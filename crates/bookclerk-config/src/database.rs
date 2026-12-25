//! Database backend plugins (`[database]`, `[database.sqlite]`, `[database.postgres]`).
//!
//! Exactly one backend is active (`plugin`). Default is local SQLite.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ConfigError, Result};

/// Default `[database].plugin` id (`sqlite`) when the key is omitted.
fn default_plugin() -> String {
    String::from("sqlite")
}

/// Serde default for per-backend `enabled` flags (ignored unless that plugin is active).
fn default_true() -> bool {
    true
}

/// Which first-party database plugin is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DatabasePluginKind {
    /// Local SQLite file under the files directory (default).
    #[default]
    Sqlite,
    /// PostgreSQL via a connection URL.
    Postgres,
}

impl DatabasePluginKind {
    /// Stable TOML / CLI id (`sqlite`, `postgres`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
        }
    }

    /// Parse a first-party backend id or kind token (`sqlite`, `postgres`, `pg`).
    ///
    /// Does **not** inspect PluginKey text. A provenance-qualified occupancy
    /// string such as `cargo:https://evil.example#postgres` is not a kind.
    /// First-party classification belongs in plugin-host after resolving a
    /// discovered install (PluginKey + verified provenance).
    ///
    /// # Returns
    ///
    /// `Some` when recognised; `None` for unknown values.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sqlite" | "local" => Some(Self::Sqlite),
            "postgres" | "postgresql" | "pg" => Some(Self::Postgres),
            _ => None,
        }
    }
}

/// Database plugin ids that are no longer supported as the library
/// database. `validate` refuses them with a pointer to the recovery-point
/// path instead of looking for a third-party adapter of that name.
const RETIRED_PLUGIN_IDS: &[&str] = &["d1", "cloudflare-d1", "cloudflare_d1"];

/// Top-level `[database]` — selects the active backend plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DatabaseConfig {
    /// Active plugin id (first-party `sqlite` / `postgres`, or any
    /// third-party database adapter plugin id).
    pub plugin: String,
    /// Local SQLite knobs (`[database.sqlite]`).
    pub sqlite: DatabaseSqliteConfig,
    /// PostgreSQL knobs (`[database.postgres]`).
    pub postgres: DatabasePostgresConfig,
    /// Opaque `[database.<id>]` tables for third-party database adapters.
    ///
    /// The host does not interpret these; the granted table is delivered to
    /// the adapter as its `DatabaseAdapterConfig.config` payload.
    #[serde(flatten)]
    pub plugins: toml::Table,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            plugin: default_plugin(),
            sqlite: DatabaseSqliteConfig::default(),
            postgres: DatabasePostgresConfig::default(),
            plugins: toml::Table::new(),
        }
    }
}

impl DatabaseConfig {
    /// Parsed first-party active plugin; `Err` for third-party adapter ids.
    ///
    /// # Errors
    ///
    /// Returns an error when the id is not a first-party plugin id.
    pub fn active_plugin(&self) -> Result<DatabasePluginKind> {
        DatabasePluginKind::parse(&self.plugin).ok_or_else(|| {
            ConfigError::Invalid(format!(
                "[database].plugin `{}` is not a first-party plugin id",
                self.plugin
            ))
        })
    }

    /// Borrow the opaque `[database.<id>]` table for a third-party adapter.
    #[must_use]
    pub fn plugin_table(&self, id: &str) -> Option<&toml::Table> {
        self.plugins.get(id)?.as_table()
    }

