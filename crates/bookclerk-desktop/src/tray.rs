//! The tray of a branch: **Open Bookclerk**, **Start at sign-in** and
//! **Quit Bookclerk**.
//!
//! On Linux it is a StatusNotifierItem over D-Bus (`ksni`), which some
//! desktops don't show, so [`Tray::is_shown`] says whether this one does.
//! On Windows and macOS it is Tauri's own, on Tauri's event loop.

#[cfg(target_os = "linux")]
pub use sni::Tray;

#[cfg(not(target_os = "linux"))]
pub use native::Tray;

/// The label of the entry that brings the window back.
const OPEN: &str = "Open Bookclerk";
/// The label of the entry that turns starting with the computer on or off.
const START_AT_SIGN_IN: &str = "Start at sign-in";
/// The label of the entry that ends the app.
const QUIT: &str = "Quit Bookclerk";

/// The Linux tray.
#[cfg(target_os = "linux")]
mod sni {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use ksni::blocking::{Handle, TrayMethods as _};
    use ksni::menu::{CheckmarkItem, StandardItem};
    use ksni::{MenuItem, OfflineReason, ToolTip};
    use tauri::AppHandle;

    use super::{OPEN, QUIT, START_AT_SIGN_IN};
    use crate::background::{set_login_start, show_window};

    /// The tray icon, while there is one.
    #[derive(Default)]
    pub struct Tray {
        /// The running item.
        item: Mutex<Option<Handle<Item>>>,
        /// Whether a tray on this desktop shows it.
        shown: Arc<AtomicBool>,
    }

    impl Tray {
        /// Whether the desktop shows the icon.
        pub fn is_shown(&self) -> bool {
            self.shown.load(Ordering::SeqCst)
        }

        /// Shows the icon; already there, it stays. A desktop without a
        /// tray, or whose panel starts later, shows it once it has one.
        ///
        /// # Arguments
        ///
        /// * `app` - The running app.
        /// * `at_sign_in` - Whether the app starts at sign-in, or `None` to
        ///   leave the entry out.
        pub async fn show(&self, app: &AppHandle, at_sign_in: Option<bool>) {
            if self.lock().is_some() {
                return;
            }
            let icon = bookclerk_tray::icon_rgba();
            let (Ok(width), Ok(height)) = (icon.width.try_into(), icon.height.try_into()) else {
                return;
            };
            let mut data = icon.pixels;
            for pixel in data.as_chunks_mut::<4>().0 {
                // RGBA to the ARGB a StatusNotifierItem carries.
                pixel.rotate_right(1);
            }
            let item = Item {
                app: app.clone(),
                icon: ksni::Icon {
                    width,
                    height,
                    data,
                },
                at_sign_in,
                shown: Arc::clone(&self.shown),
            };
            self.shown.store(true, Ordering::SeqCst);
            // Its blocking calls must not run on a runtime worker.
            let spawned = bookclerk_config::task::spawn_blocking(move || {
                item.assume_sni_available(true).spawn()
            })
            .await;
            match spawned {
                Ok(Ok(handle)) => *self.lock() = Some(handle),
                Ok(Err(err)) => {
                    self.shown.store(false, Ordering::SeqCst);
                    tracing::warn!(error = %err, "no tray icon on this desktop");
                }
                Err(err) => {
                    self.shown.store(false, Ordering::SeqCst);
                    tracing::error!(error = %err, "the tray did not start");
                }
            }
        }

        /// Removes the icon.
        pub async fn hide(&self, _app: &AppHandle) {
            self.shown.store(false, Ordering::SeqCst);
            let item = self.lock().take();
            if let Some(item) = item {
                let gone = bookclerk_config::task::spawn_blocking(move || item.shutdown().wait());
                if let Err(err) = gone.await {
                    tracing::warn!(error = %err, "the tray did not stop cleanly");
                }
            }
        }

        /// The item, under its lock.
        fn lock(&self) -> std::sync::MutexGuard<'_, Option<Handle<Item>>> {
            self.item.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// The item the desktop's tray shows.
    struct Item {
        /// The running app.
        app: AppHandle,
        /// The icon's pixels.
        icon: ksni::Icon,
        /// Whether the app starts at sign-in; `None` leaves the entry out.
        at_sign_in: Option<bool>,
        /// Told whether a tray shows the item.
        shown: Arc<AtomicBool>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "bookclerk-desktop".into()
        }

        fn title(&self) -> String {
            "Bookclerk".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icon.clone()]
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: "Bookclerk".into(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            show_window(&self.app);
        }

        fn watcher_online(&self) {
            self.shown.store(true, Ordering::SeqCst);
        }

