//! Serving the host's router on `daemon.listen`.
//!
//! [`until_stopped`] binds every configured address and serves the router
//! there, binding again when a config reload changes the address, until its
//! [`Stop`] fires. `bookclerkd` stops with its process; the desktop window
//! stops when this computer is no longer a branch or the window closes
//! (`embedded::branch_server`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_config::task::JoinSetExt as _;
use bookclerkd_core::cut_off::CutListener;
use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;

use crate::api::{bind_listen_addrs, revert_listen_after_bind_failure, AppState};
use crate::node_api::tls::NodeApiGate;
use crate::{node_api, restart, shutdown_signal, tray_companion};

/// How long a failed bind waits before the addresses are tried again.
const BIND_RETRY: Duration = Duration::from_secs(5);

/// What the listeners serve, and what goes with them.
pub(crate) struct Serving {
    /// The running host.
    pub(crate) state: Arc<AppState>,
    /// The web app and API router.
    pub(crate) app: axum::Router,
    /// Whether the node API is mounted, for every request.
    pub(crate) node_api_gate: NodeApiGate,
    /// Notified when `daemon.listen` changed and must be bound again.
    pub(crate) listen_reload: Arc<Notify>,
    /// Whether to start the tray (which opens the web app in the browser)
    /// once the listeners are up. The desktop window is its own way in.
    pub(crate) tray: bool,
    /// Cancelled to cut off the connections still open after a stop. `None`
    /// when the process exits then anyway.
    pub(crate) cut: Option<CancellationToken>,
}

/// What ends [`until_stopped`].
#[derive(Debug, Clone)]
pub(crate) enum Stop {
    /// The process is asked to stop (Ctrl+C, SIGTERM) or to restart; the
    /// flag is then set.
    Process(Arc<AtomicBool>),
    /// The sender says true, or is gone. No signal handler is installed,
    /// so the window's process keeps the system's own.
    Told(watch::Receiver<bool>),
}

impl Stop {
    /// Whether serving should already have ended.
    fn is_set(&self) -> bool {
        match self {
            Self::Process(flag) => flag.load(Ordering::SeqCst),
            Self::Told(told) => *told.borrow() || told.has_changed().is_err(),
        }
    }

    /// Completes when serving should end.
    async fn wait(self) {
        match self {
            Self::Process(flag) => {
                tokio::select! {
                    () = shutdown_signal() => {}
                    () = restart::requested() => {}
                }
                flag.store(true, Ordering::SeqCst);
            }
            Self::Told(mut told) => {
                // An error means the sender is gone, which stops too.
                let _ = told.wait_for(|stop| *stop).await;
            }
        }
    }
}

/// Binds `daemon.listen` and serves `serving` on every address until `stop`,
/// binding again when the address changes. When no address can be bound it
/// keeps trying: the last addresses that worked, else the same ones.
///
/// While it serves, [`AppState::last_bound_listen`] says where.
pub(crate) async fn until_stopped(serving: &Serving, stop: Stop) {
    while let Some(listeners) = bind(serving, &stop).await {
        for listener in &listeners {
            if let Ok(addr) = listener.local_addr() {
                tracing::info!(%addr, "bookclerkd listening");
            }
        }
        if serving.tray {
            // After bind so the tray's first browser open reaches a live
            // listener.
            start_or_update_tray(&serving.state).await;
        }

        let mut set = tokio::task::JoinSet::new();
        for listener in listeners {
            // The node API's transport policy needs both ends of each
            // connection: the accepted socket's local address, which stays
            // loopback for a same-machine client on a wildcard bind.
            let app = serving
                .app
                .clone()
                .layer(axum::Extension(serving.node_api_gate.clone()));
            let app = node_api::transport::ConnAddrsMakeService::new(app);
            let ended = stopped_or_rebind(stop.clone(), Arc::clone(&serving.listen_reload));
            let listener = CutListener::new(listener, serving.cut.clone());
            set.spawn_traced(async move {
                axum::serve(listener, app)
                    .with_graceful_shutdown(ended)
                    .await
            });
        }
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(err)) => tracing::error!(error = %err, "HTTP listener exited with error"),
                Err(err) => tracing::error!(error = %err, "HTTP listener task panicked"),
            }
        }
        if !stop.is_set() {
            tracing::info!("HTTP listeners shut down for rebind");
        }
    }
}

/// Binds the configured addresses, trying again every [`BIND_RETRY`] (or
/// when the address changes) until one binds.
///
/// # Returns
///
/// The bound listeners, or `None` once `stop` is set.
async fn bind(serving: &Serving, stop: &Stop) -> Option<Vec<tokio::net::TcpListener>> {
    let state = &serving.state;
    let mut logged = None;
    while !stop.is_set() {
        let listen = state.config.read().await.daemon.listen.clone();
        let err = match bind_listen_addrs(&listen).await {
            Ok(listeners) => {
                *state.last_bound_listen.write().await = Some(listen);
                *state.bound_addrs.write().await = listeners
                    .iter()
                    .filter_map(|listener| listener.local_addr().ok())
                    .collect();
                return Some(listeners);
            }
            Err(err) => err,
        };
        let reverted = revert_listen_after_bind_failure(state).await;
        let error = err.to_string();
        // A port another program keeps would log the same line every retry.
        if logged.as_ref() == Some(&error) {
            tracing::debug!(%error, "daemon.listen is still not free");
        } else {
            tracing::error!(
                %error,
                reverted,
                "failed to bind any daemon.listen address; retrying every 5s and on config reload"
            );
            logged = Some(error);
        }
        tokio::select! {
            () = tokio::time::sleep(BIND_RETRY) => {}
            () = serving.listen_reload.notified() => {
                tracing::info!("daemon.listen changed during bind retry; re-reading address");
            }
            () = stop.clone().wait() => {}
        }
    }
    None
}

/// Starts the tray the first time, and tells a running one where the
/// listeners are now.
async fn start_or_update_tray(state: &Arc<AppState>) {
    let cfg = state.config.read().await.clone();
    let mut tray_slot = state.tray.write().await;
    match tray_slot.as_ref() {
        Some(handle) => tray_companion::update_tray_after_reload(handle, &cfg),
        None => *tray_slot = tray_companion::maybe_spawn_tray(&cfg, state),
    }
}

/// Completes when serving should end, or the listeners must bind again
/// after a config reload.
async fn stopped_or_rebind(stop: Stop, listen_reload: Arc<Notify>) {
    tokio::select! {
        () = stop.wait() => {}
        () = listen_reload.notified() => {}
    }
}