    /// Resolve the SQLite file path (relative paths join `files_dir`).
    #[must_use]
    pub fn sqlite_path(&self, files_dir: &std::path::Path) -> PathBuf {
        let raw = self
            .sqlite
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("library.db"));
        if raw.is_absolute() {
            raw
        } else {
            files_dir.join(raw)
        }
    }

    /// Soft validation for the selected plugin (required ids / URL presence).
    ///
    /// # Errors
    ///
    /// Returns [`crate::ConfigError::Invalid`] when the active plugin is unknown
    /// or missing required fields.
    pub fn validate(&self) -> Result<()> {
        // Empty plugin means no backend is selected (Settings can clear the
        // active database by unchecking the enabled toggle).
        if self.plugin.trim().is_empty() {
            return Ok(());
        }
        if RETIRED_PLUGIN_IDS.contains(&self.plugin.trim().to_ascii_lowercase().as_str()) {
            return Err(ConfigError::Invalid(format!(
                "[database].plugin `{}`: Cloudflare D1 is no longer a supported library \
                 database; restore a recovery point onto sqlite or postgres \
                 (see docs/server/backups.md)",
                self.plugin.trim()
            )));
        }
        // Third-party adapter ids validate their own knobs from the granted
        // `[database.<id>]` table; the host has nothing to check here.
        let Ok(active) = self.active_plugin() else {
            return Ok(());
        };
        match active {
            DatabasePluginKind::Sqlite => Ok(()),
            DatabasePluginKind::Postgres => {
                let url_empty = self
                    .postgres
                    .url
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty();
                let url_file_empty = self.postgres.url_file.is_none();
                if url_empty && url_file_empty && !self.postgres.stored_credential {
                    return Err(ConfigError::Invalid(
                        "[database.postgres].url, url_file or stored_credential is required when plugin = \"postgres\" \
                         (or set BOOKCLERK_DATABASE_POSTGRES_URL / BOOKCLERK_DATABASE_POSTGRES_URL_FILE)"
                            .into(),
                    ));
                }
                self.postgres.connections.validate()
            }
        }
    }
}

/// Local SQLite destination (`[database.sqlite]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DatabaseSqliteConfig {
    /// Kept for symmetry with other plugins; ignored when another plugin is active.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// DB file path (default `library.db` under the files dir).
    pub path: Option<PathBuf>,
}

impl Default for DatabaseSqliteConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
        }
    }
}

/// PostgreSQL backend (`[database.postgres]`).
///
/// Connect via a standard Postgres connection URL:
/// `postgres://user:password@host:5432/dbname`
///
/// The URL contains credentials — prefer `url_file` (pointing at a secrets volume)
/// or the `BOOKCLERK_DATABASE_POSTGRES_URL` environment variable over embedding the
/// URL in TOML.
///
/// A server on another machine is reached over TLS with its certificate
/// checked, unless the URL's `sslmode` asks for a weaker check; `sslrootcert`
/// names a file with a private authority's certificate, relative to
/// `$BOOKCLERK_FILES_DIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DatabasePostgresConfig {
    /// Kept for symmetry with other plugins; ignored when another plugin is active.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// PostgreSQL connection URL (e.g. `postgres://user:pass@host/db`).
    /// Registered as a secret for redaction.  Prefer `url_file` in production.
    pub url: Option<String>,
    /// Path to a file containing the connection URL (one line, trimmed).
    /// Relative paths are resolved under `$BOOKCLERK_FILES_DIR`.
    pub url_file: Option<PathBuf>,
    /// True when the URL is kept sealed in `database.credential` beside
    /// `master.key` (in the master key's store) rather than in `url` or
    /// `url_file`: how a joined shared branch keeps its library's URL.
    /// `url` and `url_file` still win when set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stored_credential: bool,
    /// How many server connections this node's guest may open
    /// (`[database.postgres.connections]`).
    #[serde(default, skip_serializing_if = "PostgresConnectionsConfig::is_default")]
    pub connections: PostgresConnectionsConfig,
}

impl Default for DatabasePostgresConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            url: None,
            url_file: None,
            stored_credential: false,
            connections: PostgresConnectionsConfig::default(),
        }
    }
}

/// PostgreSQL connection budget of one node (`[database.postgres.connections]`).
///
/// Every connection the node's Postgres guest opens comes out of `max`: the
/// library pool takes `library`, `maintenance` and `listener` are set aside,
/// and plugin database bindings share the rest, each binding's pool holding
/// at most `per_binding`. Every host that opens the library (each shared
/// branch, and the CLI while it runs beside the daemon) has a budget of its
/// own, so size the server for their sum. See `docs/server/database.md`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct PostgresConnectionsConfig {
    /// Most server connections the guest holds at once, every pool and
    /// reserve included (default 20).
    pub max: u32,
    /// Size of the library pool, at least 1 (default 10).
    pub library: u32,
    /// Most connections one plugin database binding's pool holds, at least 1
    /// (default 2).
    pub per_binding: u32,
    /// Connections set aside for creating and dropping binding databases and
    /// staging restores (default 2).
    pub maintenance: u32,
    /// Connections set aside for the notification listener that wakes
    /// this node's workers when another host commits; 0 turns cross-host
    /// wake-ups off and leaves the one-minute safety sweep. Left out, it is
    /// 1 when that still leaves bindings at least `per_binding`
    /// connections and 0 otherwise ([`Self::listener`]), so a budget sized
    /// before the listener existed keeps its binding room.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listener: Option<u32>,
    /// Seconds an idle connection is kept before it is closed; `0` keeps idle
    /// connections open (default 300).
    pub idle_timeout_secs: u64,
    /// Seconds a caller waits for a connection or for room in the budget
    /// before it fails, at least 1 (default 30).
    pub acquire_timeout_secs: u64,
}

