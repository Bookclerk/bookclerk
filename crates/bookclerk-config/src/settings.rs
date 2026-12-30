//! Application settings loaded from TOML with environment overrides.
//!
//! # Audience
//!
//! Host binaries and crates that load [`Config`]. Guest plugins receive opaque
//! tables in their spawn config and do not parse this module.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ConfigError, Result};
use crate::naming_profile::NamingProfile;
use crate::output::OutputConfig;
use crate::paths::{resolve_config_path, resolve_files_dir, Paths};
use crate::pipeline_opts::{ChapterJsonMode, OutputFormat};
use crate::plugins::IntegrationsConfig;

/// Top-level Bookclerk configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Config {
    /// Filesystem layout (resolved at load time; not always present in TOML).
    #[serde(skip)]
    pub paths: Option<Paths>,

    /// Library / scan / acquire behaviour (`[library]`).
    pub library: LibraryConfig,
    /// Library database backend plugin (`[database]`).
    #[serde(default)]
    pub database: crate::database::DatabaseConfig,
    /// Acquire packaging (`[output]`). After control-plane enrollment every
    /// field except the host-local `in_progress` is overlaid from the
    /// `core.output` database document; the TOML table only seeds it once.
    pub output: OutputConfig,
    /// HTTP control-plane / tray settings (`[daemon]`).
    pub daemon: DaemonConfig,
    /// Master-key wrapping passphrase (`[auth]`).
    pub auth: AuthConfig,
    /// Connect-portal settings (`[integrations]`). Not diagnostics.
    pub integrations: IntegrationsConfig,
    /// Discovery / recommendations / request queue (`[discovery]`).
    #[serde(default)]
    pub discovery: DiscoveryConfig,
    /// Opt-in crash / error-burst report upload (`[diagnostics]`).
    #[serde(default)]
    pub diagnostics: DiagnosticsConfig,
    /// Media decode / encode worker pool (`[media]`).
    #[serde(default)]
    pub media: crate::MediaConfig,
    /// Durable job queue (`[jobs]`).
    #[serde(default)]
    pub jobs: crate::JobsConfig,
    /// Durable domain-event outbox (`[events]`).
    #[serde(default)]
    pub events: crate::EventsConfig,
    /// How external plugin guests are run (`[plugins]`).
    #[serde(default)]
    pub plugins: crate::PluginsConfig,
    /// Upload limits on this node (`[uploads]`).
    #[serde(default)]
    pub uploads: crate::UploadsConfig,
    /// Revision of the DB-authoritative `[events]` document after overlay.
    ///
    /// Absent until control-plane bootstrap or reconcile loads `core.events`.
    /// Not serialized to `config.toml`. Compared only with
    /// [`Self::events_authority`].
    #[serde(skip)]
    pub events_revision: Option<i64>,
    /// Library id that produced [`Self::events_revision`].
    ///
    /// A revision from another library is not newer or older; a database swap
    /// replaces this authority explicitly. Not serialized to `config.toml`.
    #[serde(skip)]
    pub events_authority: Option<String>,
    /// Revision of the DB-authoritative `[output]` document (`core.output`)
    /// after overlay. Absent until control-plane bootstrap or reconcile loads
    /// it; compared only with [`Self::output_authority`]. Not serialized.
    #[serde(skip)]
    pub output_revision: Option<i64>,
    /// Library id that produced [`Self::output_revision`]. Not serialized.
    #[serde(skip)]
    pub output_authority: Option<String>,
    /// The environment's auth password, resolved once by [`Self::load`] so
    /// a secret file changing mid-run can't change it. Not serialized.
    #[serde(skip)]
    pub env_auth_password: crate::EnvAuthPassword,
    /// Exact connection selected by the running first-party Postgres adapter.
    /// Runtime clones (including plugin restarts) keep it. Disk reads and
    /// serialized settings contain only the operator's configured source.
    #[serde(skip)]
    pub connected_postgres_url: Option<crate::ConnectedPostgresUrl>,
}

/// Auth encryption settings (`[auth]` section).
///
/// Bookclerk always encrypts credentials via the process DEK (`master.key`).
/// Set `BOOKCLERK_AUTH_PASSWORD` or `BOOKCLERK_AUTH_PASSWORD_FILE` (preferred)
/// or `[auth].password` to wrap the
/// DEK with a passphrase at rest (`BCK1` → `BCK2`). A later password can be
/// applied via CLI (`config master-key wrap`) or daemon config reload — no GUI
/// in this surface.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AuthConfig {
    /// Optional passphrase wrapping `master.key`. Prefer `BOOKCLERK_AUTH_PASSWORD`
    /// env (wins when both are set). Registered for log redaction on load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Where this install keeps the library's data-encryption key
    /// (`[auth].key_store`). Unset means the host's default: the OS keychain
    /// for the desktop app, the `master.key` file for the daemon and CLI.
    /// Set to `keychain`, it is required: a keychain that can't be reached
    /// is an error rather than a fallback to the file. `systemd-creds`
    /// always falls back to the file when the key can't be sealed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_store: Option<KeyStoreKind>,
    /// Optional upstream OIDC/OAuth identity broker (`[auth.oidc]`).
    #[serde(default, skip_serializing_if = "crate::OidcBrokerConfig::is_unset")]
    pub oidc: crate::OidcBrokerConfig,
}

/// Where an install keeps the library's data-encryption key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyStoreKind {
    /// `{files_dir}/master.key` holds the key itself (`BCK1`, or `BCK2`
    /// under the auth password).
    File,
    /// The OS keychain (Keychain Services, Credential Manager or Secret
    /// Service) holds the key; `master.key` only names the item (`BCK3`).
    Keychain,
    /// `systemd-creds` seals the key to this machine (its TPM where there
    /// is one) and the daemon's user, or the service unit hands it in;
    /// `master.key` only names the item (`BCK4`). For headless Linux.
    SystemdCreds,
}

impl KeyStoreKind {
    /// The setting's spelling: `file`, `keychain` or `systemd-creds`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Keychain => "keychain",
            Self::SystemdCreds => "systemd-creds",
        }
    }
}

impl std::str::FromStr for KeyStoreKind {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.trim() {
            "file" => Ok(Self::File),
            "keychain" => Ok(Self::Keychain),
            "systemd-creds" => Ok(Self::SystemdCreds),
            other => Err(format!(
                "unknown key store `{other}` (expected `file`, `keychain` or `systemd-creds`)"
            )),
        }
    }
}

/// Default for [`LibraryConfig::upgrade_daily_limit`].
pub const DEFAULT_UPGRADE_DAILY_LIMIT: u32 = 5;

/// Highest [`LibraryConfig::upgrade_daily_limit`] the settings accept.
pub const MAX_UPGRADE_DAILY_LIMIT: u32 = 100;

/// Library / scan related settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LibraryConfig {
    /// Automatically acquire newly scanned titles (daemon).
    pub auto_acquire: bool,
    /// Scan interval in minutes for `bookclerkd` (0 = disabled).
    pub scan_interval_minutes: u64,
    /// Import podcast episodes during scan (`ImportEpisodes`).
    pub import_episodes: bool,
    /// Import membership titles (Audible Plus) during scan
    /// (`ImportPlusTitles`; default on). A title the store no longer lets the
    /// account play stays in the library, marked ended, and is not acquired.
    pub import_plus_titles: bool,
    /// Acquire podcast episodes (`DownloadEpisodes`; distinct from `ImportEpisodes`).
    pub download_episodes: bool,
    /// Save podcast episodes into the parent show's folder (`SavePodcastsToParentFolder`).
    pub save_podcasts_to_parent_folder: bool,
    /// After scan, match non-Audible rows (e.g. Libro.fm) to Audible ASINs via the public
    /// Audible catalog and the deployed metadata providers (the Audnexus plugin).
    pub enrich_from_audible: bool,
    /// Minimum match confidence (0–100) to accept an Audible ASIN enrichment.
    /// Uses AudioBookshelf-style duration/title/author scoring (default 90).
    pub enrich_min_confidence: u8,
    /// When matching storage to the library, relocate matched audio (and
    /// accompanying sidecars) onto the configured naming-profile layout.
    /// Default false — match in place without moving files.
    pub fix_storage_layout: bool,
    /// Once a day, ask each store that answers quality offers whether an
    /// account would now download a better file than the one the library
    /// holds, and download it again when it would (`bookclerkd`). Off by
    /// default.
    pub upgrade_quality: bool,
    /// Most quality upgrades queued per store account per day (at least
    /// 1); each download also waits for the account's pace.
    pub upgrade_daily_limit: u32,
}

