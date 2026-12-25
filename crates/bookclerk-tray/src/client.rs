//! What the tray's menu does: open the web UI signed in, start a scan, and
//! copy a sign-in link.
//!
//! The tray runs inside `bookclerkd`, so it asks the daemon through
//! [`DaemonActions`] and never sends or holds the operator token.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the tray asks of the daemon it runs in. Each call may block for as
/// long as the daemon's own work takes.
pub trait DaemonActions: Send + Sync {
    /// Makes a one-time sign-in ticket for this computer's browser.
    ///
    /// # Returns
    ///
    /// The ticket, or `None` when operator authentication is off and no
    /// sign-in is needed.
    ///
    /// # Errors
    ///
    /// When the daemon is stopping.
    fn sign_in_ticket(&self) -> anyhow::Result<Option<SignInTicket>>;

    /// Starts a scan of the library's accounts.
    ///
    /// # Errors
    ///
    /// When the scan could not be queued.
    fn scan(&self) -> anyhow::Result<()>;
}

/// A one-time code a browser on this computer signs in with.
///
/// Not `Debug`, so the code reaches no log.
pub struct SignInTicket {
    /// The code `GET /api/auth/tray-handoff?code=` takes, once.
    pub code: String,
    /// How long the code works.
    pub expires_in: Duration,
}

/// Configuration for the in-process tray (no child `bookclerkd` process).
#[derive(Clone)]
pub struct TrayConfig {
    /// The daemon's address in a browser (e.g. `http://localhost:8787`).
    pub base_url: String,
    /// The daemon the tray runs in.
    pub daemon: Arc<dyn DaemonActions>,
}

impl fmt::Debug for TrayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayConfig")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// Where the browser goes, and for how long the link signs in.
struct SignInLink {
    /// `GET /api/auth/tray-handoff?code=` URL (never the operator token).
    url: String,
    /// How long to keep the URL on the clipboard.
    expires_in: Duration,
}

/// Shared tray config so the daemon can refresh `base_url` after listen rebinds.
pub type SharedTrayConfig = Arc<Mutex<TrayConfig>>;

/// Whether `base` (an `http://host:port` URL) names `localhost`,
/// `127.0.0.1` or `::1`: the only hosts a sign-in link works on.
fn is_loopback_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or_default()
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Opens `url` in the user's default browser.
///
/// On macOS through `NSWorkspace` in this process: the `open` command would
/// show the link, with its code, to every user of the computer in the list
/// of running programs. On Linux the link does pass through such a command
/// line, and the daemon takes the code only from this user's programs.
///
/// # Errors
///
/// When no browser could be started.
fn open_in_browser(url: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};

        let address = NSURL::URLWithString(&NSString::from_str(url))
            .ok_or_else(|| anyhow::anyhow!("the daemon's address is not a URL"))?;
        anyhow::ensure!(
            NSWorkspace::sharedWorkspace().openURL(&address),
            "no browser opened the page"
        );
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        // The error names the command it ran, link and all: keep its kind.
        open::that(url).map_err(|err| anyhow::anyhow!("no browser opened the page: {}", err.kind()))
    }
}

impl TrayConfig {
    /// The page the browser opens: a one-time sign-in link, or the plain
    /// address when operator authentication is off.
    ///
    /// # Returns
    ///
    /// The link, and `None` when no sign-in is needed.
    ///
    /// # Errors
    ///
    /// Fails when the daemon listens on no loopback address, where a
    /// sign-in link would be refused, or is stopping.
    fn sign_in_link(&self) -> anyhow::Result<Option<SignInLink>> {
        let Some(ticket) = self.daemon.sign_in_ticket()? else {
            return Ok(None);
        };
        anyhow::ensure!(
            is_loopback_base(&self.base_url),
            "bookclerkd listens on no loopback address ({}); a sign-in link works only on \
             127.0.0.1 or ::1",
            self.base_url
        );
        let base = self.base_url.trim_end_matches('/');
        Ok(Some(SignInLink {
            url: format!("{base}/api/auth/tray-handoff?code={}", ticket.code),
            expires_in: ticket.expires_in,
        }))
    }

