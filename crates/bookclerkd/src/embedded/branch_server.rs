//! The desktop window's server: `daemon.listen`, while this computer is a
//! branch.
//!
//! A branch (a library of its own, or a branch of another one) serves the
//! web app and API at `daemon.listen`, as `bookclerkd` does: on this
//! computer only unless the operator changes the address, so a browser, the
//! `bookclerk` command and store sign-in pages reach it. A computer nobody
//! set up yet, or one that is only a clerk of other libraries, opens no
//! port.
//!
//! [`BranchServer`] watches what the install is ([`InstallKind`]) and
//! starts or stops the listeners to match: at launch, right after the first
//! Owner is created or a library link changes, and on a slow backstop pass
//! for anything else (another process's writes). Leaving a library keeps
//! this computer's own, so it stays a branch and keeps its server. The node API's TLS
//! listener (`daemon.node_api` in `acme` or `self_signed` mode) starts and
//! stops with it. The tray and a public ingress address stay `bookclerkd`'s.
//!
//! The window never waits for any of this: when no address is free, that is
//! logged and they are tried again (the TLS listener too), and an address that would be unsafe without operator
//! auth is refused, while the window keeps working over its own scheme.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bookclerk_config::Config;
use bookclerk_library::commit_signal::{self, CommitTopic};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use crate::api::{validate_daemon_listen_against_auth, AppState};
use crate::library_link::join::InstallKind;
use crate::node_api::{
    self,
    tls::{NodeApiStatus, NodeApiTls},
};
use crate::serve::{self, Serving, Stop};

/// How often the install is looked at again when nothing said it changed.
const BACKSTOP: Duration = Duration::from_secs(60);

/// How long requests in flight may take to finish once the server stops.
const DRAIN: Duration = Duration::from_secs(5);

/// The service that keeps the listeners in step with what this install is.
pub(super) struct BranchServer {
    /// Asks for a look at the install now.
    look: Arc<Notify>,
    /// Set to true when the window closes.
    closing: watch::Sender<bool>,
    /// Whether this computer is a branch, as last read; `None` until then.
    branch: watch::Receiver<Option<bool>>,
    /// The service, taken when it is waited for.
    task: Mutex<Option<JoinHandle<()>>>,
}

impl BranchServer {
    /// Starts the service: the listeners come up at once when this install
    /// is already a branch.
    ///
    /// # Arguments
    ///
    /// * `state` - The running host.
    /// * `app` - The web app and API router the window uses too.
    pub(super) fn start(state: Arc<AppState>, app: axum::Router) -> Self {
        let look = Arc::new(Notify::new());
        let (closing, closed) = watch::channel(false);
        let (says, branch) = watch::channel(None);
        let task = bookclerk_config::task::spawn_service(
            "desktop.branch_server",
            keep_in_step(state, app, Arc::clone(&look), says, closed),
        );
        Self {
            look,
            closing,
            branch,
            task: Mutex::new(Some(task)),
        }
    }

    /// Whether this computer is a branch: the last answer, and each change.
    pub(super) fn branch(&self) -> watch::Receiver<Option<bool>> {
        self.branch.clone()
    }

    /// Asks the service to look at the install now, after a request that
    /// may have made this computer a branch.
    pub(super) fn look(&self) {
        self.look.notify_one();
    }

    /// Stops the listeners and the service, and waits for both.
    pub(super) async fn close(&self) {
        self.closing.send_replace(true);
        let task = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = task {
            if let Err(err) = task.await {
                tracing::error!(error = %err, "the branch server's service panicked");
            }
        }
    }
}

/// The listeners while they run.
struct Running {
    /// Set to true to stop them.
    stop: watch::Sender<bool>,
    /// Cancelled to cut off the connections still open after that.
    cut: CancellationToken,
    /// The task serving `daemon.listen`.
    task: JoinHandle<()>,
    /// The node API's TLS listener, when its mode has one.
    tls: NodeApiTls,
}

impl Running {
    /// Starts serving `app`, or says why the configured addresses are
    /// refused.
    ///
    /// # Errors
    ///
    /// Returns an error when `daemon.listen` is invalid, or reaches beyond
    /// this computer while operator auth is off.
    async fn start(state: &Arc<AppState>, app: &axum::Router) -> anyhow::Result<Self> {
        let tls = {
            // A reload that turns auth off is checked against the bound TLS
            // address, so none may run between the check here and the bind.
            let _no_reload = state.reload_lock.lock().await;
            let cfg = state.config.read().await.clone();
            validate_daemon_listen_against_auth(&cfg, state.auth_snapshot().await.enabled)?;
            start_tls(state, &cfg, app).await
        };
        Ok(Self::serve(state, app, tls))
    }

