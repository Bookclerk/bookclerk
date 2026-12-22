//! The Linux tray: a StatusNotifierItem ([`crate::sni`]), with no GTK.

use std::sync::mpsc;

use crate::client::SharedTrayConfig;
use crate::icon;
use crate::sni::{self, TrayAction};

/// StatusNotifierItem tray that opens the UI, triggers a scan, and copies a sign-in link.
pub struct BookclerkTray {
    /// Shared daemon listen URL and operator token used by menu actions.
    client: SharedTrayConfig,
}

impl BookclerkTray {
    /// Builds a tray bound to `config`.
    pub fn new(config: SharedTrayConfig) -> Self {
        Self { client: config }
    }

    /// Shows the tray icon and handles its clicks on this thread until Hide
    /// tray; the daemon process stays running.
    ///
    /// The D-Bus side runs on a runtime of its own, so a slow action never
    /// keeps the panel waiting. Dropping the runtime closes the connection,
    /// which takes the icon away.
    ///
    /// # Errors
    ///
    /// When there is no session bus, or no panel that shows tray icons.
    pub fn run(self) -> anyhow::Result<()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("bookclerk-tray-dbus")
            .enable_all()
            .build()?;
        let (actions, clicks) = mpsc::channel();
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn = runtime.block_on(async {
            let builder = zbus::connection::Builder::session();
            let conn = sni::serve(builder, icon::tray_icon(), actions).await?;
            conn.request_name(name.as_str()).await?;
            sni::register(&conn, &name).await?;
            anyhow::Ok(conn)
        })?;
        runtime.spawn(async move {
            if let Err(err) = sni::follow_watcher(&conn, &name).await {
                tracing::debug!(%err, "the tray does not follow panel restarts");
                // Keep serving the icon the panel has.
                std::future::pending::<()>().await;
            }
        });
        for action in clicks {
            if action == TrayAction::Hide {
                break;
            }
            self.act(action);
        }
        Ok(())
    }

    /// Does what a click asked for, logging a failure.
    fn act(&self, action: TrayAction) {
        let client = match self.client.lock() {
            Ok(client) => client,
            Err(err) => {
                tracing::error!(%err, "tray config lock poisoned");
                return;
            }
        };
        match action {
            TrayAction::Open => {
                if let Err(err) = client.open_ui() {
                    tracing::warn!(%err, "open UI failed");
                }
            }
            TrayAction::Scan => {
                if let Err(err) = client.trigger_scan() {
                    tracing::warn!(%err, "scan failed");
                }
            }
            TrayAction::CopySignInLink => client.copy_sign_in_link(),
            // The run loop ends on it.
            TrayAction::Hide => {}
        }
    }
}