    /// Opens the daemon web UI in the default browser, signed in.
    ///
    /// # Errors
    ///
    /// Returns an error when no sign-in link could be made or no browser
    /// started.
    pub fn open_ui(&self) -> anyhow::Result<()> {
        match self.sign_in_link()? {
            Some(link) => open_in_browser(&link.url),
            None => open_in_browser(&format!("{}/", self.base_url.trim_end_matches('/'))),
        }
    }

    /// Starts a scan of the library's accounts.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon could not queue it.
    pub fn trigger_scan(&self) -> anyhow::Result<()> {
        self.daemon.scan()
    }

    /// Copy a loopback sign-in link to the clipboard (never the durable token).
    pub fn copy_sign_in_link(&self) {
        match self.sign_in_link() {
            Ok(None) => tracing::info!("operator auth is disabled"),
            Ok(Some(SignInLink { url, expires_in })) => {
                if std::thread::Builder::new()
                    .name("bookclerk-clipboard".into())
                    .spawn(move || persist_clipboard_secret(url, expires_in))
                    .is_err()
                {
                    tracing::warn!("clipboard unavailable — run `bookclerk login`");
                }
            }
            Err(err) => tracing::warn!(
                %err,
                "could not make a sign-in link; run `bookclerk login`"
            ),
        }
    }

    /// Changes the daemon's address after it moved to another port.
    ///
    /// # Arguments
    ///
    /// * `base_url` - The daemon's absolute URL in a browser.
    pub fn set_base_url(&mut self, base_url: impl Into<String>) {
        self.base_url = base_url.into();
    }
}

/// Writes `secret` to the clipboard, keeps the selection alive for `ttl`, then
/// removes that value if it is still present.
///
/// Holding the handle for the TTL avoids arboard's Linux warning (and missed
/// pastes) when `Clipboard` is dropped immediately after `set_text`. On Linux,
/// `exclude_from_history` asks Klipper / GNOME not to persist the link; after
/// the TTL we only `clear()` (relinquish ownership). Overwriting with `""`
/// first would stamp a new write and trigger arboard's "dropped very quickly"
/// warning on drop.
fn persist_clipboard_secret(secret: String, ttl: Duration) {
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(_) => {
            tracing::warn!("clipboard unavailable — run `bookclerk login`");
            return;
        }
    };
    if place_secret_on_clipboard(&mut clipboard, &secret).is_err() {
        tracing::warn!("clipboard unavailable — run `bookclerk login`");
        return;
    }
    tracing::info!(ttl_secs = ttl.as_secs(), "sign-in link copied to clipboard");
    std::thread::sleep(ttl);
    match remove_secret_from_clipboard(&mut clipboard, &secret) {
        ClipboardSecretRemoval::Removed => {
            tracing::info!("sign-in link cleared from clipboard");
        }
        ClipboardSecretRemoval::NotPresent => {
            tracing::debug!("sign-in link no longer on clipboard");
        }
        ClipboardSecretRemoval::ClearFailed => {
            tracing::warn!("could not clear sign-in link from clipboard");
        }
    }
}

/// Places `secret` on the clipboard, excluding it from desktop clipboard history.
fn place_secret_on_clipboard(
    clipboard: &mut arboard::Clipboard,
    secret: &str,
) -> Result<(), arboard::Error> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use arboard::SetExtLinux;
        clipboard.set().exclude_from_history().text(secret)
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        clipboard.set_text(secret)
    }
}

/// Whether [`remove_secret_from_clipboard`] found and deleted the secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardSecretRemoval {
    /// Clipboard text matched the secret and was cleared.
    Removed,
    /// Clipboard was empty, unreadable, or held a different value.
    NotPresent,
    /// Clipboard still held the secret but `clear` failed.
    ClearFailed,
}