/// Default `discovery.pool_max_listings`: about 300 MB of listings with
/// their full descriptions.
pub const DEFAULT_POOL_MAX_LISTINGS: u64 = 100_000;

/// Least `discovery.pool_max_listings`, so one Discover fetch never prunes
/// what it just stored.
pub const MIN_POOL_MAX_LISTINGS: u64 = 1_000;

/// Default `discovery.catalog_fill_daily_calls`: listing calls the
/// catalog fill job makes to one store in one UTC day.
pub const DEFAULT_CATALOG_FILL_DAILY_CALLS: u32 = 500;

/// Discovery / recommendations / embeddings settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DiscoveryConfig {
    /// Reserved for a future WorldCat provider (requires API key).
    pub worldcat_enabled: bool,
    /// Expand recommendations from storefront catalogs (unowned titles).
    pub storefront_candidates: bool,
    /// Max local taste seeds used for storefront expansion.
    pub storefront_seed_limit: usize,
    /// Cap remote storefront HTTP calls per recommend run.
    pub storefront_max_remote_calls: usize,
    /// When true, drop GraphicAudio Magento series-set SKUs from candidates.
    /// Default false — series sets are included.
    pub exclude_graphicaudio_series_sets: bool,
    /// How often `bookclerkd` syncs ABS listening progress (0 = disabled).
    pub listen_sync_interval_minutes: u64,
    /// Default number of titles returned by a recommendations run (default 20).
    pub recommend_limit: usize,
    /// How many store listings the shared listing pool keeps before the
    /// longest-unseen ones nothing refers to are deleted (default 100,000;
    /// at least 1,000).
    pub pool_max_listings: u64,
    /// Listing calls the catalog fill job makes to one store in one UTC day
    /// (default 500; 0 turns catalog fill off).
    pub catalog_fill_daily_calls: u32,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            worldcat_enabled: false,
            storefront_candidates: true,
            storefront_seed_limit: 8,
            storefront_max_remote_calls: 32,
            exclude_graphicaudio_series_sets: false,
            listen_sync_interval_minutes: 60,
            recommend_limit: 20,
            pool_max_listings: DEFAULT_POOL_MAX_LISTINGS,
            catalog_fill_daily_calls: DEFAULT_CATALOG_FILL_DAILY_CALLS,
        }
    }
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self {
            auto_acquire: false,
            scan_interval_minutes: 60,
            import_episodes: true,
            import_plus_titles: true,
            download_episodes: true,
            save_podcasts_to_parent_folder: false,
            enrich_from_audible: true,
            enrich_min_confidence: 90,
            fix_storage_layout: false,
            upgrade_quality: false,
            upgrade_daily_limit: DEFAULT_UPGRADE_DAILY_LIMIT,
        }
    }
}

/// Audible download bitrate tier (`high` / `normal` in TOML).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioQuality {
    /// Highest offered bitrate for the title (default).
    #[default]
    High,
    /// Standard / lower bitrate when the store offers a choice.
    Normal,
}

/// Daemon / HTTP control plane settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DaemonConfig {
    /// Bind addresses for the HTTP control plane (string or array in TOML).
    ///
    /// Default binds both IPv4 and IPv6 loopback on port 8787.
    pub listen: crate::ListenAddrs,
    /// Emit JSON logs on stderr when true (journald sink is always structured).
    pub json_logs: bool,
    /// When true, `bookclerkd` starts an in-process system tray in a graphical
    /// session (opens the web UI in the system browser).
    ///
    /// Headless hosts (no `DISPLAY`/`WAYLAND_DISPLAY`, no session bus) skip the
    /// tray. Override with `BOOKCLERK_NO_TRAY=1` or `BOOKCLERK_DAEMON_TRAY=0`.
    pub tray: bool,
    /// Operator authentication for the HTTP API / GUI.
    pub auth: DaemonAuthConfig,
    /// Peer addresses trusted to set `X-Forwarded-For` / `Forwarded` (CIDR or IP).
    ///
    /// Empty (default): always use the direct TCP peer — safe behind no proxy.
    /// When the peer matches an entry, login throttling uses the rightmost
    /// `X-Forwarded-For` address that is not itself a match, because anything
    /// left of it came from the client.
    ///
    /// In `[daemon.node_api] mode = "proxy"`, a matching peer is also the only
    /// one whose `X-Forwarded-Proto` the node API believes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_proxies: Vec<String>,
    /// Transport policy for the branch-node API (`[daemon.node_api]`).
    /// Bootstrap configuration, like [`Self::listen`].
    #[serde(default, skip_serializing_if = "NodeApiConfig::is_default")]
    pub node_api: NodeApiConfig,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            listen: crate::ListenAddrs::default(),
            json_logs: true,
            tray: true,
            auth: DaemonAuthConfig::default(),
            trusted_proxies: Vec::new(),
            node_api: NodeApiConfig::default(),
        }
    }
}

/// How branch nodes may reach the node API (`[daemon.node_api] mode`).
///
/// Plain HTTP is accepted only on loopback, in every mode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeApiMode {
    /// Loopback connections only (the default).
    #[default]
    Loopback,
    /// A TLS-terminating reverse proxy listed in `daemon.trusted_proxies`.
    Proxy,
    /// The built-in TLS listener with an ACME (Let's Encrypt) certificate.
    Acme,
    /// The built-in TLS listener with a self-signed certificate whose SPKI
    /// pin travels in enrollment links.
    SelfSigned,
    /// The library's active relay ingress plugin carries public traffic
    /// through its `ORIGIN` binding; branches verify the relay's edge
    /// certificate against the webpki roots.
    Tunnel,
}

impl NodeApiMode {
    /// Stable TOML spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::Proxy => "proxy",
            Self::Acme => "acme",
            Self::SelfSigned => "self_signed",
            Self::Tunnel => "tunnel",
        }
    }
}

/// `[daemon.node_api]`: transport policy for branch nodes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct NodeApiConfig {
    /// Which connections may reach the node API.
    pub mode: NodeApiMode,
    /// ACME account contact (`mailto:ops@example.com`). Required for `acme`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_contact: Option<String>,
    /// Address of the built-in TLS listener (`0.0.0.0:8443`). Required for
    /// `acme` and `self_signed`. ACME's TLS-ALPN-01 challenge reaches it on
    /// port 443 of the public origin's host, so forward 443 here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_listen: Option<String>,
    /// ACME directory URL. Defaults to Let's Encrypt production
    /// ([`LETS_ENCRYPT_DIRECTORY`]); set it for staging or a private ACME CA.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_directory: Option<String>,
    /// PEM file of extra root certificates trusted for the ACME directory's
    /// own HTTPS (a private ACME CA). The webpki roots are always trusted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_directory_ca: Option<String>,
}

/// Let's Encrypt's production ACME directory.
pub const LETS_ENCRYPT_DIRECTORY: &str = "https://acme-v02.api.letsencrypt.org/directory";

/// True when `directory` is a Let's Encrypt directory (production or
/// staging), which only certifies registrable, dotted DNS names.
fn is_public_acme(directory: &str) -> bool {
    let host = directory
        .strip_prefix("https://")
        .unwrap_or(directory)
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "letsencrypt.org" || host.ends_with(".letsencrypt.org")
}

/// Directory under `$BOOKCLERK_FILES_DIR` holding the ACME account and
/// certificate cache (mode 0700 on Unix).
pub const NODE_API_ACME_DIR: &str = "acme";

