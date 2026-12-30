//! The email notifier, as shipped (`notifier-email`'s committed
//! `modules/index.js`), runs in a jailed workerd isolate and submits mail
//! through the host's egress relay.
//!
//! - **Plaintext relay** (`security = "none"`): a full submission reaches a
//!   local SMTP server, and the message carries the branded HTML with the
//!   inline logo, which only React Email's edge renderer produces (the
//!   guest's fallback has no logo part). So the pinned workerd runs the
//!   renderer.
//! - **STARTTLS** and **implicit TLS**: the plugin asks the relay for TLS
//!   (an upgrade after `220`, or TLS from the first byte) and the relay runs
//!   a real handshake with the server, whose self-signed certificate (valid
//!   for the dialed address) it refuses as an unknown issuer, since it
//!   trusts Mozilla's roots only. The send fails as `unavailable` and the
//!   server sees nothing after the handshake. A handshake that verifies is
//!   covered by the relay's own tests (`egress_relay`), which can hand it a
//!   test root.
//! - The `server` setting's destination is approved the way an operator
//!   approves it (`setting_destinations`, with loopback added as an operator
//!   CIDR); the guest's grant reaches nothing else.
//! - **Upgrade from the native guest** (0.1.0, whose manifest is kept in
//!   `fixtures/`): a grant the operator approved for it still approves the
//!   `server` destination, so mail keeps flowing with the same settings, and
//!   the checker hosts, which 0.2.0 fetches instead of dialing, wait for a
//!   new approval: the deliverability check reports each as not approved
//!   and the host dials nothing.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_host::PluginError;
use bookclerk_plugin_host::{
    consent_request, discover_plugins, setting_grant_statuses, DiscoveredPlugin, PluginGrantStore,
    PluginSession, SessionServices, HOST_SHARED_ACCOUNT,
};
use bookclerk_plugin_sdk::{
    BindingValues, ExtensibleConfig, NotificationMessage, NotifyDestination, NotifyDestinationKind,
    NotifySendParams,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The plugin's id in `plugin.toml`.
const PLUGIN_ID: &str = "email";

/// The plugin's source directory, holding `plugin.toml` and the committed
/// bundle.
fn plugin_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bookclerk-plugins/optional/notifier-email")
}

/// One install with the email plugin and its `server` destination approved.
struct Install {
    /// Keeps the files directory alive.
    _files: tempfile::TempDir,
    /// The host configuration.
    config: Config,
    /// The plugin's settings document.
    settings: Value,
}

/// Which grant the operator approved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Approved {
    /// The current manifest's request.
    Current,
    /// The native guest's (0.1.0) request, before the upgrade.
    Native,
}

impl Install {
    /// Installs the plugin with `settings` and approves what they name.
    fn new(settings: Value) -> Self {
        Self::with_grant(settings, Approved::Current)
    }

    /// Installs the plugin with `settings` and approves what they name
    /// against `approved`'s manifest.
    fn with_grant(settings: Value, approved: Approved) -> Self {
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        let root = paths.files_dir.join("plugins").join(PLUGIN_ID);
        std::fs::create_dir_all(root.join("modules")).expect("install dir");
        let source = plugin_source();
        std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
        std::fs::copy(
            source.join("modules/index.js"),
            root.join("modules/index.js"),
        )
        .expect("bundle");
        let mut config = Config {
            paths: Some(paths),
            ..Default::default()
        };
        config.plugins.isolation = Isolation::Required;
        let plugin = find(&config);
        let native;
        let manifest = match approved {
            Approved::Current => &plugin.manifest,
            Approved::Native => {
                native = bookclerk_plugin_manifest::parse(include_str!(
                    "fixtures/notifier-email-0.1.0.plugin.toml"
                ))
                .expect("0.1.0 manifest");
                &native
            }
        };
        let mut grant = consent_request(manifest, plugin.plugin_key());
        // The operator approves the server the settings name, and loopback
        // (not a public address) for it.
        let mut destinations = BTreeMap::new();
        for status in setting_grant_statuses(manifest, &settings, None) {
            if let Some(destination) = status.destination {
                destinations
                    .entry(status.key)
                    .or_insert_with(BTreeSet::new)
                    .insert(destination);
            }
        }
        assert!(
            destinations.contains_key("server"),
            "the server setting names a destination"
        );
        grant.setting_destinations = destinations;
        grant.operator_added_cidrs.insert("127.0.0.1/32".into());
        grant.address_cidrs.insert("127.0.0.1/32".into());
        let mut grants = PluginGrantStore::default();
        grants.upsert(grant);
        grants
            .save(&config.paths().files_dir)
            .expect("write plugin-grants.json");
        Self {
            _files: files,
            config,
            settings,
        }
    }

