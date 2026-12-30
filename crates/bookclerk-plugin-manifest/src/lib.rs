//! `plugin.toml` schema — parse, validate, and canonical format.
//!
//! This crate is the Rust projection of the install-time plugin descriptor.
//! It is shared by the host (`bookclerk-plugin-host`), the workerd launcher
//! (`bookclerk-workerd`), and the Rust guest SDK author tools (`check` /
//! `fmt`). Language SDKs (TypeScript / Python) validate against the committed
//! JSON Schema in [`PLUGIN_TOML_SCHEMA_JSON`] (`schema/plugin-toml.json`),
//! which must stay in sync with the types here.
//!
//! # Audience
//!
//! - **Host / launcher authors** — parse manifests at discovery, build
//!   [`EgressPolicy`] for isolate injection, map network + OAuth bindings to
//!   jail policy via [`PluginManifest::jail_network_need`].
//! - **Plugin authors / SDK tools** — validate and pretty-print `plugin.toml`
//!   without pulling host dependencies.
//!
//! # Modules
//!
//! | Module | Responsibility |
//! | --- | --- |
//! | [`cron`] | Five-field UTC cron schedules for `[triggers] crons` |
//! | [`egress`] | Hostname allowlist policy, IDNA normalization, Pyodide hosts |
//! | [`error`] | Parse / validate error type |
//! | [`fmt`] | Canonical TOML serialization for `fmt --check` |
//! | [`id`] | Strict plugin id grammar |
//! | [`description`] | One-line `description` text validation |
//! | [`logo`] | Remote URL vs embedded path logo validation |
//! | [`scope`] | Consent scopes and the ones a manifest asks for |
//! | [`types`] | `PluginManifest` and nested capability / workerd tables |
//! | [`workerd_contract`] | Compatibility date, Python flag allowlist, module extensions |
//!
//! Product narrative: `docs/plugins/README.md` (network consent, egress matching,
//! packaging). ABI contract: `bookclerk-plugin-abi`.
//!
//! # Examples
//!
//! ```
//! use bookclerk_plugin_manifest::parse;
//!
//! let manifest = parse(r#"
//! api_version = 3
//! id = "echo"
//! runtime = "native"
//! command = "./echo"
//! entrypoints = ["cli"]
//!
//! [capabilities.network]
//! mode = "deny"
//! "#).expect("valid plugin.toml");
//! assert_eq!(manifest.id, "echo");
//! ```

pub mod account_permissions;
pub mod address;
pub mod bindings;
pub mod cron;
pub mod description;
pub mod egress;
pub mod error;
pub mod fmt;
pub mod host_paths;
pub mod id;
pub mod link_codes;
pub mod logo;
pub mod media_address;
pub mod scope;
pub mod setting_network;
pub mod types;
pub mod webhooks;
pub mod workerd_contract;

pub use address::{
    address_allowed, canonical_ip, is_local_network, is_public_internet, is_restricted_hostname,
    workerd_network_allow, CidrGrant,
};