/// Directory under `$BOOKCLERK_FILES_DIR` holding the self-signed node API
/// certificate, its key, and its SPKI pin (mode 0700 on Unix).
pub const NODE_API_SELF_SIGNED_DIR: &str = "node-api/self-signed";

/// File in [`NODE_API_SELF_SIGNED_DIR`] holding the SPKI pin
/// (base64url SHA-256 of the certificate's SubjectPublicKeyInfo).
pub const NODE_API_SPKI_PIN_FILE: &str = "spki-pin";

/// The SPKI pin of the daemon's self-signed node API certificate, once the
/// daemon has generated it. Enrollment links carry it in
/// `[daemon.node_api] mode = "self_signed"`.
#[must_use]
pub fn read_node_api_spki_pin(files_dir: &std::path::Path) -> Option<String> {
    let path = files_dir
        .join(NODE_API_SELF_SIGNED_DIR)
        .join(NODE_API_SPKI_PIN_FILE);
    let pin = std::fs::read_to_string(path).ok()?;
    let pin = pin.trim();
    // base64url of 32 bytes, no padding.
    (pin.len() == 43
        && pin
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| pin.to_string())
}

/// Host of an `https://host[:port]` origin, without brackets or port.
fn origin_host(origin: &str) -> Option<&str> {
    let rest = origin.trim().strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split_once(']').map(|(host, _)| host);
    }
    Some(authority.split(':').next().unwrap_or(authority))
}

impl NodeApiConfig {
    /// True for the default table (skipped when writing `config.toml`).
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Checks that the mode has what it needs. An invalid table makes the
    /// node API refuse every connection.
    ///
    /// # Errors
    ///
    /// Returns a description of the first missing or invalid setting.
    pub fn validate(
        &self,
        trusted_proxies: &[String],
        public_origin: Option<&str>,
    ) -> std::result::Result<(), String> {
        let https_origin = public_origin
            .map(str::trim)
            .is_some_and(|origin| origin.starts_with("https://") && origin.len() > 8);
        let tls_listen = || match self.tls_listen.as_deref().map(str::trim) {
            Some(addr) if addr.parse::<std::net::SocketAddr>().is_ok() => Ok(()),
            Some(_) => Err("daemon.node_api.tls_listen must be an ip:port address".to_string()),
            None => Err(format!(
                "daemon.node_api.mode = \"{}\" needs daemon.node_api.tls_listen",
                self.mode.as_str()
            )),
        };
        match self.mode {
            // The relay plugin reports the public origin; no listener or
            // proxy to configure here.
            NodeApiMode::Loopback | NodeApiMode::Tunnel => Ok(()),
            NodeApiMode::Proxy => {
                if trusted_proxies.iter().all(|entry| entry.trim().is_empty()) {
                    return Err(
                        "daemon.node_api.mode = \"proxy\" needs daemon.trusted_proxies".into(),
                    );
                }
                if !https_origin {
                    return Err("daemon.node_api.mode = \"proxy\" needs an https \
                         integrations.public_origin"
                        .into());
                }
                Ok(())
            }
            NodeApiMode::Acme => {
                let contact = self.acme_contact.as_deref().map(str::trim).unwrap_or("");
                if !contact.starts_with("mailto:") || contact.len() <= "mailto:".len() {
                    return Err("daemon.node_api.mode = \"acme\" needs \
                         daemon.node_api.acme_contact (mailto:…)"
                        .into());
                }
                if !https_origin {
                    return Err("daemon.node_api.mode = \"acme\" needs an https \
                         integrations.public_origin"
                        .into());
                }
                // ACME certifies a DNS name, not an address. The public
                // directory also needs a registrable (dotted) name; a private
                // directory may issue single-label internal names.
                let host = public_origin.and_then(origin_host).unwrap_or("");
                let private_directory = self
                    .acme_directory
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|directory| !directory.is_empty() && !is_public_acme(directory));
                if host.is_empty()
                    || host.parse::<std::net::IpAddr>().is_ok()
                    || (!private_directory && !host.contains('.'))
                {
                    return Err("daemon.node_api.mode = \"acme\" needs a DNS name \
                         (not an IP address) in integrations.public_origin"
                        .into());
                }
                if let Some(directory) = self.acme_directory.as_deref() {
                    if !directory.trim().starts_with("https://") {
                        return Err("daemon.node_api.acme_directory must be an https URL".into());
                    }
                }
                tls_listen()
            }
            NodeApiMode::SelfSigned => {
                // Enrollment links carry the public origin and hosts dial it
                // over TLS. Without one, links fall back to the plain-HTTP
                // loopback UI origin, which no remote host can reach.
                let host = public_origin.and_then(origin_host).unwrap_or("");
                if !https_origin || host.is_empty() {
                    return Err("daemon.node_api.mode = \"self_signed\" needs an https \
                         integrations.public_origin naming the TLS listener"
                        .into());
                }
                tls_listen()
            }
        }
    }
}

/// Default tray/CLI loopback sign-in link lifetime (seconds).
pub const TRAY_HANDOFF_TTL_SECS_DEFAULT: u64 = 180;
/// Minimum allowed [`DaemonAuthConfig::tray_handoff_ttl_secs`].
pub const TRAY_HANDOFF_TTL_SECS_MIN: u64 = 30;
/// Maximum allowed [`DaemonAuthConfig::tray_handoff_ttl_secs`].
pub const TRAY_HANDOFF_TTL_SECS_MAX: u64 = 900;

/// Operator token / session settings for the daemon HTTP API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DaemonAuthConfig {
    /// When true, `/api/*` (and legacy control routes) require Bearer or session cookie.
    pub enabled: bool,
    /// Browser session lifetime in hours after `POST /api/auth/login`.
    pub session_ttl_hours: u64,
    /// Failed sign-in attempts before a lockout. Counted per client (an IPv4
    /// address or an IPv6 `/64`), per account over all clients, and per
    /// account for password re-checks by a signed-in user (elevation,
    /// password change, `current_password`).
    pub login_max_failures: u32,
    /// How long a lockout lasts, in seconds, after [`Self::login_max_failures`]
    /// misses. An account's lockout doubles each time it is reached again,
    /// up to an hour.
    pub login_lockout_secs: u64,
    /// When true, password login requires TOTP or the user must sign in with a passkey.
    #[serde(default)]
    pub require_second_factor: bool,
    /// How long a tray/CLI loopback `?code=` ticket stays valid (clamped to 30..=900).
    pub tray_handoff_ttl_secs: u64,
}

impl Default for DaemonAuthConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            session_ttl_hours: 12,
            login_max_failures: 5,
            login_lockout_secs: 60,
            require_second_factor: false,
            tray_handoff_ttl_secs: TRAY_HANDOFF_TTL_SECS_DEFAULT,
        }
    }
}

impl DaemonAuthConfig {
    /// Ticket lifetime used when minting a loopback sign-in code.
    #[must_use]
    pub fn tray_handoff_ttl_secs_clamped(&self) -> u64 {
        self.tray_handoff_ttl_secs
            .clamp(TRAY_HANDOFF_TTL_SECS_MIN, TRAY_HANDOFF_TTL_SECS_MAX)
    }
}

