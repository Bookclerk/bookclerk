//! The tray of a branch: **Open Bookclerk**, **Start at sign-in** and
//! **Quit Bookclerk**.
//!
//! On Linux it is a StatusNotifierItem over D-Bus, served by
//! [`bookclerk_tray`] as `bookclerkd`'s is. Some desktops don't show one, so [`Tray::is_shown`] says whether this one does.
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
    use std::sync::{Arc, Mutex, PoisonError};

    use bookclerk_config::task::{spawn_blocking, spawn_on};
    use bookclerk_tray::menu::{Entry, Menu};
    use bookclerk_tray::sni::{Look, PanelItem};
    use tauri::{AppHandle, Manager as _};
    use tokio::runtime::Handle;

    use super::{OPEN, QUIT, START_AT_SIGN_IN};
    use crate::background::{set_login_start, show_window, Background};

    /// What a click in the tray asks for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Action {
        /// Bring the window back.
        Open,
        /// Turn starting at sign-in on or off.
        StartAtSignIn,
        /// End the app.
        Quit,
    }

    /// The tray icon, while there is one.
    #[derive(Default)]
    pub struct Tray {
        /// The icon on the bus.
        item: Mutex<Option<Arc<PanelItem<Action>>>>,
        /// Whether the app starts at sign-in, as the menu says. Held while a
        /// click changes it, so two quick clicks follow each other.
        at_sign_in: tokio::sync::Mutex<bool>,
    }

    impl Tray {
        /// Whether the desktop shows the icon.
        pub fn is_shown(&self) -> bool {
            self.item().is_some_and(|item| item.is_shown())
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
            if self.item().is_some() {
                return;
            }
            *self.at_sign_in.lock().await = at_sign_in.unwrap_or_default();
            let look = Look {
                id: "bookclerk-desktop",
                icon: bookclerk_tray::tray_icon(),
                description: "",
                activate: Action::Open,
            };
            let on_click = {
                let (app, runtime) = (app.clone(), Handle::current());
                Arc::new(move |action| match action {
                    Action::Open => show_window(&app),
                    Action::StartAtSignIn => {
                        spawn_on(&runtime, toggle_login(app.clone()));
                    }
                    Action::Quit => app.exit(0),
                })
            };
            match PanelItem::new(look, menu(at_sign_in), on_click).await {
                Ok(item) => *self.lock() = Some(Arc::new(item)),
                Err(err) => tracing::warn!(error = %err, "no tray icon on this desktop"),
            }
        }

        /// Removes the icon.
        pub async fn hide(&self, _app: &AppHandle) {
            let item = self.lock().take();
            if let Some(item) = item {
                if let Err(err) = item.remove().await {
                    tracing::warn!(error = %err, "the tray did not stop cleanly");
                }
            }
        }

        /// The icon, while there is one.
        fn item(&self) -> Option<Arc<PanelItem<Action>>> {
            self.lock().clone()
        }

        /// The icon, under its lock.
        fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<PanelItem<Action>>>> {
            self.item.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// The menu.
    ///
    /// # Arguments
    ///
    /// * `at_sign_in` - Whether the app starts at sign-in, or `None` to
    ///   leave the entry out.
    fn menu(at_sign_in: Option<bool>) -> Menu<Action> {
        let mut entries = vec![Entry::Button {
            label: OPEN,
            icon_name: "",
            action: Action::Open,
        }];
        entries.extend(at_sign_in.map(|checked| Entry::Check {
            label: START_AT_SIGN_IN,
            checked,
            action: Action::StartAtSignIn,
        }));
        entries.push(Entry::Separator);
        entries.push(Entry::Button {
            label: QUIT,
            icon_name: "application-exit",
            action: Action::Quit,
        });
        Menu::new(entries)
    }

    /// Follows a click on **Start at sign-in**, and shows what it came to.
    async fn toggle_login(app: AppHandle) {
        let tray = app.state::<Background>().inner().tray();
        let mut at_sign_in = tray.at_sign_in.lock().await;
        let wanted = !*at_sign_in;
        let changed = {
            let app = app.clone();
            spawn_blocking(move || set_login_start(&app, wanted)).await
        };
        match changed {
            Ok(now) => *at_sign_in = now,
            Err(err) => tracing::error!(error = %err, "changing the startup entry did not end"),
        }
        if let Some(item) = tray.item() {
            if let Err(err) = item.set_checked(Action::StartAtSignIn, *at_sign_in).await {
                tracing::warn!(error = %err, "the tray's sign-in entry was not updated");
            }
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
