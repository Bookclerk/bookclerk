//! The Linux tray: a StatusNotifierItem ([`crate::sni`]), with no GTK.

use std::sync::{mpsc, Arc};

use crate::client::SharedTrayConfig;
use crate::icon;
use crate::menu::{self, TrayAction};
use crate::sni::{Look, PanelItem};

/// StatusNotifierItem tray that opens the UI, triggers a scan, and copies a sign-in link.
pub struct BookclerkTray {
    /// The daemon and its address, for the menu's actions.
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
        self.run_on(zbus::connection::Builder::session())
    }

    /// [`Self::run`] on the bus that `builder` connects to.
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    fn run_on(self, builder: zbus::connection::Builder<'_>) -> anyhow::Result<()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("bookclerk-tray-dbus")
            .enable_all()
            .build()?;
        let (actions, clicks) = mpsc::channel();
        let look = Look {
            id: "bookclerk",
            icon: icon::tray_icon(),
            description: "Open the library web UI in your browser",
            activate: TrayAction::Open,
        };
        let on_click = Arc::new(move |action| {
            // A tray that is shutting down no longer listens, and then the
            // click has nothing left to do.
            let _ = actions.send(action);
        });
        let item = runtime.block_on(PanelItem::on(builder, look, menu::daemon_menu(), on_click))?;
        if !item.is_shown() {
            anyhow::bail!("nothing on this desktop shows tray icons");
        }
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
        // A copy, so the daemon can move the tray while an action runs.
        let client = match self.client.lock() {
            Ok(client) => client.clone(),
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

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    use zbus::connection::Builder;
    use zbus::Variant;

    use super::*;
    use crate::client::tests::{config, FakeDaemon};
    use crate::sni::tests::{item_name, panel, proxy};

    /// A tray for a daemon that asks for no sign-in.
    fn tray() -> (BookclerkTray, Arc<FakeDaemon>) {
        let (config, daemon) = config("http://127.0.0.1:9", false);
        (BookclerkTray::new(Arc::new(Mutex::new(config))), daemon)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clicks_act_until_the_tray_is_hidden() {
        let (tray, daemon) = tray();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let running = std::thread::spawn(move || tray.run_on(Builder::unix_stream(ours).p2p()));
        let (panel, registered) = panel(theirs, true).await;
        let menu = proxy(&panel, "/MenuBar", "com.canonical.dbusmenu").await;
        let click = |id: i32| (id, "clicked", Variant::from(0_i32), 0_u32);

        // Scan library; copy sign-in link has nothing to copy here; Hide tray ends it.
        menu.call::<_, _, ()>("Event", &click(2)).await.unwrap();
        menu.call::<_, _, ()>("Event", &click(3)).await.unwrap();
        menu.call::<_, _, ()>("Event", &click(5)).await.unwrap();
        tokio::task::spawn_blocking(move || running.join().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(daemon.scans.load(Ordering::SeqCst), 1);
        assert_eq!(*registered.lock().unwrap(), [item_name()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_desktop_that_shows_no_icons_ends_the_tray() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let running = std::thread::spawn(move || tray().0.run_on(Builder::unix_stream(ours).p2p()));
        let _panel = panel(theirs, false).await;
        let ended = tokio::task::spawn_blocking(move || running.join().unwrap())
            .await
            .unwrap();
        assert!(ended.is_err());
    }
}