/// Compile-time default from `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL` when running `cargo build`.
fn compile_time_collector_url() -> Option<&'static str> {
    option_env!("BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Opt-in sharing of recent **redacted** logs on crash or error bursts.
///
/// Defaults to disabled. Operators flip `share_reports` and set `collector_url`
/// (or bake `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL` at `cargo build` time).
/// The client POSTs to `/submit`; a GitHub Action calls `/report`.
///
/// Bookclerk never manages log-file rotation — use journald / the container
/// runtime (Windows Event Log / macOS unified logging are future work).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DiagnosticsConfig {
    /// When true, share redacted crash/ERROR-burst reports with the collector.
    #[serde(alias = "upload_enabled")]
    pub share_reports: bool,
    /// Worker origin (HTTPS). When empty, uses `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL`
    /// from config/runtime env, else the value baked in at `cargo build` time.
    #[serde(alias = "upload_url")]
    pub collector_url: String,
    /// Upload the ring buffer from the panic hook.
    pub upload_on_crash: bool,
    /// Upload when ERROR volume crosses the burst threshold.
    pub upload_on_error_burst: bool,
    /// Upload when WARN volume crosses the warn-burst threshold.
    pub upload_on_warn_burst: bool,
    /// Number of ERROR events inside the window that trigger an upload.
    pub error_burst_threshold: u32,
    /// Sliding window length for error-burst detection, in seconds.
    pub error_burst_window_secs: u64,
    /// Number of WARN events inside the window that trigger an upload.
    pub warn_burst_threshold: u32,
    /// Sliding window length for warn-burst detection, in seconds.
    pub warn_burst_window_secs: u64,
    /// Max redacted events retained for upload: Bookclerk's own events
    /// through TRACE, the database statement trace, other crates' from INFO
    /// up.
    pub ring_buffer_capacity: u32,
    /// When true, send a weekly anonymous check-in (a random install ID,
    /// version, platform and kind) so the project can count active installs.
    /// Separate from `share_reports`; reports carry the install ID only when
    /// this is on.
    pub share_usage: bool,
    /// Marks this install as a copy of the hosted demo: reports say
    /// `deployment = "demo"` and no check-in is sent. The demo image sets it.
    pub demo: bool,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            share_reports: false,
            collector_url: String::new(),
            upload_on_crash: true,
            upload_on_error_burst: true,
            upload_on_warn_burst: true,
            error_burst_threshold: 10,
            error_burst_window_secs: 60,
            warn_burst_threshold: 20,
            warn_burst_window_secs: 60,
            ring_buffer_capacity: 1000,
            share_usage: false,
            demo: false,
        }
    }
}

impl DiagnosticsConfig {
    /// Resolved Worker origin: config/env `collector_url`, else baked deploy URL.
    #[must_use]
    pub fn effective_collector_url(&self) -> String {
        let explicit = self.collector_url.trim();
        if !explicit.is_empty() {
            return explicit.to_string();
        }
        compile_time_collector_url()
            .map(str::to_string)
            .unwrap_or_default()
    }

    /// HTTPS endpoint the install reads its own reports back from
    /// (`…/lookup`; deletion is `…/lookup/delete`), or empty when no
    /// collector is configured.
    #[must_use]
    pub fn effective_lookup_url(&self) -> String {
        let base = self.effective_collector_url();
        let base = base.trim_end_matches('/');
        // A `collector_url` naming the submit route still names the collector.
        let base = if base.to_ascii_lowercase().ends_with("/submit") {
            &base[..base.len() - "/submit".len()]
        } else {
            base
        };
        if base.is_empty() {
            String::new()
        } else {
            format!("{base}/lookup")
        }
    }

    /// HTTPS endpoint clients POST redacted JSON to (`…/submit`).
    #[must_use]
    pub fn effective_submit_url(&self) -> String {
        let base = self
            .effective_collector_url()
            .trim_end_matches('/')
            .to_string();
        if base.is_empty() {
            return String::new();
        }
        if base.to_ascii_lowercase().ends_with("/submit") {
            base
        } else {
            format!("{base}/submit")
        }
    }

    /// True when report sharing is enabled and a collector URL can be resolved.
    #[must_use]
    pub fn upload_ready(&self) -> bool {
        self.share_reports && !self.effective_collector_url().is_empty()
    }
}

/// Process-wide lock around `BOOKCLERK_*` environment reads and test writes.
///
/// `std::env::set_var` races with `std::env::var`. [`Config::load`] holds this
/// lock while it reads overrides. A test that publishes an override holds the
/// same lock for the whole mutation, including the later load on that thread.
pub struct ProcessEnvGuard {
    /// `None` only after drop has started.
    _guard: Option<std::sync::MutexGuard<'static, ()>>,
}

impl ProcessEnvGuard {
    /// Blocks until this thread owns the process environment lock.
    #[must_use]
    pub fn enter() -> Self {
        let guard = process_env_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        PROCESS_ENV_HELD.with(|held| held.set(true));
        Self {
            _guard: Some(guard),
        }
    }
}

impl Drop for ProcessEnvGuard {
    fn drop(&mut self) {
        PROCESS_ENV_HELD.with(|held| held.set(false));
    }
}

/// Process-wide mutex serializing `BOOKCLERK_*` environment access.
fn process_env_lock() -> &'static std::sync::Mutex<()> {
    static PROCESS_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    &PROCESS_ENV
}

