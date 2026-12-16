//! Store-side values the SQL plans and the store both use.
//!
//! The named atomic operations in [`crate::sql_plan`] stamp the same trace
//! parent and guard with the same second-factor check as the library's
//! store, so the shared definitions live here.

/// The caller's W3C `traceparent` as the text a `trace_parent` column keeps
/// (empty outside any trace), so a queued job, event or delivery continues
/// the trace of the code that wrote it.
#[doc(hidden)]
pub fn current_trace_parent() -> String {
    bookclerk_config::trace_context::TraceParent::to_stored(
        bookclerk_config::trace_context::current_traceparent().as_ref(),
    )
}

/// SQL true while user `?` has a second factor: an authenticator app or at
/// least one passkey. Recovery codes exist only alongside one.
#[doc(hidden)]
pub const HAS_SECOND_FACTOR: &str = "EXISTS (SELECT 1 FROM users WHERE users.id = ? \
     AND (users.totp_enabled <> 0 OR EXISTS (SELECT 1 FROM webauthn_credentials \
     WHERE webauthn_credentials.user_id = users.id)))";