        fn watcher_offline(&self, reason: OfflineReason) -> bool {
            tracing::info!(?reason, "this desktop shows no tray icon for now");
            self.shown.store(false, Ordering::SeqCst);
            true
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let mut menu = vec![StandardItem {
                label: OPEN.into(),
                activate: Box::new(|item: &mut Self| show_window(&item.app)),
                ..Default::default()
            }
            .into()];
            if let Some(checked) = self.at_sign_in {
                menu.push(
                    CheckmarkItem {
                        label: START_AT_SIGN_IN.into(),
                        checked,
                        activate: Box::new(move |item: &mut Self| {
                            item.at_sign_in = Some(set_login_start(&item.app, !checked));
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            menu.push(MenuItem::Separator);
            menu.push(
                StandardItem {
                    label: QUIT.into(),
                    icon_name: "application-exit".into(),
                    activate: Box::new(|item: &mut Self| item.app.exit(0)),
                    ..Default::default()
                }
                .into(),
            );
            menu
        }
    }
}

/// The Windows and macOS tray.
#[cfg(not(target_os = "linux"))]
mod native {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tauri::image::Image;
    use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::AppHandle;

    use super::{OPEN, QUIT, START_AT_SIGN_IN};
    use crate::background::{set_login_start, show_window};

    /// The id Tauri keeps the icon under.
    const ID: &str = "branch";

    /// The tray icon, while there is one.
    #[derive(Default)]
    pub struct Tray {
        /// Whether the icon is there.
        shown: AtomicBool,
    }

    impl Tray {
        /// Whether the system shows the icon.
        pub fn is_shown(&self) -> bool {
            self.shown.load(Ordering::SeqCst)
        }

        /// Shows the icon; already there, it stays.
        ///
        /// # Arguments
        ///
        /// * `app` - The running app.
        /// * `at_sign_in` - Whether the app starts at sign-in, or `None` to
        ///   leave the entry out.
        pub async fn show(&self, app: &AppHandle, at_sign_in: Option<bool>) {
            if self.is_shown() {
                return;
            }
            let handle = app.clone();
            match on_main(app, move || build(&handle, at_sign_in)).await {
                Ok(()) => self.shown.store(true, Ordering::SeqCst),
                Err(err) => tracing::warn!(error = %err, "no tray icon"),
            }
        }

        /// Removes the icon.
        pub async fn hide(&self, app: &AppHandle) {
            if !self.shown.swap(false, Ordering::SeqCst) {
                return;
            }
            let handle = app.clone();
            let gone = on_main(app, move || {
                drop(handle.remove_tray_by_id(ID));
                Ok(())
            });
            if let Err(err) = gone.await {
                tracing::warn!(error = %err, "the tray icon was not removed");
            }
        }
    }

    /// Runs `work` on the main thread, where both systems want their trays
    /// and menus made, and waits for it.
    ///
    /// # Errors
    ///
    /// Returns what `work` returned, or an error when the app is ending.
    async fn on_main(
        app: &AppHandle,
        work: impl FnOnce() -> tauri::Result<()> + Send + 'static,
    ) -> anyhow::Result<()> {
        let (done, ended) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            // Nobody waits any more when the app is ending.
            let _ = done.send(work());
        })?;
        Ok(ended.await??)
    }

    /// Builds the icon and its menu.
    ///
    /// # Errors
    ///
    /// Returns an error when the system refuses either.
    fn build(app: &AppHandle, at_sign_in: Option<bool>) -> tauri::Result<()> {
        let menu = Menu::new(app)?;
        let open = MenuItem::new(app, OPEN, true, None::<&str>)?;
        let quit = MenuItem::new(app, QUIT, true, None::<&str>)?;
        menu.append(&open)?;
        let login = at_sign_in
            .map(|on| CheckMenuItem::new(app, START_AT_SIGN_IN, true, on, None::<&str>))
            .transpose()?;
        if let Some(login) = &login {
            menu.append(login)?;
        }
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        menu.append(&quit)?;
        let icon = bookclerk_tray::icon_rgba();
        TrayIconBuilder::with_id(ID)
            .icon(Image::new_owned(icon.pixels, icon.width, icon.height))
            .tooltip("Bookclerk")
            .menu(&menu)
            // Windows opens the menu on the right button only; macOS menu
            // bar icons open theirs on any click.
            .show_menu_on_left_click(cfg!(target_os = "macos"))
            .on_menu_event(move |app, event| {
                if event.id() == open.id() {
                    show_window(app);
                } else if event.id() == quit.id() {
                    app.exit(0);
                } else if let Some(login) = login.as_ref().filter(|login| event.id() == login.id())
                {
                    toggle_login(app, login);
                }
            })
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    if !cfg!(target_os = "macos") {
                        show_window(tray.app_handle());
                    }
                }
            })
            .build(app)?;
        Ok(())
    }

    /// Follows a click on **Start at sign-in**, whose check mark the system
    /// has already flipped, and flips it back when the change failed.
    fn toggle_login(app: &AppHandle, login: &CheckMenuItem<tauri::Wry>) {
        let changed = login.is_checked().and_then(|on| {
            let now = set_login_start(app, on);
            if now == on {
                Ok(())
            } else {
                login.set_checked(now)
            }
        });
        if let Err(err) = changed {
            tracing::warn!(error = %err, "the tray's sign-in entry was not updated");
        }
    }
}