impl Default for PostgresConnectionsConfig {
    fn default() -> Self {
        Self {
            max: 20,
            library: 10,
            per_binding: 2,
            maintenance: 2,
            listener: None,
            idle_timeout_secs: 300,
            acquire_timeout_secs: 30,
        }
    }
}

impl PostgresConnectionsConfig {
    /// True when every field holds its default (left out when serialized).
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The listener reserve in effect: `listener` when set, otherwise 1
    /// when `max` still leaves bindings `per_binding` connections after
    /// the library, maintenance and that listener, and 0 when it does not.
    #[must_use]
    pub fn listener(&self) -> u32 {
        self.listener.unwrap_or_else(|| {
            let left = u64::from(self.max)
                .saturating_sub(u64::from(self.library))
                .saturating_sub(u64::from(self.maintenance));
            u32::from(left > u64::from(self.per_binding))
        })
    }

    /// Checks that the budget can be honoured.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Invalid`] when `library` or `per_binding` is
    /// 0 (every pool needs a connection to run batches on), `acquire_timeout_secs` is
    /// 0, or `library + maintenance + listener` exceeds `max`.
    pub fn validate(&self) -> Result<()> {
        let invalid = |what: String| {
            Err(ConfigError::Invalid(format!(
                "[database.postgres.connections] {what}"
            )))
        };
        if self.library < 1 {
            return invalid("library must be at least 1".into());
        }
        if self.per_binding < 1 {
            return invalid("per_binding must be at least 1".into());
        }
        if self.acquire_timeout_secs == 0 {
            return invalid("acquire_timeout_secs must be at least 1".into());
        }
        let fixed =
            u64::from(self.library) + u64::from(self.maintenance) + u64::from(self.listener());
        if fixed > u64::from(self.max) {
            return invalid(format!(
                "library + maintenance + listener ({fixed}) exceeds max ({})",
                self.max
            ));
        }
        Ok(())
    }
}

/// The PostgreSQL URL a verified running adapter was opened with. Its
/// last in-memory copy is zeroized and its debug representation is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectedPostgresUrl(std::sync::Arc<zeroize::Zeroizing<String>>);

impl ConnectedPostgresUrl {
    /// Retains the already-resolved URL for this adapter and its bindings.
    pub fn new(url: zeroize::Zeroizing<String>) -> Self {
        Self(std::sync::Arc::new(url))
    }

