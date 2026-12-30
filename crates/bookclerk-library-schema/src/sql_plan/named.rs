//! Host compiler for named `DbAtomicParams` into a generic SQL plan.
//!
//! Control flow lives in `WHERE` clauses (and a status `SELECT`) so a named
//! operation is one atomic batch with no mid-transaction round trips.
//! Consume-once ops use `DELETE … RETURNING`. Receipt wrapping is host SQL.

use crate::atomic_ops::{atomic_status, AcquireWriteGuard, DbAtomicParams};
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, DbType, DbValue, ExecuteRequest, TxnLockName,
    TypedDbStatement,
};
use sea_orm::DbErr;
use serde_json::Value as JsonValue;

#[cfg(feature = "test-support")]
use crate::atomic_ops::DbAtomicResult;
#[cfg(feature = "test-support")]
use serde_json::json;

use super::{AtomicSelection, CompiledAtomic};
use crate::entities::sign_in_counts;
use crate::store_support::{bump, bump_if_any, bump_if_stamped, LiveTopic};

/// One statement in a planned batch (SQL, binds, and structural kind).
#[derive(Clone, Debug)]
pub struct SqlStmt {
    /// Dialect-neutral SQL text.
    pub sql: String,
    /// Ordered typed binds.
    pub binds: Vec<DbValue>,
    /// Host-authored kind; adapters must not reparse SQL.
    pub kind: DbPlanStatementKind,
    /// Proven row upper bound (`0` = unproven). Host `Returning` is `1`.
    pub max_rows: u32,
}

/// Planned batch plus the index of the application-status `SELECT`.
pub struct AtomicPlan {
    /// Ordered statements that run as one SQL transaction.
    pub statements: Vec<SqlStmt>,
    /// Index of the application-status `SELECT` inside [`AtomicPlan::statements`].
    pub outcome_index: usize,
    /// Index of the payload `SELECT` when the op returns a user or identity row.
    pub payload_index: Option<usize>,
    /// `DELETE … RETURNING` consume-once; when set, expiry uses this cutoff.
    #[allow(dead_code)]
    pub consume_once: Option<(ConsumeOnceKind, String)>,
    /// When set, interpret from this `SELECT` of `bookclerk_receipts`.
    pub receipt_select_index: Option<usize>,
    /// Receipt `SELECT` at the start of the plan; a row means this attempt is a replay.
    pub prior_receipt_index: Option<usize>,
    /// SHA-256 hex of the idempotency-relevant request; compared on receipt replay.
    pub expected_hash: Option<String>,
    /// Named transaction locks the adapter takes before the first statement
    /// (empty for plans whose statements are guarded on their own).
    pub locks: Vec<TxnLockName>,
}

/// Bindings shared by every receipt select/insert in one atomic attempt.
struct ReceiptCtx {
    /// Caller-owned idempotency key reused across retries of the same attempt.
    operation_id: String,
    /// SHA-256 hex of the operation payload; a mismatch is an idempotency conflict.
    request_hash: String,
    /// Wire operation name stored on the receipt (`deleteUser`, …).
    kind: &'static str,
    /// RFC 3339 timestamp shared by every statement in this batch.
    now: String,
    /// RFC 3339 cutoff after which maintenance may prune this receipt (24 hours from `now`).
    expires_at: String,
}

#[derive(Debug, Clone, Copy)]
/// Which consume-once table a `DELETE … RETURNING` plan targets.
pub enum ConsumeOnceKind {
    /// OIDC RP state row consumed from `oidc_rp_states`.
    OidcRpState,
    /// WebAuthn challenge row consumed from `webauthn_challenges`.
    WebauthnChallenge,
}

/// Compiles a named atomic request into canonical Bookclerk SQL.
///
/// Adapters lower placeholders and functions at execute time.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when the named operation is missing or invalid.
pub fn compile_named_request(
    operation_id: &str,
    params: &DbAtomicParams,
    now: &str,
) -> std::result::Result<CompiledAtomic, DbErr> {
    let mut inner = plan_atomic(operation_id, params, now)?;
    let edition_id = if let DbAtomicParams::SetAcquireStatus { edition_id, .. } = params {
        Some(edition_id.as_str())
    } else {
        None
    };
    append_live_bump(
        &mut inner,
        live_topic_of(params),
        edition_id,
        operation_id,
        now,
    )?;
    let expected_hash = inner.expected_hash.clone().unwrap_or_default();
    // Canonical Bookclerk SQL (`?` placeholders, SQLite-shaped helpers).
    // Adapters lower placeholders and functions at execute time.
    Ok(compiled_from_inner(operation_id, inner, expected_hash))
}

/// Compiles a host-side CAS claim for one pending `event_deliveries` row.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when wrapping the plan fails.
#[allow(clippy::too_many_arguments)]
pub fn compile_claim_event_delivery(
    operation_id: &str,
    delivery_id: &str,
    owner: &str,
    lease_secs: i64,
    plugin_id: &str,
    resource_class: &str,
    max_in_flight: i64,
    now: &str,
) -> std::result::Result<CompiledAtomic, DbErr> {
    let inner = plan_claim_event_delivery_cas(
        delivery_id,
        owner,
        lease_secs,
        plugin_id,
        resource_class,
        max_in_flight,
        now,
    );
    let request_hash = {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"claimEventDelivery:");
        hasher.update(delivery_id.as_bytes());
        hasher.update(b":");
        hasher.update(owner.as_bytes());
        hasher.update(b":");
        hasher.update(lease_secs.to_string().as_bytes());
        hasher.update(b":");
        hasher.update(plugin_id.as_bytes());
        hasher.update(b":");
        hasher.update(resource_class.as_bytes());
        hasher.update(b":");
        hasher.update(max_in_flight.to_string().as_bytes());
        hex::encode(hasher.finalize())
    };
    let ctx = ReceiptCtx {
        operation_id: operation_id.to_string(),
        request_hash: request_hash.clone(),
        kind: "claimEventDelivery",
        now: now.to_string(),
        expires_at: receipt_expiry(now),
    };
    let mut wrapped = wrap_status_op(inner, &ctx, PayloadKind::JsonFromPlan);
    append_live_bump(
        &mut wrapped,
        Some(LiveTopic::Deliveries),
        None,
        operation_id,
        now,
    )?;
    Ok(compiled_from_inner(operation_id, wrapped, request_hash))
}

/// The live-socket topic whose table `op` writes, if any.
fn live_topic_of(op: &DbAtomicParams) -> Option<LiveTopic> {
    match op {
        DbAtomicParams::DeleteUser { .. }
        | DbAtomicParams::SetUserStatus { .. }
        | DbAtomicParams::SetUserPasswordHash { .. }
        | DbAtomicParams::SetUserRole { .. }
        | DbAtomicParams::ConfirmTotpEnrollment { .. }
        | DbAtomicParams::DisableUserTotp { .. }
        | DbAtomicParams::RedeemClaimTicket { .. } => Some(LiveTopic::Users),
        DbAtomicParams::EnqueueJob { .. } => Some(LiveTopic::Jobs),
        DbAtomicParams::SetAcquireStatus { .. } => Some(LiveTopic::Library),
        DbAtomicParams::DispatchEventDeliveries { .. }
        | DbAtomicParams::ClaimNextEventDelivery { .. } => Some(LiveTopic::Deliveries),
        DbAtomicParams::TakeOidcRpState { .. }
        | DbAtomicParams::TakeWebauthnChallenge { .. }
        | DbAtomicParams::ReserveJobTemp { .. }
        | DbAtomicParams::PublishDomainEvent { .. }
        | DbAtomicParams::LinkListing(_)
        | DbAtomicParams::WriteCredits(_) => None,
    }
}

/// Appends `topic`'s live counter bump as the plan's last statement, after
/// the receipt read, so no index the reply is read by moves. `edition_id`
/// is the edition an acquire status write names (the library topic's
/// probe); `None` for every other operation.
///
/// The jobs and deliveries writes stamp `updated_at` with this attempt's
/// `now`, so their bump is [`bump_if_stamped`]: it moves exactly when this
/// attempt changed a row (including a sweep that ran before an `empty`
/// outcome) and never on a replay, which writes nothing. An acquire status
/// write stamps its edition's `edition_acquisitions` row the same way. A user
/// delete leaves no row to stamp, so user operations bump when this attempt
/// wrote an `ok` receipt (a replay finds the receipt with an older
/// `created_at`).
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when the topic has no change stamp to check.
fn append_live_bump(
    plan: &mut AtomicPlan,
    topic: Option<LiveTopic>,
    edition_id: Option<&str>,
    operation_id: &str,
    now: &str,
) -> std::result::Result<(), DbErr> {
    let Some(topic) = topic else {
        return Ok(());
    };
    let bump = match topic {
        LiveTopic::Users => bump_if_any(
            topic,
            TypedDbStatement {
                sql: format!(
                    "SELECT 1 FROM bookclerk_receipts \
                     WHERE operation_id = ? AND status = '{ok}' AND created_at = ?",
                    ok = atomic_status::OK
                ),
                parameters: vec![j_str(operation_id), j_str(now)],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            },
        ),
        // The library topic has no stamped table of its own; an acquire
        // status write stamps the edition's acquisition with this attempt's
        // `now`, which a replay never writes.
        LiveTopic::Library => bump_if_any(
            topic,
            TypedDbStatement {
                sql: String::from(
                    "SELECT 1 FROM edition_acquisitions \
                     WHERE edition_id = ? AND updated_at = ? LIMIT 1",
                ),
                parameters: vec![j_str(edition_id.unwrap_or_default()), j_str(now)],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            },
        ),
        LiveTopic::Jobs
        | LiveTopic::Deliveries
        | LiveTopic::Nodes
        | LiveTopic::Consents
        | LiveTopic::Discover => {
            bump_if_stamped(topic, now).map_err(|err| DbErr::Custom(err.to_string()))?
        }
        // No change stamp to test; no named operation writes these today.
        LiveTopic::Config
        | LiveTopic::Libraries
        | LiveTopic::Playback
        | LiveTopic::Notifications
        | LiveTopic::Accounts
        | LiveTopic::Theme => bump(topic),
    };
    plan.statements.push(SqlStmt {
        sql: bump.sql,
        binds: bump.parameters,
        kind: DbPlanStatementKind::Execute,
        max_rows: 0,
    });
    Ok(())
}

/// SHA-256 hex of the idempotency-relevant fields of `op`, mapped to [`DbErr`].
fn request_hash(op: &DbAtomicParams) -> std::result::Result<String, DbErr> {
    crate::db_atomic_request_hash(op).map_err(|err| DbErr::Custom(err.to_string()))
}

/// Wire `operationKind` string stored on `bookclerk_receipts` for `op`.
pub fn operation_kind(op: &DbAtomicParams) -> &'static str {
    match op {
        DbAtomicParams::DeleteUser { .. } => "deleteUser",
        DbAtomicParams::SetUserStatus { .. } => "setUserStatus",
        DbAtomicParams::SetUserPasswordHash { .. } => "setUserPasswordHash",
        DbAtomicParams::SetUserRole { .. } => "setUserRole",
        DbAtomicParams::RedeemClaimTicket { .. } => "redeemClaimTicket",
        DbAtomicParams::TakeOidcRpState { .. } => "takeOidcRpState",
        DbAtomicParams::TakeWebauthnChallenge { .. } => "takeWebauthnChallenge",
        DbAtomicParams::EnqueueJob { .. } => "enqueueJob",
        DbAtomicParams::ReserveJobTemp { .. } => "reserveJobTemp",
        DbAtomicParams::ConfirmTotpEnrollment { .. } => "confirmTotpEnrollment",
        DbAtomicParams::DisableUserTotp { .. } => "disableUserTotp",
        DbAtomicParams::PublishDomainEvent { .. } => "publishDomainEvent",
        DbAtomicParams::SetAcquireStatus { .. } => "setAcquireStatus",
        DbAtomicParams::DispatchEventDeliveries { .. } => "dispatchEventDeliveries",
        DbAtomicParams::ClaimNextEventDelivery { .. } => "claimNextEventDelivery",
        DbAtomicParams::LinkListing(_) => "linkListing",
        DbAtomicParams::WriteCredits(_) => "writeCredits",
    }
}

/// RFC 3339 timestamp 24 hours after `now`, or `now` when the input is unparseable.
fn receipt_expiry(now: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(now)
        .map(|dt| (dt + chrono::Duration::hours(24)).to_rfc3339())
        .unwrap_or_else(|_| now.to_string())
}

/// Reject oversized or blank `publishDomainEvent` fields before hashing.
fn validate_publish_domain_event(op: &DbAtomicParams) -> std::result::Result<(), DbErr> {
    let DbAtomicParams::PublishDomainEvent {
        event_type,
        dedup_key,
        payload,
        queue_name,
        content_type,
        ..
    } = op
    else {
        return Ok(());
    };
    const MAX_PAYLOAD: usize = 65_536;
    if payload.len() > MAX_PAYLOAD {
        return Err(DbErr::Custom(format!(
            "domain event payload of {} bytes exceeds {MAX_PAYLOAD}",
            payload.len()
        )));
    }
    if dedup_key.trim().is_empty() {
        return Err(DbErr::Custom("domain event dedup_key is required".into()));
    }
    let queue = crate::models::queue_name_or_bus(queue_name);
    if !crate::models::is_valid_queue_name(queue) {
        return Err(DbErr::Custom(format!("queue name `{queue}` is invalid")));
    }
    let on_bus = queue == crate::models::CORE_EVENTS_QUEUE;
    if on_bus && event_type.trim().is_empty() {
        return Err(DbErr::Custom(
            "domain event type is required on the event bus".into(),
        ));
    }
    if !on_bus && !event_type.trim().is_empty() {
        return Err(DbErr::Custom(
            "queue message must not carry an event type".into(),
        ));
    }
    let content = content_type.trim();
    if !content.is_empty() && !matches!(content, "json" | "text" | "bytes") {
        return Err(DbErr::Custom(format!(
            "queue message content type `{content}` must be json, text, or bytes"
        )));
    }
    Ok(())
}

