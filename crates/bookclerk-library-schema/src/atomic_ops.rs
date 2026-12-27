//! Host-owned named atomic operations and interpreted results.
//!
//! Database guests execute typed [`bookclerk_plugin_abi::ExecuteRequest`]
//! batches and return [`bookclerk_plugin_abi::ExecuteReply`]. The host
//! compiles [`DbAtomicParams`] and interprets [`DbAtomicResult`].

use bookclerk_plugin_abi::DbTiming;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::error::{LibraryError, Result};

/// Application status strings produced by host plan interpretation.
pub mod atomic_status {
    /// Operation committed with the expected payload (or no payload).
    pub const OK: &str = "ok";
    /// Consume-once lookup found nothing (or the row was expired).
    pub const EMPTY: &str = "empty";
    /// Target row does not exist.
    pub const NOT_FOUND: &str = "notFound";
    /// Refused: would remove the last active owner.
    pub const LAST_OWNER: &str = "lastOwner";
    /// Claim ticket missing, expired, or already redeemed.
    pub const CLAIM_INVALID: &str = "claimInvalid";
    /// Local claim login needs a password; the ticket was not consumed.
    pub const PASSWORD_REQUIRED: &str = "passwordRequired";
    /// Same `operationId` reused with a different request body.
    pub const IDEMPOTENCY_CONFLICT: &str = "idempotencyConflict";
    /// Job admit found an equivalent pending/running row.
    pub const DUPLICATE: &str = "duplicate";
    /// Job admit refused because the pending+running cap was reached.
    pub const QUEUE_FULL: &str = "queueFull";
    /// Another writer changed the rows a listing link read; resolve again.
    pub const RETRY: &str = "retry";
}

/// Which edition state a [`DbAtomicParams::SetAcquireStatus`] write may
/// replace, decided by the batch itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AcquireWriteGuard {
    /// Write under the holding rules alone: the writing holding must still
    /// hold the edition, and an edition another holding that still sells it
    /// acquired keeps its state, unless this write is of an acquire that
    /// replaced the stored copy that state names: the new key is recorded
    /// as stored and the old one no longer is.
    #[default]
    Plain,
    /// Release an acquired edition whose copies are gone: write (and
    /// publish) only while the edition is acquired by the writing holding
    /// (or by one that no longer sells it) and no destination other than
    /// `losing` holds a stored copy of it.
    ///
    /// A copy an acquire records after this write's read of the copies is
    /// seen by the batch, so the release never leaves a stored copy behind
    /// an edition that reads not acquired.
    #[serde(rename_all = "camelCase")]
    ReleaseUnstored {
        /// The copy being lost, which does not count as stored while it is
        /// still the version that was read; `None` when every stored copy
        /// counts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        losing: Option<LosingCopy>,
    },
}

/// The stored copy a release sets aside: the copy at `destination` as it
/// was read, identified by its `write_id`.
///
/// Every copy write sets a fresh `write_id`, so a copy at that destination
/// written since (an acquire stored it again, even within the same second)
/// counts as stored.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LosingCopy {
    /// The destination whose copy is being lost.
    pub destination: String,
    /// The copy's `edition_copies.write_id` when it was read.
    pub write_id: String,
}

