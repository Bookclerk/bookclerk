//! Host configuration, files-dir layout, and logging for Bookclerk.
//!
//! # Audience
//!
//! Host binaries (`bookclerk`, `bookclerkd`) and in-process host crates — not
//! guest plugins. Parses `config.toml`, applies env overrides, resolves
//! `BOOKCLERK_FILES_DIR`, and installs tracing / diagnostics.
//!
//! Product narrative: `docs/server/configuration.md`, `docs/server/diagnostics.md`. Style:
//! `docs/contributing/code-documentation.md`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

mod atomic_replace;
/// Where the password that wraps `master.key` comes from.
mod auth_password;
mod cache_settings;
mod client_address;
mod cookie_flags;
mod cookie_write;
mod database;
mod desktop;
mod diagnostics;
/// [`ConfigError`] and the crate [`Result`] alias.
mod error;
mod events;
mod extras;
pub mod foreground;
mod install_id;
mod intake;
pub mod invocation;
mod isolation;
mod jobs;
mod journal;
mod listen;
mod logging;
mod media;
mod naming_profile;
mod oidc_broker;
mod operator_auth;
mod output;
mod output_copy;
mod output_language;
mod overrides;
mod path_limits;
mod paths;
mod pipeline_opts;
mod placement;
mod platform;
mod plugin_folders;
mod plugins;
mod private_file;
mod redact;
mod relayed_log;
mod report_history;
mod report_lookup;
pub mod report_telemetry;
/// Secrets given in environment variables, and how they leave the environment.
mod secret_env;
mod secret_registry;
mod settings;
pub mod task;
pub mod telemetry_tap;
pub mod trace_context;
mod uploads;