pub use account_permissions::{
    AccountPermissionManifest, MAX_ACCOUNT_PERMISSIONS, MAX_ACCOUNT_PERMISSION_DESCRIPTION_CHARS,
    MAX_ACCOUNT_PERMISSION_TITLE_CHARS,
};
pub use bindings::{
    ActivityBindings, BindingAsk, BindingRow, BindingsManifest, DiscoverBindings,
    IdentityBindingRow, LibraryBindings,
};
pub use cron::{CronError, CronSchedule, UnixMinute, MAX_CRON_SOURCE_BYTES};
pub use description::{validate_description, MAX_DESCRIPTION_CHARS};
pub use egress::{
    consent_domains_for, host_matches, host_user_agent, manifest_needs_python,
    normalize_domain_pattern, normalize_hostname, normalize_local_name, normalize_media_host,
    normalize_own_user_agent_host, normalize_tcp_host, split_domain_entry,
    with_python_runtime_hosts, EgressPolicy, PendingSettingDestination, TcpGrant, ANY_PUBLIC_HOST,
    DEFAULT_MAX_REDIRECTS, FETCH_DEFAULT_PORTS, HOST_USER_AGENT_URL, PYODIDE_EGRESS_HOSTS,
};
pub use error::{Error, Result};
pub use fmt::format_manifest;
pub use host_paths::{
    protected_in, HostPath, HostPathRoot, MAX_HOST_FILE_TARGET_LEN, MAX_HOST_PATH_LEN,
    PROTECTED_HOME_PATHS, PROTECTED_UNIX_PATHS, PROTECTED_WINDOWS_PATHS, UNPROTECTED_UNIX_HOLES,
};
pub use id::validate_plugin_id;
pub use link_codes::{
    LinkCodeKindManifest, LinkCodesManifest, MAX_LINK_CODE_HINT_CHARS, MAX_LINK_CODE_NAME_CHARS,
};
pub use logo::{
    embedded_logo_api_path, logo_content_type, validate_logo, LogoKind, LOGO_EXTENSIONS,
    MAX_EMBEDDED_LOGO_BYTES,
};
pub use media_address::MediaAddresses;
pub use scope::{
    event_access, event_identity_fields, scope_granted, validate_publisher_key, EventAccess,
    IdentityRequest, Scope, ScopeAccess, ScopeArea, ScopeRequest, MAX_PUBLISHER_KEY_BYTES,
};
pub use setting_network::{
    derive_setting_destination, DestinationScope, SettingDestination, SettingDestinationError,
};
pub use types::*;
pub use webhooks::{
    is_valid_webhook_name, validate_webhooks, Ed25519Signature, HmacSignature, SignatureEncoding,
    WebhookManifest, WebhookSignature, DEFAULT_WEBHOOK_MAX_BODY_BYTES,
    DEFAULT_WEBHOOK_RATE_PER_MINUTE, DEFAULT_WEBHOOK_RESPONSE_MS, DEFAULT_WEBHOOK_RETENTION_SECS,
    DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS, MAX_WEBHOOKS, MAX_WEBHOOK_BODY_BYTES,
    MAX_WEBHOOK_HEADERS, MAX_WEBHOOK_RATE_PER_MINUTE, MAX_WEBHOOK_RESPONSE_MS,
    MAX_WEBHOOK_RETENTION_SECS, MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS, MIN_WEBHOOK_RESPONSE_MS,
    WEBHOOKS_BINDING,
};
pub use workerd_contract::{
    apply_author_compatibility_date, module_load_key, validate_author_compatibility_date,
    validate_author_compatibility_flags, validate_module_declarations, workerd_module_is_embedded,
    AppliedCompatibilityDate, PYTHON_COMPATIBILITY_FLAGS, WORKERD_PIN_COMPAT_DATE,
};

/// Embedded JSON Schema text for authoring tools (`check` in TS/Python SDKs).
///
/// Identical on disk to `schema/plugin-toml.json`. Prefer this constant over
/// reading the file when packaging tools as a single crate artifact.
pub const PLUGIN_TOML_SCHEMA_JSON: &str = include_str!("../schema/plugin-toml.json");

/// Parses and validates a `plugin.toml` document.
///
/// Equivalent to [`PluginManifest::parse`]: deserializes TOML then runs
/// [`PluginManifest::validate`].
///
/// # Arguments
///
/// * `text` - Full contents of a `plugin.toml` file (UTF-8).
///
/// # Returns
///
/// A validated [`PluginManifest`].
///
/// # Errors
///
/// Returns [`Error::TomlDe`] on malformed TOML, or [`Error::Message`] when
/// semantic validation fails (id grammar, runtime requirements, network
/// domains, logo, and so on).
///
/// # Examples
///
/// ```
/// use bookclerk_plugin_manifest::parse;
///
/// let m = parse(r#"
/// api_version = 3
/// id = "sqlite"
/// runtime = "native"
/// command = "./bookclerk-plugin-database-sqlite"
/// entrypoints = ["databaseAdapter"]
///
/// [capabilities.network]
/// mode = "deny"
/// "#).unwrap();
/// assert_eq!(m.primary_family().as_str(), "database");
/// ```
pub fn parse(text: &str) -> Result<PluginManifest> {
    PluginManifest::parse(text)
}