/// Named atomic library operation compiled by the host into a generic plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum DbAtomicParams {
    /// Delete a first-party user and personal data (last-owner guarded).
    #[serde(rename_all = "camelCase")]
    DeleteUser {
        /// `users.id` to delete.
        user_id: i64,
    },
    /// Set `users.status` (`active` / `disabled`; last-owner guarded).
    #[serde(rename_all = "camelCase")]
    SetUserStatus {
        /// `users.id` to update.
        user_id: i64,
        /// Canonical status string (`active` or `disabled`).
        status: String,
    },
    /// Set or clear the Argon2id password hash and bump `security_version`.
    #[serde(rename_all = "camelCase")]
    SetUserPasswordHash {
        /// `users.id` to update.
        user_id: i64,
        /// New hash, or `null` to clear.
        password_hash: Option<String>,
    },
    /// Set `users.role` (last-owner guarded on demotion).
    #[serde(rename_all = "camelCase")]
    SetUserRole {
        /// `users.id` to update.
        user_id: i64,
        /// Canonical role string (`owner` / `administrator` / `member`).
        role: String,
    },
    /// Consume a claim ticket, optionally set a first password, mint a session.
    #[serde(rename_all = "camelCase")]
    RedeemClaimTicket {
        /// SHA-256 hex digest of the claim ticket.
        token_hash: String,
        /// SHA-256 hex digest of the new portal session token.
        session_hash: String,
        /// RFC 3339 expiry for the minted session.
        expires_at: String,
        /// Raw User-Agent captured at session mint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_agent: Option<String>,
        /// Best-effort device class.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_type: Option<String>,
        /// Best-effort OS / client label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_label: Option<String>,
        /// Argon2id hash to set when the local user has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_password_hash: Option<String>,
        /// Domain-separated HMAC of the invite password for idempotency.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        password_fingerprint: Option<String>,
    },
    /// Consume a one-time OIDC RP state (`DELETE` + expiry check).
    #[serde(rename_all = "camelCase")]
    TakeOidcRpState {
        /// SHA-256 hex digest of the OAuth `state` parameter.
        state_hash: String,
    },
    /// Consume a one-time WebAuthn challenge (`DELETE` + expiry check).
    #[serde(rename_all = "camelCase")]
    TakeWebauthnChallenge {
        /// Public ceremony id returned to the browser.
        challenge_id: String,
        /// `register`, `login`, or `elevate`.
        kind: String,
    },
    /// Admit a durable job (dedup + pending cap + insert).
    #[serde(rename_all = "camelCase")]
    EnqueueJob {
        /// Job kind wire string (`scan`, `acquire`, `listen_sync`, `integration_scan`).
        kind: String,
        /// Versioned command envelope JSON.
        payload_json: String,
        /// Higher values are claimed first.
        priority: i64,
        /// Maximum claims before a failure is terminal.
        max_attempts: i64,
        /// Global cap on pending+running rows.
        max_pending: i64,
        /// Optional RFC 3339 delay before the job becomes claimable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_after: Option<String>,
    },
    /// Reserve scratch-quota bytes for one job path.
    #[serde(rename_all = "camelCase")]
    ReserveJobTemp {
        /// Owning job id.
        job_id: String,
        /// Absolute filesystem path.
        path: String,
        /// Bytes to reserve for this path.
        reserved_bytes: i64,
        /// Global reserved-bytes cap.
        quota_bytes: i64,
    },
    /// Promote a sealed TOTP secret to `primary` and set `users.totp_enabled`.
    #[serde(rename_all = "camelCase")]
    ConfirmTotpEnrollment {
        /// `users.id` to enroll.
        user_id: i64,
        /// Payload format (`sealed-v2`).
        format: String,
        /// Sealed TOTP secret bytes (`b64:…`).
        ciphertext: String,
        /// Cipher algorithm identifier, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cipher_algorithm: Option<String>,
        /// AEAD nonce (`b64:…`), if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cipher_nonce: Option<String>,
        /// KDF algorithm; no current format has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kdf_algorithm: Option<String>,
        /// KDF salt (`b64:…`); no current format has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kdf_salt: Option<String>,
        /// KDF memory cost in KiB; no current format has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kdf_m_cost: Option<i64>,
        /// KDF iterations; no current format has any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kdf_t_cost: Option<i64>,
        /// KDF parallel lanes; no current format has any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kdf_p_cost: Option<i64>,
        /// RFC 3339 timestamp to store as `created_at` on the primary row.
        created_at: String,
    },
    /// Delete TOTP secrets and clear `users.totp_enabled`.
    #[serde(rename_all = "camelCase")]
    DisableUserTotp {
        /// `users.id` to disable.
        user_id: i64,
    },
    /// Persist a domain event in the outbox (dedup on eventType+dedupKey).
    #[serde(rename_all = "camelCase")]
    PublishDomainEvent {
        /// Stable event id (UUID).
        id: String,
        /// Event type (`book_acquired`).
        event_type: String,
        /// Payload schema version.
        schema_version: i64,
        /// Tenant / account id.
        #[serde(default)]
        account_id: String,
        /// Producer plugin id; empty when unknown.
        #[serde(default)]
        source: String,
        /// Trace correlation id.
        #[serde(default)]
        correlation_id: String,
        /// Causing event or job id.
        #[serde(default)]
        causation_id: String,
        /// Unique with `eventType`.
        dedup_key: String,
        /// Bounded JSON payload.
        payload: String,
        /// FIFO key copied onto deliveries.
        #[serde(default)]
        ordering_key: String,
        /// Queue name; empty means the domain-event bus (`core.events`).
        #[serde(default)]
        queue_name: String,
        /// Body encoding (`json`, `text`, `bytes`); empty means `json`.
        #[serde(default)]
        content_type: String,
        /// RFC 3339 earliest delivery time; empty means now.
        #[serde(default)]
        deliver_after: String,
    },
    /// Write an edition's acquire state for the account holding that made
    /// the write, and publish its event in the same batch.
    #[serde(rename_all = "camelCase")]
    SetAcquireStatus {
        /// The account holding (`holdings.id`) that wrote the state; every
        /// statement is gated on it still holding `edition_id`.
        holding_id: String,
        /// The edition whose `edition_acquisitions` row is written.
        edition_id: String,
        /// Acquire status string (`acquired`, `downloading`, …).
        status: String,
        /// Object-storage key for the primary audio artifact.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage_key: Option<String>,
        /// Optional failure message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
        /// Event id when publishing; empty skips the outbox insert.
        #[serde(default)]
        event_id: String,
        /// Event type when publishing (`book_acquired`).
        #[serde(default)]
        event_type: String,
        /// Payload schema version.
        #[serde(default)]
        schema_version: i64,
        /// Tenant / account id on the event.
        #[serde(default)]
        event_account_id: String,
        /// Producer plugin id; empty when unknown.
        #[serde(default)]
        source: String,
        /// Trace correlation id.
        #[serde(default)]
        correlation_id: String,
        /// Causing event or job id.
        #[serde(default)]
        causation_id: String,
        /// Unique with `eventType`.
        #[serde(default)]
        dedup_key: String,
        /// Bounded JSON payload.
        #[serde(default)]
        payload: String,
        /// FIFO key copied onto deliveries.
        #[serde(default)]
        ordering_key: String,
        /// RFC 3339 earliest delivery time of the event (the spec's
        /// delay); empty means now.
        #[serde(default)]
        deliver_after: String,
        /// Which edition state the write may replace; a plain write by
        /// default.
        #[serde(default)]
        guard: AcquireWriteGuard,
    },
    /// Create per-subscriber deliveries and mark the event dispatched.
    #[serde(rename_all = "camelCase")]
    DispatchEventDeliveries {
        /// Parent event id.
        event_id: String,
        /// JSON array of `{ "pluginId": "…" }` subscriber snapshots.
        subscribers_json: String,
        /// When true, this page is the last snapshot and may mark the parent dispatched.
        #[serde(default = "default_mark_dispatched")]
        mark_dispatched: bool,
    },
    /// Claim the next ready event delivery for `owner`.
    #[serde(rename_all = "camelCase")]
    ClaimNextEventDelivery {
        /// Worker id stored as `lease_owner`.
        owner: String,
        /// Lease length in seconds.
        lease_secs: i64,
        /// JSON array of plugin ids this worker can execute (`[]` claims nothing).
        #[serde(default)]
        plugin_ids_json: String,
        /// Library-wide max `running` deliveries per `(plugin_id, resource_class)`.
        #[serde(default = "default_claim_max_in_flight")]
        max_in_flight: i64,
    },
    /// Write one resolved store listing: new work, expression and edition,
    /// identifiers, the listing, its holding, conflicts and events.
    ///
    /// Answers `retry` when another writer stored the listing or claimed a
    /// strong identifier first.
    LinkListing(Box<crate::library_link::ListingLinkParams>),
    /// Write contributors, credits, series and series entries (idempotent).
    WriteCredits(Box<crate::library_link::CreditBatchParams>),
}

