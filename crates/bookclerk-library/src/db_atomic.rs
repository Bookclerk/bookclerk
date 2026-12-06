//! Named atomic execution for SQLite and PostgreSQL.
//!
//! Compiles host-owned SQL plans and runs them as one native transaction
//! with a durable `operationId` receipt. Timing is measured around the
//! transaction and is not part of the request hash.

use crate::atomic_ops::{atomic_status, DbAtomicParams, DbAtomicResult};
use crate::atomic_txn::AtomicTxnBackend;
use crate::in_process_atomic::InProcessSqliteAtomic;
use crate::sql_plan::CompiledAtomic;
use crate::EntityKind;
use chrono::{DateTime, Utc};
use sea_orm::DatabaseConnection;
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::error::{LibraryError, Result};
use crate::models::{PortalIdentity, UserRecord};
use crate::secrets::EncryptedSecretRecord;
use crate::{bytes_to_b64_string, SessionClientInfo};

/// Runs a compiled named atomic as one native SQL transaction.
///
/// # Errors
///
/// Returns [`LibraryError`] for engine failures. Application outcomes
/// (`lastOwner`, `empty`, …) are returned as [`DbAtomicResult`], not errors.
pub async fn execute_db_atomic(
    db: &DatabaseConnection,
    compiled: CompiledAtomic,
) -> Result<DbAtomicResult> {
    crate::sql_plan::execute_compiled_on(db, compiled).await
}

/// Compiles `params` and runs the plan as one native SQL transaction.
///
/// # Errors
///
/// Returns [`LibraryError`] for engine failures or invalid named operations.
pub async fn execute_named_atomic(
    db: &DatabaseConnection,
    operation_id: &str,
    params: &DbAtomicParams,
) -> Result<DbAtomicResult> {
    let now = Utc::now().to_rfc3339();
    let compiled = crate::sql_plan::compile_named_request(operation_id, params, &now)
        .map_err(LibraryError::Orm)?;
    execute_db_atomic(db, compiled).await
}

/// The in-process backend over `db`: the same named operations the plugin
/// host sends an adapter, run on the local connection.
fn in_process(db: &DatabaseConnection) -> InProcessSqliteAtomic {
    InProcessSqliteAtomic::on(db.clone())
}

/// Deletes a user in one native atomic transaction (fails closed on last owner).
pub(crate) async fn delete_user(db: &DatabaseConnection, id: i64) -> Result<()> {
    in_process(db).delete_user(id).await
}

/// Sets a user's status (`active`/`disabled`) inside a atomic transaction.
pub(crate) async fn set_user_status(
    db: &DatabaseConnection,
    id: i64,
    status: crate::UserStatus,
) -> Result<UserRecord> {
    in_process(db).set_user_status(id, status).await
}

/// Replaces or clears a user's Argon2 password hash inside a atomic transaction.
pub(crate) async fn set_user_password_hash(
    db: &DatabaseConnection,
    id: i64,
    password_hash: Option<&str>,
) -> Result<UserRecord> {
    in_process(db)
        .set_user_password_hash(id, password_hash)
        .await
}

/// Changes a user's portal role inside a atomic transaction (fails closed on last owner).
pub(crate) async fn set_user_role(
    db: &DatabaseConnection,
    id: i64,
    role: crate::UserRole,
) -> Result<UserRecord> {
    in_process(db).set_user_role(id, role).await
}

/// Consumes a claim ticket and mints a portal session in one atomic transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn redeem_claim_ticket_to_session(
    db: &DatabaseConnection,
    token_hash: &str,
    session_hash: &str,
    expires_at: DateTime<Utc>,
    client: Option<&SessionClientInfo>,
    new_password_hash: Option<&str>,
    password_fingerprint: Option<&str>,
) -> Result<PortalIdentity> {
    in_process(db)
        .redeem_claim_ticket_to_session(
            token_hash,
            session_hash,
            expires_at,
            client,
            new_password_hash,
            password_fingerprint,
        )
        .await
}

/// Consumes one-time OIDC RP state (PKCE verifier, nonce) keyed by hashed `state`.
pub(crate) async fn take_oidc_rp_state(
    db: &DatabaseConnection,
    state_hash: &str,
    call: &ConsumeCallId,
) -> Result<Option<(String, String, String, String, Option<i64>)>> {
    in_process(db).take_oidc_rp_state(state_hash, call).await
}