/// Builds the atomic batch for `op`. `now` is the RFC 3339 timestamp shared by
/// every statement in the batch (consume correlation, `updated_at`, sessions).
pub fn plan_atomic(
    operation_id: &str,
    operation: &DbAtomicParams,
    now: &str,
) -> std::result::Result<AtomicPlan, DbErr> {
    validate_publish_domain_event(operation)?;
    let inner = plan_inner(operation, now);
    let ctx = ReceiptCtx {
        operation_id: operation_id.to_string(),
        request_hash: request_hash(operation)?,
        kind: operation_kind(operation),
        now: now.to_string(),
        expires_at: receipt_expiry(now),
    };
    Ok(match operation {
        DbAtomicParams::TakeOidcRpState { state_hash } => wrap_consume_oidc(state_hash, now, &ctx),
        DbAtomicParams::TakeWebauthnChallenge { challenge_id, kind } => {
            wrap_consume_webauthn(challenge_id, kind, now, &ctx)
        }
        DbAtomicParams::DeleteUser { .. } => wrap_status_op(inner, &ctx, PayloadKind::None),
        DbAtomicParams::SetUserStatus { user_id, .. }
        | DbAtomicParams::SetUserPasswordHash { user_id, .. }
        | DbAtomicParams::SetUserRole { user_id, .. } => {
            wrap_status_op(inner, &ctx, PayloadKind::User { user_id: *user_id })
        }
        DbAtomicParams::RedeemClaimTicket { .. } => {
            wrap_status_op(inner, &ctx, PayloadKind::Identity)
        }
        DbAtomicParams::EnqueueJob { .. }
        | DbAtomicParams::ReserveJobTemp { .. }
        | DbAtomicParams::PublishDomainEvent { .. }
        | DbAtomicParams::SetAcquireStatus { .. }
        | DbAtomicParams::DispatchEventDeliveries { .. }
        | DbAtomicParams::ClaimNextEventDelivery { .. } => {
            wrap_status_op(inner, &ctx, PayloadKind::JsonFromPlan)
        }
        DbAtomicParams::ConfirmTotpEnrollment { .. }
        | DbAtomicParams::DisableUserTotp { .. }
        | DbAtomicParams::LinkListing(_)
        | DbAtomicParams::WriteCredits(_) => wrap_status_op(inner, &ctx, PayloadKind::None),
    })
}

/// A plan whose last statement is the application-status `SELECT`.
fn outcome_last(statements: Vec<SqlStmt>) -> AtomicPlan {
    let outcome_index = statements.len().saturating_sub(1);
    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Compiles `op` into the inner SQL statements before receipt wrapping.
fn plan_inner(op: &DbAtomicParams, now: &str) -> AtomicPlan {
    match op {
        DbAtomicParams::LinkListing(p) => outcome_last(super::link::plan_link_listing(p, now)),
        DbAtomicParams::WriteCredits(p) => outcome_last(super::link::plan_write_credits(p, now)),
        DbAtomicParams::DeleteUser { user_id } => plan_delete_user(*user_id),
        DbAtomicParams::SetUserStatus { user_id, status } => {
            plan_set_user_status(*user_id, status, now)
        }
        DbAtomicParams::SetUserPasswordHash {
            user_id,
            password_hash,
        } => plan_set_user_password_hash(*user_id, password_hash.as_deref(), now),
        DbAtomicParams::SetUserRole { user_id, role } => plan_set_user_role(*user_id, role, now),
        DbAtomicParams::RedeemClaimTicket {
            token_hash,
            session_hash,
            expires_at,
            user_agent,
            device_type,
            client_label,
            new_password_hash,
            password_fingerprint: _,
        } => plan_redeem_claim(
            token_hash,
            session_hash,
            expires_at,
            user_agent.as_deref(),
            device_type.as_deref(),
            client_label.as_deref(),
            new_password_hash.as_deref(),
            now,
        ),
        DbAtomicParams::TakeOidcRpState { state_hash } => plan_take_oidc_rp_state(state_hash, now),
        DbAtomicParams::TakeWebauthnChallenge { challenge_id, kind } => {
            plan_take_webauthn_challenge(challenge_id, kind, now)
        }
        DbAtomicParams::EnqueueJob {
            kind,
            payload_json,
            priority,
            max_attempts,
            max_pending,
            run_after,
        } => plan_enqueue_job(
            kind,
            payload_json,
            *priority,
            *max_attempts,
            *max_pending,
            run_after.as_deref(),
            now,
        ),
        DbAtomicParams::ReserveJobTemp {
            job_id,
            path,
            reserved_bytes,
            quota_bytes,
        } => plan_reserve_job_temp(job_id, path, *reserved_bytes, *quota_bytes, now),
        DbAtomicParams::ConfirmTotpEnrollment {
            user_id,
            format,
            ciphertext,
            cipher_algorithm,
            cipher_nonce,
            kdf_algorithm,
            kdf_salt,
            kdf_m_cost,
            kdf_t_cost,
            kdf_p_cost,
            created_at,
        } => plan_confirm_totp_enrollment(
            *user_id,
            format,
            ciphertext,
            cipher_algorithm.as_deref(),
            cipher_nonce.as_deref(),
            kdf_algorithm.as_deref(),
            kdf_salt.as_deref(),
            *kdf_m_cost,
            *kdf_t_cost,
            *kdf_p_cost,
            created_at,
            now,
        ),
        DbAtomicParams::DisableUserTotp { user_id } => plan_disable_user_totp(*user_id, now),
        DbAtomicParams::PublishDomainEvent {
            id,
            event_type,
            schema_version,
            account_id,
            source,
            correlation_id,
            causation_id,
            dedup_key,
            payload,
            ordering_key,
            queue_name,
            content_type,
            deliver_after,
        } => {
            let minted = if id.trim().is_empty() {
                uuid::Uuid::new_v4().to_string()
            } else {
                id.trim().to_string()
            };
            plan_publish_domain_event(
                &PublishRow {
                    id: &minted,
                    event_type,
                    schema_version: *schema_version,
                    account_id,
                    source,
                    correlation_id,
                    causation_id,
                    dedup_key,
                    payload,
                    ordering_key,
                    queue_name: crate::models::queue_name_or_bus(queue_name),
                    content_type: if content_type.trim().is_empty() {
                        "json"
                    } else {
                        content_type.trim()
                    },
                    deliver_after,
                },
                now,
            )
        }
        DbAtomicParams::SetAcquireStatus {
            holding_id,
            edition_id,
            status,
            storage_key,
            error_message,
            event_id,
            event_type,
            schema_version,
            event_account_id,
            source,
            correlation_id,
            causation_id,
            dedup_key,
            payload,
            ordering_key,
            deliver_after,
            guard,
        } => {
            let minted = if event_id.trim().is_empty() && !event_type.trim().is_empty() {
                uuid::Uuid::new_v4().to_string()
            } else {
                event_id.trim().to_string()
            };
            plan_set_acquire_status(
                holding_id,
                edition_id,
                status,
                storage_key.as_deref(),
                error_message.as_deref(),
                &minted,
                event_type,
                *schema_version,
                event_account_id,
                source,
                correlation_id,
                causation_id,
                dedup_key,
                payload,
                ordering_key,
                deliver_after,
                guard,
                now,
            )
        }
        DbAtomicParams::DispatchEventDeliveries {
            event_id,
            subscribers_json,
            mark_dispatched,
        } => plan_dispatch_event_deliveries(event_id, subscribers_json, *mark_dispatched, now),
        DbAtomicParams::ClaimNextEventDelivery {
            owner,
            lease_secs,
            plugin_ids_json,
            max_in_flight,
        } => {
            plan_lease_next_event_delivery(owner, *lease_secs, plugin_ids_json, *max_in_flight, now)
        }
    }
}

/// The wire statement of a planned one.
pub(super) fn typed(stmt: SqlStmt) -> TypedDbStatement {
    TypedDbStatement {
        sql: stmt.sql,
        parameters: stmt.binds,
        kind: stmt.kind,
        max_rows: stmt.max_rows,
        result_selection: match stmt.kind {
            DbPlanStatementKind::Execute => DbResultSelection::AffectedRows,
            _ => DbResultSelection::Rows,
        },
        parameter_sets: Vec::new(),
    }
}

/// Typed [`ExecuteRequest`] plus domain result-selection indexes.
///
/// `expected_hash` is the domain receipt hash: it is already bound into the
/// receipt SQL and is compared on replay via [`CompiledAtomic::expected_hash`].
/// The wire `requestHash` stays empty so host authorization stamps the
/// canonical Cap'n digest; a non-empty one is a guest retry token and must
/// equal that digest, which a domain hash never does.
fn compiled_from_inner(
    operation_id: &str,
    inner: AtomicPlan,
    expected_hash: String,
) -> CompiledAtomic {
    let statements = inner.statements.into_iter().map(typed).collect();
    CompiledAtomic {
        locks: inner.locks,
        request: ExecuteRequest {
            operation_id: operation_id.to_string(),
            request_hash: String::new(),
            statements,
            deadline_unix_ms: 0,
        },
        selection: AtomicSelection {
            outcome_index: u32::try_from(inner.outcome_index).unwrap_or(0),
            payload_index: inner.payload_index.and_then(|i| u32::try_from(i).ok()),
            prior_receipt_index: inner
                .prior_receipt_index
                .and_then(|i| u32::try_from(i).ok()),
            receipt_select_index: inner
                .receipt_select_index
                .and_then(|i| u32::try_from(i).ok()),
        },
        expected_hash,
    }
}

/// Pairs SQL text with typed binds and a structural kind.
pub(super) fn sql(text: &str, params: Vec<DbValue>) -> SqlStmt {
    let sql = text.to_string();
    let kind = authored_kind(&sql);
    let max_rows = proven_max_rows(kind, &sql);
    SqlStmt {
        sql,
        binds: params,
        kind,
        max_rows,
    }
}

/// Proven row upper bound: 1-row `Returning`, or `Select … LIMIT 1`.
pub fn proven_max_rows(kind: DbPlanStatementKind, sql: &str) -> u32 {
    match kind {
        DbPlanStatementKind::Returning => 1,
        DbPlanStatementKind::Select if select_limit_is_one(sql) => 1,
        _ => 0,
    }
}

/// True when the statement's trailing limit is exactly `LIMIT 1`.
fn select_limit_is_one(sql: &str) -> bool {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let upper = trimmed.to_ascii_uppercase();
    let Some(rest) = upper.strip_suffix("LIMIT 1") else {
        return false;
    };
    rest.ends_with(|c: char| c.is_ascii_whitespace() || c == ')')
}

/// Host-authored kind from the SQL this helper just wrote (not adapter sniffing).
pub fn authored_kind(sql: &str) -> DbPlanStatementKind {
    bookclerk_plugin_abi::guest_statement_kind(sql)
}

/// Byte offset of a top-level `RETURNING` keyword, if present.
fn find_returning_clause(sql: &str) -> Option<usize> {
    last_top_level_keyword(sql, "RETURNING")
}

/// True when `keyword` appears at parenthesis depth 0 (not inside quotes).
fn has_top_level_keyword(sql: &str, keyword: &str) -> bool {
    last_top_level_keyword(sql, keyword).is_some()
}

/// Start index of the last top-level match of `keyword` (ASCII, case-insensitive).
fn last_top_level_keyword(sql: &str, keyword: &str) -> Option<usize> {
    let want = keyword.to_ascii_uppercase();
    let mut last = None;
    for_each_top_level_keyword(sql, |idx, kw| {
        if kw.eq_ignore_ascii_case(&want) {
            last = Some(idx);
        }
    });
    last
}

/// Invokes `on_keyword` for each unquoted, top-level identifier.
fn for_each_top_level_keyword(sql: &str, mut on_keyword: impl FnMut(usize, &str)) {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    let mut in_squote = false;
    let mut in_dquote = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_squote {
            if c == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_squote = false;
            }
            i += 1;
            continue;
        }
        if in_dquote {
            if c == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_dquote = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => {
                in_squote = true;
                i += 1;
            }
            b'"' => {
                in_dquote = true;
                i += 1;
            }
            b'(' => {
                depth = depth.saturating_add(1);
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ if depth == 0 && c.is_ascii_alphabetic() => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                on_keyword(start, &sql[start..i]);
            }
            _ => i += 1,
        }
    }
}

