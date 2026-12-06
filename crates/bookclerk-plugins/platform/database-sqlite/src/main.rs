//! Platform SQLite database plugin guest.

use bookclerk_plugin_database_sqlite::plugin::SqliteRoot;
use bookclerk_plugin_sdk::serve;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let serving = serve(SqliteRoot);
    tokio::pin!(serving);
    let served = loop {
        tokio::select! {
            served = &mut serving => break served,
            () = stop_requested() => {
                tracing::info!("sqlite guest stopping on request");
                break Ok(());
            }
            () = console_interrupt() => {
                // The console's Ctrl+C reaches every process attached to it,
                // the guest too. Keep serving so the host still stops its
                // plugins in order, but checkpoint now in case it cannot.
                let done = bookclerk_plugin_database_sqlite::checkpoint_open_databases();
                tracing::info!(checkpointed = done, "sqlite guest checkpointed on a console interrupt");
            }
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

/// Completes on each console interrupt (Ctrl+C or Ctrl+Break) on Windows.
///
/// Windows sends those to every process attached to the console, and the
/// default handler would end the guest before the host stops it. Installing
/// a handler replaces that default. Never completes elsewhere (a Unix guest
/// runs in its own process group, so a terminal's SIGINT does not reach it)
/// or when the handler cannot be installed.
async fn console_interrupt() {
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        match (ctrl_c(), ctrl_break()) {
            (Ok(mut interrupt), Ok(mut brk)) => {
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = brk.recv() => {}
                }
                return;
            }
            (Err(err), _) | (_, Err(err)) => {
                tracing::warn!(error = %err, "sqlite guest has no console interrupt handler");
            }
        }
    }
    std::future::pending::<()>().await;
}
