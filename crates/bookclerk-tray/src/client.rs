//! Talk to the local `bookclerkd` HTTP API from the tray thread.

use bookclerk_tls::ureq;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Configuration for the in-process tray (no child `bookclerkd` process).
#[derive(Debug, Clone)]
pub struct TrayConfig {
    /// Daemon HTTP base URL (e.g. `http://127.0.0.1:8787`).
    pub base_url: String,
    /// When true, operator-token auth is required for tray actions.
    pub auth_enabled: bool,
    /// Operator bearer token used for authenticated daemon calls.
    pub operator_token: Option<String>,
}

/// JSON body from `POST /api/auth/tray-handoff/prepare`.
#[derive(serde::Deserialize)]
struct TrayHandoffPrepareBody {
    /// Single-use loopback handoff code to place on the GET URL.
    code: String,
    /// Seconds until the ticket expires; omitted by older daemons.
    #[serde(default)]
    expires_in_secs: u64,
}

/// Loopback sign-in URL plus the server-advertised clipboard/ticket TTL.
struct PreparedHandoff {
    /// `GET /api/auth/tray-handoff?code=` URL (never includes the durable token).
    url: String,
    /// Seconds to keep the URL on the clipboard (and until the ticket dies).
    expires_in_secs: u64,
}

/// Shared tray config so the daemon can refresh `base_url` after listen rebinds.
pub type SharedTrayConfig = Arc<Mutex<TrayConfig>>;

/// Fallback clipboard TTL when prepare omits `expires_in_secs` (matches daemon default).
const SIGN_IN_LINK_CLIPBOARD_TTL_SECS: u64 = 180;

/// How long the tray waits for the daemon to answer one call.
const DAEMON_CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The agent the tray's daemon calls go through: the hosts' TLS settings,
/// no proxy and no redirects, so a Bearer header goes straight to the
/// loopback socket whatever `HTTP_PROXY` says.
fn daemon_agent() -> ureq::Agent {
    /// The agent, built on first use.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::Agent::config_builder()
                .tls_config(bookclerk_tls::ureq_tls_config())
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(DAEMON_CALL_TIMEOUT))
                .build()
                .new_agent()
        })
        .clone()
}

/// Whether `base` (an `http://host:port` URL) names `localhost`,
/// `127.0.0.1` or `::1`: the only hosts the tray sends the operator token to.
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

impl TrayConfig {
    /// Builds an HTTP base URL from a daemon listen address.
    ///
    /// # Arguments
    ///
    /// * `listen` - `host:port` or an absolute `http(s)://` URL (trailing `/` stripped).
    ///
    /// # Returns
    ///
    /// Absolute base URL with an `http://` scheme when `listen` was host-only.
    #[must_use]
    pub fn base_url(listen: &str) -> String {
        let listen = listen.trim().trim_end_matches('/');
        if listen.starts_with("http://") || listen.starts_with("https://") {
            listen.to_string()
        } else {
            format!("http://{listen}")
        }
    }