/// Inserts a write gate before top-level `ORDER BY` / `LIMIT` / `RETURNING`.
///
/// `INSERT … VALUES` is rewritten to `INSERT … SELECT` first so a trailing
/// `WHERE` is valid SQL. Splicing before `ORDER BY`/`LIMIT` keeps
/// `INSERT … SELECT … ORDER BY … LIMIT … RETURNING` valid after the gate.
pub fn apply_write_predicate(sql: &str, kind: DbPlanStatementKind, pred: &str) -> String {
    let sql = rewrite_insert_values_to_select(sql);
    let returning_at = match kind {
        DbPlanStatementKind::Returning => find_returning_clause(&sql),
        _ => None,
    };
    let (body, returning) = if let Some(idx) = returning_at {
        (sql[..idx].trim_end(), Some(sql[idx..].trim_start()))
    } else {
        (sql.as_str(), None)
    };
    let cut = find_first_top_level_keyword(body, "ORDER")
        .or_else(|| find_first_top_level_keyword(body, "LIMIT"))
        .unwrap_or(body.len());
    let head = body[..cut].trim_end();
    let tail = body[cut..].trim_start();
    let mut out = format!("{head} {} {pred}", where_or_and(head));
    if !tail.is_empty() {
        out.push(' ');
        out.push_str(tail);
    }
    if let Some(ret) = returning {
        out.push(' ');
        out.push_str(ret);
    }
    out
}

/// Rewrites a top-level `INSERT … VALUES (…)` tuple into `INSERT … SELECT …`.
///
/// Multi-row `VALUES (…), (…)` and `DEFAULT VALUES` are left unchanged.
pub(super) fn rewrite_insert_values_to_select(sql: &str) -> String {
    if find_first_top_level_keyword(sql, "SELECT").is_some() {
        return sql.to_string();
    }
    let Some(values_at) = find_first_top_level_keyword(sql, "VALUES") else {
        return sql.to_string();
    };
    let after = skip_ascii_ws(sql, values_at + "VALUES".len());
    if sql.as_bytes().get(after) != Some(&b'(') {
        return sql.to_string();
    }
    let Some(end) = skip_balanced_parens(sql, after) else {
        return sql.to_string();
    };
    if sql[end..].trim_start().starts_with(',') {
        return sql.to_string();
    }
    let inner = sql[after + 1..end - 1].trim();
    format!("{}SELECT {inner}{}", &sql[..values_at], &sql[end..])
}

/// Byte offset of the first top-level keyword matching `want`, if present.
fn find_first_top_level_keyword(sql: &str, want: &str) -> Option<usize> {
    let mut found = None;
    for_each_top_level_keyword(sql, |idx, kw| {
        if found.is_none() && kw.eq_ignore_ascii_case(want) {
            found = Some(idx);
        }
    });
    found
}

/// Advances `i` past ASCII whitespace.
fn skip_ascii_ws(sql: &str, mut i: usize) -> usize {
    let bytes = sql.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Index just past a balanced `(...)` group starting at `start`.
fn skip_balanced_parens(sql: &str, start: usize) -> Option<usize> {
    if sql.as_bytes().get(start) != Some(&b'(') {
        return None;
    }
    let bytes = sql.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    let mut in_s = false;
    let mut in_d = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_s {
            if c == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_s = false;
            }
            i += 1;
            continue;
        }
        if in_d {
            if c == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_d = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => {
                in_s = true;
                i += 1;
            }
            b'"' => {
                in_d = true;
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// `AND` when `sql` already has a top-level `WHERE`; otherwise `WHERE`.
fn where_or_and(sql: &str) -> &'static str {
    if has_top_level_keyword(sql, "WHERE") {
        "AND"
    } else {
        "WHERE"
    }
}

/// Integer bind for a signed 64-bit column.
pub(super) fn j_i64(n: i64) -> DbValue {
    DbValue::Int64(n)
}

/// Text bind. Contents stay [`DbValue::Text`] even when they start with `b64:`.
pub(super) fn j_str(s: &str) -> DbValue {
    DbValue::Text(s.to_string())
}

/// Text bind, or an untyped SQL null when the optional value is absent.
pub(super) fn j_opt_str(s: Option<&str>) -> DbValue {
    match s {
        Some(v) => j_str(v),
        None => DbValue::Null(DbType::Unspecified),
    }
}

/// Integer bind, or a typed Int64 null when the optional value is absent.
pub(super) fn j_opt_i64(n: Option<i64>) -> DbValue {
    match n {
        Some(v) => DbValue::Int64(v),
        None => DbValue::Null(DbType::Int64),
    }
}

/// Blob bind: decode a `b64:`-prefixed string to [`DbValue::Bytes`].
///
/// Used only for BLOB columns (`ciphertext`, `kdf_salt`, `cipher_nonce`). A
/// missing or invalid `b64:` prefix is treated as the raw octet string so the
/// column never silently becomes text.
fn j_blob(s: &str) -> DbValue {
    match crate::b64_string_to_bytes(s) {
        Some(bytes) => DbValue::Bytes(bytes),
        None => DbValue::Bytes(s.as_bytes().to_vec()),
    }
}

/// Blob bind, or a typed Bytes null when the optional value is absent.
fn j_opt_blob(s: Option<&str>) -> DbValue {
    match s {
        Some(v) => j_blob(v),
        None => DbValue::Null(DbType::Bytes),
    }
}

/// Which receipt payload `SELECT` to attach after a status-gated write.
enum PayloadKind {
    /// No payload row; the receipt stores status only.
    None,
    /// Scoped to a concrete library user id.
    User {
        /// Library user id for this atomic scope.
        user_id: i64,
    },
    /// Portal-identity JSON payload after a successful claim redeem.
    Identity,
    /// Use the inner plan's payload `SELECT` as receipt JSON.
    JsonFromPlan,
}

/// Selects the receipt row for this `operation_id`, if one already exists.
fn select_receipt(ctx: &ReceiptCtx) -> SqlStmt {
    sql(
        "SELECT operation_id, request_hash, status, payload, created_at \
         FROM bookclerk_receipts WHERE operation_id = ?",
        vec![j_str(&ctx.operation_id)],
    )
}

/// Appends a `NOT EXISTS` receipt gate so writes skip when this attempt already ran.
fn gate_write(mut stmt: SqlStmt, operation_id: &str) -> SqlStmt {
    if !matches!(
        stmt.kind,
        DbPlanStatementKind::Execute | DbPlanStatementKind::Returning
    ) {
        return stmt;
    }
    stmt.binds.push(j_str(operation_id));
    stmt.sql = apply_write_predicate(
        &stmt.sql,
        stmt.kind,
        "NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)",
    );
    stmt
}

/// Like [`gate_write`], and only when this attempt's outcome `SELECT` is `ok`.
///
/// Uses the live outcome subquery, not a prior `bookclerk_receipts` row, so a
/// committed `ok` receipt cannot authorize replay mutations.
fn gate_write_when_outcome_ok(mut stmt: SqlStmt, operation_id: &str, outcome: &SqlStmt) -> SqlStmt {
    if !matches!(
        stmt.kind,
        DbPlanStatementKind::Execute | DbPlanStatementKind::Returning
    ) {
        return stmt;
    }
    stmt.binds.push(j_str(operation_id));
    stmt.binds.extend(outcome.binds.clone());
    let pred = format!(
        "NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?) \
         AND EXISTS (SELECT 1 FROM ({}) o WHERE o.status = '{ok}')",
        outcome.sql,
        ok = atomic_status::OK,
    );
    stmt.sql = apply_write_predicate(&stmt.sql, stmt.kind, &pred);
    stmt
}

/// Scratch `bookclerk_slots` key that holds this attempt's outcome bump.
fn outcome_scratch_key(operation_id: &str) -> String {
    format!("atomic-outcome:{operation_id}")
}

/// Maps an outcome status expression to a durable integer bump.
fn status_to_bump_sql(status_sql: &str) -> String {
    format!(
        "CASE {status_sql} \
            WHEN '{ok}' THEN 1 \
            WHEN '{empty}' THEN 2 \
            WHEN '{not_found}' THEN 3 \
            WHEN '{last_owner}' THEN 4 \
            WHEN '{claim_invalid}' THEN 5 \
            WHEN '{password_required}' THEN 6 \
            WHEN '{conflict}' THEN 7 \
            WHEN '{duplicate}' THEN 8 \
            WHEN '{queue_full}' THEN 9 \
            WHEN '{retry}' THEN 10 \
            ELSE 0 END",
        ok = atomic_status::OK,
        empty = atomic_status::EMPTY,
        not_found = atomic_status::NOT_FOUND,
        last_owner = atomic_status::LAST_OWNER,
        claim_invalid = atomic_status::CLAIM_INVALID,
        password_required = atomic_status::PASSWORD_REQUIRED,
        conflict = atomic_status::IDEMPOTENCY_CONFLICT,
        duplicate = atomic_status::DUPLICATE,
        queue_full = atomic_status::QUEUE_FULL,
        retry = atomic_status::RETRY,
    )
}

/// Maps a scratch bump back to an outcome status string.
fn bump_to_status_sql(bump_sql: &str) -> String {
    format!(
        "CASE {bump_sql} \
            WHEN 1 THEN '{ok}' \
            WHEN 2 THEN '{empty}' \
            WHEN 3 THEN '{not_found}' \
            WHEN 4 THEN '{last_owner}' \
            WHEN 5 THEN '{claim_invalid}' \
            WHEN 6 THEN '{password_required}' \
            WHEN 7 THEN '{conflict}' \
            WHEN 8 THEN '{duplicate}' \
            WHEN 9 THEN '{queue_full}' \
            WHEN 10 THEN '{retry}' \
            ELSE '{claim_invalid}' END",
        ok = atomic_status::OK,
        empty = atomic_status::EMPTY,
        not_found = atomic_status::NOT_FOUND,
        last_owner = atomic_status::LAST_OWNER,
        claim_invalid = atomic_status::CLAIM_INVALID,
        password_required = atomic_status::PASSWORD_REQUIRED,
        conflict = atomic_status::IDEMPOTENCY_CONFLICT,
        duplicate = atomic_status::DUPLICATE,
        queue_full = atomic_status::QUEUE_FULL,
        retry = atomic_status::RETRY,
    )
}

/// Inserts the outcome scratch row unless this `operation_id` already has a receipt.
fn snapshot_outcome_insert(ctx: &ReceiptCtx) -> SqlStmt {
    sql(
        "INSERT OR IGNORE INTO bookclerk_slots (slot_key, bump) \
         SELECT ?, 0 WHERE NOT EXISTS (\
            SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?\
         )",
        vec![
            j_str(&outcome_scratch_key(&ctx.operation_id)),
            j_str(&ctx.operation_id),
        ],
    )
}

/// Records the live outcome status before later writes can invalidate it.
fn snapshot_outcome_update(ctx: &ReceiptCtx, outcome: &SqlStmt) -> SqlStmt {
    let bump = status_to_bump_sql("o.status");
    let mut params = outcome.binds.clone();
    params.push(j_str(&outcome_scratch_key(&ctx.operation_id)));
    sql(
        &format!(
            "UPDATE bookclerk_slots SET bump = (\
                SELECT {bump} FROM ({}) o\
             ) WHERE slot_key = ? AND bump = 0",
            outcome.sql,
        ),
        params,
    )
}

/// Inserts the receipt from the pre-write outcome scratch, not a later re-read.
fn receipt_insert_from_snapshot(ctx: &ReceiptCtx) -> SqlStmt {
    let status = bump_to_status_sql("s.bump");
    sql(
        &format!(
            "INSERT INTO bookclerk_receipts (\
                operation_id, operation_kind, request_hash, status, payload, created_at, expires_at\
             ) SELECT ?, ?, ?, {status}, NULL, ?, ? \
               FROM bookclerk_slots s \
               WHERE s.slot_key = ? \
                 AND NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)"
        ),
        vec![
            j_str(&ctx.operation_id),
            j_str(ctx.kind),
            j_str(&ctx.request_hash),
            j_str(&ctx.now),
            j_str(&ctx.expires_at),
            j_str(&outcome_scratch_key(&ctx.operation_id)),
            j_str(&ctx.operation_id),
        ],
    )
}

/// Drops the outcome scratch row after the receipt is durable.
fn clear_outcome_snapshot(ctx: &ReceiptCtx) -> SqlStmt {
    sql(
        "DELETE FROM bookclerk_slots WHERE slot_key = ?",
        vec![j_str(&outcome_scratch_key(&ctx.operation_id))],
    )
}

/// Selects a claim's receipt payload from the `event_deliveries` row
/// `from_and_rest` names: the claim's fence
/// ([`crate::EventDeliveryFence`]) and nothing else.
///
/// The payload is one cell, held to the adapter's `maxCellBytes`, and a
/// delivery's checkpoint alone may fill a minimum cell. The claimer reads
/// the row itself back by the fence, a cell per column.
fn select_event_delivery_fence_payload(from_and_rest: &str) -> String {
    format!(
        "SELECT json_object(\
            'delivery_id', id, 'owner', lease_owner, 'generation', lease_generation\
         ) AS payload FROM {from_and_rest}"
    )
}

/// SQL that builds the guest user JSON object (password present as a boolean).
fn user_payload_json_sql() -> &'static str {
    "SELECT json_object(\
        'id', id, 'role', role, 'status', status, \
        'display_name', display_name, 'login_name', login_name, 'email', email, \
        'has_password', json(CASE WHEN password_hash IS NOT NULL AND password_hash != '' THEN 'true' ELSE 'false' END), \
        'security_version', security_version, 'created_at', created_at, 'updated_at', updated_at, \
        'last_seen_at', last_seen_at, 'avatar_source', avatar_source\
     ) AS payload FROM users WHERE id = ?"
}

/// Opening SQL for wrapping a portal-identity subquery as receipt payload JSON.
fn identity_payload_json_sql() -> &'static str {
    "SELECT json_object(\
        'id', id, 'provider', provider, 'external_user_id', external_user_id, \
        'label', label, 'user_id', user_id, 'created_at', created_at, 'picture_url', picture_url\
     ) AS payload FROM ("
}

