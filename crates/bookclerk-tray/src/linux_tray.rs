//! The Linux tray: a StatusNotifierItem ([`crate::sni`]), with no GTK.

use std::sync::mpsc;

use crate::client::SharedTrayConfig;
use crate::icon;
use crate::menu::TrayAction;
use crate::sni;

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
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let (conn, changes) = runtime.block_on(async {
            let conn = sni::serve(builder, icon::tray_icon(), actions).await?;
            conn.request_name(name.as_str()).await?;
            let changes = sni::watcher_changes(&conn).await;
            sni::register(&conn, &name).await?;
            anyhow::Ok((conn, changes))
        })?;
        let entered = runtime.enter();
        bookclerk_config::task::spawn_service(sni::WATCH_SERVICE, async move {
            match changes {
                Ok(changes) => sni::follow_watcher(&conn, &name, changes).await,
                Err(err) => {
                    tracing::debug!(%err, "the tray does not follow panel restarts");
                    // Keep serving the icon the panel has.
                    std::future::pending::<()>().await;
                }
            }
        });
        drop(entered);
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

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::net::TcpListener;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::connection::Builder;
    use zbus::Variant;

    use super::*;
    use crate::client::TrayConfig;
    use crate::sni::tests::{item_name, panel, proxy};

    /// A tray for a daemon at `base_url` that asks for no sign-in.
    fn tray(base_url: String) -> BookclerkTray {
        BookclerkTray::new(Arc::new(Mutex::new(TrayConfig {
            base_url,
            auth_enabled: false,
            operator_token: None,
        })))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clicks_act_until_the_tray_is_hidden() {
        let daemon = TcpListener::bind("127.0.0.1:0").unwrap();
        let tray = tray(format!("http://{}", daemon.local_addr().unwrap()));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let running = std::thread::spawn(move || tray.run_on(Builder::unix_stream(ours).p2p()));
        let (panel, registered) = panel(theirs, true).await;
        let menu = proxy(&panel, "/MenuBar", "com.canonical.dbusmenu").await;
        let click = |id: i32| (id, "clicked", Variant::from(0_i32), 0_u32);

        // Scan library, which the daemon hears and hangs up on.
        menu.call::<_, _, ()>("Event", &click(2)).await.unwrap();
        let request = tokio::task::spawn_blocking(move || {
            let (stream, _) = daemon.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            line
        })
        .await
        .unwrap();
        assert!(request.starts_with("POST "), "{request}");

        // Copy sign-in link has nothing to copy here; Hide tray ends it.
        menu.call::<_, _, ()>("Event", &click(3)).await.unwrap();
        menu.call::<_, _, ()>("Event", &click(5)).await.unwrap();
        tokio::task::spawn_blocking(move || running.join().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*registered.lock().unwrap(), [item_name()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_desktop_that_shows_no_icons_ends_the_tray() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let running = std::thread::spawn(move || {
            tray("http://127.0.0.1:9".to_string()).run_on(Builder::unix_stream(ours).p2p())
        });
        let _panel = panel(theirs, false).await;
        let ended = tokio::task::spawn_blocking(move || running.join().unwrap())
            .await
            .unwrap();
        assert!(ended.is_err());
    }
}