    /// Serves `app` on `daemon.listen`, beside `tls`.
    fn serve(state: &Arc<AppState>, app: &axum::Router, tls: NodeApiTls) -> Self {
        let cut = CancellationToken::new();
        let serving = Serving {
            state: Arc::clone(state),
            app: app.clone(),
            node_api_gate: tls.gate.clone(),
            listen_reload: Arc::clone(&state.listen_reload),
            tray: false,
            cut: Some(cut.clone()),
        };
        let (stop, told) = watch::channel(false);
        let task = bookclerk_config::task::spawn_service("desktop.serve", async move {
            serve::until_stopped(&serving, Stop::Told(told)).await;
        });
        Self {
            stop,
            cut,
            task,
            tls,
        }
    }

    /// Tries the node API's TLS listener again when it could not start (its
    /// port was taken, say). Once it does, `daemon.listen` is served anew,
    /// since the node API is mounted there with it.
    ///
    /// # Returns
    ///
    /// The listeners as they run now.
    async fn with_tls_retried(self, state: &Arc<AppState>, app: &axum::Router) -> Self {
        // ACME retries by itself once its listener is bound.
        if self.tls.local.is_some() || self.tls.gate.status() != NodeApiStatus::Failed {
            return self;
        }
        let tls = {
            let _no_reload = state.reload_lock.lock().await;
            let cfg = state.config.read().await.clone();
            start_tls(state, &cfg, app).await
        };
        if tls.local.is_none() {
            return self;
        }
        self.stop(state).await;
        Self::serve(state, app, tls)
    }

    /// Closes the listeners, giving requests in flight [`DRAIN`] to finish;
    /// connections still open then are cut off.
    async fn stop(self, state: &AppState) {
        let Self {
            stop,
            cut,
            mut task,
            tls,
        } = self;
        stop.send_replace(true);
        let plain = async {
            let drained = tokio::time::timeout(DRAIN, &mut task).await.is_ok();
            // Always: the server does not wait for WebSockets, so they are
            // still open even when it ended in time.
            cut.cancel();
            if !drained {
                tracing::info!("cut off the requests still open on the branch's server");
                let _ = task.await;
            }
        };
        tokio::join!(plain, tls.stop(state, DRAIN));
        *state.last_bound_listen.write().await = None;
        state.bound_addrs.write().await.clear();
    }
}

/// Starts the node API's TLS listener `cfg` asks for, serving `app` too.
/// The caller holds the reload lock.
async fn start_tls(state: &Arc<AppState>, cfg: &Config, app: &axum::Router) -> NodeApiTls {
    let files_dir = cfg.paths().files_dir.clone();
    node_api::tls::start_with(state, cfg, &files_dir, Some(app.clone())).await
}

/// Starts and stops the listeners as the install becomes a branch or stops
/// being one, until `closed` says true, and tells `says` which it is.
async fn keep_in_step(
    state: Arc<AppState>,
    app: axum::Router,
    look: Arc<Notify>,
    says: watch::Sender<Option<bool>>,
    mut closed: watch::Receiver<bool>,
) {
    let mut links = commit_signal::subscribe(CommitTopic::Links);
    let mut running: Option<Running> = None;
    let mut refused = None;
    let mut backstop = false;
    loop {
        links.mark_seen();
        let span = bookclerk_config::task::pass_span("desktop.branch_server");
        // A database that does not answer must not hold up closing.
        let branch = tokio::select! {
            _ = closed.wait_for(|closed| *closed) => break,
            branch = is_branch(&state).instrument(span.clone()) => branch,
        };
        if let Some(branch) = branch {
            // First, so the shell need not wait for the listeners.
            says.send_if_modified(|said| said.replace(branch) != Some(branch));
            pass(&state, &app, branch, &mut running, &mut refused)
                .instrument(span.clone())
                .await;
        }
        if backstop {
            if let Some(up) = running.take() {
                running = Some(up.with_tls_retried(&state, &app).instrument(span).await);
            }
        }
        backstop = tokio::select! {
            _ = closed.wait_for(|closed| *closed) => break,
            () = look.notified() => false,
            () = links.changed() => false,
            // A refused address may have been corrected.
            () = state.listen_reload.notified() => false,
            () = tokio::time::sleep(BACKSTOP) => true,
        };
    }
    if let Some(running) = running {
        running.stop(&state).await;
    }
}

/// Whether this computer is a branch, or `None` (logged) when the library
/// could not say; the next look decides then.
async fn is_branch(state: &AppState) -> Option<bool> {
    let library = state.library_snapshot().await;
    match InstallKind::read(&library).await {
        Ok(kind) => Some(kind == InstallKind::Branch),
        Err(err) => {
            tracing::warn!(error = %err, "could not read whether this computer is a branch");
            None
        }
    }
}