/// Wraps a status-gated plan with a prior-receipt select, gated writes, and a final receipt select.
///
/// Expired receipts are removed by scheduled maintenance
/// ([`super::expired_receipt_prune`]), not by the plan.
fn wrap_status_op(plan: AtomicPlan, ctx: &ReceiptCtx, payload: PayloadKind) -> AtomicPlan {
    let outcome_index = plan.outcome_index;
    let payload_index = plan.payload_index;
    let outcome = plan.statements[outcome_index].clone();
    let payload_stmt = payload_index.and_then(|idx| plan.statements.get(idx).cloned());
    let mut statements = vec![select_receipt(ctx)];
    let prior_receipt_index = Some(0);
    for (i, stmt) in plan.statements.into_iter().enumerate() {
        if Some(i) == payload_index {
            continue;
        }
        if i == outcome_index {
            statements.push(snapshot_outcome_insert(ctx));
            statements.push(snapshot_outcome_update(ctx, &outcome));
            continue;
        }
        if i < outcome_index {
            statements.push(gate_write(stmt, &ctx.operation_id));
        } else {
            statements.push(gate_write_when_outcome_ok(
                stmt,
                &ctx.operation_id,
                &outcome,
            ));
        }
    }
    statements.push(receipt_insert_from_snapshot(ctx));
    statements.push(clear_outcome_snapshot(ctx));
    if let Some(update) = receipt_payload_update(ctx, payload, payload_stmt) {
        statements.push(update);
    }
    statements.push(select_receipt(ctx));
    let receipt_select_index = statements.len() - 1;
    AtomicPlan {
        locks: plan.locks,
        statements,
        outcome_index: 0,
        payload_index: None,
        consume_once: None,
        receipt_select_index: Some(receipt_select_index),
        prior_receipt_index,
        expected_hash: Some(ctx.request_hash.clone()),
    }
}

/// Execute-kind statement from already-owned SQL text.
fn exec_sql(sql: String, binds: Vec<DbValue>) -> SqlStmt {
    SqlStmt {
        sql,
        binds,
        kind: DbPlanStatementKind::Execute,
        max_rows: 0,
    }
}

/// Updates an `ok` receipt with user or identity JSON when the payload is still null.
fn receipt_payload_update(
    ctx: &ReceiptCtx,
    payload: PayloadKind,
    payload_stmt: Option<SqlStmt>,
) -> Option<SqlStmt> {
    match payload {
        PayloadKind::None => None,
        PayloadKind::User { user_id } => {
            let sql = format!(
                "UPDATE bookclerk_receipts SET payload = ({}) \
                 WHERE operation_id = ? AND status = '{ok}' AND payload IS NULL",
                user_payload_json_sql(),
                ok = atomic_status::OK,
            );
            Some(exec_sql(
                sql,
                vec![j_i64(user_id), j_str(&ctx.operation_id)],
            ))
        }
        PayloadKind::Identity => {
            let payload = payload_stmt?;
            let sql = format!(
                "UPDATE bookclerk_receipts SET payload = ({}{}) AS ident) \
                 WHERE operation_id = ? AND status = '{ok}' AND payload IS NULL",
                identity_payload_json_sql(),
                payload.sql,
                ok = atomic_status::OK,
            );
            let mut params = payload.binds;
            params.push(j_str(&ctx.operation_id));
            Some(exec_sql(sql, params))
        }
        PayloadKind::JsonFromPlan => {
            let payload = payload_stmt?;
            let sql = format!(
                "UPDATE bookclerk_receipts SET payload = ({}) \
                 WHERE operation_id = ? AND status IN ('{ok}', '{dup}') AND payload IS NULL",
                payload.sql,
                ok = atomic_status::OK,
                dup = atomic_status::DUPLICATE,
            );
            let mut params = payload.binds;
            params.push(j_str(&ctx.operation_id));
            Some(exec_sql(sql, params))
        }
    }
}

/// Builds the consume-once batch that copies then deletes an OIDC RP state row.
fn wrap_consume_oidc(state_hash: &str, now: &str, ctx: &ReceiptCtx) -> AtomicPlan {
    wrap_consume(
        ctx,
        "takeOidcRpState",
        "oidc_rp_states",
        "state_hash = ?",
        vec![j_str(state_hash)],
        format!("oidc:{state_hash}"),
        "json_object(\
            'provider_id', d.provider_id, 'pkce_verifier', d.pkce_verifier, \
            'nonce', d.nonce, 'purpose', d.purpose, 'user_id', d.user_id, \
            'created_at', d.created_at)",
        now,
    )
}

/// Builds the consume-once batch that copies then deletes a WebAuthn challenge row.
fn wrap_consume_webauthn(
    challenge_id: &str,
    kind: &str,
    now: &str,
    ctx: &ReceiptCtx,
) -> AtomicPlan {
    wrap_consume(
        ctx,
        "takeWebauthnChallenge",
        "webauthn_challenges",
        "challenge_id = ? AND kind = ?",
        vec![j_str(challenge_id), j_str(kind)],
        format!("webauthn:{challenge_id}:{kind}"),
        "json_object('user_id', d.user_id, 'state_json', d.state_json)",
        now,
    )
}

#[allow(clippy::too_many_arguments)]
/// Copies a consume-once row into a receipt (unique `consume_key`), then deletes the source.
fn wrap_consume(
    ctx: &ReceiptCtx,
    kind: &str,
    table: &str,
    where_sql: &str,
    where_params: Vec<DbValue>,
    consume_key: String,
    ok_json: &str,
    now: &str,
) -> AtomicPlan {
    // SQLite rejects `DELETE … RETURNING` in a subquery. Copy the row
    // into the receipt first with a unique `consume_key` so a second caller
    // cannot also observe it, then delete the source row.
    let insert_from_row = format!(
        "INSERT OR IGNORE INTO bookclerk_receipts (\
            operation_id, operation_kind, request_hash, status, payload, created_at, expires_at, consume_key\
         ) SELECT ?, ?, ?, \
            CASE WHEN d.expires_at <= ? THEN '{empty}' ELSE '{ok}' END, \
            CASE WHEN d.expires_at <= ? THEN NULL ELSE {ok_json} END, \
            ?, ?, ? \
           FROM {table} AS d \
          WHERE {where_sql} \
            AND NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)",
        empty = atomic_status::EMPTY,
        ok = atomic_status::OK,
    );
    let mut from_row_params = vec![
        j_str(&ctx.operation_id),
        j_str(kind),
        j_str(&ctx.request_hash),
        j_str(now),
        j_str(now),
        j_str(&ctx.now),
        j_str(&ctx.expires_at),
        j_str(&consume_key),
    ];
    from_row_params.extend(where_params.clone());
    from_row_params.push(j_str(&ctx.operation_id));

    let delete_sql = format!(
        "DELETE FROM {table} \
         WHERE {where_sql} \
           AND EXISTS (\
             SELECT 1 FROM bookclerk_receipts \
              WHERE operation_id = ? AND created_at = ?\
           )"
    );
    let mut delete_params = where_params;
    delete_params.push(j_str(&ctx.operation_id));
    delete_params.push(j_str(&ctx.now));

    let insert_empty = format!(
        "INSERT INTO bookclerk_receipts (\
            operation_id, operation_kind, request_hash, status, payload, created_at, expires_at, consume_key\
         ) SELECT ?, ?, ?, '{empty}', NULL, ?, ?, NULL \
          WHERE NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)",
        empty = atomic_status::EMPTY,
    );
    let empty_params = vec![
        j_str(&ctx.operation_id),
        j_str(kind),
        j_str(&ctx.request_hash),
        j_str(&ctx.now),
        j_str(&ctx.expires_at),
        j_str(&ctx.operation_id),
    ];
    let statements = vec![
        select_receipt(ctx),
        sql(&insert_from_row, from_row_params),
        sql(&delete_sql, delete_params),
        sql(&insert_empty, empty_params),
        select_receipt(ctx),
    ];
    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index: 0,
        payload_index: None,
        consume_once: None,
        receipt_select_index: Some(4),
        prior_receipt_index: Some(0),
        expected_hash: Some(ctx.request_hash.clone()),
    }
}

/// Last active owner predicate. Binds `user_id` twice.
fn last_owner_sql() -> &'static str {
    "((SELECT role FROM users WHERE id = ?) = 'owner' \
      AND (SELECT status FROM users WHERE id = ?) = 'active' \
      AND (SELECT COUNT(*) FROM users WHERE role = 'owner' AND status = 'active') <= 1)"
}

/// Bind parameters for [`last_owner_sql`], which references `user_id` twice.
fn last_owner_params(user_id: i64) -> Vec<DbValue> {
    vec![j_i64(user_id), j_i64(user_id)]
}

/// `WHERE` fragment that allows mutation only when the user exists and is not the last active owner.
fn allow_mutate_sql() -> String {
    format!(
        "EXISTS (SELECT 1 FROM users WHERE id = ?) AND NOT {}",
        last_owner_sql()
    )
}

/// Bind parameters for [`allow_mutate_sql`]: user id plus the last-owner pair.
fn allow_mutate_params(user_id: i64) -> Vec<DbValue> {
    let mut p = vec![j_i64(user_id)];
    p.extend(last_owner_params(user_id));
    p
}

