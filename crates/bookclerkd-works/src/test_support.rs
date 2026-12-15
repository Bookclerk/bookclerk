//! Test support shared with the daemon's router tests (the `test-support`
//! feature): pause points the tests use to interleave a request with a
//! write. Never enabled by product builds.

use std::sync::Arc;

tokio::task_local! {
    /// Pauses just this request after its first revision read.
    pub static BROWSE_READ: Arc<tokio::sync::Barrier>;
}

/// Lets a test commit a rename while a page is being assembled.
pub async fn after_browse_revision_read() {
    if let Ok(gate) = BROWSE_READ.try_with(Arc::clone) {
        gate.wait().await;
        gate.wait().await;
    }
}