/// Removes `secret` from `clipboard` only when the current text is that value.
fn remove_secret_from_clipboard(
    clipboard: &mut arboard::Clipboard,
    secret: &str,
) -> ClipboardSecretRemoval {
    match clipboard.get_text() {
        Ok(current) if clipboard_text_is_secret(&current, secret) => {
            if clipboard.clear().is_ok() {
                ClipboardSecretRemoval::Removed
            } else {
                ClipboardSecretRemoval::ClearFailed
            }
        }
        Ok(_) => ClipboardSecretRemoval::NotPresent,
        Err(_) => ClipboardSecretRemoval::NotPresent,
    }
}

/// True when `current` is the secret the tray placed on the clipboard.
///
/// Clipboard managers often append a trailing newline; ignore CR/LF on both sides.
fn clipboard_text_is_secret(current: &str, secret: &str) -> bool {
    fn normalize(s: &str) -> &str {
        s.trim_end_matches(['\r', '\n'])
    }
    let current = normalize(current);
    let secret = normalize(secret);
    !secret.is_empty() && current == secret
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A daemon that hands out one code and counts scans.
    pub(crate) struct FakeDaemon {
        /// Whether operator authentication is on.
        pub(crate) auth_enabled: bool,
        /// Scans asked for so far.
        pub(crate) scans: AtomicUsize,
    }

    impl DaemonActions for FakeDaemon {
        fn sign_in_ticket(&self) -> anyhow::Result<Option<SignInTicket>> {
            Ok(self.auth_enabled.then(|| SignInTicket {
                code: "abc".to_owned(),
                expires_in: Duration::from_secs(60),
            }))
        }

        fn scan(&self) -> anyhow::Result<()> {
            self.scans.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// A tray of a [`FakeDaemon`] at `base_url`.
    pub(crate) fn config(base_url: &str, auth_enabled: bool) -> (TrayConfig, Arc<FakeDaemon>) {
        let daemon = Arc::new(FakeDaemon {
            auth_enabled,
            scans: AtomicUsize::new(0),
        });
        let config = TrayConfig {
            base_url: base_url.to_owned(),
            daemon: Arc::clone(&daemon) as Arc<dyn DaemonActions>,
        };
        (config, daemon)
    }

    #[test]
    fn a_sign_in_link_carries_the_one_time_code() {
        let (config, _) = config("http://localhost:8787/", true);
        let link = config.sign_in_link().unwrap().unwrap();
        assert_eq!(
            link.url,
            "http://localhost:8787/api/auth/tray-handoff?code=abc"
        );
        assert_eq!(link.expires_in, Duration::from_secs(60));
    }

    #[test]
    fn no_sign_in_link_without_operator_auth_or_off_loopback() {
        let (open, _) = config("http://192.168.1.5:9000", false);
        assert!(open.sign_in_link().unwrap().is_none());
        let (remote, _) = config("http://192.168.1.5:9000", true);
        assert!(remote.sign_in_link().is_err());
    }

    #[test]
    fn a_scan_is_asked_of_the_daemon() {
        let (config, daemon) = config("http://localhost:8787", true);
        config.trigger_scan().unwrap();
        assert_eq!(daemon.scans.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_loopback_bases_are_loopback() {
        assert!(is_loopback_base("http://localhost:8787"));
        assert!(is_loopback_base("http://127.0.0.1:8787/"));
        assert!(is_loopback_base("http://[::1]:8787"));
        assert!(!is_loopback_base("http://192.168.1.5:9000"));
        assert!(!is_loopback_base("http://127.0.0.2:8787"));
        assert!(!is_loopback_base("http://localhost.example:8787"));
        assert!(!is_loopback_base("http://[2001:db8::1]:8787"));
        assert!(!is_loopback_base("https://localhost:8787"));
    }

    #[test]
    fn clipboard_removal_targets_the_exact_secret() {
        let url = "http://localhost:8787/api/auth/tray-handoff?code=abc";
        assert!(clipboard_text_is_secret(url, url));
        assert!(clipboard_text_is_secret(&format!("{url}\n"), url));
        assert!(clipboard_text_is_secret(&format!("{url}\r\n"), url));
        assert!(!clipboard_text_is_secret("other", url));
        assert!(!clipboard_text_is_secret("", url));
        assert!(!clipboard_text_is_secret(url, "durable-operator-token"));
    }
}