    /// The exact URL to pass to a trusted PostgreSQL adapter.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for ConnectedPostgresUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// The longest certificate file `sslrootcert` may name, in bytes.
const MAX_ROOT_CERT_FILE_BYTES: u64 = 1024 * 1024;

/// The most PEM text the certificates of one `sslrootcert` file may take,
/// in bytes. The URL carries them, and a shared branch receives and seals
/// that URL whole.
const MAX_ROOT_CERT_PEM_BYTES: usize = 24 * 1024;

/// Replaces a file named by the URL's `sslrootcert` with the certificates
/// it holds, as PEM text in the same parameter.
///
/// The database guest is jailed and cannot read the operator's files, and a
/// shared branch gets the URL without them. Only `CERTIFICATE` blocks are
/// taken, so a private key in the same file, or a wrong path, never leaves
/// the host.
///
/// # Arguments
///
/// * `url` - The configured URL.
/// * `base` - Folder a relative path is read from; `None` for the working
///   directory.
///
/// # Returns
///
/// The URL as given when it names no file (no `sslrootcert`, `system`, PEM
/// text already, or text that is not a URL, which the adapter refuses).
///
/// # Errors
///
/// [`ConfigError::Invalid`] when the file cannot be read, holds no
/// certificate or holds too many. The message names the file, never the URL.
pub fn inline_postgres_root_cert(url: &str, base: Option<&Path>) -> Result<String> {
    let is_root_cert = |key: &str| matches!(key, "sslrootcert" | "ssl-root-cert" | "ssl-ca");
    let Ok(mut parsed) = url::Url::parse(url) else {
        return Ok(url.to_string());
    };
    let named = parsed
        .query_pairs()
        .filter(|(key, _)| is_root_cert(key))
        .last()
        .map(|(_, value)| value.into_owned());
    let path = match named {
        Some(value) if value != "system" && !value.trim_start().starts_with("-----BEGIN") => {
            PathBuf::from(value)
        }
        _ => return Ok(url.to_string()),
    };
    let path = match base {
        Some(base) => base.join(path),
        None => path,
    };
    let invalid = |what: String| {
        ConfigError::Invalid(format!("postgres sslrootcert {}: {what}", path.display()))
    };
    let mut text = String::new();
    std::fs::File::open(&path)
        .and_then(|file| {
            file.take(MAX_ROOT_CERT_FILE_BYTES)
                .read_to_string(&mut text)
        })
        .map_err(|err| invalid(err.to_string()))?;
    let pem = certificate_blocks(&text);
    if pem.is_empty() {
        return Err(invalid("the file holds no PEM certificate".into()));
    }
    if pem.len() > MAX_ROOT_CERT_PEM_BYTES {
        return Err(invalid(format!(
            "the certificates take more than {MAX_ROOT_CERT_PEM_BYTES} bytes; keep only the \
             authorities that sign your server's certificate"
        )));
    }
    let rest: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| !is_root_cert(key))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    parsed
        .query_pairs_mut()
        .clear()
        .extend_pairs(&rest)
        .append_pair("sslrootcert", &pem);
    Ok(parsed.into())
}

/// The `CERTIFICATE` blocks of PEM text, without anything between them.
fn certificate_blocks(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    // The block being read. It joins `out` only once it is whole, so a
    // cut-off one never brings along what follows it, such as a key.
    let mut block = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("-----BEGIN ") {
            inside = line == "-----BEGIN CERTIFICATE-----";
            block.clear();
        }
        if inside {
            block.push_str(line);
            block.push('\n');
        }
        if inside && line == "-----END CERTIFICATE-----" {
            out.push_str(&block);
            inside = false;
        }
    }
    out
}