/// Promotes a sealed TOTP secret to `primary` and sets `totp_enabled` in one atomic transaction.
pub(crate) async fn confirm_totp_enrollment(
    db: &DatabaseConnection,
    user_id: i64,
    record: &EncryptedSecretRecord,
) -> Result<()> {
    in_process(db)
        .confirm_totp_enrollment(user_id, record)
        .await
}

/// Deletes TOTP secrets and clears `totp_enabled` in one atomic transaction.
pub(crate) async fn disable_user_totp(db: &DatabaseConnection, user_id: i64) -> Result<()> {
    in_process(db).disable_user_totp(user_id).await
}

/// Consumes a one-time WebAuthn challenge row for login or registration.
pub(crate) async fn take_webauthn_challenge(
    db: &DatabaseConnection,
    challenge_id: &str,
    kind: &str,
    call: &ConsumeCallId,
) -> Result<Option<(Option<i64>, String)>> {
    in_process(db)
        .take_webauthn_challenge(challenge_id, kind, call)
        .await
}

/// Caller-owned idempotency key for an atomic attempt.
///
/// Claim redeem includes the session hash; callers must derive that session
/// from the ticket plus browser nonce (see
/// [`crate::derive_claim_session_token`]) so a new HTTP request after a lost
/// reply reuses this id. Consume-once ops key on their [`ConsumeCallId`]
/// instead (see [`db_consume_operation_id`]); called here they, like every
/// other op, mint a UUID for this attempt and never replay.
#[must_use]
pub fn db_atomic_operation_id(op: &DbAtomicParams) -> String {
    match op {
        DbAtomicParams::RedeemClaimTicket {
            token_hash,
            session_hash,
            ..
        } => format!("redeemClaimTicket:{token_hash}:{session_hash}"),
        _ => uuid::Uuid::new_v4().to_string(),
    }
}

/// Idempotency key of a consume-once op (`takeOidcRpState`,
/// `takeWebauthnChallenge`) for one request.
///
/// The key joins the consumed row's identity with the request's
/// [`ConsumeCallId`]: a retry of the same request resumes the receipt and
/// gets the payload again, while an independent request that consumes the
/// same state or challenge runs the plan afresh and finds it gone. Any other
/// op falls back to [`db_atomic_operation_id`].
#[must_use]
pub fn db_consume_operation_id(op: &DbAtomicParams, call: &ConsumeCallId) -> String {
    match op {
        DbAtomicParams::TakeOidcRpState { state_hash } => {
            format!("takeOidcRpState:{state_hash}:{call}")
        }
        DbAtomicParams::TakeWebauthnChallenge { challenge_id, kind } => {
            format!("takeWebauthnChallenge:{challenge_id}:{kind}:{call}")
        }
        // Not consume-once: listed by name so a new op has to choose.
        other @ (DbAtomicParams::DeleteUser { .. }
        | DbAtomicParams::SetUserStatus { .. }
        | DbAtomicParams::SetUserPasswordHash { .. }
        | DbAtomicParams::SetUserRole { .. }
        | DbAtomicParams::RedeemClaimTicket { .. }
        | DbAtomicParams::EnqueueJob { .. }
        | DbAtomicParams::ReserveJobTemp { .. }
        | DbAtomicParams::ConfirmTotpEnrollment { .. }
        | DbAtomicParams::DisableUserTotp { .. }
        | DbAtomicParams::PublishDomainEvent { .. }
        | DbAtomicParams::SetAcquireStatus { .. }
        | DbAtomicParams::DispatchEventDeliveries { .. }
        | DbAtomicParams::ClaimNextEventDelivery { .. }
        | DbAtomicParams::LinkListing { .. }
        | DbAtomicParams::WriteCredits { .. }) => db_atomic_operation_id(other),
    }
}

/// One request's identity for a consume-once op, reused by every retry of
/// that request and never shared between requests.
///
/// The HTTP handler mints one per request with [`ConsumeCallId::new`] and
/// hands it to every attempt of the consume, so a lost reply replays the
/// stored receipt instead of reporting the state as already used, and two
/// requests racing for the same state or challenge get one payload between
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConsumeCallId(String);

