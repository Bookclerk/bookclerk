//! Platform SQLite database plugin guest.

use bookclerk_plugin_database_sqlite::plugin::SqliteRoot;
use bookclerk_plugin_sdk::serve;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let served = tokio::select! {
        served = serve(SqliteRoot) => served,
        () = stop_requested() => {
            tracing::info!("sqlite guest stopping on request");
            Ok(())
        }
    };
    // Whether the host closed the transport or asked the guest to stop
    // (SIGTERM, before it kills the process), copy each open library's WAL
    // into its database file before exiting, so committed pages do not stay
    // only in `-wal` (issue #1655).
    let done = bookclerk_plugin_database_sqlite::checkpoint_open_databases();
    tracing::debug!(checkpointed = done, "sqlite guest checkpointed before exit");
    served?;
    Ok(())
}

/// Completes when the host asks the guest to stop (SIGTERM on Unix).
///
/// Never completes where the handler cannot be installed or on Windows,
/// whose session Job ends the guest; the guest then stops when its
/// transport closes, and the next open replays any WAL left behind.
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
                return;
            }
            Err(err) => tracing::warn!(error = %err, "sqlite guest has no SIGTERM handler"),
        }
    }
    std::future::pending::<()>().await;
}
