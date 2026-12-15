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
const STORE_CALL: Duration = Duration::from_secs(30);
/// The API deadline of `POST /api/observability/query`: the fan-out, two
/// store calls (the first may refuse the other replicas' rows, and
/// the daemon's observability query then asks once more without them) and a margin, so
/// a silent replica leaves a partial answer rather than a timeout.
#[doc(hidden)]
pub const QUERY_ROUTE_BUDGET: Duration = FAN_OUT_DEADLINE
    .saturating_add(STORE_CALL.saturating_mul(2))
    .saturating_add(Duration::from_secs(2));
/// The API deadline of `GET /api/observability/traces/{trace_id}`: one
/// store call more, since it queries spans and then logs (only one of
/// them can be asked twice: a refusal drops the rows for the other).
#[doc(hidden)]
pub const TRACE_ROUTE_BUDGET: Duration = QUERY_ROUTE_BUDGET.saturating_add(STORE_CALL);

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