impl ConsumeCallId {
    /// A fresh call id (a random UUID) for one request.
    #[must_use]
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    /// The id as it appears inside the operation id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ConsumeCallId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for ConsumeCallId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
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

/// Wire params for confirming TOTP with an already-sealed primary secret.
pub(crate) fn confirm_totp_params(user_id: i64, record: &EncryptedSecretRecord) -> DbAtomicParams {
    DbAtomicParams::ConfirmTotpEnrollment {
        user_id,
        format: record.format.clone(),
        ciphertext: bytes_to_b64_string(&record.ciphertext),
        cipher_algorithm: record.cipher_algorithm.clone(),
        cipher_nonce: record.cipher_nonce.as_deref().map(bytes_to_b64_string),
        kdf_algorithm: record.kdf_algorithm.clone(),
        kdf_salt: record.kdf_salt.as_deref().map(bytes_to_b64_string),
        kdf_m_cost: record.kdf_m_cost.map(i64::from),
        kdf_t_cost: record.kdf_t_cost.map(i64::from),
        kdf_p_cost: record.kdf_p_cost.map(i64::from),
        created_at: record.created_at.clone(),
    }
}

/// Turns an atomic status back into `LibraryError` for crate-internal callers.
pub(crate) fn app_err(status: &str, not_found: LibraryError) -> Option<LibraryError> {
    match status {
        s if s == atomic_status::OK => None,
        s if s == atomic_status::NOT_FOUND => Some(not_found),
        s if s == atomic_status::LAST_OWNER => Some(LibraryError::LastOwner),
        s if s == atomic_status::CLAIM_INVALID => Some(LibraryError::Other(anyhow::anyhow!(
            "claim ticket invalid, expired, or already redeemed"
        ))),
        s if s == atomic_status::PASSWORD_REQUIRED => Some(LibraryError::Other(anyhow::anyhow!(
            "password required — set a password to finish claim login"
        ))),
        s if s == atomic_status::IDEMPOTENCY_CONFLICT => Some(LibraryError::Other(
            anyhow::anyhow!("database atomic operation_id reused with a different request"),
        )),
        other => Some(LibraryError::Other(anyhow::anyhow!(
            "database atomic operation failed: {other}"
        ))),
    }
}

/// Accepts an OK unit result or maps a non-OK status onto `LibraryError`.
pub(crate) fn unit_from_atomic(result: DbAtomicResult, not_found: LibraryError) -> Result<()> {
    if let Some(err) = app_err(&result.status, not_found) {
        return Err(err);
    }
    Ok(())
}

/// Decodes a user record from an OK payload, or maps status onto `LibraryError`.
pub(crate) fn user_from_atomic(
    result: DbAtomicResult,
    not_found: LibraryError,
) -> Result<UserRecord> {
    if let Some(err) = app_err(&result.status, not_found) {
        return Err(err);
    }
    decode_payload(result.payload, "user")
}

/// Decodes a portal identity from an OK payload, or maps status onto `LibraryError`.
pub(crate) fn identity_from_atomic(result: DbAtomicResult) -> Result<PortalIdentity> {
    if let Some(err) = app_err(
        &result.status,
        LibraryError::missing(EntityKind::ClaimTicket),
    ) {
        return Err(err);
    }
    decode_payload(result.payload, "portal identity")
}

/// Deserializes an OK payload; missing or malformed JSON fails closed.
pub(crate) fn decode_payload<T: serde::de::DeserializeOwned>(
    payload: Option<JsonValue>,
    what: &str,
) -> Result<T> {
    let value = payload.ok_or_else(|| {
        LibraryError::Other(anyhow::anyhow!(
            "database atomic operation ok without {what} payload"
        ))
    })?;
    serde_json::from_value(value).map_err(|err| {
        LibraryError::Other(anyhow::anyhow!("database atomic {what} payload: {err}"))
    })
}

#[derive(serde::Deserialize)]
/// Payload of a consumed OIDC RP state row (one-time; hashed `state` is the key).
pub(crate) struct AtomicOidcRpState {
    /// IdP id that started this authorize.
    pub(crate) provider_id: String,
    /// PKCE verifier needed for the token exchange (never logged).
    pub(crate) pkce_verifier: String,
    /// Nonce expected in the id_token.
    pub(crate) nonce: String,
    /// `login` or `elevate`.
    pub(crate) purpose: String,
    #[serde(default)]
    /// Owner user id when purpose is elevate; absent for login.
    pub(crate) user_id: Option<i64>,
}

#[derive(serde::Deserialize)]
/// Payload of a consumed WebAuthn challenge (one-time).
pub(crate) struct AtomicWebauthnChallenge {
    #[serde(default)]
    /// User id for registration; absent for discoverable login.
    pub(crate) user_id: Option<i64>,
    /// Serialized webauthn-rs challenge state needed to finish the ceremony.
    pub(crate) state_json: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LibraryStore, UserRole};
    use chrono::Duration as ChronoDuration;