impl DbAtomicParams {
    /// The operation's name as its `op` tag spells it, for logs: a fixed
    /// word that carries none of the operation's values.
    #[must_use]
    pub fn op_name(&self) -> &'static str {
        match self {
            Self::DeleteUser { .. } => "deleteUser",
            Self::SetUserStatus { .. } => "setUserStatus",
            Self::SetUserPasswordHash { .. } => "setUserPasswordHash",
            Self::SetUserRole { .. } => "setUserRole",
            Self::RedeemClaimTicket { .. } => "redeemClaimTicket",
            Self::TakeOidcRpState { .. } => "takeOidcRpState",
            Self::TakeWebauthnChallenge { .. } => "takeWebauthnChallenge",
            Self::EnqueueJob { .. } => "enqueueJob",
            Self::ReserveJobTemp { .. } => "reserveJobTemp",
            Self::ConfirmTotpEnrollment { .. } => "confirmTotpEnrollment",
            Self::DisableUserTotp { .. } => "disableUserTotp",
            Self::PublishDomainEvent { .. } => "publishDomainEvent",
            Self::SetAcquireStatus { .. } => "setAcquireStatus",
            Self::DispatchEventDeliveries { .. } => "dispatchEventDeliveries",
            Self::ClaimNextEventDelivery { .. } => "claimNextEventDelivery",
            Self::LinkListing(_) => "linkListing",
            Self::WriteCredits(_) => "writeCredits",
        }
    }
}

