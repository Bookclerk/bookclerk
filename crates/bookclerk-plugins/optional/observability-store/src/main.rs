//! Serves the local observability store over the plugin protocol.
//!
//! When the host asks the guest to stop (SIGTERM on Unix), the store writes
//! what it holds in memory while the session, and so its bucket, still
//! answers, for up to [`FLUSH_GRACE`]; the host waits longer than that
//! before it kills the guest. On Windows the host stops a guest by closing
//! its transport, so rows not yet paged out are lost there.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_plugin_observability_store::worker::StoreWorker;
use bookclerk_plugin_sdk::{serve_plugin_stdio, MAX_STREAM_WINDOW_BYTES};

/// How long the store spends writing its memory out once told to stop; the
/// host allows a stopping guest six seconds.
const FLUSH_GRACE: Duration = Duration::from_secs(4);

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The guest's own folder (`HOME`) survives restarts on this node, so
    // the file cache does too. The host empties `.cache` instead of
    // refusing to start the store when the folder is over its disk grant.
    let cache_dir =
        std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"));
    let worker = StoreWorker::with_cache_dir(cache_dir);
    let store = worker.handle();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            // The SDK takes an `Arc<dyn PluginWorker>`, but this guest serves
            // on one thread inside a `LocalSet`, so the worker never crosses
            // threads despite holding `Rc` state.
            #[allow(clippy::arc_with_non_send_sync)]
            let worker = Arc::new(worker);
            let serving = serve_plugin_stdio(worker, MAX_STREAM_WINDOW_BYTES);
            tokio::pin!(serving);
            tokio::select! {
                served = &mut serving => return served.map_err(|err| err.to_string().into()),
                () = stop_requested() => {}
            }
            // Keep serving while the store writes, so its bucket calls get
            // answers; stop when the writes finish, the grace runs out or
            // the host closes the session.
            tokio::select! {
                served = &mut serving => served.map_err(|err| err.to_string())?,
                _ = tokio::time::timeout(FLUSH_GRACE, store.flush()) => {}
            }
            Ok(())
        })
        .await
}

/// Completes when the host asks the guest to stop (SIGTERM on Unix).
///
/// Never completes where the handler cannot be installed or on Windows,
/// where the host stops a guest by closing its transport (serving ends).
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            terminate.recv().await;
            return;
        }
    }
    std::future::pending::<()>().await;
}
