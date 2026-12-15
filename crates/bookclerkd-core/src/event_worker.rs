//! What the event worker shares with the event consumers and the control
//! plane: the catalog lease kept on [`crate::api::AppState`], the
//! membership-change wake, and the spans batched deliveries trace in. The
//! dispatcher and the catalog upkeep stay in the daemon.

use bookclerk_library::LibraryStore;
use tracing::warn;

/// Rows this process successfully registered. A heartbeat only renews
/// these rows, so a removed member or an old process cannot be kept alive.
#[derive(Default)]
#[doc(hidden)]
pub struct CatalogLease {
    /// Library and node identity against which the rows were registered.
    pub target: Option<(LibraryStore, String)>,
    /// Current host and plugin row keys.
    pub members: Vec<String>,
    /// Membership inputs from the last deployment reconciliation, including missed wakes.
    pub deployments: Option<bookclerk_plugin_host::DeploymentCatalogSnapshot>,
    /// A transient read or write failure requires a fresh discovery pass.
    pub retry: bool,
}

impl CatalogLease {
    /// Renews the last verified catalog. A missing row or incomplete discovery
    /// requires refreshing the membership and subscriptions from the sources.
    pub async fn needs_refresh(&self) -> bool {
        let Some((library, node)) = &self.target else {
            return true;
        };
        if self.retry {
            return true;
        }
        match library.renew_event_subscribers(node, &self.members).await {
            Ok(count) => count != u64::try_from(self.members.len()).unwrap_or(u64::MAX),
            Err(err) => {
                warn!(error = %err, "catalog heartbeat failed");
                true
            }
        }
    }
}

/// Stores a permit if an install or deployment changes during registration.
#[doc(hidden)]
pub static MEMBERSHIP_CHANGED: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Requests fresh membership after a control-plane change.
#[doc(hidden)]
pub fn membership_changed() {
    MEMBERSHIP_CHANGED.notify_one();
}

/// The span a batched delivery's own lines go in.
///
/// A drain handles its batch inside the first delivery's `event.deliver`
/// span. Lines about one delivery (refused, failed, acked) belong in that
/// delivery's trace: this answers the current span when the delivery has
/// no trace or shares the current one, and otherwise a root
/// `event.batched` span that continues the delivery's publisher trace and
/// names the batch's trace in `batch_trace_id`.
///
/// # Arguments
///
/// * `delivery` - The delivery a line is about.
#[doc(hidden)]
pub fn delivery_span(delivery: &bookclerk_library::EventDeliveryRecord) -> tracing::Span {
    let current = tracing::Span::current();
    let Some(parent) = &delivery.trace_parent else {
        return current;
    };
    let batch = bookclerk_config::trace_context::traceparent_of(&current);
    if batch
        .as_ref()
        .is_some_and(|batch| batch.trace_id_hex() == parent.trace_id_hex())
    {
        return current;
    }
    let span = bookclerk_config::root_span!(
        "event.batched",
        delivery_id = %delivery.id,
        event_id = %delivery.event_id,
        batch_trace_id = tracing::field::Empty,
    );
    if let Some(batch) = &batch {
        span.record("batch_trace_id", batch.trace_id_hex());
    }
    bookclerk_config::trace_context::set_remote_parent(&span, parent);
    span
}

/// Notes a delivery a host consumer claimed into the batch it is running,
/// so the delivery's own trace shows where it went.
///
/// A drain (the library and search index consumers) claims more deliveries
/// inside the `event.deliver` span of the first one and handles them
/// together, so the shared work is traced under that first delivery. This
/// writes one line in the batched delivery's own trace (an `event.batched`
/// span continuing its publisher's trace, naming the batch's trace as
/// `batch_trace_id`) and one in the batch naming the delivery's trace as
/// `linked_trace_id`. A delivery queued outside any trace writes neither.
///
/// # Arguments
///
/// * `delivery` - The delivery just claimed into the batch.
#[doc(hidden)]
pub fn note_batched_delivery(delivery: &bookclerk_library::EventDeliveryRecord) {
    let Some(parent) = &delivery.trace_parent else {
        return;
    };
    tracing::debug!(
        delivery_id = %delivery.id,
        event_id = %delivery.event_id,
        linked_trace_id = %parent.trace_id_hex(),
        "claimed a delivery into this batch"
    );
    delivery_span(delivery).in_scope(|| {
        tracing::debug!("handled in the batch named by batch_trace_id");
    });
}