/// Serde default: one in-flight event delivery per (plugin, class).
fn default_claim_max_in_flight() -> i64 {
    1
}

/// Serde default: last dispatch page marks the parent event dispatched.
fn default_mark_dispatched() -> bool {
    true
}

/// Host-interpreted result of a named atomic operation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DbAtomicResult {
    /// Application outcome (`ok`, `empty`, `notFound`, `lastOwner`, …).
    pub status: String,
    /// Op-specific record when `status` is `ok`, or the existing record a
    /// `duplicate` folded into (`enqueueJob`, `publishDomainEvent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<JsonValue>,
    /// Echo of the request `operationId`.
    #[serde(default)]
    pub operation_id: String,
    /// True when this result was loaded from a durable receipt.
    #[serde(default)]
    pub replayed: bool,
    /// RFC 3339 timestamp when the receipt was first written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_created_at: Option<String>,
    /// Handler/engine timing. Not hashed for idempotency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<DbTiming>,
}

impl DbAtomicResult {
    /// Successful operation with a JSON payload.
    #[must_use]
    pub fn ok(payload: JsonValue) -> Self {
        Self {
            status: atomic_status::OK.into(),
            payload: Some(payload),
            operation_id: String::new(),
            replayed: false,
            receipt_created_at: None,
            timing: None,
        }
    }

    /// Successful operation with no payload (`deleteUser`).
    #[must_use]
    pub fn ok_unit() -> Self {
        Self {
            status: atomic_status::OK.into(),
            payload: None,
            operation_id: String::new(),
            replayed: false,
            receipt_created_at: None,
            timing: None,
        }
    }

    /// Application failure or empty consume-once result (no payload).
    #[must_use]
    pub fn with_status(status: &str) -> Self {
        Self {
            status: status.to_string(),
            payload: None,
            operation_id: String::new(),
            replayed: false,
            receipt_created_at: None,
            timing: None,
        }
    }
}

/// SHA-256 hex digest of the idempotency-relevant fields of `op`.
///
/// Claim redeem omits `expires_at`, client metadata, and the randomized Argon2
/// `new_password_hash`. Idempotency uses `password_fingerprint` (HMAC of the
/// plaintext password) so a retry with a fresh Argon2 salt still matches.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn db_atomic_request_hash(op: &DbAtomicParams) -> Result<String> {
    let bytes = match op {
        DbAtomicParams::RedeemClaimTicket {
            token_hash,
            session_hash,
            password_fingerprint,
            ..
        } => serde_json::to_vec(&serde_json::json!({
            "op": "redeemClaimTicket",
            "token_hash": token_hash,
            "session_hash": session_hash,
            "password_fingerprint": password_fingerprint,
        })),
        other => serde_json::to_vec(other),
    }
    .map_err(|err| LibraryError::Other(anyhow::anyhow!(err.to_string())))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