    /// Spawns the plugin through the workerd front door.
    async fn spawn(&self) -> PluginSession {
        let plugin = find(&self.config);
        let session = tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            PluginSession::spawn_with(
                &plugin,
                &self.config,
                self.settings.clone(),
                HOST_SHARED_ACCOUNT,
                &[],
                SessionServices::default(),
            ),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .unwrap_or_else(|err| panic!("spawn through the workerd front door failed: {err}"));
        // A deployment opens the entrypoints with the instance's settings as
        // `CONFIG`; the session fills `NETWORK` from the grant itself.
        tokio::time::timeout(
            ng_harness::RPC_TIMEOUT,
            session.open(BindingValues {
                config: ExtensibleConfig::json(&self.settings),
                secrets: ExtensibleConfig::json(&json!({})),
                ..BindingValues::default()
            }),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("open timed out"))
        .expect("open with the settings");
        session
    }
}

/// The installed email plugin.
fn find(config: &Config) -> DiscoveredPlugin {
    discover_plugins(config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == PLUGIN_ID)
        .expect("email plugin discovered")
}

/// Settings for a server on `port` with `security`.
fn settings(port: u16, security: &str) -> Value {
    json!({
        "server": format!("127.0.0.1:{port}"),
        "security": security,
        "from_address": "clerk@example.com",
        "from_name": "Riverside Library",
        "to": "ops@example.com",
    })
}

/// Sends one channel message.
async fn send(session: &PluginSession) -> Result<(), PluginError> {
    let params = NotifySendParams {
        recipients: Vec::new(),
        message: NotificationMessage {
            notification_id: "n-1".into(),
            notification_type: "test".into(),
            title: "Test message".into(),
            text: "Hello from the library.".into(),
            link: Some("https://library.example.com/".into()),
            ..Default::default()
        },
        destination: NotifyDestination {
            kind: NotifyDestinationKind::Channel,
            destination_id: "c1".into(),
            address_json: String::new(),
        },
        theme: Default::default(),
    };
    let call = session.notifier(move |stub| async move { stub.send(params).await });
    tokio::time::timeout(ng_harness::RPC_TIMEOUT, call)
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("send timed out"))
        .map(drop)
}

/// What the plaintext server saw.
#[derive(Default)]
struct Seen {
    /// Commands, without line ends.
    commands: Vec<String>,
    /// The message, as sent after DATA (dot-stuffed, up to `.`).
    data: String,
}

/// An accepting SMTP server with no TLS and no sign-in, for one session.
async fn accept_one(listener: TcpListener, seen: Arc<Mutex<Seen>>) {
    let Ok((stream, _)) = listener.accept().await else {
        return;
    };
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read);
    let _ = write.write_all(b"220 mx.example.com ready\r\n").await;
    let mut in_data = false;
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        if in_data {
            seen.lock().unwrap().data.push_str(&line);
            if line == ".\r\n" {
                in_data = false;
                let _ = write.write_all(b"250 queued\r\n").await;
            }
            continue;
        }
        seen.lock()
            .unwrap()
            .commands
            .push(line.trim_end().to_owned());
        let verb = line
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let reply: &[u8] = match verb.as_str() {
            "EHLO" => b"250-mx.example.com\r\n250-SIZE 10000000\r\n250 8BITMIME\r\n",
            "DATA" => {
                in_data = true;
                b"354 go\r\n"
            }
            "QUIT" => {
                let _ = write.write_all(b"221 bye\r\n").await;
                return;
            }
            _ => b"250 ok\r\n",
        };
        let _ = write.write_all(reply).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plaintext_relay_gets_the_branded_message() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let server = tokio::spawn(accept_one(listener, Arc::clone(&seen)));

    let install = Install::new(settings(port, "none"));
    let session = install.spawn().await;
    let health = tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        session.notifier(|stub| async move { stub.health().await }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("health timed out"))
    .expect("health");
    assert!(health.ok, "{}", health.detail);

    send(&session).await.expect("the relay accepts the message");
    let _ = tokio::time::timeout(Duration::from_secs(10), server).await;
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.commands.first().map(String::as_str),
        Some("EHLO example.com")
    );
    assert!(
        seen.commands
            .iter()
            .any(|c| c.starts_with("MAIL FROM:<clerk@example.com>")),
        "{:?}",
        seen.commands
    );
    assert!(seen
        .commands
        .iter()
        .any(|c| c == "RCPT TO:<ops@example.com>"));
    let mail = &seen.data;
    assert!(
        mail.starts_with("From: \"Riverside Library\" <clerk@example.com>\r\n"),
        "{mail}"
    );
    assert!(mail.contains("\r\nSubject: Test message\r\n"), "{mail}");
    assert!(mail.contains("Content-Type: text/plain; charset=utf-8"));
    assert!(mail.contains("Content-Type: multipart/related;"), "{mail}");
    // Only the React Email layout carries the inline logo; the fallback
    // HTML does not, so this part proves the renderer ran in workerd.
    assert!(mail.contains("Content-ID: <mark@bookclerk>"), "{mail}");
    assert!(mail.contains("Content-Type: image/png"), "{mail}");
    assert!(mail.ends_with("\r\n.\r\n"));
}

