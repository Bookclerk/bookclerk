//! A branch outlives its window.
//!
//! While this computer is a branch, closing the window only hides it: the
//! host, its server and the page keep running, and the tray brings the
//! window back or quits. A computer that is not a branch has nothing to
//! keep running, so closing its window ends the app. [`keep_in_step`]
//! follows what the install is and shows or removes the tray and the
//! startup entry ([`crate::login`]) to match.
//!
//! Some Linux desktops show no tray. There the window asks before it
//! hides, and opening the app again brings it back. A run on other files
//! than the installed app's can't be opened again, so without a tray
//! closing its window ends it.

use std::sync::atomic::{AtomicBool, Ordering};

use bookclerkd::embedded::MAIN_WINDOW_LABEL;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogResult};
use tokio::sync::watch;

use crate::login::{LoginStart, StartupEntry as _, BACKGROUND_ARG};
use crate::tray::Tray;

/// What closing the window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnClose {
    /// The window closes, and the app ends with it.
    Quit,
    /// The window hides; the tray keeps the app in reach.
    Hide,
    /// The person chooses, since nothing on the screen would show that the
    /// app still runs.
    Ask,
}

impl OnClose {
    /// What closing does, by what this install is and what the system
    /// shows.
    ///
    /// # Arguments
    ///
    /// * `branch` - Whether this computer is a branch, once the host knows.
    /// * `tray` - Whether the system shows the app's tray icon.
    /// * `reopens` - Whether opening the app again brings a hidden window
    ///   back.
    pub fn of(branch: Option<bool>, tray: bool, reopens: bool) -> Self {
        match (branch, tray, reopens) {
            (Some(false), _, _) => Self::Quit,
            (Some(true), true, _) => Self::Hide,
            (Some(true) | None, _, true) => Self::Ask,
            // Hidden, the window would be out of reach.
            (Some(true) | None, _, false) => Self::Quit,
        }
    }
}

/// Whether anyone asked for the window. Managed before the host starts,
/// since the app can be opened again while a start in the background is
/// still loading.
#[derive(Default)]
pub struct WindowWanted(AtomicBool);

/// How the app runs behind its window, kept in Tauri's managed state.
pub struct Background {
    /// Whether this computer is a branch, as the host last said.
    branch: watch::Receiver<Option<bool>>,
    /// The tray icon, while there is one.
    tray: Tray,
    /// Starting at sign-in; `None` when this run is not the installed app
    /// on its own files, which a startup entry could not start again.
    login: Option<LoginStart>,
    /// Whether opening the app again reaches this run.
    reopens: bool,
    /// Whether the question of [`ask_on_close`] is on the screen.
    asking: AtomicBool,
}

impl Background {
    /// Nothing in the background yet.
    ///
    /// # Arguments
    ///
    /// * `branch` - What the host says this install is.
    /// * `login` - Starting at sign-in, where that is offered.
    /// * `reopens` - Whether opening the app again reaches this run and
    ///   brings its window back.
    pub fn new(
        branch: watch::Receiver<Option<bool>>,
        login: Option<LoginStart>,
        reopens: bool,
    ) -> Self {
        Self {
            branch,
            tray: Tray::default(),
            login,
            reopens,
            asking: AtomicBool::new(false),
        }
    }

    /// What closing the window does now.
    pub fn on_close(&self) -> OnClose {
        OnClose::of(*self.branch.borrow(), self.tray.is_shown(), self.reopens)
    }

    /// The tray icon, while there is one.
    #[cfg(target_os = "linux")]
    pub fn tray(&self) -> &Tray {
        &self.tray
    }

    /// Applies what this install is to the startup entry.
    ///
    /// # Returns
    ///
    /// Whether the app starts at sign-in, or `None` where that is not
    /// offered. After a failure (logged) it is what the system's list says.
    fn apply_login(&self, app: &AppHandle, branch: bool) -> Option<bool> {
        match self.login.as_ref()?.apply(app, branch) {
            Ok(on) => Some(on),
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not update starting at sign-in");
                Some(app.is_on().unwrap_or(false))
            }
        }
    }
}

/// Turns starting at sign-in on or off from the tray.
///
/// # Returns
///
/// Whether it is on now. After a failure (logged) it is what the system's
/// list says, since the entry may have changed before the failure.
pub fn set_login_start(app: &AppHandle, on: bool) -> bool {
    let background = app.state::<Background>();
    let Some(login) = background.login.as_ref() else {
        return false;
    };
    match login.set(app, on) {
        Ok(()) => {
            tracing::info!(on, "starting at sign-in changed from the tray");
            on
        }
        Err(err) => {
            tracing::warn!(error = %format!("{err:#}"), "could not change starting at sign-in");
            app.is_on().unwrap_or(!on)
        }
    }
}