// True on a thread that already holds `ProcessEnvGuard`.
std::thread_local! {
    static PROCESS_ENV_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `body` while the process environment lock is held.
///
/// A caller that already entered [`ProcessEnvGuard`] on this thread does not
/// lock again.
fn with_process_env<T>(body: impl FnOnce() -> T) -> T {
    if PROCESS_ENV_HELD.with(|held| held.get()) {
        return body();
    }
    let _guard = ProcessEnvGuard::enter();
    body()
}

impl Config {
    /// Load config: defaults ← optional TOML file ← environment overrides.
    ///
    /// # Arguments
    ///
    /// * `cli_files_dir` - Optional override for `BOOKCLERK_FILES_DIR`.
    /// * `config_path` - Optional explicit path to `config.toml`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ConfigError`] when the file cannot be read or parsed,
    /// when `BOOKCLERK_AUTH_PASSWORD_FILE` or the `bookclerk-auth-password`
    /// credential is named but gives no password (see
    /// [`crate::auth_password_from_env`]), or when soft validation of
    /// destinations / database fails after merge.
    pub fn load(cli_files_dir: Option<PathBuf>, config_path: Option<PathBuf>) -> Result<Self> {
        let files_dir = resolve_files_dir(cli_files_dir);
        let paths = Paths::from_files_dir(files_dir);
        let path = config_path.unwrap_or_else(|| resolve_config_path(&paths.files_dir));

        let mut cfg = if path.exists() {
            Self::from_toml_file(&path)?
        } else {
            tracing::debug!(?path, "config file not found; using defaults");
            Self::default()
        };

        with_process_env(|| cfg.apply_env_overrides());
        // Record the path actually used for load so writers (`config set`,
        // `plugins deploy`, …) update the same file the user pointed at via
        // `--config` / `BOOKCLERK_CONFIG`, not only `{files_dir}/config.toml`.
        let mut paths = paths;
        paths.config_file = path;
        // Honour `[database.sqlite].path` (and env override) for library.db.
        paths.library_db = cfg.database.sqlite_path(&paths.files_dir);
        cfg.paths = Some(paths);
        cfg.resolve_relative_paths();
        // A named password source that gives no password stops the load
        // here, before anything can mint an unwrapped key. The value is kept
        // so later key operations use the password this load saw.
        cfg.env_auth_password = crate::EnvAuthPassword::Resolved(
            crate::auth_password_from_env()?.map(zeroize::Zeroizing::new),
        );
        cfg.register_known_secrets();
        // Callers should invoke [`Self::warn_unsupported_options`] *after*
        // `init_tracing_with` so startup guidance is not dropped.
        cfg.validate()?;
        Ok(cfg)
    }

    /// Deserialize configuration from a TOML file on disk.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ConfigError::Read`] or [`crate::ConfigError::Parse`].
    pub fn from_toml_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_toml_str(&text, &path.display().to_string())
    }

    /// Deserialize configuration from a TOML string (tests / embedded configs).
    ///
    /// # Errors
    ///
    /// Returns [`crate::ConfigError::Parse`] on invalid TOML.
    pub fn from_toml_str(text: &str, origin: &str) -> Result<Self> {
        toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: origin.to_string(),
            source,
        })
    }

    /// Apply `BOOKCLERK_*` environment overrides.
    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("BOOKCLERK_DATABASE_PLUGIN") {
            if !v.trim().is_empty() {
                self.database.plugin = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DATABASE_SQLITE_PATH") {
            if !v.trim().is_empty() {
                self.database.sqlite.path = Some(PathBuf::from(v));
            }
        }
        if let Some(v) = crate::secret_var("BOOKCLERK_DATABASE_POSTGRES_URL") {
            if !v.trim().is_empty() {
                self.database.postgres.url = Some(v.trim().to_string());
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DATABASE_POSTGRES_URL_FILE") {
            if !v.trim().is_empty() {
                self.database.postgres.url_file = Some(PathBuf::from(v.trim()));
            }
        }
        self.media.apply_env_overrides();
        self.jobs.apply_env_overrides();
        self.events.apply_env_overrides();
        self.plugins.apply_env_overrides();
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_LISTEN") {
            match crate::ListenAddrs::parse_list(&v) {
                Ok(addrs) => self.daemon.listen = addrs,
                Err(err) => tracing::warn!(
                    value = %v,
                    error = %err,
                    "ignoring invalid BOOKCLERK_DAEMON_LISTEN"
                ),
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_JSON_LOGS") {
            self.daemon.json_logs = parse_bool(&v).unwrap_or(self.daemon.json_logs);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_TRAY") {
            self.daemon.tray = parse_bool(&v).unwrap_or(self.daemon.tray);
        }
        // Explicit kill-switch wins over BOOKCLERK_DAEMON_TRAY / config.toml.
        if std::env::var_os("BOOKCLERK_NO_TRAY").is_some() {
            self.daemon.tray = false;
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_ENABLED") {
            self.daemon.auth.enabled = parse_bool(&v).unwrap_or(self.daemon.auth.enabled);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_SESSION_TTL_HOURS") {
            if let Ok(hours) = v.trim().parse::<u64>() {
                self.daemon.auth.session_ttl_hours = hours.max(1);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_LOGIN_MAX_FAILURES") {
            if let Ok(n) = v.trim().parse::<u32>() {
                self.daemon.auth.login_max_failures = n.max(1);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_LOGIN_LOCKOUT_SECS") {
            if let Ok(secs) = v.trim().parse::<u64>() {
                self.daemon.auth.login_lockout_secs = secs.max(1);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_REQUIRE_SECOND_FACTOR") {
            self.daemon.auth.require_second_factor =
                parse_bool(&v).unwrap_or(self.daemon.auth.require_second_factor);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_AUTH_TRAY_HANDOFF_TTL_SECS") {
            if let Ok(secs) = v.trim().parse::<u64>() {
                self.daemon.auth.tray_handoff_ttl_secs =
                    secs.clamp(TRAY_HANDOFF_TTL_SECS_MIN, TRAY_HANDOFF_TTL_SECS_MAX);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DAEMON_TRUSTED_PROXIES") {
            let parsed: Vec<String> = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if !parsed.is_empty() {
                self.daemon.trusted_proxies = parsed;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_SHARE_REPORTS")
            .or_else(|_| std::env::var("BOOKCLERK_DIAGNOSTICS_UPLOAD_ENABLED"))
        {
            self.diagnostics.share_reports =
                parse_bool(&v).unwrap_or(self.diagnostics.share_reports);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL")
            .or_else(|_| std::env::var("BOOKCLERK_DIAGNOSTICS_UPLOAD_URL"))
        {
            self.diagnostics.collector_url = v;
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_UPLOAD_ON_CRASH") {
            self.diagnostics.upload_on_crash =
                parse_bool(&v).unwrap_or(self.diagnostics.upload_on_crash);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_UPLOAD_ON_ERROR_BURST") {
            self.diagnostics.upload_on_error_burst =
                parse_bool(&v).unwrap_or(self.diagnostics.upload_on_error_burst);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_UPLOAD_ON_WARN_BURST") {
            self.diagnostics.upload_on_warn_burst =
                parse_bool(&v).unwrap_or(self.diagnostics.upload_on_warn_burst);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_ERROR_BURST_THRESHOLD") {
            if let Ok(n) = v.parse() {
                self.diagnostics.error_burst_threshold = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_ERROR_BURST_WINDOW_SECS") {
            if let Ok(n) = v.parse() {
                self.diagnostics.error_burst_window_secs = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_WARN_BURST_THRESHOLD") {
            if let Ok(n) = v.parse() {
                self.diagnostics.warn_burst_threshold = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_WARN_BURST_WINDOW_SECS") {
            if let Ok(n) = v.parse() {
                self.diagnostics.warn_burst_window_secs = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DIAGNOSTICS_RING_BUFFER_CAPACITY") {
            if let Ok(n) = v.parse() {
                self.diagnostics.ring_buffer_capacity = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_AUTO_ACQUIRE") {
            self.library.auto_acquire = parse_bool(&v).unwrap_or(self.library.auto_acquire);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_ENRICH_FROM_AUDIBLE") {
            self.library.enrich_from_audible =
                parse_bool(&v).unwrap_or(self.library.enrich_from_audible);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_ENRICH_MIN_CONFIDENCE") {
            if let Ok(n) = v.parse::<u8>() {
                self.library.enrich_min_confidence = n.min(100);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DISCOVERY_STOREFRONT_CANDIDATES") {
            self.discovery.storefront_candidates =
                parse_bool(&v).unwrap_or(self.discovery.storefront_candidates);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DISCOVERY_EXCLUDE_GRAPHICAUDIO_SERIES_SETS") {
            self.discovery.exclude_graphicaudio_series_sets =
                parse_bool(&v).unwrap_or(self.discovery.exclude_graphicaudio_series_sets);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DISCOVERY_LISTEN_SYNC_INTERVAL_MINUTES") {
            if let Ok(n) = v.parse::<u64>() {
                self.discovery.listen_sync_interval_minutes = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_DISCOVERY_RECOMMEND_LIMIT") {
            if let Ok(n) = v.parse::<usize>() {
                self.discovery.recommend_limit = n.max(1);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_FIX_STORAGE_LAYOUT") {
            self.library.fix_storage_layout =
                parse_bool(&v).unwrap_or(self.library.fix_storage_layout);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_SCAN_INTERVAL_MINUTES") {
            if let Ok(n) = v.parse() {
                self.library.scan_interval_minutes = n;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_INTEGRATIONS_PUBLIC_ORIGIN") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                self.integrations.public_origin = Some(trimmed.to_string());
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_WIDEVINE")
            .or_else(|_| std::env::var("BOOKCLERK_WIDEVINE"))
        {
            self.output.widevine = parse_bool(&v).unwrap_or(self.output.widevine);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_XHE_AAC")
            .or_else(|_| std::env::var("BOOKCLERK_XHE_AAC"))
        {
            self.output.xhe_aac = parse_bool(&v).unwrap_or(self.output.xhe_aac);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_WIDEVINE_CDM_PROVIDER")
            .or_else(|_| std::env::var("BOOKCLERK_WIDEVINE_CDM_PROVIDER"))
        {
            self.output.widevine_cdm_provider = Some(v);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_NAMING_PROFILE")
            .or_else(|_| std::env::var("BOOKCLERK_NAMING_PROFILE"))
        {
            if let Some(profile) = NamingProfile::parse(&v) {
                self.output.naming_profile = profile;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_FOLDER_TEMPLATE")
            .or_else(|_| std::env::var("BOOKCLERK_FOLDER_TEMPLATE"))
        {
            self.output.folder_template = Some(v);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_FILE_TEMPLATE")
            .or_else(|_| std::env::var("BOOKCLERK_FILE_TEMPLATE"))
        {
            self.output.file_template = Some(v);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_DOWNLOAD_COVER")
            .or_else(|_| std::env::var("BOOKCLERK_DOWNLOAD_COVER"))
        {
            self.output.download_cover = parse_bool(&v).unwrap_or(self.output.download_cover);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_DOWNLOAD_PDF")
            .or_else(|_| std::env::var("BOOKCLERK_DOWNLOAD_PDF"))
        {
            self.output.download_pdf = parse_bool(&v).unwrap_or(self.output.download_pdf);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_CREATE_CUE")
            .or_else(|_| std::env::var("BOOKCLERK_CREATE_CUE"))
        {
            self.output.create_cue = parse_bool(&v).unwrap_or(self.output.create_cue);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_FIXUP_METADATA")
            .or_else(|_| std::env::var("BOOKCLERK_FIXUP_METADATA"))
        {
            self.output.fixup_metadata = parse_bool(&v).unwrap_or(self.output.fixup_metadata);
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_SAVE_CHAPTER_JSON")
            .or_else(|_| std::env::var("BOOKCLERK_SAVE_CHAPTER_JSON"))
        {
            if let Some(mode) = ChapterJsonMode::parse(&v) {
                self.output.chapter_json = mode;
            } else if let Some(b) = parse_bool(&v) {
                self.output.save_chapter_json = Some(b);
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_CHAPTER_JSON")
            .or_else(|_| std::env::var("BOOKCLERK_CHAPTER_JSON"))
        {
            if let Some(mode) = ChapterJsonMode::parse(&v) {
                self.output.chapter_json = mode;
            }
        }
        if let Ok(v) =
            std::env::var("BOOKCLERK_OUTPUT_FORMAT").or_else(|_| std::env::var("BOOKCLERK_OUTPUT"))
        {
            if let Some(output) = OutputFormat::parse(&v) {
                self.output.format = output;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_COVER_SIZE")
            .or_else(|_| std::env::var("BOOKCLERK_COVER_SIZE"))
        {
            if !v.trim().is_empty() {
                self.output.cover_size = v;
            }
        }
        if let Ok(v) = std::env::var("BOOKCLERK_OUTPUT_CHAPTER_LAYOUT")
            .or_else(|_| std::env::var("BOOKCLERK_CHAPTER_LAYOUT"))
        {
            if !v.trim().is_empty() {
                self.output.chapter_layout = v;
            }
        }
    }

    /// Soft validation of cross-field constraints.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn validate(&self) -> Result<()> {
        self.database.validate()?;
        self.auth.oidc.validate()?;
        if self.diagnostics.share_reports && self.diagnostics.effective_collector_url().is_empty() {
            return Err(ConfigError::Invalid(
                "diagnostics.share_reports=true requires diagnostics.collector_url, \
                 BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL at runtime, or the same variable \
                 set when running cargo build"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Resolve the passphrase that wraps `master.key`.
    ///
    /// Prefers the environment (`BOOKCLERK_AUTH_PASSWORD`, the file named by
    /// `BOOKCLERK_AUTH_PASSWORD_FILE`, or the `bookclerk-auth-password`
    /// systemd credential; see [`crate::auth_password_from_env`]) over
    /// `[auth].password`. A loaded config uses the value [`Self::load`]
    /// resolved (which already refused a named source that gives no
    /// password), never re-reading the file. A config built without `load`
    /// reads the environment now; if a named source fails there, this logs
    /// the error and returns `None` rather than using `[auth].password`.
    #[must_use]
    pub fn auth_password(&self) -> Option<String> {
        match &self.env_auth_password {
            crate::EnvAuthPassword::Resolved(Some(pw)) => return Some(pw.to_string()),
            crate::EnvAuthPassword::Resolved(None) => {}
            crate::EnvAuthPassword::Unresolved => match crate::auth_password_from_env() {
                Ok(Some(pw)) => return Some(pw),
                Ok(None) => {}
                Err(err) => {
                    tracing::error!("{err}");
                    return None;
                }
            },
        }
        self.auth
            .password
            .as_ref()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
    }

    /// Register config/env secrets for exact-value log redaction.
    pub fn register_known_secrets(&self) {
        crate::redact::register_secrets_from_env();
        if let Some(pw) = self.auth_password() {
            crate::register_secret(&pw);
        }
        for provider in &self.auth.oidc.providers {
            for value in [
                provider.client_secret.as_deref(),
                provider.apple_private_key.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    crate::register_secret(trimmed);
                }
            }
            for env_key in [
                crate::oidc_client_secret_env_key(&provider.id),
                crate::oidc_apple_private_key_env_key(&provider.id),
            ] {
                if let Some(v) = crate::secret_var(&env_key) {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() {
                        crate::register_secret(trimmed);
                    }
                }
            }
        }
        for env_key in [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
        ] {
            if let Some(v) = crate::secret_var(env_key) {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    crate::register_secret(trimmed);
                }
            }
        }
        // Operators commonly keep a Cloudflare token in the environment for
        // other tools; keep it out of logs even though no first-party
        // database reads it any more.
        if let Some(v) = crate::secret_var("CLOUDFLARE_API_TOKEN") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                crate::register_secret(trimmed);
            }
        }
        // Postgres URL contains credentials — register as a secret for redaction.
        if let Some(url) = &self.database.postgres.url {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                crate::register_secret_url(trimmed);
            }
        }
        if let Some(v) = crate::secret_var("BOOKCLERK_DATABASE_POSTGRES_URL") {
            let trimmed = v.trim().to_string();
            if !trimmed.is_empty() {
                crate::register_secret_url(&trimmed);
            }
        }
        if let Some(path) = &self.database.postgres.url_file {
            if let Ok(raw) = std::fs::read_to_string(path) {
                let trimmed = raw.trim().to_string();
                if !trimmed.is_empty() {
                    crate::register_secret_url(&trimmed);
                }
            }
        }
    }

    /// Resolve relative file paths (scratch dir, database files) under `files_dir`.
    ///
    /// Absolute paths are unchanged; relative ones become
    /// `{BOOKCLERK_FILES_DIR}/<path>` so systemd/Docker cwd does not matter.
    pub fn resolve_relative_paths(&mut self) {
        let Some(paths) = &self.paths else {
            return;
        };
        if let Some(scratch) = &self.output.in_progress {
            if scratch.is_relative() {
                self.output.in_progress = Some(paths.files_dir.join(scratch));
            }
        }
        if let Some(db_path) = &self.database.sqlite.path {
            if db_path.is_relative() {
                self.database.sqlite.path = Some(paths.files_dir.join(db_path));
            }
        }
        if let Some(url_file) = &self.database.postgres.url_file {
            if url_file.is_relative() {
                self.database.postgres.url_file = Some(paths.files_dir.join(url_file));
            }
        }
    }

    /// Warn / note about Widevine / auth encryption setup.
    pub fn warn_unsupported_options(&self) {
        if self.output.widevine {
            tracing::info!(
                "output.widevine=true — a Widevine acquire needs an L3 CDM: the Audible plugin's \
                 own widevine_device setting, or one from output.widevine_cdm_provider (default: \
                 AudibleCdm, a third-party service; off = never) once the account's owner allows \
                 it on the Accounts page"
            );
        }
        if self.auth_password().is_none() {
            tracing::warn!(
                "no auth password set — master.key may be BCK1 (unwrapped DEK). \
                 Set BOOKCLERK_AUTH_PASSWORD, BOOKCLERK_AUTH_PASSWORD_FILE or \
                 [auth].password, then \
                 `bookclerk config master-key wrap` (or reload bookclerkd)."
            );
        }
    }

    /// Write the config as TOML (skips resolved `paths`).
    ///
    /// Stages a same-directory temp file, `fsync`s it, then atomically replaces
    /// `path` so a crash cannot leave a truncated `config.toml`.
    ///
    /// On Unix, `rename` replaces the destination. On Windows, `std::fs::rename`
    /// cannot replace an existing file, so this uses `MoveFileExW` with
    /// `MOVEFILE_REPLACE_EXISTING` instead of delete-then-rename.
    ///
    /// The file may hold passwords, so a new one is readable by this user
    /// only. One that exists keeps the permissions it has.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn write_toml_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            crate::create_private_dir(parent)?;
        }
        let text = self.to_toml_string()?;
        crate::replace_private_file(path, text.as_bytes())?;
        Ok(())
    }

    /// Serialize to a TOML string suitable for `config.toml`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn to_toml_string(&self) -> Result<String> {
        // Clone without paths so they are not written.
        let mut out = self.clone();
        out.paths = None;
        toml::to_string_pretty(&out).map_err(|source| ConfigError::Invalid(source.to_string()))
    }

    /// Resolved paths (panic only if `load` was not used — callers should use `load`).
    ///
    /// # Panics
    ///
    /// Panics when an internal invariant does not hold.
    #[must_use]
    pub fn paths(&self) -> &Paths {
        self.paths
            .as_ref()
            .expect("Config.paths populated by Config::load")
    }

    /// Scratch directory for downloads / decrypt (`InProgress` or default cache).
    #[must_use]
    pub fn download_cache_dir(&self) -> PathBuf {
        self.output
            .in_progress
            .clone()
            .unwrap_or_else(|| self.paths().cache_dir.clone())
    }
}

/// Same-directory staging path unique per write (pid + nonce + counter).
///
/// Concurrent `write_toml_file` calls in one process must not share a temp name.
pub(crate) fn staging_toml_path(dir: &Path, dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.toml");
    let mut nonce = [0u8; 8];
    if getrandom::fill(&mut nonce).is_err() {
        nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            .to_le_bytes();
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce = u64::from_le_bytes(nonce);
    dir.join(format!(
        ".{name}.tmp-{}-{nonce:016x}-{n}",
        std::process::id()
    ))
}

/// Parses `1`/`true`/`yes`/`on` or `0`/`false`/`no`/`off`; other strings are `None`.
fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize_storage_prefix;

    /// `BOOKCLERK_DAEMON_AUTH_REQUIRE_SECOND_FACTOR` turns the second
    /// factor on and off over `config.toml`; a value that is neither, such
    /// as a typo, leaves what the file says instead of turning it off.
    #[test]
    fn the_environment_sets_the_required_second_factor() {
        const NAME: &str = "BOOKCLERK_DAEMON_AUTH_REQUIRE_SECOND_FACTOR";
        let _env = ProcessEnvGuard::enter();
        let before = std::env::var_os(NAME);
        let dir = tempfile::tempdir().unwrap();
        let mut wrong = Vec::new();
        for (value, answer) in [
            (Some("true"), Some(true)),
            (Some(" ON "), Some(true)),
            (Some("1"), Some(true)),
            (Some("yes"), Some(true)),
            (Some("false"), Some(false)),
            (Some("0"), Some(false)),
            (Some("treu"), None),
            (Some(""), None),
            (None, None),
        ] {
            match value {
                Some(value) => std::env::set_var(NAME, value),
                None => std::env::remove_var(NAME),
            }
            for file in [true, false] {
                let path = dir.path().join("config.toml");
                std::fs::write(
                    &path,
                    format!("[daemon.auth]\nrequire_second_factor = {file}\n"),
                )
                .unwrap();
                let got = Config::load(Some(dir.path().to_path_buf()), Some(path))
                    .unwrap()
                    .daemon
                    .auth
                    .require_second_factor;
                if got != answer.unwrap_or(file) {
                    wrong.push(format!("{value:?} over {file} gave {got}"));
                }
            }
        }
        match before {
            Some(before) => std::env::set_var(NAME, before),
            None => std::env::remove_var(NAME),
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn node_api_table_parses_and_validates() {
        let text = r#"
[daemon]
trusted_proxies = ["10.0.0.2"]

[daemon.node_api]
mode = "proxy"
"#;
        let cfg = Config::from_toml_str(text, "test").unwrap();
        assert_eq!(cfg.daemon.node_api.mode, NodeApiMode::Proxy);
        let proxies = &cfg.daemon.trusted_proxies;
        assert!(cfg
            .daemon
            .node_api
            .validate(proxies, Some("https://owner.example"))
            .is_ok());
        assert!(cfg
            .daemon
            .node_api
            .validate(proxies, Some("http://owner.example"))
            .is_err());
        assert!(cfg
            .daemon
            .node_api
            .validate(&[], Some("https://owner.example"))
            .is_err());

        let default = Config::from_toml_str("", "test").unwrap();
        assert_eq!(default.daemon.node_api.mode, NodeApiMode::Loopback);
        assert!(default.daemon.node_api.validate(&[], None).is_ok());

        let acme = Config::from_toml_str(
            "[daemon.node_api]\nmode = \"acme\"\nacme_contact = \"mailto:ops@example.com\"\ntls_listen = \"0.0.0.0:8443\"\n",
            "test",
        )
        .unwrap();
        assert!(acme
            .daemon
            .node_api
            .validate(&[], Some("https://owner.example"))
            .is_ok());
        // ACME certifies a DNS name.
        for origin in [
            "https://203.0.113.7",
            "https://[2001:db8::1]:8443",
            "https://localhost",
        ] {
            assert!(
                acme.daemon.node_api.validate(&[], Some(origin)).is_err(),
                "{origin}"
            );
        }
        let mut staging = acme.daemon.node_api.clone();
        staging.acme_directory = Some("http://pebble:14000/dir".into());
        assert!(staging
            .validate(&[], Some("https://owner.example"))
            .is_err());
        staging.acme_directory = Some("https://pebble:14000/dir".into());
        // A private directory may certify a single-label internal name; the
        // public one may not.
        assert!(staging.validate(&[], Some("https://bookclerk")).is_ok());
        for public in [
            LETS_ENCRYPT_DIRECTORY,
            "https://acme-staging-v02.api.letsencrypt.org/directory",
        ] {
            staging.acme_directory = Some(public.into());
            assert!(
                staging.validate(&[], Some("https://bookclerk")).is_err(),
                "{public}"
            );
        }
        assert!(acme
            .daemon
            .node_api
            .validate(&[], Some("https://bookclerk"))
            .is_err());
        assert!(staging
            .validate(&[], Some("https://owner.example:8443/"))
            .is_ok());
        let self_signed = NodeApiConfig {
            mode: NodeApiMode::SelfSigned,
            tls_listen: Some("not an address".into()),
            ..NodeApiConfig::default()
        };
        assert!(self_signed.validate(&[], None).is_err());
        let self_signed = NodeApiConfig {
            tls_listen: Some("0.0.0.0:8443".into()),
            ..self_signed
        };
        assert!(self_signed.validate(&[], None).is_err());
        assert!(self_signed
            .validate(&[], Some("https://owner.example:8443"))
            .is_ok());
        assert!(self_signed
            .validate(&[], Some("http://owner.example:8443"))
            .is_err());
        assert!(self_signed.validate(&[], Some("https://")).is_err());
        assert!(Config::from_toml_str("[daemon.node_api]\nmode = \"plain\"\n", "test").is_err());
    }

    #[test]
    fn parse_example_toml() {
        let text = r#"
[library]
auto_acquire = true
scan_interval_minutes = 30

[output]
format = "enriched_m4b"
widevine = true
xhe_aac = false

[daemon]
listen = "0.0.0.0:8787"
json_logs = true
"#;
        let cfg = Config::from_toml_str(text, "test").unwrap();
        assert!(cfg.library.auto_acquire);
        assert_eq!(cfg.library.scan_interval_minutes, 30);
        assert!(cfg.output.widevine);
        assert_eq!(cfg.daemon.listen.as_slice(), ["0.0.0.0:8787"]);
        assert!(!cfg.diagnostics.share_reports);
        assert_eq!(cfg.daemon.auth.tray_handoff_ttl_secs, 180);
    }

    #[test]
    fn tray_handoff_ttl_clamps() {
        let mut auth = DaemonAuthConfig::default();
        assert_eq!(auth.tray_handoff_ttl_secs_clamped(), 180);
        auth.tray_handoff_ttl_secs = 10;
        assert_eq!(auth.tray_handoff_ttl_secs_clamped(), 30);
        auth.tray_handoff_ttl_secs = 9_999;
        assert_eq!(auth.tray_handoff_ttl_secs_clamped(), 900);
        auth.tray_handoff_ttl_secs = 45;
        assert_eq!(auth.tray_handoff_ttl_secs_clamped(), 45);
    }

    #[test]
    fn normalize_storage_prefix_trims_and_slashes() {
        assert_eq!(normalize_storage_prefix(""), "");
        assert_eq!(normalize_storage_prefix("  "), "");
        assert_eq!(normalize_storage_prefix("library"), "library/");
        assert_eq!(normalize_storage_prefix("library/"), "library/");
        assert_eq!(normalize_storage_prefix("/library"), "library/");
    }

    #[test]
    fn diagnostics_top_level_table() {
        let text = r#"
[diagnostics]
share_reports = true
collector_url = "https://reports.example"
"#;
        let cfg = Config::from_toml_str(text, "test").unwrap();
        assert!(cfg.diagnostics.share_reports);
        assert_eq!(cfg.diagnostics.collector_url, "https://reports.example");
        // Integrations stay empty / distinct from diagnostics.
        assert_eq!(cfg.integrations, crate::IntegrationsConfig::default());
    }

    #[test]
    fn integrations_diagnostics_is_rejected() {
        let text = r#"
[integrations.diagnostics]
share_reports = true
"#;
        // `[integrations]` holds portal knobs only; a nested table is a parse
        // error so a stale `[integrations.<plugin>]` cannot be silently ignored.
        let err = Config::from_toml_str(text, "test").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("diagnostics"),
            "expected unknown-field error naming diagnostics, got: {msg}"
        );
    }

    #[test]
    fn diagnostics_share_reports_defaults_off() {
        let cfg = Config::default();
        assert!(!cfg.diagnostics.share_reports);
        assert!(cfg.validate().is_ok());
        assert!(cfg.diagnostics.effective_collector_url().is_empty());
    }

    #[test]
    fn diagnostics_compile_time_collector_url_when_config_empty() {
        let baked = compile_time_collector_url();
        let mut cfg = Config::default();
        cfg.diagnostics.share_reports = true;
        match baked {
            Some(url) => {
                assert!(cfg.validate().is_ok());
                assert_eq!(cfg.diagnostics.effective_collector_url(), url);
            }
            None => {
                assert!(cfg.validate().is_err());
            }
        }
    }

    #[test]
    fn diagnostics_share_reports_requires_collector_url() {
        let mut cfg = Config::default();
        cfg.diagnostics.share_reports = true;
        assert!(cfg.validate().is_err());
        cfg.diagnostics.collector_url = "https://reports.example".into();
        assert!(cfg.validate().is_ok());
        assert_eq!(
            cfg.diagnostics.effective_submit_url(),
            "https://reports.example/submit"
        );
    }

    #[test]
    fn diagnostics_submit_url_preserves_explicit_submit_path() {
        let mut cfg = Config::default();
        cfg.diagnostics.collector_url = "https://reports.example/submit".into();
        assert_eq!(
            cfg.diagnostics.effective_submit_url(),
            "https://reports.example/submit"
        );
        cfg.diagnostics.collector_url = "https://reports.example/submit/".into();
        assert_eq!(
            cfg.diagnostics.effective_submit_url(),
            "https://reports.example/submit"
        );
    }

    #[test]
    fn diagnostics_lookup_url_names_the_collector() {
        let mut cfg = Config::default();
        for (url, want) in [
            ("https://reports.example", "https://reports.example/lookup"),
            ("https://reports.example/", "https://reports.example/lookup"),
            (
                "https://reports.example/SUBMIT/",
                "https://reports.example/lookup",
            ),
        ] {
            cfg.diagnostics.collector_url = url.into();
            assert_eq!(cfg.diagnostics.effective_lookup_url(), want, "{url}");
        }
    }

    #[test]
    fn diagnostics_accepts_legacy_upload_enabled_alias() {
        let text = r#"
[diagnostics]
upload_enabled = true
upload_url = "https://example.invalid"
"#;
        let cfg = Config::from_toml_str(text, "test").unwrap();
        assert!(cfg.diagnostics.share_reports);
        assert_eq!(cfg.diagnostics.collector_url, "https://example.invalid");
        assert_eq!(
            cfg.diagnostics.effective_submit_url(),
            "https://example.invalid/submit"
        );
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn default_widevine_is_off() {
        assert!(!Config::default().output.widevine);
    }

    #[test]
    fn write_toml_roundtrip() {
        let mut cfg = Config::default();
        cfg.library.auto_acquire = true;
        cfg.output.cover_size = "900".into();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        cfg.write_toml_file(&path).unwrap();
        let loaded = Config::from_toml_file(&path).unwrap();
        assert!(loaded.library.auto_acquire);
        assert_eq!(loaded.output.cover_size, "900");
    }

    #[test]
    fn staging_toml_path_is_unique_per_call() {
        let dir = Path::new("/tmp");
        let dest = dir.join("config.toml");
        let a = staging_toml_path(dir, &dest);
        let b = staging_toml_path(dir, &dest);
        assert_ne!(a, b, "concurrent writers must not share a temp name");
        assert_eq!(a.parent(), Some(dir));
        assert!(a
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with(".config.toml.tmp-")));
    }

    #[cfg(unix)]
    #[test]
    fn write_toml_is_private_and_keeps_a_set_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/config.toml");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        Config::default().write_toml_file(&path).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        for set in [0o400, 0o640] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(set)).unwrap();
            Config::default().write_toml_file(&path).unwrap();
            assert_eq!(mode(&path), set);
        }
    }

    #[test]
    fn write_toml_concurrent_same_process_leaves_valid_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                crate::task::thread(move || {
                    let mut cfg = Config::default();
                    cfg.library.auto_acquire = i % 2 == 0;
                    cfg.write_toml_file(&path)
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        let loaded = Config::from_toml_file(&path).unwrap();
        let _ = loaded.library.auto_acquire;
    }

    #[test]
    fn write_toml_replaces_existing_file_atomically() {
        let mut cfg = Config::default();
        cfg.library.auto_acquire = true;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "this should be replaced entirely\n").unwrap();
        cfg.write_toml_file(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("replaced entirely"), "{text}");
        assert!(text.contains("auto_acquire"), "{text}");
        let loaded = Config::from_toml_file(&path).unwrap();
        assert!(loaded.library.auto_acquire);
    }

    #[test]
    fn register_known_secrets_includes_apple_private_key() {
        use crate::redact::{redact_str, secrets_registry_test_lock, REDACTED};
        use crate::secret_registry::clear_registered_secrets;
        use crate::OidcProviderConfig;

        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        let key = ["APPLE", "P8", "FIXTURE", "xyzzy"].concat();
        let mut cfg = Config::default();
        cfg.auth.oidc.providers.push(OidcProviderConfig {
            id: "apple".into(),
            apple_private_key: Some(key.clone()),
            ..OidcProviderConfig::default()
        });
        cfg.register_known_secrets();
        let out = redact_str(&format!("pem {key} leak"));
        assert!(!out.contains(&key), "{out}");
        assert!(out.contains(REDACTED), "{out}");
        clear_registered_secrets();
    }

    #[test]
    fn load_records_explicit_config_path() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("files");
        std::fs::create_dir_all(&files).unwrap();
        let custom = dir.path().join("custom.toml");
        std::fs::write(&custom, "library.auto_acquire = true\n").unwrap();
        let cfg = Config::load(Some(files), Some(custom.clone())).unwrap();
        assert_eq!(cfg.paths().config_file, custom);
        assert!(cfg.library.auto_acquire);
    }

    #[test]
    fn chapter_json_defaults_off_and_maps_legacy_bool() {
        let cfg = OutputConfig::default();
        assert_eq!(cfg.effective_chapter_json(), ChapterJsonMode::Off);
        assert_eq!(cfg.effective_format(), OutputFormat::EnrichedM4b);

        let legacy = OutputConfig {
            save_chapter_json: Some(true),
            chapter_layout: "flat".into(),
            ..Default::default()
        };
        assert_eq!(legacy.effective_chapter_json(), ChapterJsonMode::Flat);

        let explicit = OutputConfig {
            chapter_json: ChapterJsonMode::Both,
            save_chapter_json: Some(false),
            ..Default::default()
        };
        assert_eq!(explicit.effective_chapter_json(), ChapterJsonMode::Both);
    }

    #[test]
    fn output_format_is_direct() {
        let mut cfg = OutputConfig {
            format: OutputFormat::SingleMp3,
            ..Default::default()
        };
        assert_eq!(cfg.effective_format(), OutputFormat::SingleMp3);
        cfg.format = OutputFormat::None;
        assert_eq!(cfg.effective_format(), OutputFormat::None);
    }
}