/// One look at the install: starts the listeners for a branch without them,
/// and stops them for anything else.
///
/// # Arguments
///
/// * `branch` - Whether this computer is a branch.
/// * `running` - The listeners, while they run.
/// * `refused` - Why the addresses were last refused, so the same reason is
///   logged once.
async fn pass(
    state: &Arc<AppState>,
    app: &axum::Router,
    branch: bool,
    running: &mut Option<Running>,
    refused: &mut Option<String>,
) {
    if !branch {
        *refused = None;
        if let Some(running) = running.take() {
            tracing::info!("this computer is no longer a branch; closing its server");
            running.stop(state).await;
        }
        return;
    }
    if running.is_some() {
        return;
    }
    match Running::start(state, app).await {
        Ok(started) => {
            tracing::info!("this computer is a branch; starting its server");
            *refused = None;
            *running = Some(started);
        }
        Err(err) => {
            let reason = err.to_string();
            if refused.as_ref() != Some(&reason) {
                tracing::error!(
                    error = %reason,
                    "this branch's server did not start; the window works without it"
                );
                *refused = Some(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::{NodeApiStatus, Running};
    use crate::startup_tests::opened;
    use crate::{assemble_host, HostMode};

    /// Waits until `daemon.listen` is served.
    async fn bound(state: &crate::api::AppState) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while state.last_bound_listen.read().await.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the server came up");
    }

    /// A TLS port taken at the start is tried again, and mounts the node
    /// API once it is free; stopping then cuts off a connection that stays
    /// open instead of waiting for it.
    #[tokio::test]
    async fn a_taken_tls_port_is_retried_and_open_connections_are_cut_off() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let files = tempfile::tempdir().unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tls_listen = taken.local_addr().unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = free.local_addr().unwrap();
        drop(free);
        let config = format!(
            "[daemon]\nlisten = \"{listen}\"\n\n[integrations]\npublic_origin = \"https://owner.example\"\n\n[daemon.node_api]\nmode = \"self_signed\"\ntls_listen = \"{tls_listen}\"\n"
        );
        let host = assemble_host(opened(&files, &config).await, HostMode::Embedded)
            .await
            .unwrap();
        let socket = |upgrade: axum::extract::WebSocketUpgrade| async move {
            upgrade.on_upgrade(|mut socket| async move { while socket.recv().await.is_some() {} })
        };
        let app = host.app.route("/test/socket", axum::routing::get(socket));
        let state = host.state;

        let running = Running::start(&state, &app).await.unwrap();
        bound(&state).await;
        assert_eq!(running.tls.gate.status(), NodeApiStatus::Failed);
        let running = running.with_tls_retried(&state, &app).await;
        assert!(running.tls.local.is_none(), "still taken");
        assert!(state.last_bound_listen.read().await.is_some());

        drop(taken);
        let running = running.with_tls_retried(&state, &app).await;
        assert_eq!(running.tls.local, Some(tls_listen));
        assert_eq!(running.tls.gate.status(), NodeApiStatus::Ready);
        bound(&state).await;

        let mut open = tokio::net::TcpStream::connect(listen).await.unwrap();
        open.write_all(b"GET /half HTTP/1.1\r\n").await.unwrap();
        // Accepted before the stop, so it is a connection to cut off.
        tokio::time::sleep(Duration::from_millis(200)).await;
        tokio::time::timeout(Duration::from_secs(20), running.stop(&state))
            .await
            .expect("the open connection does not hold it up");
        let mut rest = Vec::new();
        let ended = tokio::time::timeout(Duration::from_secs(5), open.read_to_end(&mut rest));
        let _ = ended.await.expect("the connection ended");

        // The server doesn't wait for a WebSocket, so with nothing else open
        // the drain ends at once and the socket must still be cut off.
        let running = Running::start(&state, &app).await.unwrap();
        bound(&state).await;
        let (client, _) = tokio_tungstenite::client_async(
            format!("ws://{listen}/test/socket"),
            tokio::net::TcpStream::connect(listen).await.unwrap(),
        )
        .await
        .unwrap();
        running.stop(&state).await;
        let mut connection = client.into_inner();
        let mut rest = Vec::new();
        let read = connection.read_to_end(&mut rest);
        let ended = tokio::time::timeout(Duration::from_secs(5), read);
        let _ = ended.await.expect("the WebSocket ended");
        assert!(tokio::net::TcpStream::connect(listen).await.is_err());
        assert!(tokio::net::TcpStream::connect(tls_listen).await.is_err());
    }
}