#[cfg(test)]
mod tests {
    /// An operation's log name is its wire `op` tag, for every operation.
    #[test]
    fn the_op_name_is_the_op_tag() {
        let s = String::new;
        let all = [
            DbAtomicParams::DeleteUser { user_id: 7 },
            DbAtomicParams::SetUserStatus {
                user_id: 7,
                status: s(),
            },
            DbAtomicParams::SetUserPasswordHash {
                user_id: 7,
                password_hash: None,
            },
            DbAtomicParams::SetUserRole {
                user_id: 7,
                role: s(),
            },
            DbAtomicParams::RedeemClaimTicket {
                token_hash: s(),
                session_hash: s(),
                expires_at: s(),
                user_agent: None,
                device_type: None,
                client_label: None,
                new_password_hash: None,
                password_fingerprint: None,
            },
            DbAtomicParams::TakeOidcRpState { state_hash: s() },
            DbAtomicParams::TakeWebauthnChallenge {
                challenge_id: s(),
                kind: s(),
            },
            DbAtomicParams::EnqueueJob {
                kind: s(),
                payload_json: s(),
                priority: 0,
                max_attempts: 0,
                max_pending: 0,
                run_after: None,
            },
            DbAtomicParams::ReserveJobTemp {
                job_id: s(),
                path: s(),
                reserved_bytes: 0,
                quota_bytes: 0,
            },
            DbAtomicParams::ConfirmTotpEnrollment {
                user_id: 7,
                format: s(),
                ciphertext: s(),
                cipher_algorithm: None,
                cipher_nonce: None,
                kdf_algorithm: None,
                kdf_salt: None,
                kdf_m_cost: None,
                kdf_t_cost: None,
                kdf_p_cost: None,
                created_at: s(),
            },
            DbAtomicParams::DisableUserTotp { user_id: 7 },
            DbAtomicParams::PublishDomainEvent {
                id: s(),
                event_type: s(),
                schema_version: 1,
                account_id: s(),
                source: s(),
                correlation_id: s(),
                causation_id: s(),
                dedup_key: s(),
                payload: s(),
                ordering_key: s(),
                queue_name: s(),
                content_type: s(),
                deliver_after: s(),
            },
            DbAtomicParams::SetAcquireStatus {
                holding_id: s(),
                edition_id: s(),
                status: s(),
                storage_key: None,
                error_message: None,
                event_id: s(),
                event_type: s(),
                schema_version: 1,
                event_account_id: s(),
                source: s(),
                correlation_id: s(),
                causation_id: s(),
                dedup_key: s(),
                payload: s(),
                ordering_key: s(),
                deliver_after: s(),
                guard: AcquireWriteGuard::default(),
            },
            DbAtomicParams::DispatchEventDeliveries {
                event_id: s(),
                subscribers_json: s(),
                mark_dispatched: false,
            },
            DbAtomicParams::ClaimNextEventDelivery {
                owner: s(),
                lease_secs: 0,
                plugin_ids_json: s(),
                max_in_flight: 0,
            },
            DbAtomicParams::WriteCredits(Box::default()),
        ];
        for params in all {
            let wire = serde_json::to_value(&params).expect("serialize");
            assert_eq!(wire["op"], params.op_name());
        }
    }

    use super::*;

    #[test]
    fn db_atomic_params_use_camel_case_op_tag() {
        let params = DbAtomicParams::DeleteUser { user_id: 7 };
        let v = serde_json::to_value(&params).unwrap();
        assert_eq!(v["op"], "deleteUser");
        assert_eq!(v["userId"], 7);
        let back: DbAtomicParams = serde_json::from_value(v).unwrap();
        assert_eq!(back, params);

        let take = DbAtomicParams::TakeOidcRpState {
            state_hash: "abc".into(),
        };
        let tv = serde_json::to_value(&take).unwrap();
        assert_eq!(tv["op"], "takeOidcRpState");
        assert_eq!(tv["stateHash"], "abc");

        let chal = DbAtomicParams::TakeWebauthnChallenge {
            challenge_id: "c1".into(),
            kind: "login".into(),
        };
        let cv = serde_json::to_value(&chal).unwrap();
        assert_eq!(cv["op"], "takeWebauthnChallenge");
        assert_eq!(cv["challengeId"], "c1");

        let disable = DbAtomicParams::DisableUserTotp { user_id: 9 };
        let dis_v = serde_json::to_value(&disable).unwrap();
        assert_eq!(dis_v["op"], "disableUserTotp");
        assert_eq!(dis_v["userId"], 9);
    }
}
