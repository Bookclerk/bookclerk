//! The command's trace, for the requests the CLI sends to the daemon.
//!
//! Each command runs in one root span (`cli.command`). Requests to the
//! daemon are often sent from a blocking thread, where that span is not
//! current, so its `traceparent` is kept here once and every request adds
//! it ([`traced`]). The daemon continues the trace because the CLI's
//! requests carry the operator token.

use std::sync::OnceLock;

use bookclerk_config::trace_context::traceparent_of;
use bookclerk_tls::ureq;

/// The command's `traceparent`, set once when the root span is created.
static TRACEPARENT: OnceLock<String> = OnceLock::new();

/// Keeps `root`'s trace for later requests. Only the first call counts.
///
/// # Arguments
///
/// * `root` - The command's root span.
pub(crate) fn remember(root: &tracing::Span) {
    if let Some(parent) = traceparent_of(root) {
        let _ = TRACEPARENT.set(parent.to_string());
    }
}

/// `request` with the command's `traceparent` header, when there is one.
///
/// # Arguments
///
/// * `request` - A request to the daemon.
pub(crate) fn traced<B>(request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
    match TRACEPARENT.get() {
        Some(value) => request.header("traceparent", value.as_str()),
        None => request,
    }
}