/// A server that greets, optionally answers EHLO and STARTTLS in the clear,
/// then runs a TLS handshake with a self-signed certificate for 127.0.0.1.
/// It reports the handshake's outcome and whether anything arrived after it.
async fn tls_server(
    listener: TcpListener,
    starttls: bool,
    outcome: tokio::sync::oneshot::Sender<(Result<(), String>, Vec<String>)>,
) {
    let issued = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).expect("cert");
    let server_tls =
        tokio_rustls::rustls::ServerConfig::builder_with_provider(bookclerk_tls::crypto_provider())
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![issued.cert.der().clone()],
                tokio_rustls::rustls::pki_types::PrivateKeyDer::Pkcs8(
                    issued.signing_key.serialize_der().into(),
                ),
            )
            .expect("server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_tls));
    let Ok((mut stream, _)) = listener.accept().await else {
        return;
    };
    let mut plain = Vec::new();
    if starttls {
        let _ = stream.write_all(b"220 mx ready\r\n").await;
        for reply in [&b"250-mx\r\n250 STARTTLS\r\n"[..], &b"220 go ahead\r\n"[..]] {
            match read_line(&mut stream).await {
                Some(line) => plain.push(line),
                None => return,
            }
            let _ = stream.write_all(reply).await;
        }
    }
    let result = match acceptor.accept(stream).await {
        Ok(mut tls) => {
            let mut buf = [0_u8; 256];
            let n = tls.read(&mut buf).await.unwrap_or(0);
            plain.push(String::from_utf8_lossy(&buf[..n]).into_owned());
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    };
    let _ = outcome.send((result, plain));
}

/// Reads one CRLF line, byte by byte (so nothing after it is consumed).
async fn read_line(stream: &mut TcpStream) -> Option<String> {
    let mut out = Vec::new();
    loop {
        let mut byte = [0_u8; 1];
        if stream.read(&mut byte).await.ok()? == 0 {
            return None;
        }
        out.push(byte[0]);
        if out.ends_with(b"\r\n") {
            return Some(String::from_utf8_lossy(&out).trim_end().to_owned());
        }
    }
}

/// Runs one send against a TLS server with an untrusted certificate.
async fn refused_certificate(security: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(tls_server(listener, security == "starttls", tx));

    let install = Install::new(settings(port, security));
    let session = install.spawn().await;
    let err = send(&session)
        .await
        .expect_err("a self-signed server must not verify");
    // The guest's `unavailable` reaches the host as a retryable failure.
    assert!(
        matches!(&err, PluginError::Unavailable { message, .. } if message.contains("TLS handshake failed")),
        "{err:?}"
    );

    let (handshake, plain) = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .expect("the relay ran a handshake")
        .expect("the server reported its outcome");
    assert!(
        handshake.is_err(),
        "the relay must abort the handshake, not complete it"
    );
    let expected: &[&str] = if security == "starttls" {
        &["EHLO example.com", "STARTTLS"]
    } else {
        &[]
    };
    assert_eq!(
        plain, expected,
        "nothing but EHLO and STARTTLS in the clear"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starttls_refuses_an_untrusted_certificate() {
    refused_certificate("starttls").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn implicit_tls_refuses_an_untrusted_certificate() {
    refused_certificate("tls").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_from_the_native_guest_keeps_the_server_and_asks_for_the_checkers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let server = tokio::spawn(accept_one(listener, Arc::clone(&seen)));

    let install = Install::with_grant(settings(port, "none"), Approved::Native);
    let session = install.spawn().await;
    let report = tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        session.notifier(|stub| async move {
            stub.check_deliverability(bookclerk_plugin_sdk::NotifyDeliverabilityParams {
                message: NotificationMessage {
                    notification_id: "n-2".into(),
                    notification_type: "test".into(),
                    title: "Test message".into(),
                    text: "Hello.".into(),
                    ..Default::default()
                },
                theme: Default::default(),
            })
            .await
        }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("check timed out"))
    .expect("the check reports, it does not fail");
    // Postmark and the DNS lookups are refused by the host (not approved
    // yet); mail-tester is not set up.
    assert_eq!(report.checks.len(), 3);
    for check in &report.checks[..2] {
        assert_eq!(
            check.outcome,
            bookclerk_plugin_sdk::NotifyCheckOutcome::Skipped,
            "{}",
            check.summary
        );
        assert!(check.summary.contains("not approved"), "{}", check.summary);
    }

    // The server the operator approved for 0.1.0 still takes mail.
    send(&session)
        .await
        .expect("the approved server still works");
    let _ = tokio::time::timeout(Duration::from_secs(10), server).await;
    assert!(seen
        .lock()
        .unwrap()
        .commands
        .iter()
        .any(|c| c == "RCPT TO:<ops@example.com>"));
}
