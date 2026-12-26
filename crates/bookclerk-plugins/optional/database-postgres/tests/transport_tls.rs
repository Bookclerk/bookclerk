//! What the adapter puts on the wire before it authenticates.
//!
//! A fixture stands in for the workerd socket gateway and for every
//! PostgreSQL server behind it: it answers the guest's `CONNECT`, records the
//! first protocol message, completes a TLS handshake with its own
//! certificate when asked, and then refuses the sign-in. Nothing here needs
//! a PostgreSQL server.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use bookclerk_plugin_abi::PostgresConnectionBudget;
use bookclerk_plugin_database_postgres::ConnectionBudget;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_rustls::rustls;

/// Protocol number of a PostgreSQL `StartupMessage` (version 3.0).
const STARTUP_V3: u32 = 196_608;
/// Request code of a PostgreSQL `SSLRequest`.
const SSL_REQUEST: u32 = 80_877_103;

/// What a fixture server saw on one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    /// A startup message (user and database names) in cleartext.
    CleartextStartup,
    /// An `SSLRequest` the fixture declined with `N`, and nothing after it.
    TlsDeclined,
    /// An `SSLRequest` whose TLS handshake the client abandoned.
    HandshakeFailed,
    /// A startup message inside TLS, with the server name the client sent.
    TlsStartup(Option<String>),
}

/// The fixture gateway: its certificate authority and what it saw per host.
struct Gateway {
    /// PEM of the private authority that signed the server certificate.
    ca_pem: String,
    /// PEM of the certificate `own.example` signed itself.
    own_pem: String,
    /// Connections seen, by the host name in the `CONNECT` request.
    seen: Arc<Mutex<HashMap<String, Vec<Seen>>>>,
}

/// Starts the gateway once per test process and points the guest at it.
fn gateway() -> &'static Gateway {
    static GATEWAY: OnceLock<Gateway> = OnceLock::new();
    GATEWAY.get_or_init(|| {
        let dir = std::path::PathBuf::from(format!("/tmp/bc-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("proxy.sock");
        let _ = std::fs::remove_file(&socket);
        std::env::set_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV, &socket);
        std::env::set_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, &dir);

        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(ca_params, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec![
            "db.example.com".to_string(),
            "10.1.2.3".to_string(),
            "fd00::5".to_string(),
        ])
        .unwrap()
        .signed_by(&key, &issuer)
        .unwrap();
        let acceptor = acceptor(&cert, &key);
        let own_key = rcgen::KeyPair::generate().unwrap();
        let mut own = rcgen::CertificateParams::new(vec!["own.example".to_string()]).unwrap();
        own.is_ca = rcgen::IsCa::ExplicitNoCa;
        let own = own.self_signed(&own_key).unwrap();
        let own_acceptor = self::acceptor(&own, &own_key);

        let seen: Arc<Mutex<HashMap<String, Vec<Seen>>>> = Arc::default();
        let log = Arc::clone(&seen);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        // The gateway outlives any one test's runtime.
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                    while let Ok((stream, _)) = listener.accept().await {
                        let log = Arc::clone(&log);
                        let acceptors = (acceptor.clone(), own_acceptor.clone());
                        tokio::spawn(async move {
                            let _ = serve(stream, acceptors, log).await;
                        });
                    }
                });
        });
        Gateway {
            ca_pem: ca.pem(),
            own_pem: own.pem(),
            seen,
        }
    })
}

/// A TLS server that presents `cert`.
fn acceptor(cert: &rcgen::Certificate, key: &rcgen::KeyPair) -> tokio_rustls::TlsAcceptor {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
    )
    .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

/// Reads one length-prefixed first message and returns its request code.
async fn first_code<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<u32> {
    let len = stream.read_u32().await?;
    let code = stream.read_u32().await?;
    let mut rest = vec![0_u8; usize::try_from(len).unwrap() - 8];
    stream.read_exact(&mut rest).await?;
    Ok(code)
}

/// Refuses the sign-in the way PostgreSQL does (`28P01`).
async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S) -> std::io::Result<()> {
    let body = b"SFATAL\0VFATAL\0C28P01\0Mfixture refuses every sign-in\0\0";
    stream.write_u8(b'E').await?;
    stream
        .write_u32(u32::try_from(body.len() + 4).unwrap())
        .await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

/// Serves one `CONNECT` as the PostgreSQL server it names. `acceptors` hold
/// the certificate the fixture's authority signed, then `own.example`'s.
async fn serve(
    mut stream: tokio::net::UnixStream,
    acceptors: (tokio_rustls::TlsAcceptor, tokio_rustls::TlsAcceptor),
    log: Arc<Mutex<HashMap<String, Vec<Seen>>>>,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await?);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split_whitespace().nth(1).unwrap().to_string();
    let host = target.rsplit_once(':').unwrap().0.to_string();
    let note = |seen: Seen| {
        log.lock()
            .unwrap()
            .entry(host.clone())
            .or_default()
            .push(seen);
    };
    stream
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    match first_code(&mut stream).await? {
        STARTUP_V3 => {
            note(Seen::CleartextStartup);
            refuse(&mut stream).await
        }
        SSL_REQUEST if host.starts_with("plain.") => {
            stream.write_all(b"N").await?;
            // A client that carries on in cleartext shows itself here.
            match first_code(&mut stream).await {
                Ok(_) => note(Seen::CleartextStartup),
                Err(_) => note(Seen::TlsDeclined),
            }
            Ok(())
        }
        SSL_REQUEST => {
            stream.write_all(b"S").await?;
            let acceptor = if host == "own.example" {
                acceptors.1
            } else {
                acceptors.0
            };
            let Ok(mut tls) = acceptor.accept(stream).await else {
                note(Seen::HandshakeFailed);
                return Ok(());
            };
            let name = tls.get_ref().1.server_name().map(str::to_string);
            // TLS 1.3 servers finish before the client has judged the
            // certificate, so the alert arrives on this first read.
            match first_code(&mut tls).await {
                Ok(_) => note(Seen::TlsStartup(name)),
                Err(_) => {
                    note(Seen::HandshakeFailed);
                    return Ok(());
                }
            }
            refuse(&mut tls).await
        }
        other => panic!("unexpected first message {other}"),
    }
}

