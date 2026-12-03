//! Atomic library operations for named security commands.
//!
//! Hosts compile domain ops into a generic SQL plan and send it as one
//! typed `execute` batch. Database guests run that batch as one SQL
//! transaction (D1 HTTP `batch()`, SQLite/Postgres `BEGIN`) and must not
//! parse Bookclerk operation names. Receipts live in host-authored SQL
//! against `bookclerk_receipts`. Host-private interactive transactions
//! remain for unrelated work.

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::error::Result;
use crate::models::{
    EnqueueJobSpec, EnqueueOutcome, EventDeliveryRecord, EventSubscriber, PortalIdentity,
    PublishDomainEventOutcome, PublishDomainEventSpec, UserRecord, UserRole, UserStatus,
};
use crate::secrets::EncryptedSecretRecord;
use crate::SessionClientInfo;

/// Backend that runs [`crate::LibraryStore`] named security operations as a
/// single guest atomic batch.
///
/// Implementations must preserve the same fail-closed semantics as the SeaORM
/// path: last-owner refusals mutate nothing; a failed claim redeem must not
/// consume the ticket or write a password/session; consume-once OIDC/WebAuthn
/// rows must not be observable by a concurrent caller; TOTP enroll/disable must
/// keep `encrypted_secrets` and `users.totp_enabled` in the same transaction.
#[async_trait]
pub trait AtomicTxnBackend: Send + Sync {
    /// Delete a first-party user and personal data (last-owner guarded).
    async fn delete_user(&self, id: i64) -> Result<()>;

    /// Set user status (`active` / `disabled`; last-owner guarded).
    async fn set_user_status(&self, id: i64, status: UserStatus) -> Result<UserRecord>;

    /// Set or clear the Argon2id password hash and bump `security_version`.
    async fn set_user_password_hash(
        &self,
        id: i64,
        password_hash: Option<&str>,
    ) -> Result<UserRecord>;

    /// Set user role (last-owner guarded on demotion).
    async fn set_user_role(&self, id: i64, role: UserRole) -> Result<UserRecord>;

    /// Consume a claim ticket, optionally set a first password, mint a session.
    async fn redeem_claim_ticket_to_session(
        &self,
        token_hash: &str,
        session_hash: &str,
        expires_at: DateTime<Utc>,
        client: Option<&SessionClientInfo>,
        new_password_hash: Option<&str>,
        password_fingerprint: Option<&str>,
    ) -> Result<PortalIdentity>;

    /// Consume a one-time OIDC RP state. `Ok(None)` if missing, expired or
    /// consumed by another request.
    ///
    /// `call` is the request's id: a retry with the same id replays the
    /// first attempt's payload (see [`crate::db_consume_operation_id`]).
    /// Tuple is `(provider_id, pkce_verifier, nonce, purpose, user_id)`.
    async fn take_oidc_rp_state(
        &self,
        state_hash: &str,
        call: &crate::ConsumeCallId,
    ) -> Result<Option<(String, String, String, String, Option<i64>)>>;

    /// Consume a one-time WebAuthn challenge. `Ok(None)` if missing,
    /// expired or consumed by another request.
    ///
    /// `call` is the request's id: a retry with the same id replays the
    /// first attempt's payload (see [`crate::db_consume_operation_id`]).
    /// Tuple is `(user_id, state_json)`.
    async fn take_webauthn_challenge(
        &self,
        challenge_id: &str,
        kind: &str,
        call: &crate::ConsumeCallId,
    ) -> Result<Option<(Option<i64>, String)>>;

    /// Admit a durable job in one atomic transaction.
    async fn enqueue_job(&self, spec: EnqueueJobSpec) -> Result<EnqueueOutcome>;

    /// Reserve scratch-quota bytes for `path` on `job_id`.
    async fn reserve_job_temp_path(
        &self,
        job_id: &str,
        path: &str,
        reserved_bytes: u64,
        quota_bytes: u64,
    ) -> Result<()>;

    /// Promote a sealed TOTP secret to `primary` and set `totp_enabled`.
    async fn confirm_totp_enrollment(
        &self,
        user_id: i64,
        record: &EncryptedSecretRecord,
    ) -> Result<()>;

    /// Delete TOTP secrets and clear `totp_enabled`.
    async fn disable_user_totp(&self, user_id: i64) -> Result<()>;

    /// Persist a domain event in the outbox.
    async fn publish_domain_event(
        &self,
        spec: PublishDomainEventSpec,
    ) -> Result<PublishDomainEventOutcome>;

    /// Write an edition's acquire state for the account holding that made
    /// the write, and publish its event, in one batch.
    ///
    /// Only the holding that acquired an edition, while it exists, changes
    /// it. `guard` narrows the write further, decided in the batch
    /// ([`crate::AcquireWriteGuard`]).
    ///
    /// # Returns
    ///
    /// For [`crate::AcquireWriteGuard::ReleaseUnstored`], true exactly when
    /// the release applied (its row update and event), false when the guard
    /// kept it from applying. For [`crate::AcquireWriteGuard::Plain`], true
    /// only says the holding still held the edition: the event may be
    /// published while the row keeps another live holding's acquired state,
    /// so it is not a row-change signal.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::NotFound`] when the holding no longer
    /// holds the edition, or the database error.
    async fn set_acquire_status(
        &self,
        holding: &crate::TitleHolding,
        status: crate::models::AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
        event: PublishDomainEventSpec,
        guard: crate::AcquireWriteGuard,
    ) -> Result<bool>;

    /// Create deliveries for `subscribers`. `mark_dispatched` finishes the parent event.
    async fn dispatch_event_deliveries(
        &self,
        event_id: &str,
        subscribers: &[EventSubscriber],
        operation_id: &str,
        mark_dispatched: bool,
    ) -> Result<u32>;

    /// Write one resolved listing as one guarded batch.
    ///
    /// Returns the batch status: `ok`, or `retry` when another writer
    /// changed the rows the plan was resolved against.
    async fn link_listing(&self, params: crate::library_link::ListingLinkParams) -> Result<String>;

    /// Write one batch of contributors, credits, series and series entries.
    async fn write_credits(&self, params: crate::library_link::CreditBatchParams) -> Result<()>;

    /// CAS-claim one pending delivery after the host has filtered eligibility.
    #[allow(clippy::too_many_arguments)]
    async fn claim_event_delivery(
        &self,
        delivery_id: &str,
        owner: &str,
        lease_secs: u64,
        operation_id: &str,
        plugin_id: &str,
        resource_class: &str,
        max_in_flight: u32,
    ) -> Result<Option<EventDeliveryRecord>>;
}

/// Runs a host-authorized typed [`bookclerk_plugin_abi::ExecuteRequest`] as one guest `executeAtomic`.
///
/// First-party hosts attach this alongside [`AtomicTxnBackend`] so granted job
/// sessions do not round-trip through the SeaORM proxy (`BEGIN` + nested
/// `query`/`execute`). In-process tests leave it unset and run the same
/// request on the local connection.
#[async_trait]
pub trait TypedAtomicExec: Send + Sync {
    /// Executes `req` as one typed atomic batch.
    ///
    /// # Errors
    ///
    /// Returns a plugin ABI error when validation, transport, or the engine
    /// rejects the batch.
    async fn execute_typed(
        &self,
        envelope: bookclerk_db_exec::AdapterExecuteRequest,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>;
}
