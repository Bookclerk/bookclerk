//! How a PostgreSQL connection URL is allowed to travel.
//!
//! One rule for every PostgreSQL connection Bookclerk opens: TLS, except to
//! loopback. A URL that names another machine gets a verified TLS connection
//! unless it asks by name for a weaker one, which the host logs a warning
//! about ([`PgTransport::warning`]):
//!
//! | `sslmode` | Loopback | Another machine |
//! | --- | --- | --- |
//! | absent, `allow`, `prefer` | no TLS | [`PgTls::VerifyFull`] |
//! | `disable` | no TLS | no TLS |
//! | `require` | [`PgTls::Unverified`] | [`PgTls::Unverified`] |
//! | `require` with `sslrootcert` | [`PgTls::VerifyFull`] | [`PgTls::VerifyFull`] |
//! | `verify-ca`, `verify-full` | [`PgTls::VerifyFull`] | [`PgTls::VerifyFull`] |
//!
//! `verify-ca` checks the server's name too. The driver adds `sslrootcert`
//! to the public authorities instead of replacing them, and anyone can get
//! a certificate from a public authority, so only the name tells servers
//! apart.
//!
//! `allow` and `prefer` mean "TLS if the server offers it", which anyone on
//! the network path can answer with "no", so they count as unset.
//!
//! The database guest and `bookclerk export postgres` both connect through
//! [`PgTransport`], and the host grants the guest the address
//! [`tcp_target`] reads, so the three cannot disagree about a URL.

use std::net::IpAddr;
use std::path::Path;

use sea_orm::sqlx::postgres::{PgConnectOptions, PgSslMode};
use sea_orm::{DbErr, RuntimeErr};

/// Port PostgreSQL listens on when the URL names none.
const DEFAULT_PORT: u16 = 5432;

/// Why a PostgreSQL URL cannot be used. No message holds the URL, which
/// carries the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgTransportError {
    /// The text is not a `postgres://` URL.
    NotAUrl,
    /// The URL names no server, or its port is not a number. The driver
    /// would take the server from `PGHOST`, which this rule cannot judge.
    NoServer,
    /// `sslmode` holds a value PostgreSQL does not define.
    UnknownSslMode,
    /// `PGHOSTADDR` is set, and nothing would notice that it leads to another
    /// server than the one the URL names (its host name).
    AmbientAddress(String),
    /// `sslrootcert` names a file. The host replaces the path in its own
    /// configuration with the certificate, so a path left here came from
    /// somewhere else, such as another host's settings.
    RootCertPath,
}

impl std::fmt::Display for PgTransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAUrl => f.write_str("the PostgreSQL connection is not a postgres:// URL"),
            Self::NoServer => f.write_str(
                "the PostgreSQL URL names no server (postgres://user:password@host:5432/dbname)",
            ),
            Self::UnknownSslMode => {
                f.write_str("unknown sslmode in the PostgreSQL URL (use verify-full or require)")
            }
            Self::AmbientAddress(host) => write!(
                f,
                "PGHOSTADDR is set and would replace the address of `{host}`, whose certificate \
                 is not checked; unset it, or put hostaddr=<address> in the PostgreSQL URL"
            ),
            Self::RootCertPath => f.write_str(
                "sslrootcert in the PostgreSQL URL names a file that was not read; set the URL \
                 in this host's own configuration so the certificate can be loaded",
            ),
        }
    }
}

impl std::error::Error for PgTransportError {}

impl From<PgTransportError> for DbErr {
    fn from(err: PgTransportError) -> Self {
        Self::Custom(err.to_string())
    }
}

/// The TLS a PostgreSQL connection uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgTls {
    /// Cleartext: loopback, or `sslmode=disable` in the URL.
    Off,
    /// Encrypted, but any certificate is accepted (`sslmode=require`), so
    /// someone who can redirect the connection can still read it.
    Unverified,
    /// The certificate must come from a trusted authority and name the
    /// server.
    VerifyFull,
}

/// A PostgreSQL URL split into where to dial, how to protect the connection,
/// and the rest.
#[derive(Clone, PartialEq, Eq)]
pub struct PgTransport {
    /// The URL without its `sslmode` and `sslrootcert` parameters. It holds
    /// the password.
    url: String,
    /// Host and port to dial; `None` for a URL that names a Unix socket.
    target: Option<(String, u16)>,
    /// Name the server's certificate must carry, and the TLS server name.
    server_name: String,
    /// The TLS to use.
    tls: PgTls,
    /// PEM certificates trusted beside the public authorities.
    root_cert: Option<String>,
}