/// Brings the window back in front, or has it open in view when the app is
/// still starting.
pub fn show_window(app: &AppHandle) {
    app.state::<WindowWanted>().0.store(true, Ordering::SeqCst);
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let shown = window
        .show()
        .and_then(|()| window.unminimize())
        .and_then(|()| window.set_focus());
    if let Err(err) = shown {
        tracing::warn!(error = %err, "could not bring the window back");
    }
}

/// Whether [`show_window`] was called since the app started.
pub fn window_wanted(app: &AppHandle) -> bool {
    app.state::<WindowWanted>().0.load(Ordering::SeqCst)
}

/// Hides the window; the app keeps running.
pub fn hide_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    match window.hide() {
        Ok(()) => tracing::info!("window closed; the branch keeps running"),
        Err(err) => tracing::warn!(error = %err, "could not hide the window"),
    }
}

/// The answer that hides the window.
const KEEP_RUNNING: &str = "Keep running";
/// The answer that ends the app.
const QUIT: &str = "Quit";

/// Asks whether the branch should keep running without its window, where no
/// tray would show that it does. Dismissing the question leaves the window
/// open; closing the window again while it shows asks nothing new.
pub fn ask_on_close(app: &AppHandle) {
    if app
        .state::<Background>()
        .asking
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    let handle = app.clone();
    let mut dialog = app
        .dialog()
        .message(
            "A branch keeps your library up to date and serves it to your browser and players, \
             with or without its window. This desktop shows no tray icon, so open Bookclerk again to \
             get the window back.",
        )
        .title("Keep Bookclerk running?")
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            KEEP_RUNNING.into(),
            QUIT.into(),
            "Cancel".into(),
        ));
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        dialog = dialog.parent(&window);
    }
    dialog.show_with_result(move |answer| {
        handle
            .state::<Background>()
            .asking
            .store(false, Ordering::SeqCst);
        if let MessageDialogResult::Custom(answer) = answer {
            match answer.as_str() {
                KEEP_RUNNING => hide_window(&handle),
                QUIT => handle.exit(0),
                _ => {}
            }
        }
    });
}

/// Shows or removes the tray and the startup entry as this computer becomes
/// or stops being a branch.
///
/// A start in the background that finds no branch here ends: the entry was
/// left over from an install that is gone.
///
/// # Arguments
///
/// * `app` - The running app, which manages a [`Background`].
/// * `in_background` - Whether the app was started without its window.
pub async fn keep_in_step(app: AppHandle, in_background: bool) {
    let mut branch = app.state::<Background>().branch.clone();
    let mut first = true;
    loop {
        let is_branch = *branch.borrow_and_update();
        if let Some(is_branch) = is_branch {
            let background = app.state::<Background>();
            let at_sign_in = background.apply_login(&app, is_branch);
            if is_branch {
                background.tray.show(&app, at_sign_in).await;
            } else {
                background.tray.hide(&app).await;
                if first && in_background && !window_wanted(&app) {
                    tracing::info!(
                        "this computer is not a branch; nothing to run without a window"
                    );
                    app.exit(0);
                    return;
                }
                if !first {
                    // Without the tray a hidden window is out of reach.
                    show_window(&app);
                }
            }
            first = false;
        }
        if branch.changed().await.is_err() {
            return;
        }
    }
}

/// Whether the arguments ask for a start without the window.
pub fn starts_in_background<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> bool {
    args.into_iter().any(|arg| arg.as_ref() == BACKGROUND_ARG)
}

#[cfg(test)]
mod tests {
    use super::{starts_in_background, OnClose};

    #[test]
    fn only_a_branch_outlives_its_window() {
        for reopens in [true, false] {
            assert_eq!(OnClose::of(Some(false), false, reopens), OnClose::Quit);
            assert_eq!(OnClose::of(Some(false), true, reopens), OnClose::Quit);
            assert_eq!(OnClose::of(Some(true), true, reopens), OnClose::Hide);
        }
        assert_eq!(OnClose::of(Some(true), false, true), OnClose::Ask);
        // Not known yet: never end a branch by mistake.
        assert_eq!(OnClose::of(None, false, true), OnClose::Ask);
        // Never hide a window that nothing brings back.
        assert_eq!(OnClose::of(Some(true), false, false), OnClose::Quit);
        assert_eq!(OnClose::of(None, false, false), OnClose::Quit);
    }

    #[test]
    fn only_the_startup_entry_starts_without_the_window() {
        assert!(!starts_in_background(["bookclerk-desktop"]));
        assert!(starts_in_background(["bookclerk-desktop", "--background"]));
    }
}