pub use atomic_replace::replace_file;
pub use auth_password::{
    auth_password_from_env, EnvAuthPassword, AUTH_PASSWORD_CREDENTIAL, AUTH_PASSWORD_ENV,
    AUTH_PASSWORD_FILE_ENV,
};
pub use cache_settings::{
    parse_cache_setting, CacheSettingError, CacheSettingKey, DEFAULT_CACHE_BUDGET_BYTES,
    DEFAULT_CACHE_UNVIEWED_DAYS, MAX_CACHE_BUDGET_BYTES, MAX_CACHE_UNVIEWED_DAYS,
    MIN_CACHE_BUDGET_BYTES,
};
pub use client_address::{client_address_key, peer_is_trusted};
pub use cookie_flags::{cookie_secure_suffix, oidc_transaction_cookie_flags, session_cookie_flags};
pub use cookie_write::{
    cookie_write_exempt, CookieWrite, LibraryAddress, OPERATOR_SESSION_COOKIE,
    PORTAL_SESSION_COOKIE,
};
pub use database::{
    inline_postgres_root_cert, resolve_postgres_url, ConnectedPostgresUrl, DatabaseConfig,
    DatabasePluginKind, DatabasePostgresConfig, DatabaseSqliteConfig, PostgresConnectionsConfig,
};
pub use desktop::graphical_session_available;
pub use diagnostics::{
    global as diagnostics_global, BufferedEvent, DiagnosticsHandle, ProcessRole, UploadError,
    UploadPayload, SLOW_TARGET,
};
pub use error::{ConfigError, Result};
pub use events::EventsConfig;
pub use extras::{
    apply_replacements, classic_key_aliases, default_replacement_characters,
    key_matches_reconcile_pattern, parse_replacement_characters, posix_replacement_characters,
    reconciliation_wildcard_rules, resolve_replacement_characters, s3_replacement_characters,
    windows_replacement_characters, FileTimestampMode, LameConfig, PathSanitizationMode,
    ReplacementRule, RECONCILE_WILDCARD,
};
pub use install_id::{
    checkin_due, record_checkin, send_checkin, CheckIn, InstallId, CHECKIN_INTERVAL_MS,
};
pub use intake::{
    glob_matches, parse_intake_settings, AfterIngest, IntakeAttribution, IntakeSettings,
    IntakeSettingsError, IntakeSettingsRequest, BUILTIN_IGNORE_PATTERNS,
    DEFAULT_SCAN_INTERVAL_SECONDS, DEFAULT_SETTLE_SECONDS, FAILED_FOLDER, IMPORTED_FOLDER,
    MAX_IGNORE_PATTERNS, MAX_IGNORE_PATTERN_BYTES, MAX_INTAKE_CANONICAL_BYTES,
    MAX_INTAKE_SETTINGS_BYTES, MAX_PRUNE_IMPORTED_DAYS, MAX_SCAN_INTERVAL_SECONDS,
    MAX_SETTLE_SECONDS, MIN_SCAN_INTERVAL_SECONDS, MIN_SETTLE_SECONDS,
};
pub use isolation::Isolation;
pub use jobs::{JobsConcurrencyConfig, JobsConfig};
pub use journal::{journald_available, os_log_available, OsLogFacility, OsLogLayer};
pub use listen::ListenAddrs;
pub use logging::{
    init_tracing, init_tracing_with, ring_filter, strip_ansi_escapes, LogFormat, LoggingHandle,
    StatementTraceMode, TracingOptions, RING_DEPENDENCY_LEVEL, RING_TRACE_TARGETS,
    STATEMENT_TRACE_TARGET,
};
pub use media::{MediaConfig, Transcripts};
pub use naming_profile::{NamingProfile, NamingProfileTemplates, ResolvedNamingTemplates};
pub use oidc_broker::{
    allowlist_permits, email_domain_allowed, oidc_apple_private_key_env_key,
    oidc_client_secret_env_key, oidc_secret_store_name, resolve_mapped_role, OidcBrokerConfig,
    OidcProviderConfig, OidcProvisionMode,
};
pub use operator_auth::{
    generate_operator_token, read_operator_token_env, validate_operator_token,
    ResolveOperatorTokenEnv, MIN_OPERATOR_TOKEN_BYTES,
};
pub use output::{
    normalize_storage_prefix, BadBookAction, DestinationId, DestinationNaming, MissingFileAction,
    MultiDestinationMode, OutputConfig,
};
pub use output_copy::{
    copies_to_make, mp3_cbr_kbps, validate_copies, CopyError, CopyFormat, CopyQuality,
    OpusSettings, OutputCopy, MAX_EXTRA_COPIES, MAX_QUALITY_BYTES, MP3_CBR_KBPS, OPUS_KBPS,
    OPUS_MAIN_KBPS,
};
pub use output_language::{
    format_output_languages, parse_output_languages, validate_output_languages, OutputLanguage,
    MAX_LANGUAGE_TAG_BYTES, MAX_OUTPUT_LANGUAGES,
};
pub use overrides::{
    apply_config_updates, apply_config_updates_from_path, apply_setting_overrides,
};
pub use path_limits::{
    enforce_storage_key_limits, enforce_storage_key_limits_keeping, path_len,
    truncate_filename_stem, truncate_filename_stem_keeping, truncate_path_component,
    PathLengthMeasure, PathLimits, DEFAULT_MAX_FILENAME_LENGTH, MAX_HOST_KEY_BYTES,
    MIN_MAX_FILENAME_LENGTH,
};
pub use paths::{
    resolve_config_path, resolve_files_dir, Paths, BOOKCLERK_CONFIG_ENV, BOOKCLERK_FILES_DIR_ENV,
};
pub use pipeline_opts::{ChapterJsonMode, OutputFormat};
pub use placement::{
    parse_destination_filter, DestinationFilter, FilterEffect, FilterError, FilterField,
    FilterRule, PlacementFacts, PlacementMediaKind, MAX_FILTER_RULES, MAX_FILTER_VALUE_BYTES,
};
pub use platform::{detect_distro, host_name, node_limits, NodeLimits};
pub use plugin_folders::{FolderRefusal, FolderRules};
pub use plugins::{
    host_cpu_rate_max, node_logical_cpus, IntegrationsConfig, PluginRegistryEntry, PluginsConfig,
    PluginsJailConfig, SessionCgroups, WebhooksExposure,
};
pub use private_file::{
    create_new_private_file, create_private_dir, create_private_dir_all, create_private_file,
    replace_private_file, warn_if_open_to_others,
};
pub use redact::{
    is_sensitive_field, is_upload_identifying_field, redact_field_value, redact_str,
    register_secrets_from_env, sanitize_for_remote_upload, secrets_registry_test_lock,
    truncate_upload_message, REDACTED,
};
pub use relayed_log::{parse_relayed_line, RelayedLevel, RelayedLine};
pub use report_history::{
    find_report, load_report_history, mark_report_deleted, parse_submit_reply, record_report,
    AccessCode, ReportId, ReportRecord, SubmitReply, SubmitReplyError, ACCESS_CODE_ALPHABET,
    ACCESS_CODE_LENGTH, MAX_REPORT_HISTORY, MAX_SUBMIT_REPLY_BYTES, REPORT_HISTORY_FILE,
};
pub use report_lookup::{
    delete_report, fetch_report, parse_delete_reply, parse_lookup_reply, EventLevel, IssueState,
    LookupAnswer, LookupError, LookupEvent, LookupFix, LookupIssue, LookupReplyError, LookupReport,
    MAX_LOOKUP_REPLY_BYTES,
};
pub use secret_env::{
    hand_secrets_to_restart, is_secret_variable, secret_var, secret_var_os,
    take_environment_secrets,
};
pub use secret_registry::{
    contains_registered_secret, hold_secret, register_sealed_secret, register_secret,
    register_secret_bytes, register_secret_url, register_secrets, register_temporary_secret,
    retire_sealed_secrets, unregister_secret, url_passwords, SealedContent, SecretHold,
};
pub use settings::{
    read_node_api_spki_pin, AudioQuality, AuthConfig, Config, DaemonAuthConfig, DaemonConfig,
    DiagnosticsConfig, DiscoveryConfig, KeyStoreKind, LibraryConfig, NodeApiConfig, NodeApiMode,
    ProcessEnvGuard, DEFAULT_CATALOG_FILL_DAILY_CALLS, DEFAULT_POOL_MAX_LISTINGS,
    DEFAULT_UPGRADE_DAILY_LIMIT, LETS_ENCRYPT_DIRECTORY, MAX_UPGRADE_DAILY_LIMIT,
    MIN_POOL_MAX_LISTINGS, NODE_API_ACME_DIR, NODE_API_SELF_SIGNED_DIR, NODE_API_SPKI_PIN_FILE,
    TRAY_HANDOFF_TTL_SECS_DEFAULT, TRAY_HANDOFF_TTL_SECS_MAX, TRAY_HANDOFF_TTL_SECS_MIN,
};
pub use uploads::UploadsConfig;