impl std::fmt::Debug for PgTransport {
    /// Leaves the URL out: it holds the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgTransport")
            .field("target", &self.target)
            .field("server_name", &self.server_name)
            .field("tls", &self.tls)
            .field("root_cert", &self.root_cert.is_some())
            .finish_non_exhaustive()
    }
}

impl PgTransport {
    /// Reads `url` and settles its TLS by the rule in the
    /// [module docs](self).
    ///
    /// # Arguments
    ///
    /// * `url` - A `postgres://` URL. `sslrootcert`, when present, holds the
    ///   PEM certificates themselves, or `system` for the public
    ///   authorities alone.
    ///
    /// # Errors
    ///
    /// Any [`PgTransportError`]; none of them holds the URL.
    pub fn from_url(url: &str) -> Result<Self, PgTransportError> {
        let mut parsed = url::Url::parse(url).map_err(|_| PgTransportError::NotAUrl)?;
        if !matches!(parsed.scheme(), "postgres" | "postgresql") {
            return Err(PgTransportError::NotAUrl);
        }
        let target = match target_of(&parsed).ok_or(PgTransportError::NoServer)? {
            Target::Tcp(host, port) => Some((host, port)),
            Target::Socket => None,
        };
        let mut mode = None;
        let mut root_cert = None;
        let mut named_host = None;
        let mut rest = Vec::new();
        for (key, value) in parsed.query_pairs() {
            match &*key {
                "sslmode" | "ssl-mode" => mode = Some(value.to_ascii_lowercase()),
                "sslrootcert" | "ssl-root-cert" | "ssl-ca" => root_cert = Some(value.into_owned()),
                _ => {
                    if key == "host" && !value.starts_with('/') {
                        named_host = Some(value.to_string());
                    }
                    rest.push((key.into_owned(), value.into_owned()));
                }
            }
        }
        let names_roots = root_cert.is_some();
        let root_cert = match root_cert {
            None => None,
            Some(value) if value == "system" => None,
            Some(value) if value.trim_start().starts_with("-----BEGIN") => Some(value),
            Some(_) => return Err(PgTransportError::RootCertPath),
        };
        let remote = target
            .as_ref()
            .map(|(host, _)| host)
            .filter(|host| !is_loopback(host));
        let tls = match (mode.as_deref(), remote) {
            (None | Some("allow" | "prefer"), Some(_)) => PgTls::VerifyFull,
            (None | Some("allow" | "prefer"), None) | (Some("disable"), _) => PgTls::Off,
            (Some("require"), _) if !names_roots => PgTls::Unverified,
            (Some("require" | "verify-ca" | "verify-full"), _) => PgTls::VerifyFull,
            (Some(_), _) => return Err(PgTransportError::UnknownSslMode),
        };
        // `hostaddr` says where to dial; the name to check stays the host's.
        let server_name = named_host
            .or_else(|| {
                parsed
                    .host_str()
                    .filter(|host| !host.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| target.as_ref().map(|(host, _)| host.clone()))
            .unwrap_or_default();
        parsed.set_query(None);
        if !rest.is_empty() {
            parsed.query_pairs_mut().extend_pairs(&rest);
        }
        Ok(Self {
            url: parsed.into(),
            target,
            server_name,
            tls,
            root_cert,
        })
    }

    /// The URL to parse the remaining options from. It says nothing about
    /// TLS, so options built from it must go through [`Self::apply`]. It
    /// holds the password.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Host and port to dial; `None` for a Unix-socket URL.
    #[must_use]
    pub fn target(&self) -> Option<(&str, u16)> {
        self.target
            .as_ref()
            .map(|(host, port)| (host.as_str(), *port))
    }

    /// The TLS the connection uses.
    #[must_use]
    pub fn tls(&self) -> PgTls {
        self.tls
    }

    /// What is weak about this connection, for the log; `None` when nothing
    /// is. The host logs it: the database guest has no log of its own.
    #[must_use]
    pub fn warning(&self) -> Option<&'static str> {
        let remote = self
            .target
            .as_ref()
            .is_some_and(|(host, _)| !is_loopback(host));
        match self.tls {
            PgTls::Off if remote => Some(
                "the PostgreSQL connection to another machine is not encrypted \
                 (sslmode=disable): anyone on the network between can read the password and the \
                 data. Turn on TLS on the server and remove sslmode",
            ),
            PgTls::Unverified => Some(
                "the PostgreSQL server's certificate is not checked (sslmode=require); remove \
                 sslmode, or add sslrootcert=<file> for a private authority",
            ),
            PgTls::Off | PgTls::VerifyFull => None,
        }
    }

    /// Refuses an address from the environment that this connection would
    /// follow without noticing.
    ///
    /// # Arguments
    ///
    /// * `ambient` - The environment names an address (`PGHOSTADDR`).
    ///
    /// # Errors
    ///
    /// [`PgTransportError::AmbientAddress`] when `ambient` is set, the URL
    /// names the server only by name, and no certificate check would tell a
    /// different server apart.
    pub fn check_ambient_address(&self, ambient: bool) -> Result<(), PgTransportError> {
        match (&self.target, self.tls) {
            (Some((host, _)), PgTls::Off | PgTls::Unverified)
                if ambient && self.pinned_address(true).is_none() =>
            {
                Err(PgTransportError::AmbientAddress(host.clone()))
            }
            _ => Ok(()),
        }
    }

    /// Sets this transport on sqlx options parsed from [`Self::url`].
    ///
    /// # Arguments
    ///
    /// * `options` - Options parsed from [`Self::url`].
    /// * `socket_dir` - Directory of a local Unix socket that carries the
    ///   connection to [`Self::target`], when the process may not dial TCP
    ///   itself. The certificate is still checked against the server's own
    ///   name.
    ///
    /// # Returns
    ///
    /// The options with their host, socket and TLS settings replaced.
    #[must_use]
    pub fn apply(&self, options: PgConnectOptions, socket_dir: Option<&Path>) -> PgConnectOptions {
        let mut options = options.ssl_mode(match self.tls {
            PgTls::Off => PgSslMode::Disable,
            PgTls::Unverified => PgSslMode::Require,
            PgTls::VerifyFull => PgSslMode::VerifyFull,
        });
        if let Some(pem) = &self.root_cert {
            options = options.ssl_root_cert_from_pem(pem.clone().into_bytes());
        }
        if let Some((_, port)) = &self.target {
            options = options.host(&self.server_name).port(*port);
            // The driver would otherwise dial an address from the
            // environment, whatever server the URL names.
            if let Some(address) = self.pinned_address(std::env::var_os("PGHOSTADDR").is_some()) {
                options = options.hostaddr(address);
            }
        }
        if let Some(dir) = socket_dir {
            options = options.socket(dir);
        }
        options
    }

    /// The address to hand the driver, when the name alone would leave the
    /// choice open.
    ///
    /// # Arguments
    ///
    /// * `ambient` - The environment names an address (`PGHOSTADDR`).
    ///
    /// # Returns
    ///
    /// The target when it is an address, and a loopback address for
    /// `localhost` when `ambient`. Another machine's name gets none: its
    /// certificate identifies it, or [`Self::check_ambient_address`] refuses.
    fn pinned_address(&self, ambient: bool) -> Option<IpAddr> {
        let (host, _) = self.target.as_ref()?;
        address_of(host).or_else(|| {
            (ambient && is_loopback(host)).then_some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        })
    }

    /// Adds what to do about it to a connection error that TLS caused; other
    /// errors pass through unchanged.
    #[must_use]
    pub fn explain(&self, err: DbErr) -> DbErr {
        use sea_orm::sqlx::Error;
        let tls_failed = match &err {
            DbErr::Conn(RuntimeErr::SqlxError(cause)) => match &**cause {
                Error::Tls(_) => true,
                // rustls reports a refused certificate through the socket.
                Error::Io(io) => io.kind() == std::io::ErrorKind::InvalidData,
                _ => false,
            },
            _ => false,
        };
        if !tls_failed || self.tls == PgTls::Off {
            return err;
        }
        // Only a server that has no TLS: one with a bad certificate may be an
        // impostor, which is no reason to send it the password in cleartext.
        let without = if err.to_string().contains("does not support TLS") {
            ". On a network you trust, sslmode=disable connects without TLS"
        } else {
            ""
        };
        DbErr::Conn(RuntimeErr::Internal(format!(
            "no TLS connection to the PostgreSQL server `{}`: {err}. The server must \
             offer TLS with a certificate from a trusted authority; for a private authority add \
             sslrootcert=<file> to the URL (see the TLS section of docs/server/database.md){without}",
            self.server_name
        )))
    }
}

/// What a PostgreSQL URL dials.
enum Target {
    /// Host as written, and port.
    Tcp(String, u16),
    /// A Unix socket on this machine.
    Socket,
}

/// TCP host and port a PostgreSQL URL dials; `None` when the text is not a
/// URL, names no server or names a Unix socket.
///
/// `host` and `port` in the query override the URL's authority, `hostaddr`
/// overrides both hosts, and a `host` that starts with `/` is the directory
/// of a `.s.PGSQL.{port}` socket.
///
/// # Arguments
///
/// * `url` - The connection URL.
///
/// # Returns
///
/// The host as written (an IPv6 address keeps its brackets) and the port.
#[must_use]
pub fn tcp_target(url: &str) -> Option<(String, u16)> {
    match target_of(&url::Url::parse(url).ok()?)? {
        Target::Tcp(host, port) => Some((host, port)),
        Target::Socket => None,
    }
}

/// What a parsed URL dials; `None` when it names no server or an unusable
/// port.
fn target_of(parsed: &url::Url) -> Option<Target> {
    let authority = parsed.host_str().filter(|h| !h.is_empty());
    let mut unix_socket = authority.is_some_and(|h| h.starts_with("%2F") || h.starts_with("%2f"));
    let mut host = authority.map(str::to_string);
    let mut address = None;
    let mut port = parsed.port().unwrap_or(DEFAULT_PORT);
    for (key, value) in parsed.query_pairs() {
        match &*key {
            "host" if value.starts_with('/') => unix_socket = true,
            "host" => host = Some(value.into_owned()),
            "hostaddr" => address = Some(value.into_owned()),
            "port" => port = value.parse().ok()?,
            _ => {}
        }
    }
    if unix_socket {
        return Some(Target::Socket);
    }
    Some(Target::Tcp(address.or(host)?, port))
}

/// True for `localhost` and loopback addresses. Any other name, even one
/// that resolves to loopback today, counts as another machine.
fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || address_of(host).is_some_and(|ip| ip.to_canonical().is_loopback())
}

