//! `bookclerk-desktop` — Bookclerk in its own window.
//!
//! The process runs the whole host in-process (`bookclerkd::embedded`) on
//! its own Tokio runtime and opens one Tauri window. The window loads the
//! web app from the `bookclerk` custom scheme, and every request on that
//! scheme goes straight to the host's router, never through a port. While
//! this computer is a branch the host also serves `daemon.listen` (loopback
//! by default), as `bookclerkd` does; otherwise no socket is bound.
//!
//! The window shows only pages from that scheme, except while joining a
//! library, when it shows the library's own sign-in pages until the library
//! sends it back (the host decides: `bookclerkd::embedded::Navigation`).
//! The page may call four Tauri commands: `live` for its live updates,
//! `notify` to post a system notification for a new inbox entry
//! (`alert.rs`), and `player` and `player_events` for the window's own
//! audio player (`player.rs`), since the custom scheme cannot stream audio
//! to the webview. The capability in `capabilities/main.json` allows them on the
//! app's own pages only.
//!
//! While this computer is a branch the app outlives its window: closing it
//! leaves the host running behind a tray icon (`background.rs`, `tray.rs`),
//! and the app starts again, without a window, when the person signs in to
//! the computer (`login.rs`). Otherwise closing the window ends the app.
//! Opening the app while it runs shows the window it already has.
//!
//! Started with `cli` first, the executable becomes the packaged `bookclerk`
//! command instead of opening the window (`cli.rs`, not on Windows).
//!
//! The window needs the `window` feature, which needs the platform webview's
//! development files to build; without it this binary only says so.

#[cfg(feature = "window")]
mod alert;
#[cfg(feature = "window")]
mod background;
#[cfg(all(feature = "window", unix))]
mod cli;
#[cfg(feature = "window")]
mod controls;
#[cfg(all(feature = "window", unix, not(target_os = "macos")))]
mod instance;
#[cfg(feature = "window")]
mod login;
#[cfg(feature = "window")]
mod player;
#[cfg(feature = "window")]
mod tray;
#[cfg(feature = "window")]
mod window;

#[cfg(feature = "window")]
fn main() -> anyhow::Result<()> {
    #[cfg(unix)]
    cli::exec_if_asked()?;
    bookclerk_config::take_environment_secrets();
    window::run()
}

#[cfg(not(feature = "window"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!(
        "this bookclerk-desktop was built without its window; build it with `cargo build -p bookclerk-desktop --features window`"
    )
}