/// Plans cascading deletes for a user, refusing when they are the last active owner.
pub fn plan_delete_user(user_id: i64) -> AtomicPlan {
    let mut statements = vec![
        // Also the account itself, before its sessions: storing an approval
        // takes them in that order.
        sql(
            "UPDATE users SET updated_at = updated_at \
             WHERE (role = 'owner' AND status = 'active') OR id = ?",
            vec![j_i64(user_id)],
        ),
        sql(
            &format!(
                "SELECT CASE \
                   WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                   WHEN {last_owner} THEN '{last_owner_st}' \
                   ELSE '{ok}' \
                 END AS status",
                not_found = atomic_status::NOT_FOUND,
                last_owner = last_owner_sql(),
                last_owner_st = atomic_status::LAST_OWNER,
                ok = atomic_status::OK,
            ),
            {
                let mut p = vec![j_i64(user_id)];
                p.extend(last_owner_params(user_id));
                p
            },
        ),
    ];
    let outcome_index = 1;
    let allow = allow_mutate_sql();
    let allow_p = allow_mutate_params(user_id);

    let identity_deletes = [
        "DELETE FROM account_links WHERE identity_id IN \
         (SELECT id FROM portal_identities WHERE user_id = ?) AND ",
        "DELETE FROM title_requests WHERE identity_id IN \
         (SELECT id FROM portal_identities WHERE user_id = ?) AND ",
        "DELETE FROM claim_tickets WHERE identity_id IN \
         (SELECT id FROM portal_identities WHERE user_id = ?) AND ",
        "DELETE FROM portal_sessions WHERE identity_id IN \
         (SELECT id FROM portal_identities WHERE user_id = ?) AND ",
        "DELETE FROM listening_progress WHERE identity_id IN \
         (SELECT id FROM portal_identities WHERE user_id = ?) AND ",
    ];
    for prefix in identity_deletes {
        let mut params = vec![j_i64(user_id)];
        params.extend(allow_p.clone());
        statements.push(sql(&format!("{prefix}{allow}"), params));
    }

    // Preferences keyed by one of the user's identities or by the user's
    // own subject key, in one statement so the plan stays within the
    // smallest adapter's `maxStatements`.
    let subject = format!("user:{user_id}");
    let mut prefs_p = vec![j_i64(user_id), j_str(&subject)];
    prefs_p.extend(allow_p.clone());
    statements.push(sql(
        &format!(
            "DELETE FROM user_preferences WHERE (identity_id IN \
             (SELECT id FROM portal_identities WHERE user_id = ?) OR subject_key = ?) \
             AND {allow}"
        ),
        prefs_p,
    ));

    let mut elevated_p = vec![j_i64(user_id)];
    elevated_p.extend(allow_p.clone());
    statements.push(sql(
        &format!("DELETE FROM operator_sessions WHERE elevated_from_user_id = ? AND {allow}"),
        elevated_p,
    ));

    let mut impersonate_p = vec![j_i64(user_id)];
    impersonate_p.extend(allow_p.clone());
    statements.push(sql(
        &format!(
            "UPDATE operator_sessions SET impersonating_user_id = NULL \
             WHERE impersonating_user_id = ? AND {allow}"
        ),
        impersonate_p,
    ));

    for table in [
        "oidc_auth_codes",
        "oidc_refresh_tokens",
        "webauthn_credentials",
        "webauthn_challenges",
        "oidc_rp_states",
        "user_title_state",
        "patron_controls",
        "admin_controls",
        "patron_scopes",
        "patron_sharing",
        "copy_grants",
        "holdings",
        "edition_progress",
        "playback_furthest",
        "playback_queue",
        "playback_sessions",
        "listening_slots",
        "listening_settings",
        "bookmarks",
    ] {
        let mut p = vec![j_i64(user_id)];
        p.extend(allow_p.clone());
        statements.push(sql(
            &format!("DELETE FROM {table} WHERE user_id = ? AND {allow}"),
            p,
        ));
    }

    // A person's ingest batches go with them: members first.
    let mut members_p = vec![j_i64(user_id)];
    members_p.extend(allow_p.clone());
    statements.push(sql(
        &format!(
            "DELETE FROM ingest_members WHERE batch_id IN \
             (SELECT id FROM ingest_batches WHERE user_id = ?) AND {allow}"
        ),
        members_p,
    ));
    let mut batches_p = vec![j_i64(user_id)];
    batches_p.extend(allow_p.clone());
    statements.push(sql(
        &format!("DELETE FROM ingest_batches WHERE user_id = ? AND {allow}"),
        batches_p,
    ));

    // Their second factor and the tokens of their patron links (the
    // links' rows go with the user's row).
    let mut totp_p = vec![j_str(&user_id.to_string())];
    totp_p.extend(allow_p.clone());
    statements.push(sql(
        &format!(
            "DELETE FROM encrypted_secrets WHERE kind IN ('totp', 'patron_card') \
             AND account_type = 'user' AND account_id = ? AND {allow}"
        ),
        totp_p,
    ));

    let mut ident_p = vec![j_i64(user_id)];
    ident_p.extend(allow_p.clone());
    statements.push(sql(
        &format!("DELETE FROM portal_identities WHERE user_id = ? AND {allow}"),
        ident_p,
    ));

    for table in [
        "discover_candidates",
        "discover_feeds",
        "discover_tastes",
        "discover_fetches",
        "patron_follows",
        "show_follows",
    ] {
        let mut p = vec![j_str(&subject)];
        p.extend(allow_p.clone());
        statements.push(sql(
            &format!("DELETE FROM {table} WHERE subject_key = ? AND {allow}"),
            p,
        ));
    }

    let mut user_p = vec![j_i64(user_id)];
    user_p.extend(last_owner_params(user_id));
    statements.push(sql(
        &format!(
            "DELETE FROM users WHERE id = ? AND NOT {}",
            last_owner_sql()
        ),
        user_p,
    ));

    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Plans a status update that refuses disabling the last active owner; disabling
/// drops elevated sessions, OpenID refresh grants and pending codes.
pub fn plan_set_user_status(user_id: i64, status: &str, now: &str) -> AtomicPlan {
    let last_owner_disable = format!("(? = 'disabled' AND {})", last_owner_sql());
    let mut outcome_params = vec![j_i64(user_id), j_str(status)];
    outcome_params.extend(last_owner_params(user_id));
    let statements = vec![
        sql(
            "UPDATE users SET updated_at = updated_at \
             WHERE role = 'owner' AND status = 'active'",
            vec![],
        ),
        sql(
            &format!(
                "SELECT CASE \
                   WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                   WHEN {last_owner_disable} THEN '{last_owner}' \
                   ELSE '{ok}' \
                 END AS status",
                not_found = atomic_status::NOT_FOUND,
                last_owner = atomic_status::LAST_OWNER,
                ok = atomic_status::OK,
            ),
            outcome_params,
        ),
        {
            let mut p = vec![j_str(status), j_str(now), j_i64(user_id), j_str(status)];
            p.extend(last_owner_params(user_id));
            sql(
                &format!(
                    "UPDATE users SET status = ?, updated_at = ? \
                     WHERE id = ? AND NOT {last_owner_disable}"
                ),
                p,
            )
        },
        sql(
            "DELETE FROM operator_sessions \
             WHERE elevated_from_user_id = ? AND ? = 'disabled' \
               AND EXISTS (SELECT 1 FROM users WHERE id = ? AND status = 'disabled')",
            vec![j_i64(user_id), j_str(status), j_i64(user_id)],
        ),
        // Enabling the account again must not bring its OpenID grants back.
        // Codes go first: a code being exchanged holds its row until its
        // grant is stored, so the next statement sees that grant.
        sql(
            "DELETE FROM oidc_auth_codes \
             WHERE user_id = ? AND ? = 'disabled' \
               AND EXISTS (SELECT 1 FROM users WHERE id = ? AND status = 'disabled')",
            vec![j_i64(user_id), j_str(status), j_i64(user_id)],
        ),
        sql(
            "UPDATE oidc_refresh_tokens SET revoked_at = ? \
             WHERE user_id = ? AND revoked_at IS NULL AND ? = 'disabled' \
               AND EXISTS (SELECT 1 FROM users WHERE id = ? AND status = 'disabled')",
            vec![j_str(now), j_i64(user_id), j_str(status), j_i64(user_id)],
        ),
        sql(
            "SELECT id, role, status, display_name, login_name, email, password_hash, \
                    security_version, created_at, updated_at, last_seen_at, avatar_source \
             FROM users WHERE id = ?",
            vec![j_i64(user_id)],
        ),
    ];
    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index: 1,
        payload_index: Some(6),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Plans a password-hash write that bumps `security_version`, clears elevated sessions, and
/// ends the account's sign-in lockouts and OpenID grants.
fn plan_set_user_password_hash(user_id: i64, password_hash: Option<&str>, now: &str) -> AtomicPlan {
    let account = sign_in_counts::user_account(user_id);
    let [forget_counts, forget_clients] =
        sign_in_counts::FORGET_ACCOUNT_SQL.map(|forget| sql(forget, vec![j_str(&account)]));
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                &format!(
                    "SELECT CASE \
                       WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                       ELSE '{ok}' \
                     END AS status",
                    not_found = atomic_status::NOT_FOUND,
                    ok = atomic_status::OK,
                ),
                vec![j_i64(user_id)],
            ),
            sql(
                "UPDATE users SET password_hash = ?, security_version = security_version + 1, \
                        updated_at = ? \
                 WHERE id = ?",
                vec![j_opt_str(password_hash), j_str(now), j_i64(user_id)],
            ),
            sql(
                "DELETE FROM operator_sessions WHERE elevated_from_user_id = ?",
                vec![j_i64(user_id)],
            ),
            forget_counts,
            forget_clients,
            sql(
                "SELECT id, role, status, display_name, login_name, email, password_hash, \
                        security_version, created_at, updated_at, last_seen_at, avatar_source \
                 FROM users WHERE id = ?",
                vec![j_i64(user_id)],
            ),
            // A new password also ends the account's OpenID refresh grants and
            // pending codes. The payload above is the account's row, which
            // neither statement changes. Codes go first, as in
            // `plan_set_user_status`.
            sql(
                "DELETE FROM oidc_auth_codes WHERE user_id = ?",
                vec![j_i64(user_id)],
            ),
            sql(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND revoked_at IS NULL",
                vec![j_str(now), j_i64(user_id)],
            ),
        ],
        outcome_index: 0,
        payload_index: Some(5),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Plans TOTP confirm: replace primary secret, drop pending, set `totp_enabled`.
#[allow(clippy::too_many_arguments)]
fn plan_confirm_totp_enrollment(
    user_id: i64,
    format: &str,
    ciphertext: &str,
    cipher_algorithm: Option<&str>,
    cipher_nonce: Option<&str>,
    kdf_algorithm: Option<&str>,
    kdf_salt: Option<&str>,
    kdf_m_cost: Option<i64>,
    kdf_t_cost: Option<i64>,
    kdf_p_cost: Option<i64>,
    created_at: &str,
    now: &str,
) -> AtomicPlan {
    let account_id = user_id.to_string();
    let created = if created_at.is_empty() {
        now
    } else {
        created_at
    };
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                &format!(
                    "SELECT CASE \
                       WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                       ELSE '{ok}' \
                     END AS status",
                    not_found = atomic_status::NOT_FOUND,
                    ok = atomic_status::OK,
                ),
                vec![j_i64(user_id)],
            ),
            sql(
                "DELETE FROM encrypted_secrets \
                 WHERE kind = 'totp' AND provider = 'local' AND account_type = 'user' \
                   AND account_id = ? AND name IN ('primary', 'pending')",
                vec![j_str(&account_id)],
            ),
            sql(
                "INSERT INTO encrypted_secrets (\
                    kind, provider, account_type, account_id, name, format, ciphertext, \
                    kdf_algorithm, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, \
                    cipher_algorithm, cipher_nonce, created_at, updated_at\
                 ) SELECT 'totp', 'local', 'user', ?, 'primary', ?, ?, \
                    ?, ?, ?, ?, ?, \
                    ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM users WHERE id = ?)",
                vec![
                    j_str(&account_id),
                    j_str(format),
                    j_blob(ciphertext),
                    j_opt_str(kdf_algorithm),
                    j_opt_blob(kdf_salt),
                    j_opt_i64(kdf_m_cost),
                    j_opt_i64(kdf_t_cost),
                    j_opt_i64(kdf_p_cost),
                    j_opt_str(cipher_algorithm),
                    j_opt_blob(cipher_nonce),
                    j_str(created),
                    j_str(now),
                    j_i64(user_id),
                ],
            ),
            sql(
                "UPDATE users SET totp_enabled = 1, updated_at = ? WHERE id = ?",
                vec![j_str(now), j_i64(user_id)],
            ),
        ],
        outcome_index: 0,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Plans TOTP disable: drop secrets and clear `totp_enabled`.
fn plan_disable_user_totp(user_id: i64, now: &str) -> AtomicPlan {
    let account_id = user_id.to_string();
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                &format!(
                    "SELECT CASE \
                       WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                       ELSE '{ok}' \
                     END AS status",
                    not_found = atomic_status::NOT_FOUND,
                    ok = atomic_status::OK,
                ),
                vec![j_i64(user_id)],
            ),
            sql(
                "DELETE FROM encrypted_secrets \
                 WHERE kind = 'totp' AND provider = 'local' AND account_type = 'user' \
                   AND account_id = ? AND name IN ('primary', 'pending')",
                vec![j_str(&account_id)],
            ),
            sql(
                "UPDATE users SET totp_enabled = 0, updated_at = ? WHERE id = ?",
                vec![j_str(now), j_i64(user_id)],
            ),
            // Recovery codes go with the last second factor, in the same
            // write, so no code outlives it.
            sql(
                &format!(
                    "DELETE FROM recovery_codes WHERE user_id = ? AND NOT {}",
                    crate::store::recovery_codes::HAS_SECOND_FACTOR
                ),
                vec![j_i64(user_id), j_i64(user_id)],
            ),
        ],
        outcome_index: 0,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Plans a role change that refuses demoting the last active owner and drops elevated sessions.
pub fn plan_set_user_role(user_id: i64, role: &str, now: &str) -> AtomicPlan {
    let last_owner_demote = format!("(? != 'owner' AND {})", last_owner_sql());
    let mut outcome_params = vec![j_i64(user_id), j_str(role)];
    outcome_params.extend(last_owner_params(user_id));
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                "UPDATE users SET updated_at = updated_at \
                 WHERE role = 'owner' AND status = 'active'",
                vec![],
            ),
            sql(
                &format!(
                    "SELECT CASE \
                       WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = ?) THEN '{not_found}' \
                       WHEN {last_owner_demote} THEN '{last_owner}' \
                       ELSE '{ok}' \
                     END AS status",
                    not_found = atomic_status::NOT_FOUND,
                    last_owner = atomic_status::LAST_OWNER,
                    ok = atomic_status::OK,
                ),
                outcome_params,
            ),
            {
                let mut p = vec![j_i64(user_id), j_i64(user_id), j_str(role), j_str(role)];
                p.extend(last_owner_params(user_id));
                sql(
                    &format!(
                        "DELETE FROM operator_sessions \
                         WHERE elevated_from_user_id = ? \
                           AND EXISTS (SELECT 1 FROM users WHERE id = ? AND role != ?) \
                           AND NOT {last_owner_demote}"
                    ),
                    p,
                )
            },
            {
                let mut p = vec![j_str(role), j_str(now), j_i64(user_id), j_str(role)];
                p.extend(last_owner_params(user_id));
                sql(
                    &format!(
                        "UPDATE users SET role = ?, updated_at = ? \
                         WHERE id = ? AND NOT {last_owner_demote}"
                    ),
                    p,
                )
            },
            sql(
                "SELECT id, role, status, display_name, login_name, email, password_hash, \
                        security_version, created_at, updated_at, last_seen_at, avatar_source \
                 FROM users WHERE id = ?",
                vec![j_i64(user_id)],
            ),
        ],
        outcome_index: 1,
        payload_index: Some(4),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