/// The address `host` spells, with or without IPv6 brackets.
fn address_of(host: &str) -> Option<IpAddr> {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PEM value as the host inlines it (the transport never parses it).
    const PEM: &str = "-----BEGIN%20CERTIFICATE-----%0AAA%3D%3D%0A-----END%20CERTIFICATE-----";

    /// The TLS settled for `url`.
    fn tls(url: &str) -> Result<PgTls, PgTransportError> {
        PgTransport::from_url(url).map(|t| t.tls())
    }

    #[test]
    fn another_machine_gets_verified_tls_unless_the_url_names_a_weaker_check() {
        for url in [
            "postgres://u:p@db.example.com/db",
            "postgresql://u:p@db.example.com/db",
            "postgres://u:p@db.example.com/db?sslmode=prefer",
            "postgres://u:p@db.example.com/db?sslmode=ALLOW",
            "postgres://u:p@10.0.0.5/db",
            "postgres://u:p@db/db",
            // Names that only look local.
            "postgres://u:p@localhost.example.com/db",
            "postgres://u:p@db.localhost/db",
            "postgres://u:p@%6cocalhost/db",
            // The query and `hostaddr` decide what is dialled.
            "postgres://u:p@localhost/db?host=db.example.com",
            "postgres://u:p@localhost/db?hostaddr=10.0.0.5",
            "postgres://u:p@h/db?hostaddr=10.0.0.5&host=localhost",
        ] {
            assert_eq!(tls(url), Ok(PgTls::VerifyFull), "{url}");
        }
        let at = |query: &str| tls(&format!("postgres://u:p@db.example.com/db?{query}"));
        assert_eq!(at("sslmode=disable"), Ok(PgTls::Off));
        assert_eq!(at("sslmode=require"), Ok(PgTls::Unverified));
        assert_eq!(at("sslmode=verify-ca"), Ok(PgTls::VerifyFull));
        assert_eq!(at("sslmode=verify-full"), Ok(PgTls::VerifyFull));
        assert_eq!(
            at(&format!("sslmode=require&sslrootcert={PEM}")),
            Ok(PgTls::VerifyFull)
        );
        assert_eq!(
            at("sslmode=require&sslrootcert=system"),
            Ok(PgTls::VerifyFull)
        );
        // The last value counts, as in the driver.
        assert_eq!(
            at("sslmode=disable&ssl-mode=verify-full"),
            Ok(PgTls::VerifyFull)
        );
    }

    #[test]
    fn loopback_stays_cleartext_unless_the_url_asks_for_tls() {
        for host in ["localhost", "LOCALHOST", "127.0.0.1", "127.8.9.1", "[::1]"] {
            for query in ["", "?sslmode=prefer", "?sslmode=disable"] {
                let url = format!("postgres://u:p@{host}/db{query}");
                assert_eq!(tls(&url), Ok(PgTls::Off), "{url}");
            }
            let url = format!("postgres://u:p@{host}/db?sslmode=verify-full");
            assert_eq!(tls(&url), Ok(PgTls::VerifyFull), "{url}");
        }
        assert_eq!(
            tls("postgres:///db?host=/var/run/postgresql"),
            Ok(PgTls::Off)
        );
    }

    #[test]
    fn refusals_never_repeat_the_password() {
        let refused = [
            (
                "postgres://u:hunter2@db/db?sslmode=hunter2",
                PgTransportError::UnknownSslMode,
            ),
            (
                "postgres://u:hunter2@db/db?sslrootcert=/etc/hunter2.pem",
                PgTransportError::RootCertPath,
            ),
            ("host=db password=hunter2", PgTransportError::NotAUrl),
            ("mysql://u:hunter2@db/db", PgTransportError::NotAUrl),
            // The driver would fill these in from the environment.
            (
                "postgres:///db?password=hunter2",
                PgTransportError::NoServer,
            ),
            (
                "postgres://u:hunter2@localhost/db?port=x",
                PgTransportError::NoServer,
            ),
        ];
        for (url, expected) in refused {
            let err = PgTransport::from_url(url).expect_err(url);
            assert_eq!(err, expected, "{url}");
            assert!(!err.to_string().contains("hunter2"), "{err}");
            assert!(!format!("{err:?}").contains("hunter2"), "{err:?}");
        }
        let ok = PgTransport::from_url("postgres://u:hunter2@db/db").expect("url");
        assert!(!format!("{ok:?}").contains("hunter2"), "{ok:?}");
    }

    #[test]
    fn the_remaining_url_keeps_everything_but_the_tls_parameters() {
        let t = PgTransport::from_url(&format!(
            "postgres://u:p%40w@h:6000/db?sslmode=verify-full&application_name=a%20b&sslrootcert={PEM}"
        ))
        .expect("url");
        assert_eq!(t.url(), "postgres://u:p%40w@h:6000/db?application_name=a+b");
        assert_eq!(t.target(), Some(("h", 6000)));
        let plain = PgTransport::from_url("postgres://u@h/db?sslmode=require").expect("url");
        assert_eq!(plain.url(), "postgres://u@h/db");
    }

    #[test]
    fn applied_options_dial_the_socket_but_check_the_servers_name() {
        let t = PgTransport::from_url(
            "postgres://u@ignored/db?host=db.example.com&hostaddr=10.0.0.5&port=6000",
        )
        .expect("url");
        assert_eq!(t.target(), Some(("10.0.0.5", 6000)));
        let options = t.apply(
            t.url().parse().expect("options"),
            Some(Path::new("/run/pg")),
        );
        assert_eq!(options.get_host(), "db.example.com");
        assert_eq!(options.get_port(), 6000);
        assert_eq!(
            options.get_socket().map(|p| p.as_path()),
            Some(Path::new("/run/pg"))
        );
        assert!(matches!(options.get_ssl_mode(), PgSslMode::VerifyFull));
    }

    #[test]
    fn only_a_weaker_connection_to_another_machine_warns() {
        let warning = |url: &str| {
            PgTransport::from_url(url)
                .expect(url)
                .warning()
                .unwrap_or_default()
        };
        for url in [
            "postgres://u@db/db?sslmode=disable",
            "postgres://u@localhost/db?sslmode=disable&hostaddr=10.0.0.5",
        ] {
            assert!(warning(url).contains("not encrypted"), "{url}");
        }
        assert!(warning("postgres://u@db/db?sslmode=require").contains("not checked"));
        for url in [
            "postgres://u@db/db",
            "postgres://u@localhost/db?sslmode=disable",
            "postgres:///db?host=/run/pg&sslmode=disable",
        ] {
            assert_eq!(warning(url), "", "{url}");
        }
    }

    #[test]
    fn an_address_from_the_environment_is_refused_where_no_certificate_is_checked() {
        let check = |url: &str, ambient| {
            PgTransport::from_url(url)
                .expect(url)
                .check_ambient_address(ambient)
        };
        for mode in ["disable", "require"] {
            let url = format!("postgres://u:hunter2@db/db?sslmode={mode}");
            assert_eq!(check(&url, false), Ok(()));
            let err = check(&url, true).expect_err("refused");
            assert_eq!(err, PgTransportError::AmbientAddress("db".into()));
            assert!(!err.to_string().contains("hunter2"), "{err}");
            // The URL's own address wins over the environment's.
            assert_eq!(check(&format!("{url}&hostaddr=10.0.0.5"), true), Ok(()));
        }
        for url in ["postgres://u@db/db", "postgres://u@localhost/db"] {
            assert_eq!(check(url, true), Ok(()), "{url}");
        }
    }

    /// `PGHOSTADDR` must not move a connection that was judged by its URL.
    #[test]
    fn the_environment_cannot_redirect_a_cleartext_connection() {
        let pinned = |url: &str, ambient| {
            PgTransport::from_url(url)
                .expect(url)
                .pinned_address(ambient)
                .map(|address| address.to_string())
        };
        for ambient in [false, true] {
            for (url, address) in [
                ("postgres://u@127.0.0.1/db", "127.0.0.1"),
                ("postgres://u@[::1]/db", "::1"),
                ("postgres://u@h/db?hostaddr=10.0.0.5", "10.0.0.5"),
            ] {
                assert_eq!(pinned(url, ambient).as_deref(), Some(address), "{url}");
            }
            assert_eq!(pinned("postgres://u@db.example.com/db", ambient), None);
        }
        assert_eq!(pinned("postgres://u@localhost/db", false), None);
        assert_eq!(
            pinned("postgres://u@localhost/db", true).as_deref(),
            Some("127.0.0.1")
        );
        let t = PgTransport::from_url("postgres://u@127.0.0.1/db").expect("url");
        let options = t.apply(t.url().parse().expect("options"), None);
        assert!(sea_orm::sqlx::ConnectOptions::to_url_lossy(&options)
            .query_pairs()
            .any(|(key, value)| key == "hostaddr" && value == "127.0.0.1"));
    }

    #[test]
    fn tcp_targets_follow_the_query_and_skip_unix_sockets() {
        let target = |url| tcp_target(url);
        let at = |host: &str, port| Some((host.to_string(), port));
        assert_eq!(
            target("postgres://postgres:postgres@localhost:5432/postgres"),
            at("localhost", 5432)
        );
        assert_eq!(target("postgres://u:p@127.0.0.1/b"), at("127.0.0.1", 5432));
        assert_eq!(
            target("postgres://u@db.example.com:6543/db"),
            at("db.example.com", 6543)
        );
        assert_eq!(
            target("postgres://u@h/db?host=10.0.0.5&port=5433"),
            at("10.0.0.5", 5433)
        );
        assert_eq!(
            target("postgres://u@h/db?hostaddr=10.0.0.5&host=x"),
            at("10.0.0.5", 5432)
        );
        for socket in [
            "postgres:///?host=/var/run/postgresql&port=5432",
            "postgres://%2Fvar%2Frun%2Fpostgresql/db",
            "postgres://ignored/db?host=/var/run/postgresql",
            "not a url",
        ] {
            assert_eq!(target(socket), None, "{socket}");
        }
    }

    #[test]
    fn only_tls_failures_are_explained() {
        use sea_orm::sqlx::Error;
        let t = PgTransport::from_url("postgres://u:hunter2@db.example.com/db").expect("url");
        let conn = |err: Error| DbErr::Conn(RuntimeErr::SqlxError(err.into()));
        for err in [
            Error::Tls("server does not support TLS".into()),
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid peer certificate: UnknownIssuer",
            )),
        ] {
            let text = t.explain(conn(err)).to_string();
            assert!(text.contains("sslrootcert"), "{text}");
            assert!(text.contains("db.example.com"), "{text}");
            assert!(!text.contains("hunter2"), "{text}");
            // A bad certificate is no reason to go without one.
            assert_eq!(
                text.contains("sslmode=disable"),
                text.contains("does not support TLS"),
                "{text}"
            );
        }
        let text = t.explain(conn(Error::PoolTimedOut)).to_string();
        assert!(!text.contains("sslrootcert"), "{text}");
        let text = t.explain(DbErr::Custom("other".into())).to_string();
        assert!(!text.contains("sslrootcert"), "{text}");
    }
}