/// Connects the library pool at `url`; returns the error and what the server
/// named `host` saw. A URL the adapter refuses dials nothing.
async fn connect(url: &str, host: &str) -> (String, Vec<Seen>) {
    let gateway = gateway();
    let budget = ConnectionBudget::new(
        PostgresConnectionBudget {
            acquire_timeout_secs: 5,
            ..PostgresConnectionBudget::default()
        },
        "transport-test",
    )
    .unwrap();
    let err = budget
        .connect_library(url)
        .await
        .expect_err("the fixture refuses every sign-in")
        .to_string();
    // The client can give up before the fixture has written down why.
    for _ in 0..500 {
        if let Some(seen) = gateway.seen.lock().unwrap().remove(host) {
            return (err, seen);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no connection to {host} reached the fixture: {err}");
}

#[tokio::test]
async fn a_remote_url_without_sslmode_checks_the_certificate_and_never_signs_in_without_it() {
    for (port, query) in [(7001, ""), (7002, "?sslmode=prefer")] {
        let host = format!("private-ca-{port}.example");
        let (err, seen) = connect(&format!("postgres://u:pw@{host}:{port}/db{query}"), &host).await;
        // The fixture's authority is not a public one.
        assert_eq!(seen, vec![Seen::HandshakeFailed], "{err}");
        assert!(err.contains("sslrootcert"), "{err}");
        assert!(!err.contains("pw@"), "{err}");
    }
}

#[tokio::test]
async fn a_private_authority_is_trusted_and_the_servers_own_name_is_checked() {
    let ca = percent(&gateway().ca_pem);
    let at = |host: &str, port: u16, mode: &str| {
        format!("postgres://u:pw@{host}:{port}/db?{mode}sslrootcert={ca}")
    };
    let (err, seen) = connect(&at("db.example.com", 7010, ""), "db.example.com").await;
    assert_eq!(
        seen,
        vec![Seen::TlsStartup(Some("db.example.com".into()))],
        "{err}"
    );
    // An address is checked too (and is never sent as a server name).
    let (err, seen) = connect(&at("10.1.2.3", 7011, "sslmode=verify-full&"), "10.1.2.3").await;
    assert_eq!(seen, vec![Seen::TlsStartup(None)], "{err}");
    // The URL's brackets are not part of an IPv6 address.
    let (err, seen) = connect(&at("[fd00::5]", 7016, ""), "[fd00::5]").await;
    assert_eq!(seen, vec![Seen::TlsStartup(None)], "{err}");
    // An address the certificate does not list is refused.
    let (err, seen) = connect(&at("[fd00::6]", 7017, ""), "[fd00::6]").await;
    assert_eq!(seen, vec![Seen::HandshakeFailed], "{err}");
    // The same certificate does not stand for another name...
    let (err, seen) = connect(&at("evil.example.com", 7012, ""), "evil.example.com").await;
    assert_eq!(seen, vec![Seen::HandshakeFailed], "{err}");
    // ...even when the URL asks only for the authority: the driver trusts
    // the public ones beside it, and those sign for anyone.
    for (port, mode) in [(7013, "sslmode=verify-ca&"), (7014, "sslmode=require&")] {
        let host = format!("alias-{port}.example.com");
        let (err, seen) = connect(&at(&host, port, mode), &host).await;
        assert_eq!(seen, vec![Seen::HandshakeFailed], "{mode}: {err}");
    }
}

#[tokio::test]
async fn a_server_that_signs_its_own_certificate_is_trusted_by_that_certificate() {
    let own = percent(&gateway().own_pem);
    let url = format!("postgres://u:pw@own.example:7015/db?sslrootcert={own}");
    let (err, seen) = connect(&url, "own.example").await;
    assert_eq!(
        seen,
        vec![Seen::TlsStartup(Some("own.example".into()))],
        "{err}"
    );
}

#[tokio::test]
async fn require_encrypts_without_checking_the_certificate() {
    let (err, seen) = connect(
        "postgres://u:pw@selfsigned.example:7020/db?sslmode=require",
        "selfsigned.example",
    )
    .await;
    assert_eq!(
        seen,
        vec![Seen::TlsStartup(Some("selfsigned.example".into()))],
        "{err}"
    );
}

#[tokio::test]
async fn a_remote_server_without_tls_is_refused_before_the_sign_in() {
    let (err, seen) = connect("postgres://u:pw@plain.example:7030/db", "plain.example").await;
    assert_eq!(seen, vec![Seen::TlsDeclined], "{err}");
    assert!(err.contains("does not support TLS"), "{err}");
    assert!(err.contains("sslmode=disable"), "{err}");
}

#[tokio::test]
async fn a_remote_server_is_reached_without_tls_only_when_the_url_says_so() {
    let (err, seen) = connect(
        "postgres://u:pw@plain.disabled:7031/db?sslmode=disable",
        "plain.disabled",
    )
    .await;
    assert_eq!(seen, vec![Seen::CleartextStartup], "{err}");
}

#[tokio::test]
async fn loopback_needs_no_tls() {
    let (err, seen) = connect("postgres://u:pw@localhost:7040/db", "localhost").await;
    assert_eq!(seen, vec![Seen::CleartextStartup], "{err}");
}

/// Percent-encodes a query value.
fn percent(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}
