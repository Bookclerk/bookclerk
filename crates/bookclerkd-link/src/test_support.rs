//! Test support shared with the daemon's router tests (the `test-support`
//! feature): the pause point and switch that `library_link::join` reads in
//! a test build. Never enabled by product builds.

use std::sync::Arc;

tokio::task_local! {
    /// Gate for a single request assembling a linked-window response.
    pub static WINDOW_READ: Arc<tokio::sync::Barrier>;
}

/// Allows a test to change a card or edition after the response read its inventory.
pub async fn before_window_revision_check() {
    if let Ok(gate) = WINDOW_READ.try_with(Arc::clone) {
        gate.wait().await;
        gate.wait().await;
    }
}

/// Tests have no database guests installed: treat the library's as present.
pub static ASSUME_DATABASE_GUESTS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
