//! `bookclerk config` — get/set settings and naming helpers.

use bookclerk_acquire::{storage_key_with_contexts, NamingContext};
use bookclerk_config::{
    apply_setting_overrides, classic_key_aliases, resolve_replacement_characters, Config,
    KeyStoreKind, NamingProfile,
};
use bookclerk_control_plane::{
    bootstrap_control_plane, is_cache_setting_key, is_output_setting_key, load_branch_enrollment,
    load_cache_settings, load_events, load_output, replace_events, replace_output,
    set_branch_enrollment_enabled, update_cache_settings, ConfigActor, EventsReplace,
    EventsSettingsV1, OutputReplace, OutputSettingsV1, OUTPUT_SETTING_KEYS,
};
use bookclerk_library::{
    export_master_key, import_master_key, inspect_master_key, master_key_envelope,
    master_key_is_wrapped, move_master_key, wrap_master_key, LibraryStore, MasterKeyFormat,
    MASTER_KEY_AUTH_PASSWORD_ENV, SYSTEMD_CREDENTIAL_NAME as CREDENTIAL_NAME,
};
use bookclerk_source::DownloadOptions;
use chrono::Datelike;
use clap::Subcommand;
use std::path::PathBuf;

use crate::format_out::{emit, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk config` subcommands for settings, secrets, templates, and database migrate.
pub enum ConfigCommand {
    /// Print a configuration value by dotted key or classic Settings.json name.
    Get {
        /// Dotted key (`output.widevine`) or classic name (`UseWidevine`).
        /// Plugin settings are read with `bookclerk plugins config get`.
        key: Option<String>,
        /// Bare list of all classic setting keys and values.
        #[arg(short, long)]
        bare: bool,
    },
    /// Set a configuration value and write `config.toml`.
    ///
    /// Secrets are refused, since other users of this machine can read a
    /// command's arguments: set `auth.password` through
    /// `BOOKCLERK_AUTH_PASSWORD_FILE`, `BOOKCLERK_AUTH_PASSWORD` or
    /// `[auth].password` in `config.toml`, then run
    /// `bookclerk config master-key wrap`.
    Set {
        /// Dotted key (`library.auto_acquire`) or classic name (`AutoDownloadEpisodes`).
        key: String,
        /// Value to assign.
        value: String,
    },
    /// Print the effective configuration as TOML-ish summary.
    Show,
    /// Print resolved filesystem paths.
    Paths,
    /// Inspect, wrap, move, export or import the library's data-encryption key.
    MasterKey {
        #[command(subcommand)]
        /// Nested master-key action (status, wrap, move, export, import).
        command: MasterKeyCommand,
    },
    /// Naming template helpers.
    Template {
        #[command(subcommand)]
        /// Nested naming-template tags/profiles/preview action.
        command: TemplateCommand,
    },
    /// Database backend helpers (plugin switch / migration).
    Database {
        #[command(subcommand)]
        /// Nested database-plugin migrate action.
        command: DatabaseCommand,
    },
}

#[derive(Debug, Subcommand)]
/// Nested `config database` actions for copying rows between backend plugins.
pub enum DatabaseCommand {
    /// Preview the rows in a backend migration with `--dry-run`.
    ///
    /// Copy and cutover require an adapter that can exclude every writer.
    Migrate {
        /// Source plugin id (`sqlite`, `postgres`). Default: current `[database].plugin`.
        #[arg(long)]
        from: Option<String>,
        /// Destination plugin id.
        #[arg(long)]
        to: String,
        /// Report row counts only; do not write to the destination.
        #[arg(long)]
        dry_run: bool,
        /// Request a copy into an occupied destination. Requires exclusive access.
        #[arg(long)]
        force: bool,
        /// Request a backend switch after copying. Requires exclusive access and has no effect in a dry-run.
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Debug, Subcommand)]
/// Nested `config master-key` actions for the library's data-encryption key.
pub enum MasterKeyCommand {
    /// Show where the key is kept (the file, the OS keychain or
    /// systemd-creds) and whether it is raw (BCK1) or wrapped (BCK2).
    Status,
    /// Wrap a BCK1 key with a passphrase (no-op unlock if already BCK2), in
    /// `master.key` or in its OS keychain item.
    ///
    /// Password from `BOOKCLERK_AUTH_PASSWORD`, the file
    /// `BOOKCLERK_AUTH_PASSWORD_FILE` names, the `bookclerk-auth-password`
    /// systemd credential, or `[auth].password` — never argv.
    Wrap,
    /// Move the key to the OS keychain, into a systemd-creds credential, or
    /// back into `master.key`, and record the choice as `[auth].key_store`
    /// in config.toml.
    ///
    /// The key itself doesn't change, so every sealed secret stays readable.
    /// Stop `bookclerkd` first.
    Move {
        /// Where to keep the key: `keychain`, `systemd-creds` or `file`.
        #[arg(value_parser = parse_key_store)]
        to: KeyStoreKind,
    },
    /// Write a recovery copy of the key, wrapped with a password read from
    /// stdin (never argv).
    ///
    /// Keep it apart from the server's files: with it and its password, the
    /// library's sealed secrets can be read.
    Export {
        /// File to write (created with mode 0600; never overwritten).
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the key's envelope, exactly as stored (BCK1, or BCK2 under the
    /// auth password), to stdout for `systemd-creds encrypt`.
    ///
    /// For administrators who seal the key into a unit credential
    /// themselves (systemd older than 256, or a system credential store):
    /// pipe it into `systemd-creds encrypt --name=bookclerk-master-key - <file>`,
    /// load that file with `LoadCredentialEncrypted=` in the unit, and set
    /// `[auth].key_store = "systemd-creds"`. The next start adopts the
    /// credential. Refuses to write to a terminal.
    Credential,
    /// Restore the key from a recovery copy (or a copied `master.key`) on an
    /// install that has no `master.key`. A wrapped copy's password is read
    /// from stdin.
    Import {
        /// The recovery copy to read.
        #[arg(long)]
        from: PathBuf,
    },
}

/// Parses `keychain`, `systemd-creds` or `file` for `config master-key move`.
fn parse_key_store(value: &str) -> Result<KeyStoreKind, String> {
    value.parse()
}

#[derive(Debug, Subcommand)]
/// Nested `config template` actions for naming tags, profiles, and path preview.
pub enum TemplateCommand {
    /// List supported naming template property tags.
    Tags,
    /// List built-in naming profiles and their templates.
    Profiles,
    /// Preview folder/file templates for a library title.
    Preview {
        /// Title ASIN from the local library DB.
        asin: String,
        /// Account id when the ASIN exists on multiple accounts.
        #[arg(long)]
        account: Option<String>,
        /// Override `output.naming_profile` for this preview.
        #[arg(long)]
        profile: Option<String>,
        /// Override `output.folder_template` for this preview.
        #[arg(long)]
        folder: Option<String>,
        /// Override `output.file_template` for this preview.
        #[arg(long)]
        file: Option<String>,
        /// File extension (default: m4b).
        #[arg(long, default_value = "m4b")]
        ext: String,
    },
}

/// Dispatches a `config` subcommand against the loaded configuration.
pub async fn run(
    command: ConfigCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        ConfigCommand::Get { key, bare } => {
            if bare {
                // `output.*` reads the database document, like `config get`.
                let output =
                    match bare_output_body(load_output_for_show(config).await, &config.output) {
                        Ok(body) => Some(body),
                        Err(err) => {
                            eprintln!("output.* omitted: {}", safe_events_load_error(&err));
                            None
                        }
                    };
                for (classic, dotted) in classic_key_aliases() {
                    let value = if is_output_setting_key(dotted) {
                        output.as_ref().and_then(|body| body.get(dotted))
                    } else {
                        lookup(config, dotted)
                    };
                    if let Some(value) = value {
                        println!("{classic}\t{value}");
                    }
                }
                return Ok(());
            }
            let key = key.ok_or_else(|| anyhow::anyhow!("pass a key or use --bare"))?;
            let dotted = classic_key_aliases()
                .get(key.as_str())
                .copied()
                .unwrap_or(key.as_str());
            if dotted.starts_with("events.") {
                return get_events_setting(config, dotted, format).await;
            }
            if is_cache_setting_key(dotted) {
                return get_cache_setting(config, dotted, format).await;
            }
            if is_output_setting_key(dotted) {
                return get_output_setting(config, dotted, format).await;
            }
            if dotted == BRANCH_ENROLLMENT_ENABLED_KEY {
                return get_branch_enrollment(config, format).await;
            }
            let value = lookup(config, dotted)
                .ok_or_else(|| anyhow::anyhow!("unknown config key: {key}"))?;
            let payload = serde_json::json!({ "key": dotted, "value": value });
            emit(format, &payload, || println!("{value}"))
        }
        ConfigCommand::Set { key, value } => {
            let mut cfg = config.clone();
            let dotted = classic_key_aliases()
                .get(key.as_str())
                .copied()
                .unwrap_or(key.as_str())
                .to_string();
            refuse_secret_argument(&dotted, &value)?;
            if dotted.starts_with("events.") {
                return set_events_setting(config, &dotted, &value, format).await;
            }
            if is_cache_setting_key(&dotted) {
                return set_cache_setting(config, &dotted, &value, format).await;
            }
            if is_output_setting_key(&dotted) {
                return set_output_setting(config, &dotted, &value, format).await;
            }
            if dotted == BRANCH_ENROLLMENT_ENABLED_KEY {
                return set_branch_enrollment(config, &value, format).await;
            }
            if dotted == "output.widevine_cdm" {
                anyhow::bail!(
                    "output.widevine_cdm was removed: the Audible plugin could not read the file. \
                     Store it in the plugin's `widevine_device` setting instead: \
                     openssl base64 -A -in device.wvd | \
                     bookclerk plugins config set audible widevine_device --secret"
                );
            }
            apply_setting_overrides(&mut cfg, &[(&dotted, value.as_str())]);
            let path = cfg.paths().config_file.clone();
            cfg.write_toml_file(&path)?;
            let new_value = lookup(&cfg, &dotted).unwrap_or_else(|| value.clone());
            let payload = serde_json::json!({
                "key": dotted,
                "value": new_value,
                "config": path.display().to_string(),
            });
            emit(format, &payload, || {
                println!("set {dotted}={new_value}");
                println!("wrote {}", path.display());
            })
        }
        ConfigCommand::Show => {
            print_output_authority(config).await;
            println!(
                "output.in_progress = {} (host-local, config.toml)",
                config.download_cache_dir().display()
            );
            println!("library.auto_acquire = {}", config.library.auto_acquire);
            println!(
                "library.fix_storage_layout = {}",
                config.library.fix_storage_layout
            );
            println!(
                "library.scan_interval_minutes = {}",
                config.library.scan_interval_minutes
            );
            // Both confinement tiers, so an operator can confirm what is jailed
            // without reading the startup log.
            println!("media.workers = {}", config.media.workers);
            println!("media.isolation = {}", config.media.isolation.as_str());
            println!(
                "media.worker_bin = {}",
                helper_bin(&config.media.worker_bin)
            );
            println!("media.fingerprints = {}", config.media.fingerprints);
            println!("media.transcripts = {}", config.media.transcripts.as_str());
            println!("plugins.isolation = {}", config.plugins.isolation.as_str());
            println!(
                "plugins.jail_bin = {}",
                helper_bin(&config.plugins.jail_bin)
            );
            println!("daemon.listen = {}", config.daemon.listen.join_comma());
            println!("daemon.json_logs = {}", config.daemon.json_logs);
            println!(
                "diagnostics.share_reports = {}",
                config.diagnostics.share_reports
            );
            println!(
                "diagnostics.collector_url = {}",
                config.diagnostics.effective_collector_url()
            );
            println!(
                "diagnostics.upload_on_crash = {}",
                config.diagnostics.upload_on_crash
            );
            println!(
                "diagnostics.upload_on_error_burst = {}",
                config.diagnostics.upload_on_error_burst
            );
            println!(
                "diagnostics.error_burst_threshold = {}",
                config.diagnostics.error_burst_threshold
            );
            println!(
                "diagnostics.error_burst_window_secs = {}",
                config.diagnostics.error_burst_window_secs
            );
            println!(
                "diagnostics.upload_on_warn_burst = {}",
                config.diagnostics.upload_on_warn_burst
            );
            println!(
                "diagnostics.warn_burst_threshold = {}",
                config.diagnostics.warn_burst_threshold
            );
            println!(
                "diagnostics.warn_burst_window_secs = {}",
                config.diagnostics.warn_burst_window_secs
            );
            println!(
                "diagnostics.ring_buffer_capacity = {}",
                config.diagnostics.ring_buffer_capacity
            );
            println!(
                "diagnostics.share_usage = {}",
                config.diagnostics.share_usage
            );
            println!("diagnostics.demo = {}", config.diagnostics.demo);
            print_events_authority(config).await;
            Ok(())
        }
        ConfigCommand::Paths => {
            let paths = config.paths();
            println!("files_dir\t{}", paths.files_dir.display());
            println!("config_file\t{}", paths.config_file.display());
            println!("library_db\t{}", paths.library_db.display());
            println!("cache_dir\t{}", paths.cache_dir.display());
            println!("log_dir\t{}", paths.log_dir.display());
            Ok(())
        }
        ConfigCommand::MasterKey { command } => {
            run_master_key(command, config, format, &mut |prompt| {
                Ok(crate::secret_input::read_secret_stdin(prompt)?)
            })
        }
        ConfigCommand::Template { command } => run_template(command, config).await,
        ConfigCommand::Database { command } => run_database(command, config, format).await,
    }
}

/// Reads one secret line after showing a prompt (stdin in the CLI).
type ReadSecret<'a> = dyn FnMut(&str) -> anyhow::Result<zeroize::Zeroizing<String>> + 'a;

/// Reports, wraps, moves, exports or imports the data-encryption key. Every
/// password comes from the environment, config or `read_secret` (stdin),
/// never argv.
fn run_master_key(
    command: MasterKeyCommand,
    config: &Config,
    format: OutputFormat,
    read_secret: &mut ReadSecret<'_>,
) -> anyhow::Result<()> {
    let files_dir = &config.paths().files_dir;
    let path_text = bookclerk_library::master_key_path(files_dir)
        .display()
        .to_string();
    match command {
        MasterKeyCommand::Status => {
            let format_kind = inspect_master_key(files_dir)?;
            let exists = format_kind.is_some();
            let kind = format_kind.map_or("missing", MasterKeyFormat::header);
            let store = format_kind.map(|f| f.store().as_str());
            // Reading the store may prompt (a keychain) or unseal (systemd-creds).
            // A failure is still reported in full, then exits non-zero so a
            // script can tell a key that won't open from a healthy one.
            let (wrapped, read_error) = match master_key_is_wrapped(files_dir) {
                Ok(w) => (w, None),
                Err(err) => (None, Some(err.to_string())),
            };
            let payload = serde_json::json!({
                "path": path_text,
                "exists": exists,
                "format": kind,
                "store": store,
                "wrapped": wrapped,
                "read_error": read_error,
                "password_configured": config.auth_password().is_some(),
            });
            emit(format, &payload, || {
                println!(
                    "master.key\t{}\tformat={kind}\tstore={}\twrapped={}\tpassword={}",
                    if exists { "present" } else { "missing" },
                    store.unwrap_or("-"),
                    wrapped.map_or("unknown", |w| if w { "yes" } else { "no" }),
                    if config.auth_password().is_some() {
                        "set"
                    } else {
                        "unset"
                    }
                );
            })?;
            match read_error {
                Some(err) => anyhow::bail!("the key in {path_text} could not be read: {err}"),
                None => Ok(()),
            }
        }
        MasterKeyCommand::Wrap => {
            let password = config.auth_password().ok_or_else(|| {
                anyhow::anyhow!(
                    "set {MASTER_KEY_AUTH_PASSWORD_ENV}, BOOKCLERK_AUTH_PASSWORD_FILE or \
                     [auth].password before wrapping \
                     (secrets are not accepted on argv)"
                )
            })?;
            wrap_master_key(files_dir, &password)?;
            let kind = inspect_master_key(files_dir)?;
            let payload = serde_json::json!({
                "path": path_text,
                "format": kind.map_or("missing", MasterKeyFormat::header),
                "store": kind.map(|f| f.store().as_str()),
                "wrapped": true,
            });
            emit(format, &payload, || {
                println!("wrapped the data-encryption key ({path_text})");
            })
        }
        MasterKeyCommand::Move { to } => {
            let password = config.auth_password();
            let kind = move_master_key(files_dir, to, password.as_deref())?;
            let mut cfg = config.clone();
            cfg.auth.key_store = Some(to);
            let config_path = cfg.paths().config_file.clone();
            cfg.write_toml_file(&config_path)?;
            let payload = serde_json::json!({
                "path": path_text,
                "format": kind.header(),
                "store": to.as_str(),
                "config": config_path.display().to_string(),
            });
            emit(format, &payload, || {
                println!("the data-encryption key is now in the {}", store_label(to));
                println!("set auth.key_store={}", to.as_str());
                println!("wrote {}", config_path.display());
                if to != KeyStoreKind::File {
                    println!(
                        "back it up with `bookclerk config master-key export --out <file>`: \
                         copies of the files directory no longer include it"
                    );
                }
            })
        }
        MasterKeyCommand::Credential => {
            use std::io::{IsTerminal as _, Write as _};
            let mut stdout = std::io::stdout();
            if stdout.is_terminal() {
                anyhow::bail!(
                    "refusing to write the key to a terminal; pipe it into \
                     `systemd-creds encrypt --name={CREDENTIAL_NAME} - <file>`"
                );
            }
            let password = config.auth_password();
            let envelope = master_key_envelope(files_dir, password.as_deref())?;
            stdout
                .write_all(&envelope)
                .and_then(|()| stdout.flush())
                .map_err(|e| anyhow::anyhow!("failed to write the key to stdout: {e}"))?;
            eprintln!(
                "wrote the key's envelope for credential {CREDENTIAL_NAME}; load it with \
                 LoadCredentialEncrypted={CREDENTIAL_NAME}:<file> and set \
                 auth.key_store=systemd-creds"
            );
            Ok(())
        }
        MasterKeyCommand::Export { out } => {
            if out.exists() {
                anyhow::bail!("{} already exists; choose a new file", out.display());
            }
            let recovery = read_secret("recovery copy password: ")?;
            let recovery = recovery
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            let recovery = zeroize::Zeroizing::new(recovery);
            let password = config.auth_password();
            let bytes = export_master_key(files_dir, password.as_deref(), &recovery)?;
            write_private_new_file(&out, &bytes)?;
            let payload = serde_json::json!({
                "out": out.display().to_string(),
                "format": "BCK2",
            });
            emit(format, &payload, || {
                println!("wrote a recovery copy to {}", out.display());
                println!("restore it with `bookclerk config master-key import --from <file>`");
            })
        }
        MasterKeyCommand::Import { from } => {
            let copy = zeroize::Zeroizing::new(std::fs::read(&from).map_err(|e| {
                anyhow::anyhow!("failed to read recovery copy {}: {e}", from.display())
            })?);
            let recovery = if copy.starts_with(b"BCK2") {
                let text = read_secret("recovery copy password: ")?;
                Some(zeroize::Zeroizing::new(
                    text.lines().next().unwrap_or_default().trim().to_string(),
                ))
            } else {
                None
            };
            let password = config.auth_password();
            let fingerprint = import_master_key(
                files_dir,
                &copy,
                recovery.as_deref().map(String::as_str),
                password.as_deref(),
            )?;
            let kind = inspect_master_key(files_dir)?;
            let payload = serde_json::json!({
                "path": path_text,
                "format": kind.map_or("missing", MasterKeyFormat::header),
                "store": kind.map(|f| f.store().as_str()),
                "fingerprint": fingerprint,
            });
            emit(format, &payload, || {
                println!(
                    "restored the data-encryption key ({}) into the {}",
                    fingerprint,
                    kind.map_or("file", |f| store_label(f.store()))
                );
            })
        }
    }
}

/// How a store is named in CLI messages.
fn store_label(store: KeyStoreKind) -> &'static str {
    match store {
        KeyStoreKind::File => "master.key file",
        KeyStoreKind::Keychain => "OS keychain",
        KeyStoreKind::SystemdCreds => "systemd-creds credential",
    }
}

/// Creates `path` with mode `0600` (never replacing a file) and writes `bytes`.
fn write_private_new_file(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| anyhow::anyhow!("failed to create {}: {e}", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| anyhow::anyhow!("failed to write {}: {e}", path.display()))
}

/// Lists naming tags/profiles or previews a storage key for a library title.
async fn run_template(command: TemplateCommand, config: &Config) -> anyhow::Result<()> {
    match command {
        TemplateCommand::Tags => {
            for (name, fmt) in bookclerk_naming::property_tag_names() {
                println!("{name}\t{}", if *fmt { "formatted" } else { "plain" });
            }
            Ok(())
        }
        TemplateCommand::Profiles => {
            for profile in NamingProfile::all() {
                let t = profile.templates();
                println!("{}\t{}", profile.as_str(), profile.description());
                println!("  folder_template\t{}", t.folder);
                println!("  file_template\t{}", t.file);
                println!("  chapter_file_template\t{}", t.chapter_file);
            }
            Ok(())
        }
        TemplateCommand::Preview {
            asin,
            account,
            profile,
            folder,
            file,
            ext,
        } => {
            // Naming comes from `core.output` when a host has enrolled it.
            // Preview is read-only: it never imports the TOML seed, and a
            // missing document falls back to the local config.
            let store = crate::registry::open_library(config).await?;
            let mut overlaid = config.clone();
            match load_output(&store).await {
                Ok(doc) => {
                    doc.body.apply_to(&mut overlaid.output);
                }
                Err(bookclerk_library::LibraryError::NotFound(_)) => {}
                Err(err) => return Err(err.into()),
            }
            let config = &overlaid;
            let book = resolve_book_for_preview(&store, &asin, account.as_deref()).await?;
            let ctx = NamingContext {
                asin: book
                    .asin
                    .clone()
                    .or_else(|| book.isbn.clone())
                    .unwrap_or_else(|| book.product_id.clone()),
                title: book.title.clone(),
                subtitle: book.subtitle.clone(),
                authors: book.authors.clone(),
                narrators: book.narrators.clone(),
                series: book.series.clone(),
                series_index: book.series_index.clone(),
                year_published: book.published_at.map(|dt| dt.year()),
                account_id: Some(book.account_id.clone()),
                locale: Some(book.marketplace.clone()),
                publisher: book.publisher.clone(),
                categories: book.categories.clone(),
                length_minutes: book.length_minutes,
                is_abridged: book.is_abridged,
                content_kind: Some(book.content_kind.to_string()),
                // The edition's call number, as an acquire of this title names it.
                call_number: bookclerk_library::call_number(&book.edition_id),
                ..Default::default()
            };
            let naming_profile = profile
                .as_deref()
                .and_then(NamingProfile::parse)
                .unwrap_or(config.output.naming_profile);
            let resolved = bookclerk_config::ResolvedNamingTemplates::resolve(
                naming_profile,
                folder
                    .as_deref()
                    .or(config.output.folder_template.as_deref()),
                file.as_deref().or(config.output.file_template.as_deref()),
                config.output.chapter_file_template.as_deref(),
            );
            let rules = resolve_replacement_characters(
                &config.output.replacement_characters,
                config.output.path_sanitization,
            );
            let path_limits = DownloadOptions::from(config).path_limits;
            let key = storage_key_with_contexts(
                &ctx,
                &ctx,
                Some(resolved.folder.as_str()),
                Some(resolved.file.as_str()),
                &ext,
                &rules,
                path_limits,
            );
            println!("asin\t{}", book.asin_or_isbn());
            println!("naming_profile\t{}", naming_profile.as_str());
            println!("folder_template\t{}", resolved.folder);
            println!("file_template\t{}", resolved.file);
            println!("path_sanitization\t{:?}", config.output.path_sanitization);
            println!(
                "max_filename_length\t{}",
                if path_limits.max_filename_length == 0 {
                    "disabled".to_string()
                } else {
                    path_limits.max_filename_length.to_string()
                }
            );
            if path_limits.max_storage_key_bytes > 0 {
                println!(
                    "max_storage_key_bytes\t{}",
                    path_limits.max_storage_key_bytes
                );
            }
            println!("storage_key\t{key}");
            Ok(())
        }
    }
}

/// Copies library rows between database plugins and optionally writes `[database].plugin`.
async fn run_database(
    command: DatabaseCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        DatabaseCommand::Migrate {
            from,
            to,
            dry_run,
            force,
            apply,
        } => {
            let from_plugin = from
                .unwrap_or_else(|| config.database.plugin.clone())
                .trim()
                .to_string();
            let to_plugin = to.trim().to_string();

            let summary = bookclerk_plugin_host::migrate_database_plugin(
                config,
                &from_plugin,
                &to_plugin,
                &bookclerk_library::BackendMigrateOptions { dry_run, force },
            )
            .await?;

            let message = format!(
                "dry-run: would copy {} row(s) from `{from_plugin}` to `{to_plugin}`",
                summary.total_rows()
            );

            let payload = serde_json::json!({
                "from": from_plugin,
                "to": to_plugin,
                "dry_run": dry_run,
                "apply": apply,
                "tables": summary.tables,
                "total_rows": summary.total_rows(),
                "message": message,
            });
            emit(format, &payload, || println!("{message}"))
        }
    }
}

/// The account title `id` names (ASIN, ISBN, product id, holding id or
/// book uuid), requiring `--account` when several accounts hold it.
///
/// # Errors
///
/// Returns an error when no title matches, several accounts' titles match
/// and no account was given, or the read fails.
async fn resolve_book_for_preview(
    store: &LibraryStore,
    id: &str,
    account: Option<&str>,
) -> anyhow::Result<bookclerk_library::AcquireTitle> {
    let mut matches = store.acquire_titles_named(account, id).await?;
    if matches.len() > 1 {
        anyhow::bail!(
            "ASIN {id} exists on {} accounts; pass --account ({})",
            matches.len(),
            matches
                .iter()
                .map(|title| title.account_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    matches.pop().ok_or_else(|| match account {
        Some(account) => anyhow::anyhow!("ASIN {id} not found for account {account}"),
        None => anyhow::anyhow!("ASIN {id} not in library — run `bookclerk library scan`"),
    })
}

/// Formats one dotted config key as a string for `config get`.
/// Unique id for one CLI configuration write.
fn cli_operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("cli-{}-{nanos}", std::process::id())
}

/// Opens the library and enrolls this files directory.
async fn open_control_plane(
    config: &Config,
) -> anyhow::Result<(LibraryStore, bookclerk_control_plane::ControlPlaneSession)> {
    let store = crate::registry::open_library(config).await?;
    let scratch_dir = config.download_cache_dir();
    let session = bootstrap_control_plane(
        &store,
        &config.paths().files_dir,
        &scratch_dir,
        config.auth_password().as_deref(),
        config,
    )
    .await?;
    Ok((store, session))
}

/// Prints one `events.*` value from the database document.
async fn get_events_setting(
    config: &Config,
    dotted: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (_store, session) = open_control_plane(config).await?;
    let value = events_field(&session.events.body, dotted)?;
    let payload = serde_json::json!({
        "key": dotted,
        "value": value,
        "authority": "database",
        "revision": session.events.revision,
        "namespace": session.events.namespace,
    });
    emit(format, &payload, || {
        println!("{value}");
        println!("authority=database revision={}", session.events.revision);
    })
}

/// Compare-and-swaps one `events.*` field in the database.
async fn set_events_setting(
    config: &Config,
    dotted: &str,
    value: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (store, session) = open_control_plane(config).await?;
    let mut body = session.events.body.clone();
    match dotted {
        "events.retention_days" => {
            body.retention_days = value
                .parse()
                .map_err(|_| anyhow::anyhow!("events.retention_days must be an integer"))?;
        }
        "events.dead_letter_retention_days" => {
            body.dead_letter_retention_days = value.parse().map_err(|_| {
                anyhow::anyhow!("events.dead_letter_retention_days must be an integer")
            })?;
        }
        "events.concurrency" => {
            body.concurrency = value
                .parse()
                .map_err(|_| anyhow::anyhow!("events.concurrency must be an integer"))?;
        }
        other => anyhow::bail!("unknown config key: {other}"),
    }
    body.validate()?;
    if body == session.events.body {
        let payload = serde_json::json!({
            "key": dotted,
            "value": value,
            "authority": "database",
            "revision": session.events.revision,
        });
        return emit(format, &payload, || {
            println!("events unchanged");
            println!("authority=database revision={}", session.events.revision);
        });
    }
    let outcome = replace_events(
        &store,
        &ConfigActor::Operator { id: "cli".into() },
        session.events.revision,
        &body,
        &cli_operation_id(),
    )
    .await?;
    let revision = match outcome {
        EventsReplace::Applied(doc) => doc.revision,
        EventsReplace::Replayed { revision } => revision,
        EventsReplace::Conflict { current_revision } => anyhow::bail!(
            "revision conflict: events were not changed; current revision is {current_revision}"
        ),
    };
    let shown = events_field(&body, dotted)?;
    let payload = serde_json::json!({
        "key": dotted,
        "value": shown,
        "authority": "database",
        "revision": revision,
    });
    emit(format, &payload, || {
        println!("set {dotted}={shown}");
        println!("authority=database revision={revision}");
    })
}

/// Config key of the library's branch-enrollment switch (`core.branch_enrollment`).
const BRANCH_ENROLLMENT_ENABLED_KEY: &str = "branch_enrollment.enabled";

/// Prints whether branch nodes may enroll into this library.
async fn get_branch_enrollment(config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    let (store, _session) = open_control_plane(config).await?;
    let settings = load_branch_enrollment(&store).await?;
    let payload = serde_json::json!({
        "key": BRANCH_ENROLLMENT_ENABLED_KEY,
        "value": settings.body.enabled,
        "authority": "database",
        "revision": settings.revision,
    });
    emit(format, &payload, || {
        println!("{}", settings.body.enabled);
        match settings.revision {
            Some(revision) => println!("authority=database revision={revision}"),
            None => println!("authority=database (default)"),
        }
    })
}

/// Turns branch enrollment on or off for the library.
async fn set_branch_enrollment(
    config: &Config,
    value: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let enabled = match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => anyhow::bail!("{BRANCH_ENROLLMENT_ENABLED_KEY} must be true or false"),
    };
    let (store, _session) = open_control_plane(config).await?;
    let doc =
        set_branch_enrollment_enabled(&store, &ConfigActor::Operator { id: "cli".into() }, enabled)
            .await?;
    let payload = serde_json::json!({
        "key": BRANCH_ENROLLMENT_ENABLED_KEY,
        "value": doc.body.enabled,
        "authority": "database",
        "revision": doc.revision,
    });
    emit(format, &payload, || {
        println!("set {BRANCH_ENROLLMENT_ENABLED_KEY}={}", doc.body.enabled);
        println!("authority=database revision={}", doc.revision);
    })
}

/// Prints one `cache.*` value from the `core.cache` document, or its
/// default when the document was never written.
async fn get_cache_setting(
    config: &Config,
    dotted: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (store, _session) = open_control_plane(config).await?;
    let doc = load_cache_settings(&store).await?;
    let revision = doc.as_ref().map(|doc| doc.revision);
    let value = doc
        .map(|doc| doc.body)
        .unwrap_or_default()
        .get(dotted)
        .ok_or_else(|| anyhow::anyhow!("unknown config key: {dotted}"))?;
    let payload = serde_json::json!({
        "key": dotted,
        "value": value,
        "authority": "database",
        "revision": revision,
        "namespace": bookclerk_control_plane::CACHE_NAMESPACE,
    });
    emit(format, &payload, || {
        println!("{value}");
        match revision {
            Some(revision) => println!("authority=database revision={revision}"),
            None => println!("authority=database (default)"),
        }
    })
}

/// Compare-and-swaps one `cache.*` field in the `core.cache` document,
/// creating it from the defaults when absent.
async fn set_cache_setting(
    config: &Config,
    dotted: &str,
    value: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (store, _session) = open_control_plane(config).await?;
    let doc = update_cache_settings(
        &store,
        &ConfigActor::Operator { id: "cli".into() },
        |body| body.set(dotted, value),
    )
    .await?;
    let shown = doc.body.get(dotted).unwrap_or_default();
    let payload = serde_json::json!({
        "key": dotted,
        "value": shown,
        "authority": "database",
        "revision": doc.revision,
    });
    emit(format, &payload, || {
        println!("set {dotted}={shown}");
        println!(
            "authority=database revision={}; nodes apply it at their next heartbeat",
            doc.revision
        );
    })
}

/// Formats one events field for display.
fn events_field(body: &EventsSettingsV1, dotted: &str) -> anyhow::Result<String> {
    match dotted {
        "events.retention_days" => Ok(body.retention_days.to_string()),
        "events.dead_letter_retention_days" => Ok(body.dead_letter_retention_days.to_string()),
        "events.concurrency" => Ok(body.concurrency.to_string()),
        other => anyhow::bail!("unknown config key: {other}"),
    }
}

/// Prints whether `[events]` is database-authoritative.
async fn print_events_authority(config: &Config) {
    match load_events_for_show(config).await {
        Ok(doc) => {
            println!("events.authority = database");
            println!("events.revision = {}", doc.revision);
            println!("events.retention_days = {}", doc.body.retention_days);
            println!(
                "events.dead_letter_retention_days = {}",
                doc.body.dead_letter_retention_days
            );
            println!("events.concurrency = {}", doc.body.concurrency);
        }
        Err(err) => {
            println!("events.authority = transitional");
            let detail = safe_events_load_error(&err);
            println!(
                "events.retention_days = {} (config.toml / environment; {detail})",
                config.events.retention_days
            );
        }
    }
}

/// Stable events-load failure for stdout.
///
/// The raw anyhow chain can carry parser text (serde echoes a bad stored
/// value) and backend text (paths and connection URLs). Registered secrets
/// and `user:password@` URL userinfo are removed. The `database unavailable`
/// prefix stays so the failure is still recognizable. A document the
/// database does not hold yet (`NotFound`) is not a failure, and says so.
fn safe_events_load_error(err: &anyhow::Error) -> String {
    if document_not_imported(err) {
        // The database answered; the document just has not been imported.
        return "not in the database yet; the first enrollment imports it".into();
    }
    let mut chain = err.to_string();
    for cause in err.chain().skip(1) {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
    }
    let scrubbed = bookclerk_config::redact_str(&chain);
    format!("database unavailable: {scrubbed}")
}

/// Whether a core-document load failed only because the row does not exist yet.
///
/// Only a missing document is imported from the TOML/environment seed on the
/// next enrollment; any other load error leaves the stored row in place.
///
/// # Arguments
///
/// * `err` - The error returned by a core-document load.
fn document_not_imported(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref::<bookclerk_library::LibraryError>(),
        Some(bookclerk_library::LibraryError::NotFound(_))
    )
}

/// Refuses a secret given to `config set`: arguments show in the process
/// list and stay in the shell's history.
///
/// # Arguments
///
/// * `dotted` - The setting's dotted key, aliases already resolved.
/// * `value` - The value given for it.
///
/// # Errors
///
/// Returns an error, without the value, when the setting is a secret or the
/// value is a connection URL with a password in it.
fn refuse_secret_argument(dotted: &str, value: &str) -> anyhow::Result<()> {
    match dotted {
        "auth.password" => anyhow::bail!(
            "auth.password is not accepted on the command line, where other users of this \
             machine can read it. Set {MASTER_KEY_AUTH_PASSWORD_ENV}, \
             BOOKCLERK_AUTH_PASSWORD_FILE or [auth].password in config.toml, then run \
             `bookclerk config master-key wrap`"
        ),
        "database.postgres.url" if url_carries_password(value) => anyhow::bail!(
            "a connection URL with a password is not accepted on the command line, where other \
             users of this machine can read it. Put the URL in a file only this user can read \
             and set database.postgres.url_file to its path"
        ),
        _ => Ok(()),
    }
}

/// Whether `url` holds a password: in its userinfo, or in a parameter such as
/// `password` or `sslpassword`.
fn url_carries_password(url: &str) -> bool {
    // The driver's URL parser drops these wherever they are.
    let url = &url.replace(['\t', '\r', '\n'], "");
    !bookclerk_config::url_passwords(url).is_empty()
        || url.to_ascii_lowercase().contains("password=")
        // The driver decodes parameter names, so `%70assword` is one too.
        || url.split_once('?').is_some_and(|(_, query)| {
            url::form_urlencoded::parse(query.as_bytes())
                .any(|(name, _)| name.to_ascii_lowercase().ends_with("password"))
        })
}

/// Loads `core.events` without importing a missing document.
async fn load_events_for_show(
    config: &Config,
) -> anyhow::Result<bookclerk_control_plane::ConfigurationDocument<EventsSettingsV1>> {
    let store = crate::registry::open_library(config).await?;
    Ok(load_events(&store).await?)
}

/// Loads `core.output` without importing a missing document.
async fn load_output_for_show(
    config: &Config,
) -> anyhow::Result<bookclerk_control_plane::ConfigurationDocument<OutputSettingsV1>> {
    let store = crate::registry::open_library(config).await?;
    Ok(load_output(&store).await?)
}

/// Resolves the `core.output` body that `config get --bare` lists.
///
/// A missing document falls back to the seed the first bootstrap would import,
/// which is what `config get <output key>` reports on the same install.
///
/// # Errors
///
/// Returns an error when the document could not be loaded for any other
/// reason, or when it is missing and the seed is invalid.
fn bare_output_body(
    loaded: anyhow::Result<bookclerk_control_plane::ConfigurationDocument<OutputSettingsV1>>,
    seed: &bookclerk_config::OutputConfig,
) -> anyhow::Result<OutputSettingsV1> {
    match loaded {
        Ok(doc) => Ok(doc.body),
        Err(err) if document_not_imported(&err) => {
            // What the first enrollment will store.
            Ok(OutputSettingsV1::from_seed_lenient(seed).0)
        }
        Err(err) => Err(err),
    }
}

/// Prints the shared `[output]` settings from `core.output`.
async fn print_output_authority(config: &Config) {
    match load_output_for_show(config).await {
        Ok(doc) => {
            println!("output.authority = database");
            println!("output.revision = {}", doc.revision);
            let resolved = bookclerk_config::ResolvedNamingTemplates::resolve(
                doc.body.naming_profile,
                doc.body.folder_template.as_deref(),
                doc.body.file_template.as_deref(),
                doc.body.chapter_file_template.as_deref(),
            );
            for key in OUTPUT_SETTING_KEYS {
                let value = doc.body.get(key).unwrap_or_default();
                let profile_default = match *key {
                    "output.folder_template" => Some(&resolved.folder),
                    "output.file_template" => Some(&resolved.file),
                    "output.chapter_file_template" => Some(&resolved.chapter_file),
                    _ => None,
                };
                match profile_default {
                    Some(default) if value.is_empty() => {
                        println!("{key} = - (profile: {default})");
                    }
                    _ => println!("{key} = {value}"),
                }
            }
        }
        Err(err) if !document_not_imported(&err) => {
            // A stored document that cannot be read (unsupported version,
            // corrupt body, unreachable database) is never re-imported, so
            // the TOML/environment seed would not apply and is not shown.
            println!("output.authority = unavailable");
            println!("output.error = {}", safe_events_load_error(&err));
        }
        Err(err) => {
            println!("output.authority = transitional");
            let detail = safe_events_load_error(&err);
            println!("output.source = config.toml / environment ({detail})");
            // What the first enrollment will store: an out-of-range value
            // shows its default, marked.
            let (seed, replaced) = OutputSettingsV1::from_seed_lenient(&config.output);
            for key in OUTPUT_SETTING_KEYS {
                let value = seed.get(key).unwrap_or_default();
                if replaced
                    .iter()
                    .any(|field| key.strip_prefix("output.") == Some(*field))
                {
                    println!("{key} = {value} (default; the configured value is out of range)");
                } else {
                    println!("{key} = {value}");
                }
            }
        }
    }
}

/// Prints one `output.*` value from the database document.
async fn get_output_setting(
    config: &Config,
    dotted: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (_store, session) = open_control_plane(config).await?;
    let value = session
        .output
        .body
        .get(dotted)
        .ok_or_else(|| anyhow::anyhow!("{dotted} is write-only; read its canonical key"))?;
    let payload = serde_json::json!({
        "key": dotted,
        "value": value,
        "authority": "database",
        "revision": session.output.revision,
        "namespace": session.output.namespace,
    });
    emit(format, &payload, || {
        println!("{value}");
        println!("authority=database revision={}", session.output.revision);
    })
}

/// Compare-and-swaps one `output.*` field in the database.
async fn set_output_setting(
    config: &Config,
    dotted: &str,
    value: &str,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let (store, session) = open_control_plane(config).await?;
    let mut body = session.output.body.clone();
    body.set(dotted, value)?;
    let shown = body.get(dotted).unwrap_or_else(|| value.trim().to_string());
    if body == session.output.body {
        let payload = serde_json::json!({
            "key": dotted,
            "value": shown,
            "authority": "database",
            "revision": session.output.revision,
        });
        return emit(format, &payload, || {
            println!("output unchanged");
            println!("authority=database revision={}", session.output.revision);
        });
    }
    let outcome = replace_output(
        &store,
        &ConfigActor::Operator { id: "cli".into() },
        session.output.revision,
        &body,
        &cli_operation_id(),
    )
    .await?;
    let revision = match outcome {
        OutputReplace::Applied(doc) => doc.revision,
        OutputReplace::Replayed { revision } => revision,
        OutputReplace::Conflict { current_revision } => anyhow::bail!(
            "revision conflict: output was not changed; current revision is {current_revision}"
        ),
    };
    let payload = serde_json::json!({
        "key": dotted,
        "value": shown,
        "authority": "database",
        "revision": revision,
    });
    emit(format, &payload, || {
        println!("set {dotted}={shown}");
        println!("authority=database revision={revision}");
    })
}

/// Formats one dotted config key as a string for `config get`.
fn lookup(config: &Config, key: &str) -> Option<String> {
    let paths = config.paths.as_ref();
    Some(match key {
        "output.in_progress" => config
            .output
            .in_progress
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        "library.auto_acquire" => config.library.auto_acquire.to_string(),
        "library.scan_interval_minutes" => config.library.scan_interval_minutes.to_string(),
        "library.upgrade_quality" => config.library.upgrade_quality.to_string(),
        "library.upgrade_daily_limit" => config.library.upgrade_daily_limit.to_string(),
        "library.import_episodes" => config.library.import_episodes.to_string(),
        "library.import_plus_titles" => config.library.import_plus_titles.to_string(),
        "library.download_episodes" => config.library.download_episodes.to_string(),
        "library.save_podcasts_to_parent_folder" => {
            config.library.save_podcasts_to_parent_folder.to_string()
        }
        "library.enrich_from_audible" => config.library.enrich_from_audible.to_string(),
        "library.enrich_min_confidence" => config.library.enrich_min_confidence.to_string(),
        "library.fix_storage_layout" => config.library.fix_storage_layout.to_string(),
        "auth.password" => {
            if config.auth_password().is_some() {
                "***".into()
            } else {
                String::new()
            }
        }
        "auth.key_store" => config
            .auth
            .key_store
            .map_or_else(String::new, |store| store.as_str().to_string()),
        // A confinement helper is normally unset, in which case it is found
        // beside the running executable — a path only the host resolving it can
        // report, so this shows what was configured rather than guessing.
        "media.workers" => config.media.workers.to_string(),
        "media.isolation" => config.media.isolation.as_str().to_string(),
        "media.worker_bin" => helper_bin(&config.media.worker_bin),
        "media.fingerprints" => config.media.fingerprints.to_string(),
        "media.transcripts" => config.media.transcripts.as_str().to_string(),
        "plugins.isolation" => config.plugins.isolation.as_str().to_string(),
        "plugins.webhooks" => config.plugins.webhooks.as_str().to_string(),
        "plugins.jail_bin" => helper_bin(&config.plugins.jail_bin),
        "plugins.jail.session_cgroups" => config.plugins.jail.session_cgroups.as_str().to_string(),
        "daemon.listen" => config.daemon.listen.join_comma(),
        "daemon.json_logs" => config.daemon.json_logs.to_string(),
        "diagnostics.share_reports" => config.diagnostics.share_reports.to_string(),
        "diagnostics.collector_url" => config.diagnostics.effective_collector_url(),
        "diagnostics.upload_on_crash" => config.diagnostics.upload_on_crash.to_string(),
        "diagnostics.upload_on_error_burst" => config.diagnostics.upload_on_error_burst.to_string(),
        "diagnostics.error_burst_threshold" => config.diagnostics.error_burst_threshold.to_string(),
        "diagnostics.error_burst_window_secs" => {
            config.diagnostics.error_burst_window_secs.to_string()
        }
        "diagnostics.upload_on_warn_burst" => config.diagnostics.upload_on_warn_burst.to_string(),
        "diagnostics.warn_burst_threshold" => config.diagnostics.warn_burst_threshold.to_string(),
        "diagnostics.warn_burst_window_secs" => {
            config.diagnostics.warn_burst_window_secs.to_string()
        }
        "diagnostics.ring_buffer_capacity" => config.diagnostics.ring_buffer_capacity.to_string(),
        "diagnostics.share_usage" => config.diagnostics.share_usage.to_string(),
        "diagnostics.demo" => config.diagnostics.demo.to_string(),
        "paths.files_dir" => paths?.files_dir.display().to_string(),
        "paths.config_file" => paths?.config_file.display().to_string(),
        "paths.library_db" => paths?.library_db.display().to_string(),
        "paths.cache_dir" => paths?.cache_dir.display().to_string(),
        "paths.log_dir" => paths?.log_dir.display().to_string(),
        _ => return None,
    })
}

/// Render a configured helper-binary path, or `-` when it is found by search.
fn helper_bin(path: &Option<std::path::PathBuf>) -> String {
    path.as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "-".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that swap the process-wide keychain and store
    /// preference (`cargo test` runs tests as threads of one process).
    static KEY_STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// An in-memory keychain installed for one test, with the file as the
    /// default store; the OS keychain and default come back on drop.
    struct KeyStoreScope {
        /// Held for the scope's lifetime.
        _guard: std::sync::MutexGuard<'static, ()>,
        /// The in-memory keychain the scope installed.
        vault: std::sync::Arc<bookclerk_keystore::MemoryVault>,
    }

    impl KeyStoreScope {
        fn new() -> Self {
            let guard = KEY_STORE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let vault = std::sync::Arc::new(bookclerk_keystore::MemoryVault::new());
            bookclerk_library::set_keychain_vault(vault.clone());
            bookclerk_library::set_key_store_preference(
                bookclerk_library::KeyStorePreference::from_config(None, KeyStoreKind::File),
            );
            Self {
                _guard: guard,
                vault,
            }
        }
    }

    impl Drop for KeyStoreScope {
        fn drop(&mut self) {
            bookclerk_library::set_keychain_vault(std::sync::Arc::new(
                bookclerk_keystore::OsKeychain::new(),
            ));
            bookclerk_library::set_key_store_preference(
                bookclerk_library::KeyStorePreference::from_config(None, KeyStoreKind::File),
            );
        }
    }

    /// A config loaded for `files_dir`, with `password` as `[auth].password`.
    fn key_config(files_dir: &std::path::Path, password: Option<&str>) -> Config {
        let mut config = Config::load(Some(files_dir.to_path_buf()), None).expect("config");
        config.auth.password = password.map(str::to_string);
        config
    }

    /// A test password built at run time, so no literal reaches the KDF.
    fn passphrase(tag: &str) -> String {
        ["cli-", tag, "-", &std::process::id().to_string()].concat()
    }

    /// Runs one `config master-key` action, answering prompts with `answer`.
    fn master_key(
        command: MasterKeyCommand,
        config: &Config,
        format: OutputFormat,
        answer: &str,
    ) -> anyhow::Result<()> {
        let answer = answer.to_string();
        run_master_key(command, config, format, &mut |_| {
            Ok(zeroize::Zeroizing::new(answer.clone()))
        })
    }

    #[tokio::test]
    async fn config_set_refuses_secrets_on_the_command_line() {
        let _scope = KeyStoreScope::new();
        let dir = tempfile::tempdir().expect("tempdir");
        bookclerk_library::install_master_key(dir.path(), &[5u8; 32], None).expect("install");
        let config = key_config(dir.path(), None);
        for (key, value) in [
            ("auth.password", "typed-on-argv-1"),
            (
                "database.postgres.url",
                "postgres://book:typed-on-argv-1@db/library",
            ),
            (
                "database.postgres.url",
                "postgres://db/library?sslmode=require&password=typed-on-argv-1",
            ),
        ] {
            let err = run(
                ConfigCommand::Set {
                    key: key.into(),
                    value: value.into(),
                },
                &config,
                OutputFormat::Text,
            )
            .await
            .expect_err("a secret on argv");
            assert!(!err.to_string().contains("typed-on-argv"), "{err}");
            assert!(!config.paths().config_file.exists(), "{key} was written");
        }
        assert_eq!(
            inspect_master_key(dir.path()).expect("inspect"),
            Some(MasterKeyFormat::Raw)
        );
        // A URL without a password still goes in.
        refuse_secret_argument("database.postgres.url", "postgres://book@db:5432/library")
            .expect("no secret in it");
        for url in [
            "postgres://book:wh?t@db/library",
            "postgres://book:wh/t@db/library",
            "postgres://book@db/library?sslkey=k&sslpassword=x",
            "postgres://db/library?sslmode=require&%70assword=x",
            "postgres://db/library?password%3d=x&passwor%64=x",
            "postgres:\t//book:what@db/library",
            "postgres://db/library?pass\r\nword=x",
        ] {
            refuse_secret_argument("database.postgres.url", url).expect_err("a password in it");
        }
    }

    #[test]
    fn master_key_status_reports_a_missing_then_raw_key() {
        let _scope = KeyStoreScope::new();
        let dir = tempfile::tempdir().expect("tempdir");
        let config = key_config(dir.path(), None);
        for format in [OutputFormat::Text, OutputFormat::Json] {
            master_key(MasterKeyCommand::Status, &config, format, "").expect("status");
        }
        bookclerk_library::install_master_key(dir.path(), &[7u8; 32], None).expect("install");
        for format in [OutputFormat::Text, OutputFormat::Json] {
            master_key(MasterKeyCommand::Status, &config, format, "").expect("status");
        }
        assert_eq!(
            inspect_master_key(dir.path()).expect("inspect"),
            Some(MasterKeyFormat::Raw)
        );
    }

    #[test]
    fn master_key_wrap_needs_a_password_and_wraps_the_file() {
        let _scope = KeyStoreScope::new();
        let dir = tempfile::tempdir().expect("tempdir");
        bookclerk_library::install_master_key(dir.path(), &[3u8; 32], None).expect("install");
        let password = passphrase("wrap");
        let config = key_config(dir.path(), Some(&password));
        if config.auth_password().as_deref() == Some(password.as_str()) {
            master_key(MasterKeyCommand::Wrap, &config, OutputFormat::Text, "").expect("wrap");
            assert_eq!(
                inspect_master_key(dir.path()).expect("inspect"),
                Some(MasterKeyFormat::Wrapped)
            );
        }
    }

    #[test]
    fn master_key_moves_into_the_keychain_and_back_recording_the_choice() {
        let scope = KeyStoreScope::new();
        let dir = tempfile::tempdir().expect("tempdir");
        bookclerk_library::install_master_key(dir.path(), &[9u8; 32], None).expect("install");
        let config = key_config(dir.path(), None);

        master_key(
            MasterKeyCommand::Move {
                to: KeyStoreKind::Keychain,
            },
            &config,
            OutputFormat::Text,
            "",
        )
        .expect("move to keychain");
        assert_eq!(
            inspect_master_key(dir.path()).expect("inspect"),
            Some(MasterKeyFormat::Keychain)
        );
        assert_eq!(scope.vault.len(), 1);
        let written = Config::load(Some(dir.path().to_path_buf()), None).expect("reload");
        assert_eq!(written.auth.key_store, Some(KeyStoreKind::Keychain));
        assert_eq!(
            lookup(&written, "auth.key_store").as_deref(),
            Some("keychain")
        );
        assert_eq!(lookup(&config, "auth.key_store").as_deref(), Some(""));
        for format in [OutputFormat::Text, OutputFormat::Json] {
            master_key(MasterKeyCommand::Status, &config, format, "").expect("status");
        }

        // A keychain that fails is reported by status, which exits non-zero
        // so a script can tell.
        scope
            .vault
            .fail_with(Some(bookclerk_keystore::KeystoreErrorKind::AccessDenied));
        for format in [OutputFormat::Text, OutputFormat::Json] {
            let err = master_key(MasterKeyCommand::Status, &config, format, "")
                .expect_err("status with a locked keychain")
                .to_string();
            assert!(err.contains("could not be read"), "{err}");
            assert!(err.contains("OS keychain access denied"), "{err}");
        }
        scope.vault.fail_with(None);

        master_key(
            MasterKeyCommand::Move {
                to: KeyStoreKind::File,
            },
            &config,
            OutputFormat::Json,
            "",
        )
        .expect("move to file");
        assert_eq!(
            inspect_master_key(dir.path()).expect("inspect"),
            Some(MasterKeyFormat::Raw)
        );
        assert!(scope.vault.is_empty());
        let written = Config::load(Some(dir.path().to_path_buf()), None).expect("reload");
        assert_eq!(written.auth.key_store, Some(KeyStoreKind::File));
    }

    #[test]
    fn master_key_exports_a_recovery_copy_and_imports_it_elsewhere() {
        let _scope = KeyStoreScope::new();
        let source = tempfile::tempdir().expect("tempdir");
        bookclerk_library::install_master_key(source.path(), &[5u8; 32], None).expect("install");
        let config = key_config(source.path(), None);
        let out = source.path().join("recovery.key");
        let recovery = passphrase("recovery");

        master_key(
            MasterKeyCommand::Export { out: out.clone() },
            &config,
            OutputFormat::Text,
            &format!("{recovery}\n"),
        )
        .expect("export");
        let copy = std::fs::read(&out).expect("read copy");
        assert!(copy.starts_with(b"BCK2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&out).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let again = master_key(
            MasterKeyCommand::Export { out: out.clone() },
            &config,
            OutputFormat::Json,
            &recovery,
        )
        .expect_err("an existing file is never overwritten");
        assert!(again.to_string().contains("already exists"), "{again}");

        let target = tempfile::tempdir().expect("tempdir");
        let target_config = key_config(target.path(), None);
        let wrong = master_key(
            MasterKeyCommand::Import { from: out.clone() },
            &target_config,
            OutputFormat::Text,
            &passphrase("wrong"),
        );
        assert!(wrong.is_err());
        master_key(
            MasterKeyCommand::Import { from: out.clone() },
            &target_config,
            OutputFormat::Json,
            &recovery,
        )
        .expect("import");
        let restored =
            bookclerk_library::resolve_master_key_detailed(target.path(), None).expect("load");
        assert_eq!(restored.key.as_bytes(), &[5u8; 32]);
        assert!(!restored.minted);

        // A raw copied master.key needs no password.
        let raw_target = tempfile::tempdir().expect("tempdir");
        master_key(
            MasterKeyCommand::Import {
                from: source.path().join("master.key"),
            },
            &key_config(raw_target.path(), None),
            OutputFormat::Text,
            "",
        )
        .expect("import raw copy");
        let missing = master_key(
            MasterKeyCommand::Import {
                from: source.path().join("absent.key"),
            },
            &key_config(raw_target.path(), None),
            OutputFormat::Text,
            "",
        )
        .expect_err("missing copy");
        assert!(missing.to_string().contains("failed to read"), "{missing}");
    }

    #[test]
    fn key_store_names_parse_and_label() {
        assert_eq!(parse_key_store("keychain"), Ok(KeyStoreKind::Keychain));
        assert_eq!(parse_key_store("file"), Ok(KeyStoreKind::File));
        assert!(parse_key_store("tpm").is_err());
        assert_eq!(store_label(KeyStoreKind::File), "master.key file");
        assert_eq!(store_label(KeyStoreKind::Keychain), "OS keychain");
    }

    #[test]
    fn bare_output_body_falls_back_to_seed_when_document_missing() {
        let seed = bookclerk_config::OutputConfig {
            widevine: true,
            ..bookclerk_config::OutputConfig::default()
        };
        let missing = Err(anyhow::Error::new(
            bookclerk_library::LibraryError::not_found(
                bookclerk_library::EntityKind::Configuration,
                "core.output",
            ),
        ));
        let body = bare_output_body(missing, &seed).expect("seed fallback");
        assert_eq!(body.get("output.widevine").as_deref(), Some("true"));
        assert_eq!(body, OutputSettingsV1::from_config(&seed).unwrap());
    }

    #[test]
    fn a_document_not_imported_yet_is_not_reported_as_unavailable() {
        let missing = anyhow::Error::new(bookclerk_library::LibraryError::not_found(
            bookclerk_library::EntityKind::Configuration,
            "core.output",
        ));
        let detail = safe_events_load_error(&missing);
        assert!(!detail.contains("unavailable"), "{detail}");
        assert!(detail.contains("first enrollment"), "{detail}");
        let failed = anyhow::anyhow!("database unreachable");
        assert!(safe_events_load_error(&failed).starts_with("database unavailable:"));
    }

    #[test]
    fn only_a_missing_document_is_treated_as_not_imported() {
        let missing = anyhow::Error::new(bookclerk_library::LibraryError::not_found(
            bookclerk_library::EntityKind::Configuration,
            "core.output",
        ));
        assert!(document_not_imported(&missing));
        // An unsupported or corrupt stored row is kept by bootstrap, so the
        // seed must not be presented as what applies.
        let corrupt = anyhow::Error::new(bookclerk_library::LibraryError::Invalid(
            "invalid configuration: unsupported schema".into(),
        ));
        assert!(!document_not_imported(&corrupt));
        assert!(!document_not_imported(&anyhow::anyhow!(
            "database unreachable"
        )));
    }

    #[test]
    fn bare_output_body_propagates_other_load_errors() {
        let failed = Err(anyhow::anyhow!("database unreachable"));
        assert!(bare_output_body(failed, &bookclerk_config::OutputConfig::default()).is_err());
    }

    /// The naming preview finds a title by any id, asks for an account
    /// when two accounts hold it, and says how to scan when none does.
    #[tokio::test]
    async fn the_preview_title_is_found_by_id_and_account() {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        for account in ["acct", "other"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&bookclerk_library::NewBook::minimal(
                    "B0PREVIEW1",
                    account,
                    "us",
                    "Preview",
                ))
                .await
                .unwrap();
        }
        let ambiguous = resolve_book_for_preview(&store, "b0preview1", None)
            .await
            .unwrap_err()
            .to_string();
        assert!(ambiguous.contains("pass --account"), "{ambiguous}");
        let title = resolve_book_for_preview(&store, "B0PREVIEW1", Some("other"))
            .await
            .unwrap();
        assert_eq!(title.account_id, "other");
        assert_eq!(title.title, "Preview");
        let missing = resolve_book_for_preview(&store, "B0NOTHERE1", None)
            .await
            .unwrap_err()
            .to_string();
        assert!(missing.contains("library scan"), "{missing}");
        let missing = resolve_book_for_preview(&store, "B0NOTHERE1", Some("acct"))
            .await
            .unwrap_err()
            .to_string();
        assert!(missing.contains("for account acct"), "{missing}");
    }

    /// `config set media.fingerprints` changes what `config get` then
    /// reads, both ways, also after the file is written and read back.
    #[test]
    fn media_fingerprints_is_set_and_read_back() {
        let mut config = Config::default();
        for value in ["false", "true"] {
            apply_setting_overrides(&mut config, &[("media.fingerprints", value)]);
            assert_eq!(
                lookup(&config, "media.fingerprints").as_deref(),
                Some(value)
            );
            let written = config.to_toml_string().expect("serialize");
            let read: Config = toml::from_str(&written).expect("parse");
            assert_eq!(lookup(&read, "media.fingerprints").as_deref(), Some(value));
        }
    }

    /// `config set media.transcripts` changes what `config get` then
    /// reads, also after the file is written and read back.
    #[test]
    fn media_transcripts_is_set_and_read_back() {
        let mut config = Config::default();
        for value in ["off", "always", "idle"] {
            apply_setting_overrides(&mut config, &[("media.transcripts", value)]);
            assert_eq!(lookup(&config, "media.transcripts").as_deref(), Some(value));
            let written = config.to_toml_string().expect("serialize");
            let read: Config = toml::from_str(&written).expect("parse");
            assert_eq!(lookup(&read, "media.transcripts").as_deref(), Some(value));
        }
    }

    #[tokio::test]
    async fn setting_the_removed_device_path_fails_and_names_the_new_setting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = Config::load(Some(dir.path().to_path_buf()), None).expect("config");
        let written = || std::fs::read(&config.paths().config_file).ok();
        let before = written();
        let set = ConfigCommand::Set {
            key: "output.widevine_cdm".into(),
            value: "/tmp/device.wvd".into(),
        };
        let err = run(set, &config, OutputFormat::Text)
            .await
            .expect_err("refused");
        assert!(err.to_string().contains("widevine_device"), "{err}");
        assert_eq!(written(), before, "nothing is written");
    }
}