    /// Open the UI via a loopback handoff URL that sets the session cookie.
    ///
    /// The durable operator token is never placed in the URL. [`Self::open_ui`]
    /// POSTs `/api/auth/tray-handoff/prepare` with Bearer first, then opens the
    /// returned one-time `?code=` GET (Linux `xdg-open` does not need a fragment).
    #[must_use]
    pub fn ui_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if self.auth_enabled
            && self
                .operator_token
                .as_deref()
                .is_some_and(|t| !t.is_empty())
        {
            format!("{base}/api/auth/tray-handoff")
        } else {
            format!("{base}/")
        }
    }

    /// The operator token to send, when operator auth is on and the daemon
    /// is on loopback.
    ///
    /// # Errors
    ///
    /// Fails when auth is on but [`Self::base_url`] is not a loopback
    /// address, so the token is never sent over plain HTTP to the network.
    fn loopback_bearer(&self) -> anyhow::Result<Option<&str>> {
        let token = self.operator_token.as_deref().filter(|t| !t.is_empty());
        if self.auth_enabled && token.is_some() && !is_loopback_base(&self.base_url) {
            anyhow::bail!(
                "bookclerkd listens on no loopback address ({}); the tray sends the \
                 operator token only to 127.0.0.1 or ::1",
                self.base_url
            );
        }
        Ok(token.filter(|_| self.auth_enabled))
    }

    /// Opens the daemon web UI in the default browser.
    ///
    /// # Errors
    ///
    /// Returns an error when prepare fails or the OS cannot launch a browser.
    pub fn open_ui(&self) -> anyhow::Result<()> {
        let url = if self.auth_enabled {
            self.prepare_tray_handoff()?.url
        } else {
            self.ui_url()
        };
        open::that(url)?;
        Ok(())
    }

    /// Mint a short-lived loopback handoff code (Bearer) and return the GET URL.
    fn prepare_tray_handoff(&self) -> anyhow::Result<PreparedHandoff> {
        let base = self.base_url.trim_end_matches('/');
        let url = format!("{base}/api/auth/tray-handoff/prepare");
        let bearer = self.loopback_bearer()?;
        let mut req = daemon_agent().post(&url);
        if let Some(token) = bearer {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = req.send_empty()?;
        if response.status().as_u16() == 204 {
            return Ok(PreparedHandoff {
                url: format!("{base}/"),
                expires_in_secs: SIGN_IN_LINK_CLIPBOARD_TTL_SECS,
            });
        }
        let body: TrayHandoffPrepareBody = response.body_mut().read_json()?;
        let code = body.code.trim();
        anyhow::ensure!(!code.is_empty(), "daemon returned an empty handoff code");
        let expires_in_secs = if body.expires_in_secs == 0 {
            SIGN_IN_LINK_CLIPBOARD_TTL_SECS
        } else {
            body.expires_in_secs.clamp(30, 900)
        };
        Ok(PreparedHandoff {
            url: format!("{base}/api/auth/tray-handoff?code={code}"),
            expires_in_secs,
        })
    }

    /// POSTs an authenticated library scan request to the daemon.
    ///
    /// # Errors
    ///
    /// Returns an error when the HTTP request fails or the daemon rejects it.
    pub fn trigger_scan(&self) -> anyhow::Result<()> {
        let url = format!("{}/api/library/scan", self.base_url.trim_end_matches('/'));
        let bearer = self.loopback_bearer()?;
        let mut req = daemon_agent()
            .post(&url)
            .header("Content-Type", "application/json");
        if let Some(token) = bearer {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        req.send("{}")?;
        Ok(())
    }

    /// Copy a loopback sign-in link to the clipboard (never the durable token).
    pub fn copy_sign_in_link(&self) {
        if !self.auth_enabled {
            tracing::info!("operator auth is disabled");
            return;
        }
        match self.prepare_tray_handoff() {
            Ok(PreparedHandoff {
                url,
                expires_in_secs,
            }) => {
                if std::thread::Builder::new()
                    .name("bookclerk-clipboard".into())
                    .spawn(move || {
                        persist_clipboard_secret(url, Duration::from_secs(expires_in_secs))
                    })
                    .is_err()
                {
                    tracing::warn!("clipboard unavailable — run `bookclerk login`");
                }
            }
            Err(err) => tracing::warn!(
                %err,
                "could not mint sign-in link — start bookclerkd, then run `bookclerk login`"
            ),
        }
    }

    /// Updates the configured daemon listen address used to derive [`Self::base_url`].
    ///
    /// # Arguments
    ///
    /// * `listen` - Daemon listen address (`host:port` or URL).
    pub fn set_listen(&mut self, listen: &str) {
        self.base_url = Self::base_url(listen);
    }

    /// Overrides the daemon HTTP base URL used for subsequent calls.
    ///
    /// # Arguments
    ///
    /// * `base_url` - Absolute HTTP base URL for the daemon.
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
mod tests {
    use super::{clipboard_text_is_secret, is_loopback_base, TrayConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Answers one request on `127.0.0.1` with `status` and `body`; the
    /// handle yields the request (head and body) it received.
    ///
    /// The whole request is read before the reply goes out: closing a
    /// socket with unread bytes makes Windows reset the connection, and the
    /// client then fails with os error 10053 instead of reading the reply.
    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::Builder::new()
            .spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
                request
            })
            .unwrap();
        (base, handle)
    }

    /// Reads one HTTP/1.1 request: the head up to the blank line, then as
    /// many body bytes as its `Content-Length` header names.
    fn read_request(stream: &mut impl Read) -> String {
        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "connection closed before the request head ended");
            data.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&data[..head_end]).to_string();
        let body_len = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while data.len() < head_end + body_len {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "connection closed before the request body ended");
            data.extend_from_slice(&chunk[..n]);
        }
        String::from_utf8_lossy(&data).to_string()
    }

    #[test]
    fn the_tray_sends_the_token_to_a_loopback_daemon() {
        let (base, server) = serve_once("202 Accepted", "{}");
        let cfg = TrayConfig {
            base_url: base,
            auth_enabled: true,
            operator_token: Some("secret-operator-token".into()),
        };
        cfg.trigger_scan().unwrap();
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/library/scan "), "{request}");
        assert!(
            request.contains("Bearer secret-operator-token"),
            "{request}"
        );

        let (base, server) = serve_once("200 OK", r#"{"code":"abc","expires_in_secs":60}"#);
        let cfg = TrayConfig {
            base_url: base.clone(),
            ..cfg
        };
        let prepared = cfg.prepare_tray_handoff().unwrap();
        assert_eq!(
            prepared.url,
            format!("{base}/api/auth/tray-handoff?code=abc")
        );
        assert_eq!(prepared.expires_in_secs, 60);
        assert!(server
            .join()
            .unwrap()
            .contains("Bearer secret-operator-token"));
    }

    #[test]
    fn only_loopback_bases_get_the_token() {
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
    fn the_tray_refuses_to_send_the_token_off_loopback() {
        let remote = TrayConfig {
            base_url: "http://192.168.1.5:9000".into(),
            auth_enabled: true,
            operator_token: Some("secret-operator-token".into()),
        };
        assert!(remote.loopback_bearer().is_err());
        assert!(remote.trigger_scan().is_err());
        let local = TrayConfig {
            base_url: "http://localhost:8787".into(),
            ..remote.clone()
        };
        assert_eq!(
            local.loopback_bearer().unwrap(),
            Some("secret-operator-token")
        );
        let open = TrayConfig {
            auth_enabled: false,
            ..remote
        };
        assert_eq!(open.loopback_bearer().unwrap(), None);
    }

    #[test]
    fn base_url_normalizes() {
        assert_eq!(
            TrayConfig::base_url("127.0.0.1:8787"),
            "http://127.0.0.1:8787"
        );
        assert_eq!(
            TrayConfig::base_url("http://127.0.0.1:8787/"),
            "http://127.0.0.1:8787"
        );
    }

    #[test]
    fn ui_url_has_no_query_token() {
        let cfg = TrayConfig {
            base_url: "http://127.0.0.1:8787".into(),
            auth_enabled: true,
            operator_token: Some("abc".into()),
        };
        assert_eq!(cfg.ui_url(), "http://127.0.0.1:8787/api/auth/tray-handoff");
        assert!(!cfg.ui_url().contains("token="));
    }

    #[test]
    fn ui_url_without_auth_is_root() {
        let cfg = TrayConfig {
            base_url: "http://127.0.0.1:8787".into(),
            auth_enabled: false,
            operator_token: Some("abc".into()),
        };
        assert_eq!(cfg.ui_url(), "http://127.0.0.1:8787/");
    }

    #[test]
    fn set_listen_updates_base_url() {
        let mut cfg = TrayConfig {
            base_url: "http://127.0.0.1:8787".into(),
            auth_enabled: false,
            operator_token: None,
        };
        cfg.set_listen("127.0.0.1:9999");
        assert_eq!(cfg.base_url, "http://127.0.0.1:9999");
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
