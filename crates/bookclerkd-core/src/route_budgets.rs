//! The API deadlines of the routes that wait longer than the default (see
//! [`crate::api::api_timeout_middleware`]), kept here so the middleware can
//! read them wherever the routes are served.

use std::time::Duration;

/// Longest a query waits for the other nodes' answers. A replica that has
/// to page out writes to its bucket first, so this allows for a slow one.
#[doc(hidden)]
pub const FAN_OUT_DEADLINE: Duration = Duration::from_secs(8);
/// Longest one call to the store may take (the host's own deadline on an
/// observability call).
#[doc(hidden)]
pub const STORE_CALL: Duration = Duration::from_secs(30);
/// What an observability handler keeps for finding the store before the
/// fan-out and for its calls' wait to be admitted to the store's session.
const HANDLER_OVERHEAD: Duration = Duration::from_secs(5);
/// How much sooner an observability handler ends than its route's API
/// deadline, so its own answer or error goes out rather than a timeout.
const ROUTE_MARGIN: Duration = Duration::from_secs(2);
/// The deadline the handler of `POST /api/observability/query` works to,
/// from its start to its last store call: finding the store, the fan-out,
/// and two store calls (the first may refuse the other replicas' rows, and
/// the handler then asks once more without them).
#[doc(hidden)]
pub const QUERY_HANDLER_DEADLINE: Duration = HANDLER_OVERHEAD
    .saturating_add(FAN_OUT_DEADLINE)
    .saturating_add(STORE_CALL.saturating_mul(2));
/// The deadline the handler of `GET /api/observability/traces/{trace_id}`
/// works to: two store calls more, since it queries spans and then logs,
/// and either may be asked twice.
#[doc(hidden)]
pub const TRACE_HANDLER_DEADLINE: Duration =
    QUERY_HANDLER_DEADLINE.saturating_add(STORE_CALL.saturating_mul(2));
/// The API deadline of `POST /api/observability/query`: its handler's and a
/// margin, so a silent replica leaves a partial answer rather than a
/// timeout.
#[doc(hidden)]
pub const QUERY_ROUTE_BUDGET: Duration = QUERY_HANDLER_DEADLINE.saturating_add(ROUTE_MARGIN);
/// The API deadline of `GET /api/observability/traces/{trace_id}`: its
/// handler's and a margin.
#[doc(hidden)]
pub const TRACE_ROUTE_BUDGET: Duration = TRACE_HANDLER_DEADLINE.saturating_add(ROUTE_MARGIN);

/// Whether `path` is a trace lookup.
#[doc(hidden)]
pub fn is_trace_path(path: &str) -> bool {
    path.strip_prefix("/api/observability/traces/")
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}
/// The request limit of the deliverability route, for `api_timeout_for_path`.
#[doc(hidden)]
pub const DELIVERABILITY_ROUTE_BUDGET: std::time::Duration = std::time::Duration::from_millis(
    bookclerk_plugin_abi::DELIVERABILITY_CHECK_DEADLINE_MS as u64 + 10_000,
);

/// Whether `path` is the deliverability route
/// (`/api/notifications/notifiers/{id}/deliverability`).
///
/// # Arguments
///
/// * `path` - A request path.
#[doc(hidden)]
pub fn is_deliverability_path(path: &str) -> bool {
    path.strip_prefix("/api/notifications/notifiers/")
        .and_then(|rest| rest.strip_suffix("/deliverability"))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}