/// Resolve the Postgres connection URL from config (env already applied).
///
/// A running verified adapter uses its pinned connection URL. For freshly
/// loaded settings, `url_file` takes precedence over `url`. A certificate
/// file the URL names in `sslrootcert` (a relative path is under the files
/// folder) is read here and returned inside the URL.
///
/// # Errors
///
/// Returns an error, without the URL, when none is configured, or when
/// `url_file` or the `sslrootcert` file cannot be read.
pub fn resolve_postgres_url(config: &crate::Config) -> Result<String> {
    if let Some(url) = &config.connected_postgres_url {
        return Ok(url.as_str().to_owned());
    }
    let files_dir = config.paths.as_ref().map(|paths| paths.files_dir.as_path());
    if let Some(path) = &config.database.postgres.url_file {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            ConfigError::Invalid(format!("reading postgres url_file {}: {e}", path.display()))
        })?;
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return inline_postgres_root_cert(trimmed, files_dir);
        }
        return Err(ConfigError::Invalid(format!(
            "postgres url_file {} is empty",
            path.display()
        )));
    }
    if let Some(url) = &config.database.postgres.url {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            return inline_postgres_root_cert(trimmed, files_dir);
        }
    }
    if config.database.postgres.stored_credential {
        return Err(ConfigError::Invalid(
            "the Postgres URL is kept in database.credential; read it through \
             bookclerk_library::database_credential::resolve_postgres_url"
                .into(),
        ));
    }
    Err(ConfigError::Invalid(
        "Postgres URL not configured — set [database.postgres].url, \
         [database.postgres].url_file, BOOKCLERK_DATABASE_POSTGRES_URL, \
         or BOOKCLERK_DATABASE_POSTGRES_URL_FILE (see docs/server/database.md)"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_sqlite() {
        let db = DatabaseConfig::default();
        assert_eq!(db.active_plugin().unwrap(), DatabasePluginKind::Sqlite);
        assert!(db.validate().is_ok());
    }

    #[test]
    fn retired_d1_id_is_refused_with_a_way_off() {
        let db = DatabaseConfig {
            plugin: "d1".into(),
            ..Default::default()
        };
        let err = db.validate().unwrap_err().to_string();
        assert!(
            err.contains("no longer a supported library database"),
            "{err}"
        );
    }

    #[test]
    fn postgres_plugin_parses_aliases() {
        assert_eq!(
            DatabasePluginKind::parse("postgres"),
            Some(DatabasePluginKind::Postgres)
        );
        assert_eq!(
            DatabasePluginKind::parse("postgresql"),
            Some(DatabasePluginKind::Postgres)
        );
        assert_eq!(
            DatabasePluginKind::parse("pg"),
            Some(DatabasePluginKind::Postgres)
        );
        assert_eq!(
            DatabasePluginKind::parse("POSTGRES"),
            Some(DatabasePluginKind::Postgres)
        );
        assert!(
            DatabasePluginKind::parse("platform:bookclerk/sqlite#sqlite").is_none(),
            "PluginKey fragments must not select a first-party kind"
        );
        assert!(DatabasePluginKind::parse("platform:bookclerk/postgres#postgres").is_none());
        assert!(DatabasePluginKind::parse("d1").is_none());
        assert!(
            DatabasePluginKind::parse("cargo:https://evil.example#something#postgres").is_none()
        );
        assert!(DatabasePluginKind::parse("platform:bookclerk/echo#echo").is_none());
    }

    #[test]
    fn postgres_connections_parse_from_their_own_table() {
        let db: DatabaseConfig = toml::from_str(
            r#"
            plugin = "postgres"
            [postgres]
            url = "postgres://u@h/db"
            [postgres.connections]
            max = 10
            library = 6
            per_binding = 2
            maintenance = 1
            listener = 1
            idle_timeout_secs = 60
            acquire_timeout_secs = 5
            "#,
        )
        .unwrap();
        let c = db.postgres.connections;
        assert_eq!((c.max, c.library, c.per_binding), (10, 6, 2));
        assert_eq!((c.maintenance, c.listener), (1, Some(1)));
        assert_eq!((c.idle_timeout_secs, c.acquire_timeout_secs), (60, 5));
        db.validate().unwrap();

        let defaults: DatabasePostgresConfig =
            toml::from_str("url = \"postgres://u@h/db\"").unwrap();
        assert!(defaults.connections.is_default());
        let written = toml::to_string(&defaults).unwrap();
        assert!(!written.contains("connections"), "{written}");

        let typo = toml::from_str::<DatabasePostgresConfig>("[connections]\nlibary = 3");
        assert!(typo.is_err(), "a misspelled budget key must not be ignored");
    }

    #[test]
    fn postgres_connections_reject_budgets_they_cannot_honour() {
        let with = |connections: PostgresConnectionsConfig| DatabaseConfig {
            plugin: "postgres".into(),
            postgres: DatabasePostgresConfig {
                url: Some("postgres://u@h/db".into()),
                connections,
                ..Default::default()
            },
            ..Default::default()
        };
        let base = PostgresConnectionsConfig::default();
        for (bad, needle) in [
            (
                PostgresConnectionsConfig { library: 0, ..base },
                "library must",
            ),
            (
                PostgresConnectionsConfig {
                    per_binding: 0,
                    ..base
                },
                "per_binding",
            ),
            (
                PostgresConnectionsConfig {
                    acquire_timeout_secs: 0,
                    ..base
                },
                "acquire_timeout_secs",
            ),
            (
                PostgresConnectionsConfig {
                    max: 12,
                    listener: Some(1),
                    ..base
                },
                "(13) exceeds max (12)",
            ),
        ] {
            let err = with(bad).validate().unwrap_err().to_string();
            assert!(err.contains(needle), "{err}");
        }
        let smallest = PostgresConnectionsConfig {
            max: 2,
            library: 2,
            maintenance: 0,
            listener: Some(0),
            ..base
        };
        with(smallest).validate().unwrap();
    }

    /// Left out, the listener takes a connection only when bindings keep
    /// `per_binding` of them, so budgets sized before it still validate
    /// and keep their binding room; set, it is used as written.
    #[test]
    fn the_default_listener_takes_a_connection_only_when_bindings_keep_room() {
        let base = PostgresConnectionsConfig::default();
        assert_eq!(base.listener(), 1);
        for (max, library, maintenance, listener) in [
            (2, 1, 0, 0),
            (1, 1, 0, 0),
            (12, 10, 2, 0),
            (14, 10, 2, 0),
            (15, 10, 2, 1),
        ] {
            let c = PostgresConnectionsConfig {
                max,
                library,
                maintenance,
                ..base
            };
            assert_eq!(c.listener(), listener, "{c:?}");
            c.validate().unwrap();
        }
        let explicit = PostgresConnectionsConfig {
            max: 2,
            library: 1,
            maintenance: 0,
            listener: Some(1),
            ..base
        };
        assert_eq!(explicit.listener(), 1);
        explicit.validate().unwrap();
    }

    #[test]
    fn postgres_requires_url_or_url_file() {
        let db = DatabaseConfig {
            plugin: "postgres".into(),
            ..Default::default()
        };
        let err = db.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("url") || msg.contains("postgres"),
            "expected url error, got: {msg}"
        );

        let keyed = DatabaseConfig {
            plugin: "platform:bookclerk/bookclerk-plugin-database-postgres".into(),
            ..Default::default()
        };
        assert!(
            keyed.validate().is_ok(),
            "config crate must not treat PluginKey occupancy as first-party postgres"
        );
        assert!(keyed.active_plugin().is_err());
    }

    #[test]
    fn postgres_valid_with_url() {
        let mut db = DatabaseConfig {
            plugin: "postgres".into(),
            ..Default::default()
        };
        db.postgres.url = Some("postgres://user:pass@localhost/db".into());
        assert!(db.validate().is_ok());
    }

    /// Two certificates and a private key, with text between them.
    const BUNDLE: &str = "# notes\n-----BEGIN CERTIFICATE-----\nQUE+/w==\n\
        -----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\nU0VDUkVU\n\
        -----END PRIVATE KEY-----\n-----BEGIN CERTIFICATE-----\r\nQkI=\r\n\
        -----END CERTIFICATE-----\n";

    /// The last `sslrootcert` of `url`.
    fn root_cert(url: &str) -> Option<String> {
        url::Url::parse(url)
            .unwrap()
            .query_pairs()
            .filter(|(key, _)| key == "sslrootcert")
            .last()
            .map(|(_, value)| value.into_owned())
    }

    #[test]
    fn a_root_certificate_file_travels_inside_the_url_without_its_private_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ca.pem"), BUNDLE).unwrap();
        let absolute = dir.path().join("ca.pem");
        for named in ["ca.pem", absolute.to_str().unwrap()] {
            let url = format!("postgres://u:p%40@db/lib?application_name=x&sslrootcert={named}");
            let out = inline_postgres_root_cert(&url, Some(dir.path())).unwrap();
            assert_eq!(
                root_cert(&out).unwrap(),
                "-----BEGIN CERTIFICATE-----\nQUE+/w==\n-----END CERTIFICATE-----\n\
                 -----BEGIN CERTIFICATE-----\nQkI=\n-----END CERTIFICATE-----\n"
            );
            assert!(out.starts_with("postgres://u:p%40@db/lib?application_name=x&"));
            // A shared branch stores the URL, which must hold no whitespace.
            assert!(!out.contains(char::is_whitespace), "{out}");
            // Reading the result again changes nothing.
            assert_eq!(inline_postgres_root_cert(&out, None).unwrap(), out);
        }
        let mut config = crate::Config {
            paths: Some(crate::Paths::from_files_dir(dir.path().to_path_buf())),
            ..crate::Config::default()
        };
        config.database.postgres.url = Some("postgres://u@db/lib?sslrootcert=ca.pem".into());
        assert!(root_cert(&resolve_postgres_url(&config).unwrap())
            .unwrap()
            .starts_with("-----BEGIN"));
    }

    #[test]
    fn an_unusable_root_certificate_file_is_refused_without_the_url() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write(
            "key.pem",
            "-----BEGIN PRIVATE KEY-----\nU0VDUkVU\n-----END PRIVATE KEY-----\n",
        );
        write("cut.pem", "-----BEGIN CERTIFICATE-----\nQUE=\n");
        write(
            "merged.pem",
            "-----BEGIN CERTIFICATE-----\nQUE=\n-----BEGIN PRIVATE KEY-----\nU0VDUkVU\n\
             -----END PRIVATE KEY-----\n-----END CERTIFICATE-----\n",
        );
        write("huge.pem", &BUNDLE.repeat(1000));
        for (name, why) in [
            ("missing.pem", "missing.pem"),
            ("key.pem", "no PEM certificate"),
            ("cut.pem", "no PEM certificate"),
            ("merged.pem", "no PEM certificate"),
            ("huge.pem", "keep only the authorities"),
        ] {
            let url = format!("postgres://u:hunter2@db/lib?sslrootcert={name}");
            let err = inline_postgres_root_cert(&url, Some(dir.path()))
                .unwrap_err()
                .to_string();
            assert!(err.contains(why), "{err}");
            assert!(
                !err.contains("hunter2") && !err.contains("U0VDUkVU"),
                "{err}"
            );
        }
    }

    #[test]
    fn a_url_that_names_no_certificate_file_is_left_alone() {
        for url in [
            "postgres://u:p@db/lib",
            "postgres://u:p@db/lib?sslmode=require&sslrootcert=system",
            "not a url",
        ] {
            assert_eq!(inline_postgres_root_cert(url, None).unwrap(), url);
        }
    }

    #[test]
    fn a_runtime_postgres_url_survives_same_path_replacement_without_serialization() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("url");
        let original = "postgres://original:private-a@localhost/a";
        let replacement = "postgres://replacement:private-b@localhost/b";
        std::fs::write(&file, original).unwrap();
        let mut disk = crate::Config::default();
        disk.database.postgres.url_file = Some(file.clone());
        let mut live = disk.clone();
        live.connected_postgres_url = Some(ConnectedPostgresUrl::new(zeroize::Zeroizing::new(
            resolve_postgres_url(&disk).unwrap(),
        )));
        std::fs::write(&file, replacement).unwrap();
        assert!(resolve_postgres_url(&live).unwrap() == original);
        assert!(resolve_postgres_url(&disk).unwrap() == replacement);
        let serialized = toml::to_string(&live).unwrap();
        for rendered in [&serialized, &format!("{live:?}")] {
            assert!(!rendered.contains("private-a") && !rendered.contains("private-b"));
        }
        let fresh: crate::Config = toml::from_str(&serialized).unwrap();
        assert!(fresh.connected_postgres_url.is_none());
        assert!(resolve_postgres_url(&fresh).unwrap() == replacement);
    }

    #[test]
    fn postgres_valid_with_url_file() {
        let mut db = DatabaseConfig {
            plugin: "postgres".into(),
            ..Default::default()
        };
        db.postgres.url_file = Some(PathBuf::from("/run/secrets/db_url"));
        assert!(db.validate().is_ok());
    }

    #[test]
    fn third_party_plugin_id_validates_and_keeps_its_table() {
        let toml_text = r#"
plugin = "custom-db"

[custom-db]
url = "custom://host/db"
pool_size = 4
"#;
        let db: DatabaseConfig = toml::from_str(toml_text).expect("parse");
        assert!(db.active_plugin().is_err(), "not a first-party id");
        assert!(db.validate().is_ok(), "third-party ids validate");
        let table = db.plugin_table("custom-db").expect("granted table");
        assert_eq!(
            table.get("url").and_then(|v| v.as_str()),
            Some("custom://host/db")
        );
        assert_eq!(
            table.get("pool_size").and_then(toml::Value::as_integer),
            Some(4)
        );
        // First-party tables stay on their typed fields, not in `plugins`.
        assert!(db.plugin_table("sqlite").is_none());
    }

    #[test]
    fn postgres_as_str() {
        assert_eq!(DatabasePluginKind::Postgres.as_str(), "postgres");
    }
}