#[allow(clippy::too_many_arguments)]
/// Marks a claim ticket redeemed, optionally sets a local password, and inserts the portal session.
pub fn plan_redeem_claim(
    token_hash: &str,
    session_hash: &str,
    expires_at: &str,
    user_agent: Option<&str>,
    device_type: Option<&str>,
    client_label: Option<&str>,
    new_password_hash: Option<&str>,
    now: &str,
) -> AtomicPlan {
    let password_provided = i64::from(new_password_hash.is_some());
    let token = j_str(token_hash);
    let now_v = j_str(now);
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                "UPDATE claim_tickets SET redeemed_at = ? \
                 WHERE token_hash = ? AND redeemed_at IS NULL AND expires_at > ? \
                   AND identity_id IS NOT NULL \
                   AND EXISTS (SELECT 1 FROM portal_identities WHERE id = claim_tickets.identity_id) \
                   AND NOT EXISTS ( \
                         SELECT 1 FROM portal_identities i \
                         WHERE i.id = claim_tickets.identity_id \
                           AND i.provider = 'local' \
                           AND i.user_id IS NOT NULL \
                           AND NOT EXISTS (SELECT 1 FROM users WHERE id = i.user_id) \
                       ) \
                   AND NOT EXISTS ( \
                         SELECT 1 FROM portal_identities i \
                         JOIN users u ON u.id = i.user_id \
                         WHERE i.id = claim_tickets.identity_id \
                           AND i.provider = 'local' \
                           AND u.password_hash IS NULL \
                           AND ? = 0 \
                       )",
                vec![
                    now_v.clone(),
                    token.clone(),
                    now_v.clone(),
                    DbValue::Int64(password_provided),
                ],
            ),
            sql(
                "DELETE FROM operator_sessions \
                 WHERE elevated_from_user_id IN ( \
                         SELECT i.user_id FROM claim_tickets t \
                         JOIN portal_identities i ON i.id = t.identity_id \
                         JOIN users u ON u.id = i.user_id \
                         WHERE t.token_hash = ? AND t.redeemed_at = ? \
                           AND i.provider = 'local' \
                           AND u.password_hash IS NULL \
                           AND ? = 1 \
                       )",
                vec![
                    token.clone(),
                    now_v.clone(),
                    DbValue::Int64(password_provided),
                ],
            ),
            sql(
                "UPDATE users SET password_hash = ?, \
                        security_version = security_version + 1, \
                        updated_at = ? \
                 WHERE ? = 1 AND password_hash IS NULL AND id IN ( \
                         SELECT i.user_id FROM claim_tickets t \
                         JOIN portal_identities i ON i.id = t.identity_id \
                         WHERE t.token_hash = ? AND t.redeemed_at = ? \
                           AND i.provider = 'local' AND i.user_id IS NOT NULL \
                       )",
                vec![
                    j_opt_str(new_password_hash),
                    now_v.clone(),
                    DbValue::Int64(password_provided),
                    token.clone(),
                    now_v.clone(),
                ],
            ),
            sql(
                "INSERT INTO portal_sessions ( \
                    token_hash, identity_id, expires_at, created_at, last_used_at, \
                    user_agent, device_type, client_label \
                 ) \
                 SELECT ?, t.identity_id, ?, ?, ?, ?, ?, ? \
                   FROM claim_tickets t \
                  WHERE t.token_hash = ? AND t.redeemed_at = ? AND t.identity_id IS NOT NULL",
                vec![
                    j_str(session_hash),
                    j_str(expires_at),
                    now_v.clone(),
                    now_v.clone(),
                    j_opt_str(user_agent),
                    j_opt_str(device_type),
                    j_opt_str(client_label),
                    token.clone(),
                    now_v.clone(),
                ],
            ),
            sql(
                &format!(
                    "SELECT CASE \
                       WHEN EXISTS ( \
                              SELECT 1 FROM claim_tickets t \
                              JOIN portal_sessions s ON s.token_hash = ? \
                             WHERE t.token_hash = ? AND t.redeemed_at = ? \
                           ) THEN '{ok}' \
                       WHEN EXISTS ( \
                              SELECT 1 FROM claim_tickets t \
                              JOIN portal_identities i ON i.id = t.identity_id \
                              JOIN users u ON u.id = i.user_id \
                             WHERE t.token_hash = ? AND t.redeemed_at IS NULL \
                               AND t.expires_at > ? \
                               AND i.provider = 'local' \
                               AND u.password_hash IS NULL \
                               AND ? = 0 \
                           ) THEN '{password_required}' \
                       ELSE '{claim_invalid}' \
                     END AS status",
                    ok = atomic_status::OK,
                    password_required = atomic_status::PASSWORD_REQUIRED,
                    claim_invalid = atomic_status::CLAIM_INVALID,
                ),
                vec![
                    j_str(session_hash),
                    token.clone(),
                    now_v.clone(),
                    token.clone(),
                    now_v.clone(),
                    DbValue::Int64(password_provided),
                ],
            ),
            sql(
                "SELECT i.id, i.provider, i.external_user_id, i.label, i.user_id, i.created_at, \
                        i.picture_url \
                   FROM portal_identities i \
                   JOIN claim_tickets t ON t.identity_id = i.id \
                  WHERE t.token_hash = ? AND t.redeemed_at = ?",
                vec![token, now_v],
            ),
        ],
        outcome_index: 4,
        payload_index: Some(5),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Inner `DELETE … RETURNING` for an OIDC RP state; wrapping adds the receipt copy.
