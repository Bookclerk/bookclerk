//! Optionally start the in-process system tray when a graphical session is present.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bookclerk_config::{graphical_session_available, Config};
use bookclerk_control_plane::ScanRequester;
use bookclerk_library::JobTrigger;
use bookclerk_tray::{DaemonActions, SharedTrayConfig, SignInTicket, TrayConfig};

use crate::api::AppState;
use crate::jobs::AdmitJob;

/// The daemon as its own tray calls it: in-process, so the operator token
/// is on no socket.
struct TrayDaemon {
    /// The daemon. Weak, since the state holds the tray.
    state: Weak<AppState>,
    /// Runs the daemon's work for the tray's thread, which is on no runtime.
    runtime: tokio::runtime::Handle,
}

impl TrayDaemon {
    /// The daemon's state.
    ///
    /// # Errors
    ///
    /// When the daemon has stopped.
    fn state(&self) -> anyhow::Result<Arc<AppState>> {
        self.state
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("bookclerkd is stopping"))
    }
}

impl DaemonActions for TrayDaemon {
    fn sign_in_ticket(&self) -> anyhow::Result<Option<SignInTicket>> {
        let state = self.state()?;
        let ticket = self
            .runtime
            .block_on(crate::auth::own_browser_sign_in(&state));
        let Some(ticket) = ticket else {
            return Ok(None);
        };
        let origin = ticket.origin.ok_or_else(|| {
            anyhow::anyhow!(
                "bookclerkd listens on no loopback address; a sign-in link works only on \
                 127.0.0.1 or ::1"
            )
        })?;
        Ok(Some(SignInTicket {
            code: ticket.code,
            expires_in: Duration::from_secs(ticket.expires_in_secs),
            origin,
        }))
    }

    fn scan(&self) -> anyhow::Result<()> {
        let state = self.state()?;
        let asked =
            crate::jobs::enqueue_scan(state, ScanRequester::Operator, None, None, JobTrigger::Api);
        scan_started(&self.runtime.block_on(asked)?)
    }
}

/// Whether a scan was asked for and is or will be running.
///
/// # Errors
///
/// When no job was queued and none was waiting already: no account to scan,
/// or a full queue.
fn scan_started(planned: &[AdmitJob]) -> anyhow::Result<()> {
    let (mut queued, mut already, mut refused) = (0usize, 0usize, 0usize);
    for job in planned {
        match job {
            AdmitJob::Created(_) => queued += 1,
            AdmitJob::Duplicate(_) => already += 1,
            AdmitJob::QueueFull => refused += 1,
        }
    }
    anyhow::ensure!(!planned.is_empty(), "no account to scan");
    anyhow::ensure!(queued + already > 0, "the job queue is full");
    tracing::info!(queued, already, refused, "scan asked for from the tray");
    Ok(())
}

/// Start the tray companion on a background OS thread when appropriate.
///
/// Returns a shared config handle so the daemon can refresh `base_url` after
/// a listen rebind. No-ops (returns `None`) when:
/// - `[daemon].tray = false` / `BOOKCLERK_NO_TRAY` / `BOOKCLERK_DAEMON_TRAY=0`
/// - no windowing / session-bus environment (typical systemd/Docker hosts)
///
/// Call it on the daemon's runtime, which the tray's actions then run on.
pub fn maybe_spawn_tray(config: &Config, state: &Arc<AppState>) -> Option<SharedTrayConfig> {
    if !config.daemon.tray {
        tracing::debug!("daemon.tray disabled; not starting tray");
        return None;
    }
    if !graphical_session_available() {
        tracing::debug!(
            "no graphical session (DISPLAY/WAYLAND_DISPLAY + session bus); \
             not starting tray"
        );
        return None;
    }

    let base_url = config.daemon.listen.tray_base_url();
    let tray = TrayConfig {
        base_url: base_url.clone(),
        daemon: Arc::new(TrayDaemon {
            state: Arc::downgrade(state),
            runtime: tokio::runtime::Handle::current(),
        }),
    };

    let shared: SharedTrayConfig = Arc::new(Mutex::new(tray));
    let _handle = bookclerk_tray::spawn(Arc::clone(&shared));

    // Open the browser after a brief delay on a background thread so we never
    // block the Tokio runtime, and so axum::serve has started accepting.
    let open_shared = Arc::clone(&shared);
    bookclerk_config::task::spawn_thread(
        std::thread::Builder::new().name("bookclerk-tray-open".into()),
        move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let tray = open_shared.lock().map(|guard| guard.clone());
            match tray {
                Ok(tray) => {
                    if let Err(err) = tray.open_ui() {
                        tracing::warn!(
                            url = %tray.base_url,
                            error = %err,
                            "failed to open browser; use the tray menu to retry"
                        );
                    }
                }
                Err(err) => tracing::warn!(error = %err, "tray config lock poisoned on open"),
            }
        },
    )
    .ok();

    tracing::info!(%base_url, "started in-process system tray");
    Some(shared)
}

/// Refresh the tray's listen URL after a successful reload / rebind.
pub fn update_tray_after_reload(tray: &SharedTrayConfig, config: &Config) {
    match tray.lock() {
        Ok(mut guard) => {
            let prev = guard.base_url.clone();
            guard.set_base_url(config.daemon.listen.tray_base_url());
            if prev != guard.base_url {
                tracing::info!(
                    from = %prev,
                    to = %guard.base_url,
                    "updated tray base URL after listen rebind"
                );
            }
        }
        Err(err) => tracing::warn!(error = %err, "tray config lock poisoned; not updating"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_that_queued_nothing_is_an_error() {
        let id = || String::from("1");
        assert!(scan_started(&[]).is_err());
        assert!(scan_started(&[AdmitJob::QueueFull]).is_err());
        assert!(scan_started(&[AdmitJob::QueueFull, AdmitJob::Created(id())]).is_ok());
        assert!(scan_started(&[AdmitJob::Duplicate(id())]).is_ok());
    }
}
