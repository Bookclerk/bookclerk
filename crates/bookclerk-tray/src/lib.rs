//! In-process system tray for `bookclerkd` (opens the web UI in a browser).
//!
//! - Linux: a StatusNotifierItem served over `zbus` (no GTK/WebKit)
//! - Windows / macOS: `tray-icon` with default features disabled (no GTK)

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

mod client;
mod icon;

#[cfg(target_os = "linux")]
mod linux_tray;
#[cfg(target_os = "linux")]
pub mod menu;
#[cfg(target_os = "linux")]
pub mod sni;

#[cfg(any(windows, target_os = "macos"))]
mod native_tray;

pub use client::{DaemonActions, SharedTrayConfig, SignInTicket, TrayConfig};
#[cfg(target_os = "linux")]
pub use icon::tray_icon;
pub use icon::{icon_rgba, IconRgba};

/// Run the tray on the current thread until the user chooses Quit tray.
///
/// # Arguments
///
/// * `config` - Loaded Bookclerk configuration.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub fn run_blocking(config: SharedTrayConfig) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux_tray::BookclerkTray::new(config).run()
    }

    #[cfg(any(windows, target_os = "macos"))]
    {
        native_tray::BookclerkTray::new(config).run()
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = config;
        anyhow::bail!("no tray backend on this OS")
    }
}

/// Start the tray on a dedicated OS thread (safe beside the Tokio HTTP runtime).
///
/// # Arguments
///
/// * `config` - Loaded Bookclerk configuration.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn spawn(config: SharedTrayConfig) -> std::thread::JoinHandle<anyhow::Result<()>> {
    std::thread::Builder::new()
        .name("bookclerk-tray".into())
        .spawn(move || {
            if let Err(err) = run_blocking(config) {
                tracing::warn!(error = %err, "bookclerk tray exited with error");
                return Err(err);
            }
            Ok(())
        })
        .expect("spawn bookclerk tray thread")
}