pub fn plan_take_oidc_rp_state(state_hash: &str, now: &str) -> AtomicPlan {
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![sql(
            "DELETE FROM oidc_rp_states \
             WHERE state_hash = ? \
             RETURNING provider_id, pkce_verifier, nonce, purpose, user_id, expires_at, \
             created_at",
            vec![j_str(state_hash)],
        )],
        outcome_index: 0,
        payload_index: Some(0),
        consume_once: Some((ConsumeOnceKind::OidcRpState, now.to_string())),
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Inner `DELETE … RETURNING` for a WebAuthn challenge; wrapping adds the receipt copy.
pub fn plan_take_webauthn_challenge(challenge_id: &str, kind: &str, now: &str) -> AtomicPlan {
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![sql(
            "DELETE FROM webauthn_challenges \
             WHERE challenge_id = ? AND kind = ? \
             RETURNING user_id, state_json, expires_at",
            vec![j_str(challenge_id), j_str(kind)],
        )],
        outcome_index: 0,
        payload_index: Some(0),
        consume_once: Some((ConsumeOnceKind::WebauthnChallenge, now.to_string())),
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Dedup + cap + insert for a durable job row.
pub fn plan_enqueue_job(
    kind: &str,
    payload_json: &str,
    priority: i64,
    max_attempts: i64,
    max_pending: i64,
    run_after: Option<&str>,
    now: &str,
) -> AtomicPlan {
    let run_after = run_after.unwrap_or(now);
    // The same key the ORM path admits under (`JobKind::dedup_key`), so
    // every kind, including ones added later, dedups per its own payload.
    let dedup = match (
        crate::models::JobKind::parse(kind),
        serde_json::from_str::<crate::models::JobPayload>(payload_json),
    ) {
        (Some(job_kind), Ok(payload)) => job_kind.dedup_key(&payload),
        _ => format!("{kind}:unknown"),
    };
    let job_id = format!("{}-{}", kind, uuid::Uuid::new_v4());
    // A key admitted once counts a job in any state as the existing one,
    // so a cancelled or failed send is answered as a duplicate (the caller
    // links it, and the delivery is dropped as ended) rather than replaced.
    let existing = if crate::models::dedup_admits_once(&dedup) {
        "1 = 1"
    } else {
        "state IN ('pending', 'running')"
    };
    let mut statements = Vec::new();
    statements.push(sql(
        &format!(
            "INSERT INTO jobs (\
                    id, kind, state, priority, resource_class, payload, progress, \
                    attempt_count, max_attempts, run_after, lease_owner, lease_expires_at, \
                    dedup_key, error_kind, error_message, cancel_requested, \
                    created_at, updated_at, started_at, finished_at, lease_generation, \
                    trace_parent\
                 ) SELECT ?, ?, 'pending', ?, 'network', ?, \
                    NULL, 0, ?, ?, NULL, NULL, ?, NULL, NULL, 0, ?, ?, NULL, NULL, 0, ? \
                 WHERE NOT EXISTS (\
                    SELECT 1 FROM jobs WHERE dedup_key = ? AND {existing}\
                 ) AND (SELECT COUNT(*) FROM jobs WHERE state IN ('pending', 'running')) < ?"
        ),
        vec![
            j_str(&job_id),
            j_str(kind),
            j_i64(priority),
            j_str(payload_json),
            j_i64(max_attempts.max(1)),
            j_str(run_after),
            j_str(&dedup),
            j_str(now),
            j_str(now),
            j_str(&crate::store::current_trace_parent()),
            j_str(&dedup),
            j_i64(max_pending.max(0)),
        ],
    ));
    statements.push(sql(
                &format!("SELECT CASE \
                    WHEN EXISTS (SELECT 1 FROM jobs WHERE dedup_key = ? AND state IN ('pending','running') \
                         AND created_at = ?) THEN 'ok' \
                    WHEN EXISTS (SELECT 1 FROM jobs WHERE dedup_key = ? AND {existing}) \
                         THEN 'duplicate' \
                    ELSE 'queueFull' END AS status"),
                vec![j_str(&dedup), j_str(now), j_str(&dedup)],
            ));
    statements.push(sql(
        &format!(
            "SELECT json_object('id', id) AS payload FROM jobs \
                 WHERE dedup_key = ? AND {existing} \
                 ORDER BY created_at ASC LIMIT 1"
        ),
        vec![j_str(&dedup)],
    ));
    AtomicPlan {
        locks: vec![super::job_queue_lock()],
        statements,
        outcome_index: 1,
        payload_index: Some(2),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Reserve scratch bytes when the sum of reservations stays at or under the quota.
fn plan_reserve_job_temp(
    job_id: &str,
    path: &str,
    reserved_bytes: i64,
    quota_bytes: i64,
    now: &str,
) -> AtomicPlan {
    let statements = vec![
        sql(
        "INSERT OR IGNORE INTO job_temp_paths (job_id, path, created_at, reserved_bytes) \
                 SELECT ?, ?, ?, 0 WHERE NOT EXISTS (\
                    SELECT 1 FROM job_temp_paths WHERE job_id = ? AND path = ?\
                 )",
        vec![
            j_str(job_id),
            j_str(path),
            j_str(now),
            j_str(job_id),
            j_str(path),
        ],
    ),
        sql(
        "UPDATE job_temp_paths SET reserved_bytes = ? \
                 WHERE job_id = ? AND path = ? \
                   AND (SELECT COALESCE(SUM(reserved_bytes), 0) FROM job_temp_paths) \
                       - reserved_bytes + ? <= ?",
        vec![
            j_i64(reserved_bytes),
            j_str(job_id),
            j_str(path),
            j_i64(reserved_bytes),
            j_i64(quota_bytes),
        ],
    ),
        sql(
                "SELECT CASE WHEN EXISTS (\
                    SELECT 1 FROM job_temp_paths WHERE job_id = ? AND path = ? AND reserved_bytes = ?\
                 ) THEN 'ok' ELSE 'notFound' END AS status",
                vec![j_str(job_id), j_str(path), j_i64(reserved_bytes)],
            ),
    ];
    AtomicPlan {
        locks: vec![super::job_queue_lock()],
        statements,
        outcome_index: 2,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// One outbox row to insert through [`plan_publish_domain_event`].
struct PublishRow<'a> {
    /// Minted event id.
    id: &'a str,
    /// Event type (empty on plugin-owned queues).
    event_type: &'a str,
    /// Payload schema version.
    schema_version: i64,
    /// Tenant / account id.
    account_id: &'a str,
    /// Producer id.
    source: &'a str,
    /// Trace correlation id.
    correlation_id: &'a str,
    /// Causing id.
    causation_id: &'a str,
    /// Producer idempotency key.
    dedup_key: &'a str,
    /// Encoded payload.
    payload: &'a str,
    /// FIFO key.
    ordering_key: &'a str,
    /// Resolved queue name.
    queue_name: &'a str,
    /// Resolved content type.
    content_type: &'a str,
    /// RFC 3339 earliest delivery time, or empty.
    deliver_after: &'a str,
}

/// Insert a domain event unless `(queue_name, account_id, source, event_type,
/// dedup_key)` already exists.
fn plan_publish_domain_event(row: &PublishRow<'_>, now: &str) -> AtomicPlan {
    let dedup_binds = || {
        vec![
            j_str(row.queue_name),
            j_str(row.account_id),
            j_str(row.source),
            j_str(row.event_type),
            j_str(row.dedup_key),
        ]
    };
    let mut insert_binds = vec![
        j_str(row.id),
        j_str(row.event_type),
        j_i64(row.schema_version.max(1)),
        j_str(now),
        j_str(row.account_id),
        j_str(row.source),
        j_str(row.correlation_id),
        j_str(row.causation_id),
        j_str(row.dedup_key),
        j_str(row.payload),
        j_str(row.ordering_key),
        j_str(now),
        j_str(row.queue_name),
        j_str(row.content_type),
        j_str(row.deliver_after),
        j_str(&crate::store::current_trace_parent()),
    ];
    insert_binds.extend(dedup_binds());
    let mut status_binds = vec![j_str(row.id)];
    status_binds.extend(dedup_binds());
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                "INSERT INTO domain_events (\
                    id, event_type, schema_version, occurred_at, account_id, source, \
                    correlation_id, causation_id, dedup_key, payload, ordering_key, \
                    dispatch_state, created_at, wake_pending, queue_name, content_type, \
                    deliver_after, trace_parent\
                 ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, 1, ?, ?, ?, ? \
                 WHERE NOT EXISTS (\
                    SELECT 1 FROM domain_events \
                    WHERE queue_name = ? AND account_id = ? AND source = ? \
                      AND event_type = ? AND dedup_key = ?\
                 )",
                insert_binds,
            ),
            sql(
                "SELECT CASE \
                    WHEN EXISTS (SELECT 1 FROM domain_events WHERE id = ?) THEN 'ok' \
                    WHEN EXISTS (SELECT 1 FROM domain_events \
                         WHERE queue_name = ? AND account_id = ? AND source = ? \
                           AND event_type = ? AND dedup_key = ?) \
                         THEN 'duplicate' \
                    ELSE 'notFound' END AS status",
                status_binds,
            ),
            sql(
                "SELECT json_object('id', id) AS payload FROM domain_events \
                 WHERE queue_name = ? AND account_id = ? AND source = ? \
                   AND event_type = ? AND dedup_key = ? LIMIT 1",
                dedup_binds(),
            ),
        ],
        outcome_index: 1,
        payload_index: Some(2),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Write an edition's acquire state for holding `holding_id` and insert its
/// event, in one batch.
///
/// Every statement runs only while the holding still holds the edition:
/// the holding was read before the write, and a revoke or rescan may have
/// removed it since. The outcome is `notFound` when it no longer does.
///
/// The batch decides against the state the last writer of the edition
/// committed, on every engine:
///
/// 1. It takes the edition row's lock first
///    ([`crate::store::acquire_state_sql::lock_edition_row`]). Every
///    writer of an edition's acquire state does, so under PostgreSQL
///    `READ COMMITTED` the statements after it start once the previous
///    writer committed and see its writes, including the holding that
///    writer acquired through (the owner-liveness subquery of the update
///    would otherwise read a snapshot taken before that holding existed).
///    A missing row is serialized by the insert that creates it.
/// 2. A `book_acquired` dedup key ends with the edition's announce round
///    ([`crate::store::acquire_state_sql::ANNOUNCED_KEY`]), so one that
///    only repeats an acquire already announced in this round inserts
///    nothing. Any other event starts the next round
///    ([`crate::store::acquire_state_sql::advance_announce_round`]). Both
///    are decided after the lock, in lock order.
/// 3. A [`AcquireWriteGuard::ReleaseUnstored`] write decides once, in its
///    event's insert: the edition is acquired by the holding and no
///    destination holds a stored copy other than the losing copy as it was
///    read. The row update then applies exactly when that event was
///    inserted, so the outcome (`ok`, else `empty`), the event and the row
///    always agree, whatever commits between the statements.
#[allow(clippy::too_many_arguments)]
fn plan_set_acquire_status(
    holding_id: &str,
    edition_id: &str,
    status: &str,
    storage_key: Option<&str>,
    error_message: Option<&str>,
    event_id: &str,
    event_type: &str,
    schema_version: i64,
    event_account_id: &str,
    source: &str,
    correlation_id: &str,
    causation_id: &str,
    dedup_key: &str,
    payload: &str,
    ordering_key: &str,
    deliver_after: &str,
    guard: &AcquireWriteGuard,
    now: &str,
) -> AtomicPlan {
    use crate::store::acquire_state_sql::{
        advance_announce_round, announced_key_binds, holds_binds, inserted_here_binds,
        lock_edition_row, release_unstored_guard, replaced_binds, ANNOUNCED_KEY, HOLDS,
        INSERTED_HERE, REPLACED, WRITER_GONE,
    };
    let holds = || holds_binds(holding_id, edition_id);
    let (guard_sql, guard_binds) = match guard {
        AcquireWriteGuard::Plain => (String::new(), Vec::new()),
        AcquireWriteGuard::ReleaseUnstored { losing } => {
            release_unstored_guard(holding_id, edition_id, losing.as_ref())
        }
    };
    // A `book_acquired` key ends with the edition's announce round; any
    // other event's key is its own and starts the next round.
    let announces = event_type == crate::BOOK_ACQUIRED;
    let (key_sql, key_binds) = if announces {
        (
            ANNOUNCED_KEY,
            announced_key_binds(dedup_key, edition_id).to_vec(),
        )
    } else {
        ("?", vec![j_str(dedup_key)])
    };
    let gated = |mut binds: Vec<DbValue>| {
        binds.extend(holds());
        binds.extend(guard_binds.iter().cloned());
        binds
    };
    let (lock_sql, lock_binds) = lock_edition_row(edition_id);
    let mut event_binds = vec![
        j_str(event_id),
        j_str(event_type),
        j_i64(schema_version.max(1)),
        j_str(now),
        j_str(event_account_id),
        j_str(source),
        j_str(correlation_id),
        j_str(causation_id),
    ];
    event_binds.extend(key_binds.iter().cloned());
    event_binds.extend([
        j_str(payload),
        j_str(ordering_key),
        j_str(now),
        j_str(deliver_after),
        j_str(&crate::store::current_trace_parent()),
        j_str(event_type),
        j_str(event_account_id),
        j_str(source),
        j_str(event_type),
    ]);
    event_binds.extend(key_binds.iter().cloned());
    let event_binds = gated(event_binds);
    let status_stmt = match guard {
        AcquireWriteGuard::Plain => sql(
            &format!("SELECT CASE WHEN {HOLDS} THEN 'ok' ELSE 'notFound' END AS status"),
            holds().to_vec(),
        ),
        // The release's event is inserted exactly when its guard held, and
        // its row update applies exactly when the event was inserted.
        AcquireWriteGuard::ReleaseUnstored { .. } => {
            let mut binds = inserted_here_binds(event_id, now).to_vec();
            binds.extend(holds());
            sql(
                &format!(
                    "SELECT CASE WHEN {INSERTED_HERE} THEN 'ok' \
                        WHEN NOT {HOLDS} THEN 'notFound' \
                        ELSE 'empty' END AS status"
                ),
                binds,
            )
        }
    };
    let set_binds = vec![
        j_str(status),
        j_opt_str(storage_key),
        j_opt_str(error_message),
        j_str(holding_id),
        j_str(now),
        j_str(edition_id),
    ];
    let status_update = match guard {
        AcquireWriteGuard::Plain => {
            let mut binds = set_binds;
            binds.push(j_str(holding_id));
            // An acquire that replaced the copy the row names moves the row
            // to its own, whichever holding acquired it first.
            let replaced = match storage_key {
                Some(key) if status == crate::models::AcquireStatus::Acquired.as_str() => {
                    binds.extend(replaced_binds(edition_id, key));
                    format!(" OR {REPLACED}")
                }
                _ => String::new(),
            };
            sql(
                &format!(
                    "UPDATE edition_acquisitions SET status = ?, storage_key = ?, \
                        error_message = ?, holding_id = ?, updated_at = ? \
                     WHERE edition_id = ? \
                       AND (status != 'acquired' OR holding_id = ? \
                            OR {WRITER_GONE}{replaced}) \
                       AND {HOLDS}"
                ),
                gated(binds),
            )
        }
        // A release applies exactly when its event was inserted above: the
        // guard is not evaluated again, so a copy stored between the two
        // statements cannot leave the event without the write.
        AcquireWriteGuard::ReleaseUnstored { .. } => {
            let mut binds = set_binds;
            binds.extend(inserted_here_binds(event_id, now));
            sql(
                &format!(
                    "UPDATE edition_acquisitions SET status = ?, storage_key = ?, \
                        error_message = ?, holding_id = ?, updated_at = ? \
                     WHERE edition_id = ? AND {INSERTED_HERE}"
                ),
                binds,
            )
        }
    };
    let mut statements = vec![
        sql(&lock_sql, lock_binds.clone()),
        // The edition's row: created when missing, then set unless
        // another holding that still sells it acquired it (that holding's
        // writes alone change an acquired edition, except that an acquire
        // which replaced the stored copy names its own).
        sql(
            &format!(
                "INSERT OR IGNORE INTO edition_acquisitions (\
                        edition_id, status, storage_key, error_message, holding_id, updated_at\
                     ) SELECT ?, ?, ?, ?, ?, ? \
                     WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) AND {HOLDS}{guard_sql}"
            ),
            gated(vec![
                j_str(edition_id),
                j_str(status),
                j_opt_str(storage_key),
                j_opt_str(error_message),
                j_str(holding_id),
                j_str(now),
                j_str(edition_id),
            ]),
        ),
        // The row's lock again: when the row did not exist at the first
        // lock, this batch either created it above or waited on the batch
        // that did; either way the decisions below run under the lock, so
        // no other writer commits between the announcement and the update.
        sql(&lock_sql, lock_binds.clone()),
        // The event, decided against the state before the update below.
        sql(
            &format!(
                "INSERT INTO domain_events (\
                        id, event_type, schema_version, occurred_at, account_id, source, \
                        correlation_id, causation_id, dedup_key, payload, ordering_key, \
                        dispatch_state, created_at, wake_pending, deliver_after, trace_parent\
                     ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, {key_sql}, ?, ?, 'pending', ?, 1, ?, ? \
                     WHERE ? != '' AND NOT EXISTS (\
                        SELECT 1 FROM domain_events \
                        WHERE queue_name = 'core.events' AND account_id = ? AND source = ? \
                          AND event_type = ? AND dedup_key = {key_sql}\
                     ) AND {HOLDS}{guard_sql}"
            ),
            event_binds,
        ),
        status_update,
    ];
    // Any event other than an announcement starts the edition's next
    // announce round.
    if !announces {
        let (round_sql, round_binds) = advance_announce_round(edition_id, event_id, now);
        statements.push(sql(&round_sql, round_binds));
    }
    let outcome_index = statements.len();
    statements.push(status_stmt);
    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index,
        payload_index: None,
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Create deliveries from a JSON subscriber array; mark dispatched only on the last page.
fn plan_dispatch_event_deliveries(
    event_id: &str,
    subscribers_json: &str,
    mark_dispatched: bool,
    now: &str,
) -> AtomicPlan {
    let subs: Vec<JsonValue> = serde_json::from_str(subscribers_json).unwrap_or_default();
    let mut statements = Vec::new();
    let mut page_plugins: Vec<String> = Vec::new();
    for sub in &subs {
        let plugin_id = sub
            .get("pluginId")
            .or_else(|| sub.get("plugin_id"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .trim();
        if plugin_id.is_empty() {
            continue;
        }
        let resource = sub
            .get("resourceClass")
            .or_else(|| sub.get("resource_class"))
            .and_then(JsonValue::as_str)
            .unwrap_or("network");
        if resource != "network" {
            continue;
        }
        let max_attempts = sub
            .get("maxAttempts")
            .or_else(|| sub.get("max_attempts"))
            .and_then(JsonValue::as_i64)
            .unwrap_or(crate::models::EVENT_DELIVERY_MAX_ATTEMPTS)
            .max(1);
        let delivery_id = format!("{event_id}:{plugin_id}");
        page_plugins.push(plugin_id.to_string());
        statements.push(sql(
            "INSERT OR IGNORE INTO event_deliveries (\
                id, event_id, plugin_id, idempotency_key, state, attempt_count, max_attempts, \
                lease_owner, lease_expires_at, lease_generation, run_after, invocation_sequence, \
                resume_pending, checkpoint_json, checkpoint_schema_version, ordering_key, \
                outcome, error_message, created_at, updated_at, cancel_requested, resource_class, \
                wake_event_type, wake_filter_json, wake_grants_json, queue_name, trace_parent\
             ) SELECT ?, ?, ?, ?, 'pending', 0, ?, NULL, NULL, 0, \
                MAX(?, COALESCE((SELECT deliver_after FROM domain_events WHERE id = ?), '')), \
                0, 0, NULL, 0, \
                COALESCE((SELECT ordering_key FROM domain_events WHERE id = ?), ''), \
                NULL, NULL, ?, ?, 0, 'network', '', '', '', \
                COALESCE((SELECT queue_name FROM domain_events WHERE id = ?), 'core.events'), \
                COALESCE((SELECT trace_parent FROM domain_events WHERE id = ?), '') \
             WHERE EXISTS (SELECT 1 FROM domain_events WHERE id = ?) \
             RETURNING id",
            vec![
                j_str(&delivery_id),
                j_str(event_id),
                j_str(plugin_id),
                j_str(&delivery_id),
                j_i64(max_attempts),
                j_str(now),
                j_str(event_id),
                j_str(event_id),
                j_str(now),
                j_str(now),
                j_str(event_id),
                j_str(event_id),
                j_str(event_id),
            ],
        ));
    }
    if mark_dispatched {
        statements.push(sql(
            "INSERT OR IGNORE INTO event_outbox_stats (\
                id, retries_total, suspensions_total, dead_letters_total, \
                dispatch_latency_ms_sum, dispatch_count, handler_latency_ms_sum, handler_count\
             ) SELECT 1, 0, 0, 0, 0, 0, 0, 0 WHERE TRUE",
            vec![],
        ));
        // Dispatch latency is clamped to 24 days so the millisecond value
        // fits Postgres `int4`, which `CAST(… AS INTEGER)` lowers to there.
        statements.push(sql(
            "UPDATE event_outbox_stats SET \
                dispatch_count = dispatch_count + 1, \
                dispatch_latency_ms_sum = dispatch_latency_ms_sum + MAX(0, \
                    CAST(MIN(julianday(?) - julianday((SELECT created_at FROM domain_events WHERE id = ?)), 24.0) \
                        * 86400000 AS INTEGER)\
                ) \
             WHERE id = 1 AND EXISTS (\
                SELECT 1 FROM domain_events WHERE id = ? AND dispatch_state = 'pending'\
             )",
            vec![j_str(now), j_str(event_id), j_str(event_id)],
        ));
        statements.push(sql(
            "UPDATE domain_events SET dispatch_state = 'dispatched' \
             WHERE id = ? AND dispatch_state = 'pending'",
            vec![j_str(event_id)],
        ));
    }
    let outcome_index = statements.len();
    statements.push(sql(
        "SELECT CASE WHEN EXISTS (SELECT 1 FROM domain_events WHERE id = ?) \
            THEN 'ok' ELSE 'notFound' END AS status",
        vec![j_str(event_id)],
    ));
    let payload_index = statements.len();
    let mut created_binds = vec![j_str(event_id), j_str(now)];
    let plugin_placeholders = if page_plugins.is_empty() {
        created_binds.push(j_str(""));
        "?".to_string()
    } else {
        created_binds.extend(page_plugins.iter().map(|p| j_str(p)));
        vec!["?"; page_plugins.len()].join(", ")
    };
    statements.push(sql(
        &format!(
            "SELECT json_object('created', \
                (SELECT COUNT(*) FROM event_deliveries \
                 WHERE event_id = ? AND created_at = ? AND plugin_id IN ({plugin_placeholders}))) \
             AS payload"
        ),
        created_binds,
    ));
    AtomicPlan {
        locks: Vec::new(),
        statements,
        outcome_index,
        payload_index: Some(payload_index),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Conditional CAS claim of one pending event delivery (host already filtered eligibility).
fn plan_claim_event_delivery_cas(
    delivery_id: &str,
    owner: &str,
    lease_secs: i64,
    plugin_id: &str,
    resource_class: &str,
    max_in_flight: i64,
    now: &str,
) -> AtomicPlan {
    let expires = chrono::DateTime::parse_from_rfc3339(now)
        .map(|dt| (dt + chrono::Duration::seconds(lease_secs.max(5))).to_rfc3339())
        .unwrap_or_else(|_| now.to_string());
    let class = if resource_class.trim().is_empty() {
        "network"
    } else {
        resource_class.trim()
    };
    let statements = vec![
        sql(
        "UPDATE event_deliveries SET \
            state = 'running', \
            attempt_count = CASE WHEN resume_pending = 1 THEN MAX(attempt_count, 1) ELSE attempt_count + 1 END, \
            resume_pending = 0, \
            lease_owner = ?, \
            lease_expires_at = ?, \
            lease_generation = lease_generation + 1, \
            updated_at = ? \
         WHERE id = ? AND state = 'pending' \
           AND ( \
                SELECT COUNT(*) FROM event_deliveries running \
                WHERE running.plugin_id = ? \
                  AND running.state = 'running' \
                  AND COALESCE(running.resource_class, 'network') = ? \
           ) < ?",
        vec![
            j_str(owner),
            j_str(&expires),
            j_str(now),
            j_str(delivery_id),
            j_str(plugin_id),
            j_str(class),
            j_i64(max_in_flight.max(0)),
        ],
    ),
        sql(
        "SELECT CASE WHEN EXISTS (\
            SELECT 1 FROM event_deliveries \
            WHERE id = ? AND state = 'running' AND lease_owner = ? AND updated_at = ?\
         ) THEN 'ok' ELSE 'empty' END AS status",
        vec![j_str(delivery_id), j_str(owner), j_str(now)],
    ),
        sql(
        &select_event_delivery_fence_payload(
            "event_deliveries \
         WHERE id = ? AND state = 'running' AND lease_owner = ? AND updated_at = ?",
        ),
        vec![j_str(delivery_id), j_str(owner), j_str(now)],
    ),
    ];
    let outcome_index = statements.len() - 2;
    let payload_index = statements.len() - 1;
    AtomicPlan {
        locks: vec![super::event_inflight_lock(plugin_id, class)],
        statements,
        outcome_index,
        payload_index: Some(payload_index),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

/// Conditional claim of the next pending event delivery.
fn plan_lease_next_event_delivery(
    owner: &str,
    lease_secs: i64,
    plugin_ids_json: &str,
    max_in_flight: i64,
    now: &str,
) -> AtomicPlan {
    let expires = chrono::DateTime::parse_from_rfc3339(now)
        .map(|dt| (dt + chrono::Duration::seconds(lease_secs.max(5))).to_rfc3339())
        .unwrap_or_else(|_| now.to_string());
    let ids_json = if plugin_ids_json.trim().is_empty() {
        "[]"
    } else {
        plugin_ids_json
    };
    AtomicPlan {
        locks: Vec::new(),
        statements: vec![
            sql(
                "UPDATE event_deliveries SET \
                    state = 'rejected', \
                    outcome = 'reject', \
                    error_message = 'unknown event resource class `' || resource_class || '`', \
                    updated_at = ? \
                 WHERE id IN (\
                    SELECT id FROM event_deliveries \
                    WHERE state = 'pending' \
                      AND COALESCE(resource_class, 'network') != 'network' \
                      AND COALESCE(resource_class, '') != '' \
                    LIMIT 32\
                 )",
                vec![j_str(now)],
            ),
            sql(
                "UPDATE event_deliveries SET \
                    state = 'running', \
                    attempt_count = CASE WHEN resume_pending = 1 THEN MAX(attempt_count, 1) ELSE attempt_count + 1 END, \
                    resume_pending = 0, \
                    lease_owner = ?, \
                    lease_expires_at = ?, \
                    lease_generation = lease_generation + 1, \
                    updated_at = ? \
                 WHERE id = (\
                    SELECT d.id FROM event_deliveries d \
                    WHERE d.state = 'pending' AND d.run_after <= ? \
                      AND d.plugin_id IN (SELECT value FROM json_each(?)) \
                      AND COALESCE(d.resource_class, 'network') = 'network' \
                      AND NOT EXISTS (\
                        SELECT 1 FROM event_deliveries earlier \
                        WHERE earlier.plugin_id = d.plugin_id \
                          AND earlier.ordering_key = d.ordering_key \
                          AND earlier.ordering_key != '' \
                          AND earlier.created_at < d.created_at \
                          AND earlier.state IN ('pending', 'running')\
                      ) \
                      AND ( \
                        SELECT COUNT(*) FROM event_deliveries running \
                        WHERE running.plugin_id = d.plugin_id \
                          AND running.state = 'running' \
                          AND COALESCE(running.resource_class, 'network') = COALESCE(d.resource_class, 'network') \
                      ) < ? \
                    ORDER BY d.created_at ASC LIMIT 1\
                 ) AND state = 'pending'",
                vec![
                    j_str(owner),
                    j_str(&expires),
                    j_str(now),
                    j_str(now),
                    j_str(ids_json),
                    j_i64(max_in_flight.max(0)),
                ],
            ),
            sql(
                "SELECT CASE WHEN EXISTS (\
                    SELECT 1 FROM event_deliveries WHERE lease_owner = ? AND state = 'running' \
                    AND updated_at = ?\
                 ) THEN 'ok' ELSE 'empty' END AS status",
                vec![j_str(owner), j_str(now)],
            ),
            sql(
                &select_event_delivery_fence_payload(
                    "event_deliveries \
                 WHERE lease_owner = ? AND state = 'running' AND updated_at = ? \
                 ORDER BY lease_generation DESC LIMIT 1",
                ),
                vec![j_str(owner), j_str(now)],
            ),
        ],
        outcome_index: 2,
        payload_index: Some(3),
        consume_once: None,
        receipt_select_index: None,
        prior_receipt_index: None,
        expected_hash: None,
    }
}

#[cfg(feature = "test-support")]
#[derive(Debug, Clone)]
/// Rows returned by one statement of an atomic batch reply.
pub struct BatchStmtResult {
    /// Result rows for this statement; empty when the statement did not return rows.
    pub rows: Vec<JsonValue>,
}

#[cfg(feature = "test-support")]
/// Maps batch rows onto a [`DbAtomicResult`], preferring a prior or final receipt when present.
pub fn interpret_atomic(plan: &AtomicPlan, results: &[BatchStmtResult]) -> DbAtomicResult {
    if let Some(idx) = plan.prior_receipt_index {
        if let Some(row) = results.get(idx).and_then(|r| r.rows.first()) {
            return interpret_receipt(Some(row), plan.expected_hash.as_deref().unwrap_or(""), true);
        }
    }
    if let Some(idx) = plan.receipt_select_index {
        return interpret_receipt(
            results.get(idx).and_then(|r| r.rows.first()),
            plan.expected_hash.as_deref().unwrap_or(""),
            false,
        );
    }
    if let Some((kind, now)) = &plan.consume_once {
        return interpret_consume_once(*kind, now, results.get(plan.outcome_index));
    }
    let Some(outcome) = results.get(plan.outcome_index).and_then(|r| r.rows.first()) else {
        return DbAtomicResult::with_status(atomic_status::CLAIM_INVALID);
    };
    let status = outcome
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or(atomic_status::CLAIM_INVALID);
    if status != atomic_status::OK {
        return DbAtomicResult::with_status(status);
    }
    let Some(payload_index) = plan.payload_index else {
        return DbAtomicResult::ok_unit();
    };
    let Some(row) = results.get(payload_index).and_then(|r| r.rows.first()) else {
        return DbAtomicResult::with_status(atomic_status::NOT_FOUND);
    };
    if row.get("provider").is_some() {
        DbAtomicResult::ok(identity_payload(row))
    } else {
        DbAtomicResult::ok(user_payload(row))
    }
}

#[cfg(feature = "test-support")]
/// Decodes a receipt row, flagging an idempotency conflict when `request_hash` differs.
fn interpret_receipt(
    row: Option<&JsonValue>,
    expected_hash: &str,
    replayed: bool,
) -> DbAtomicResult {
    let Some(row) = row else {
        return DbAtomicResult::with_status(atomic_status::EMPTY);
    };
    let stored_hash = row
        .get("request_hash")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    if stored_hash != expected_hash {
        return DbAtomicResult::with_status(atomic_status::IDEMPOTENCY_CONFLICT);
    }
    let status = row
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or(atomic_status::EMPTY);
    let created_at = row
        .get("created_at")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    let mut result = DbAtomicResult::with_status(status);
    // As in production: a duplicate carries the record it folded into.
    if status == atomic_status::OK || status == atomic_status::DUPLICATE {
        result.payload = decode_receipt_payload(row.get("payload"));
    }
    result.replayed = replayed;
    result.receipt_created_at = created_at;
    result
}

#[cfg(feature = "test-support")]
/// Parses a receipt `payload` cell, accepting JSON objects or a JSON-encoded string.
#[cfg(feature = "test-support")]
fn decode_receipt_payload(value: Option<&JsonValue>) -> Option<JsonValue> {
    match value {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::String(s)) => serde_json::from_str(s)
            .ok()
            .or_else(|| Some(JsonValue::String(s.clone()))),
        Some(other) => Some(other.clone()),
    }
}

/// Interprets a consume-once `RETURNING` row as empty when missing or already expired.
#[cfg(feature = "test-support")]
fn interpret_consume_once(
    kind: ConsumeOnceKind,
    now: &str,
    result: Option<&BatchStmtResult>,
) -> DbAtomicResult {
    let Some(row) = result.and_then(|r| r.rows.first()) else {
        return DbAtomicResult::with_status(atomic_status::EMPTY);
    };
    let expired = row
        .get("expires_at")
        .and_then(JsonValue::as_str)
        .map(|expires_at| expires_at <= now)
        .unwrap_or(true);
    if expired {
        return DbAtomicResult::with_status(atomic_status::EMPTY);
    }
    match kind {
        ConsumeOnceKind::OidcRpState => DbAtomicResult::ok(oidc_rp_state_payload(row)),
        ConsumeOnceKind::WebauthnChallenge => DbAtomicResult::ok(webauthn_challenge_payload(row)),
    }
}

/// Guest user JSON: `has_password` is derived; the hash itself is never returned.
#[cfg(feature = "test-support")]
fn user_payload(row: &JsonValue) -> JsonValue {
    let has_password = match row.get("password_hash") {
        Some(JsonValue::Null) | None => false,
        Some(JsonValue::String(s)) => !s.is_empty(),
        Some(_) => true,
    };
    json!({
        "id": row.get("id").cloned().unwrap_or(JsonValue::Null),
        "role": row.get("role").cloned().unwrap_or(JsonValue::Null),
        "status": row.get("status").cloned().unwrap_or(JsonValue::Null),
        "display_name": row.get("display_name").cloned().unwrap_or(JsonValue::Null),
        "login_name": row.get("login_name").cloned().unwrap_or(JsonValue::Null),
        "email": row.get("email").cloned().unwrap_or(JsonValue::Null),
        "has_password": has_password,
        "security_version": row.get("security_version").cloned().unwrap_or(JsonValue::from(0)),
        "created_at": row.get("created_at").cloned().unwrap_or(JsonValue::Null),
        "updated_at": row.get("updated_at").cloned().unwrap_or(JsonValue::Null),
        "last_seen_at": row.get("last_seen_at").cloned().unwrap_or(JsonValue::Null),
        "avatar_source": row.get("avatar_source").cloned().unwrap_or(JsonValue::Null),
    })
}

/// Guest portal-identity JSON after a successful claim redeem.
#[cfg(feature = "test-support")]
fn identity_payload(row: &JsonValue) -> JsonValue {
    json!({
        "id": row.get("id").cloned().unwrap_or(JsonValue::Null),
        "provider": row.get("provider").cloned().unwrap_or(JsonValue::Null),
        "external_user_id": row.get("external_user_id").cloned().unwrap_or(JsonValue::Null),
        "label": row.get("label").cloned().unwrap_or(JsonValue::Null),
        "user_id": row.get("user_id").cloned().unwrap_or(JsonValue::Null),
        "created_at": row.get("created_at").cloned().unwrap_or(JsonValue::Null),
        "picture_url": row.get("picture_url").cloned().unwrap_or(JsonValue::Null),
    })
}

/// Guest OIDC RP-state JSON (provider, PKCE verifier, nonce, purpose, user).
#[cfg(feature = "test-support")]
fn oidc_rp_state_payload(row: &JsonValue) -> JsonValue {
    json!({
        "provider_id": row.get("provider_id").cloned().unwrap_or(JsonValue::Null),
        "pkce_verifier": row.get("pkce_verifier").cloned().unwrap_or(JsonValue::Null),
        "nonce": row.get("nonce").cloned().unwrap_or(JsonValue::Null),
        "purpose": row.get("purpose").cloned().unwrap_or(JsonValue::Null),
        "user_id": row.get("user_id").cloned().unwrap_or(JsonValue::Null),
        "created_at": row.get("created_at").cloned().unwrap_or(JsonValue::Null),
    })
}

/// Guest WebAuthn challenge JSON (`user_id` plus opaque `state_json`).
#[cfg(feature = "test-support")]
fn webauthn_challenge_payload(row: &JsonValue) -> JsonValue {
    json!({
        "user_id": row.get("user_id").cloned().unwrap_or(JsonValue::Null),
        "state_json": row.get("state_json").cloned().unwrap_or(JsonValue::Null),
    })
}
