//! Outbound integrations and SPA portal APIs.
//!
//! Host binaries should depend on [`Integration`] / [`IntegrationRegistry`] only.
//! First-party adapters (e.g. Audiobookshelf) live in
//! `bookclerk-plugin-integration-*` crates and run as staged external guests.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(clippy::cast_possible_wrap)]

mod ai;
mod brand;
mod error;
mod factory;
mod listening;
mod metadata;
mod portal;
mod registry;
mod tickets;
mod traits;
mod types;

pub use ai::{AiRouter, RoutedModel, AI_LIST_TIMEOUT, AI_RUN_TIMEOUT};
pub use bookclerk_plugin_abi::{
    DomainEvent, EventResult, QueueBatch, QueueMessage, QueueResult, QueueRetry,
};
pub use brand::Brand;
pub use error::{IntegrationError, Result};
pub use factory::{from_config, register_builtins};
pub use listening::{import_listening_history, upsert_listening_snapshots};
pub use portal::{
    carries_page_cookie, clerk_store_router, clerk_store_routes, mint_for_external_user,
    opens_kept_answer, portal_identity_from_headers, portal_spa_router, portal_spa_routes,
    redeem_lose_next_responses, sign_in_visit, AttemptOutcome, CardIdentity, ConnectedAccount,
    CountedAttempt, ImageSrc, PortalAttempt, PortalState, RawSignInTarget, SignInAdmission,
    SignInBrowser, SignInBrowserHook, SignInEndHook, SignInGate, SignInRoutes, SignInVisit,
    CLAIM_REDEEM_TIMEOUT, CLERK_STORES_MOUNT, INTEGRATION_SIGN_IN_TIMEOUT, SIGN_IN_MOUNT,
};
pub use registry::{IntegrationRegistry, MAX_REGISTERED_INTEGRATIONS};
pub use tickets::{
    generate_token, hash_token, identity_from_session, mint_claim_ticket, redeem_ticket_to_session,
    redeem_ticket_to_session_with_client, session_for_identity, session_for_identity_until,
    session_for_identity_with_client, ticket_portal_url, MintedClaimTicket,
};
pub use traits::{
    EventSubscription, ExternalUserAccepted, Integration, IntegrationContext, OnExternalUser,
    ProvidedOidcClient, QueueSubscription, ScheduledInvocation,
};
pub use types::{
    CoverHeaders, ExternalUser, FetchedMedia, HistoryPage, HistorySession, IntegrationHealth,
    ListeningProgressSnapshot, MediaBodyEvent, SyncListeningProviderResult, SyncListeningSummary,
};

/// Serializes tests that install a process master key: the key is
/// process-wide, so a test that seals a secret must not see another test
/// swap it out mid-test.
#[cfg(test)]
pub(crate) async fn master_key_test_lock() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}