    #[tokio::test]
    async fn take_oidc_receipt_replays_after_commit() {
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let store = LibraryStore::from_connection(db.clone());
        let nonce = ["n", "once"].concat();
        store
            .insert_oidc_rp_state(
                "abc",
                "corp",
                "verifier",
                &nonce,
                "login",
                None,
                Utc::now() + ChronoDuration::minutes(5),
            )
            .await
            .unwrap();
        let first = execute_named_atomic(
            &db,
            "op-take-1",
            &DbAtomicParams::TakeOidcRpState {
                state_hash: "abc".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(first.status, atomic_status::OK);
        assert!(!first.replayed);
        assert_eq!(first.payload.as_ref().unwrap()["pkce_verifier"], "verifier");
        assert!(store
            .take_oidc_rp_state("abc", &ConsumeCallId::new())
            .await
            .unwrap()
            .is_none());

        let second = execute_named_atomic(
            &db,
            "op-take-1",
            &DbAtomicParams::TakeOidcRpState {
                state_hash: "abc".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(second.status, atomic_status::OK);
        assert!(second.replayed);
        assert_eq!(second.payload, first.payload);

        let conflict = execute_named_atomic(
            &db,
            "op-take-1",
            &DbAtomicParams::TakeOidcRpState {
                state_hash: "other".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(conflict.status, atomic_status::IDEMPOTENCY_CONFLICT);
        let _ = UserRole::Owner;
    }

    /// A reply just over the encoded reply budget rolls back with the typed
    /// limit, and one at the budget commits (#822).
    #[tokio::test]
    async fn a_reply_over_the_atomic_result_budget_rolls_back() {
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let store = LibraryStore::from_connection(db.clone());
        let nonce = ["n", "once"].concat();
        store
            .insert_oidc_rp_state(
                "big",
                "corp",
                &"v".repeat(4000),
                &nonce,
                "login",
                None,
                Utc::now() + ChronoDuration::minutes(5),
            )
            .await
            .unwrap();
        let take = DbAtomicParams::TakeOidcRpState {
            state_hash: "big".into(),
        };
        let compile = || {
            crate::sql_plan::compile_named_request("op-big", &take, &Utc::now().to_rfc3339())
                .unwrap()
        };
        // Grow the budget to what the encoded reply needs: each refusal
        // reports the size it reached, and refused attempts roll back.
        let mut caps = bookclerk_plugin_abi::DbCapabilities::advertised_sqlite();
        caps.max_atomic_result_bytes = 1024;
        let mut taken = None;
        for _ in 0..16 {
            match crate::sql_plan::execute_compiled_on_with_caps(&db, compile(), &caps).await {
                Ok(result) => {
                    taken = Some(result);
                    break;
                }
                Err(err) => {
                    let text = err.to_string();
                    let limit =
                        bookclerk_plugin_abi::LimitExceeded::from_message(&text).expect(&text);
                    assert_eq!(limit.limit, "maxAtomicResultBytes", "{text}");
                    caps.max_atomic_result_bytes = u32::try_from(limit.used).unwrap();
                }
            }
        }
        let taken = taken.expect("a budget the reply fits");
        assert_eq!(taken.status, atomic_status::OK);
        assert!(!taken.replayed, "the refused attempts left no receipt");
        assert!(store
            .take_oidc_rp_state("big", &ConsumeCallId::new())
            .await
            .unwrap()
            .is_none());
        // The same reply just over the budget (timing digits vary by a few
        // bytes) is refused and the state stays.
        store
            .insert_oidc_rp_state(
                "bia",
                "corp",
                &"v".repeat(4000),
                &nonce,
                "login",
                None,
                Utc::now() + ChronoDuration::minutes(5),
            )
            .await
            .unwrap();
        caps.max_atomic_result_bytes -= 16;
        let take_again = DbAtomicParams::TakeOidcRpState {
            state_hash: "bia".into(),
        };
        let again = crate::sql_plan::compile_named_request(
            "op-big-again",
            &take_again,
            &Utc::now().to_rfc3339(),
        )
        .unwrap();
        let err = crate::sql_plan::execute_compiled_on_with_caps(&db, again, &caps)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("maxAtomicResultBytes"), "{err}");
        assert!(store
            .take_oidc_rp_state("bia", &ConsumeCallId::new())
            .await
            .unwrap()
            .is_some());
    }

    #[test]
    fn consume_once_and_redeem_ids_are_stable() {
        let oidc = DbAtomicParams::TakeOidcRpState {
            state_hash: "abc".into(),
        };
        let call = ConsumeCallId::new();
        assert_eq!(
            db_consume_operation_id(&oidc, &call),
            db_consume_operation_id(&oidc, &call)
        );
        assert_eq!(
            db_consume_operation_id(&oidc, &call),
            format!("takeOidcRpState:abc:{call}")
        );
        // Another request consuming the same state gets its own receipt.
        assert_ne!(
            db_consume_operation_id(&oidc, &call),
            db_consume_operation_id(&oidc, &ConsumeCallId::new())
        );
        // Without a call id a consume never replays.
        assert_ne!(db_atomic_operation_id(&oidc), db_atomic_operation_id(&oidc));

        let webauthn = DbAtomicParams::TakeWebauthnChallenge {
            challenge_id: "chal".into(),
            kind: "login".into(),
        };
        assert_eq!(
            db_consume_operation_id(&webauthn, &call),
            format!("takeWebauthnChallenge:chal:login:{}", call.as_str())
        );

        let redeem = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: None,
            password_fingerprint: None,
        };
        assert_eq!(
            db_atomic_operation_id(&redeem),
            "redeemClaimTicket:ticket:session"
        );

        let delete = DbAtomicParams::DeleteUser { user_id: 1 };
        assert_ne!(
            db_atomic_operation_id(&delete),
            db_atomic_operation_id(&delete)
        );
    }

    #[test]
    fn redeem_request_hash_ignores_expires_and_client_metadata() {
        let a = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: Some("Mozilla/5.0".into()),
            device_type: None,
            client_label: None,
            new_password_hash: None,
            password_fingerprint: None,
        };
        let b = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:01Z".into(),
            user_agent: Some("retry".into()),
            device_type: Some("desktop".into()),
            client_label: Some("retry".into()),
            new_password_hash: None,
            password_fingerprint: None,
        };
        assert_eq!(
            db_atomic_request_hash(&a).unwrap(),
            db_atomic_request_hash(&b).unwrap()
        );
        let other_session = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "other".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: None,
            password_fingerprint: None,
        };
        assert_ne!(
            db_atomic_request_hash(&a).unwrap(),
            db_atomic_request_hash(&other_session).unwrap()
        );
    }

    #[test]
    fn redeem_request_hash_ignores_argon2_salt_and_binds_fingerprint() {
        let a = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: Some("argon2-salt-a".into()),
            password_fingerprint: Some("fp-one".into()),
        };
        let b = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: Some("argon2-salt-b".into()),
            password_fingerprint: Some("fp-one".into()),
        };
        assert_eq!(
            db_atomic_request_hash(&a).unwrap(),
            db_atomic_request_hash(&b).unwrap()
        );
        let other_fp = DbAtomicParams::RedeemClaimTicket {
            token_hash: "ticket".into(),
            session_hash: "session".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: Some("argon2-salt-a".into()),
            password_fingerprint: Some("fp-two".into()),
        };
        assert_ne!(
            db_atomic_request_hash(&a).unwrap(),
            db_atomic_request_hash(&other_fp).unwrap()
        );
    }
}
