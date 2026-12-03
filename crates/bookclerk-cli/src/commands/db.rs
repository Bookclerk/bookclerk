//! `bookclerk db` — schema state, backups, and explicit migrate.

use std::path::{Path, PathBuf};

use bookclerk_config::Config;
use bookclerk_library::migrations::host_migration_plan;
use bookclerk_library::{
    archive_backup, backup_library, current_schema_state, ensure_restore_target_is_replaceable,
    extract_backup_archive, list_backups, min_supported_schema_version, prune_automatic_backups,
    resolve_backup_spec, restore_backup, restore_backup_in_repo, verify_recovery_point,
    BackupReason, BackupRepository, BackupRequest, BackupResolve, CanonicalRestoreOpts,
    SchemaApplyOptions, SchemaBackupOpts, SchemaState, SCHEMA_VERSION,
};
use clap::Subcommand;
use sea_orm::DatabaseConnection;
use serde_json::json;

use crate::format_out::{emit, OutputFormat};

#[derive(Debug, Subcommand)]
/// Host schema versioning, backups, and explicit ups/downs (`migrate --to`).
pub enum DbCommand {
    /// Show this binary's frozen plan and the database's explicit schema state.
    Version,
    /// Canonical Bookclerk backup (logically full recovery points).
    Backup {
        #[command(subcommand)]
        /// Nested `backup` verb (`create`, `list`, `verify`, `prune`).
        command: BackupCommand,
    },
    /// Restore schema and data from a recovery-point id, archive, or timestamp.
    Restore {
        /// Recovery-point id, `.tar.gz` archive, or `created_at` prefix.
        ///
        /// Restores onto the currently configured database adapter (not
        /// necessarily the adapter that captured the backup).
        #[arg(long)]
        from: String,
    },
    /// Apply frozen ups or reversible downs to reach `--to`.
    Migrate {
        /// Target frozen schema version (defaults to this binary's [`SCHEMA_VERSION`]).
        #[arg(long)]
        to: Option<i64>,
        /// Include plugin-owned database bindings in the pre-migrate backup.
        #[arg(long)]
        include_plugin_databases: bool,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk db backup` verbs.
pub enum BackupCommand {
    /// Write a manual recovery point under `files_dir/backups/`.
    Create {
        /// Optional `.tar.gz` destination for this recovery point.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Capture plugin-owned database bindings in portable Bookclerk SQL.
        ///
        /// Plugin schema migration remains plugin-owned. Each database unit is
        /// replaced completely; a multi-database bundle is not one transaction.
        #[arg(long)]
        include_plugin_databases: bool,
    },
    /// List recovery points oldest-first.
    List,
    /// Verify a recovery point (objects, schema, typed rows) without restoring.
    Verify {
        /// Recovery-point id, archive, or `created_at` prefix.
        #[arg(long)]
        from: String,
    },
    /// Prune automatic pre-migrate recovery points and unreferenced objects.
    ///
    /// Manual backups are never removed.
    Prune,
}

/// Dispatches a `bookclerk db` verb.
pub async fn run(command: DbCommand, config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    match command {
        DbCommand::Version => run_version(config, format).await,
        DbCommand::Backup { command } => match command {
            BackupCommand::Create {
                path,
                include_plugin_databases,
            } => run_backup_create(config, format, path, include_plugin_databases).await,
            BackupCommand::List => run_backup_list(config, format).await,
            BackupCommand::Verify { from } => run_backup_verify(config, format, from).await,
            BackupCommand::Prune => run_backup_prune(config, format).await,
        },
        DbCommand::Restore { from } => run_restore(config, format, from).await,
        DbCommand::Migrate {
            to,
            include_plugin_databases,
        } => {
            run_migrate(
                config,
                format,
                to.unwrap_or(SCHEMA_VERSION),
                include_plugin_databases,
            )
            .await
        }
    }
}

/// Opens the library guest without applying host schema (CLI migrate / version).
async fn open_unmigrated(
    config: &Config,
) -> anyhow::Result<(DatabaseConnection, bookclerk_plugin_abi::DbCapabilities)> {
    let (db, caps, _) = open_unmigrated_with_guest(config).await?;
    Ok((db, caps))
}

/// [`open_unmigrated`], also returning the guest that holds the library
/// session, so backup and restore open their unit handles on that session.
async fn open_unmigrated_with_guest(
    config: &Config,
) -> anyhow::Result<(
    DatabaseConnection,
    bookclerk_plugin_abi::DbCapabilities,
    std::sync::Arc<bookclerk_plugin_host::ExternalDatabase>,
)> {
    let registry = bookclerk_plugin_host::load_external_database(config).await?;
    let ext = registry.active().ok_or_else(|| {
        anyhow::anyhow!("no active database plugin — stage and enable [database].plugin")
    })?;
    let (db, caps) = ext.connect_without_migrate(config).await?;
    bookclerk_library::require_schema_migrations(&caps)?;
    Ok((db, caps, ext))
}

/// Backup options used before an explicit CLI migrate.
async fn apply_opts(
    config: &Config,
    db: &DatabaseConnection,
    state: &SchemaState,
    include_plugin_databases: bool,
    caps: &bookclerk_plugin_abi::DbCapabilities,
) -> anyhow::Result<SchemaApplyOptions> {
    let backend_at_capture = bookclerk_plugin_host::backup_adapter_id(&config.database.plugin);
    let registry = bookclerk_plugin_host::load_external_database(config).await?;
    let ext = registry.active().ok_or_else(|| {
        anyhow::anyhow!("no active database plugin — stage and enable [database].plugin")
    })?;
    let plugin_units = if include_plugin_databases && !matches!(state, SchemaState::Uninitialized) {
        bookclerk_plugin_host::export_registered_plugin_units(&ext, config, db)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?
    } else {
        Vec::new()
    };
    Ok(SchemaApplyOptions {
        backup: Some(SchemaBackupOpts {
            files_dir: config.paths().files_dir.clone(),
            include_plugin_databases,
            consistent_backup_read: caps.supports_consistent_backup_read(),
            backend_at_capture,
            max_result_rows: caps.max_result_rows,
            max_result_bytes: caps.max_result_bytes,
            max_atomic_result_bytes: caps.max_atomic_result_bytes,
            plugin_units,
            adapter: Some(ext.library_backup_ops()),
            handles: Some(ext.library_unit_handles(caps.clone())),
        }),
    })
}

/// Prints this binary's frozen plan and the database's [`SchemaState`].
async fn run_version(config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    let (db, _) = open_unmigrated(config).await?;
    let state = current_schema_state(&db).await?;
    let plan = host_migration_plan();
    let frozen = state.frozen_version();
    let step = frozen.and_then(|v| plan.iter().find(|s| s.version == v));
    let payload = json!({
        "binary_frozen_plan_version": SCHEMA_VERSION,
        "min_supported_schema_version": min_supported_schema_version(),
        "database_schema_state": state.display(),
        "database_frozen_version": frozen,
        "checksum": state.checksum(),
        "introduced_in": step.map(|s| s.introduced_in),
        "app_version": env!("CARGO_PKG_VERSION"),
        "reversible": step.map(|s| s.reversible()).unwrap_or(false),
    });
    emit(format, &payload, || {
        println!(
            "binary frozen plan {}  database {}  app {}",
            SCHEMA_VERSION,
            state,
            env!("CARGO_PKG_VERSION")
        );
    })
}

/// Writes a manual recovery point and optionally packages `--path` as `.tar.gz`.
async fn run_backup_create(
    config: &Config,
    format: OutputFormat,
    path: Option<PathBuf>,
    include_plugin_databases: bool,
) -> anyhow::Result<()> {
    let (db, caps, ext) = open_unmigrated_with_guest(config).await?;
    if !caps.supports_consistent_backup_read() {
        anyhow::bail!(
            "database adapter does not advertise consistentBackupRead; backup is unsupported"
        );
    }
    let state = current_schema_state(&db).await?;
    let backend_at_capture = bookclerk_plugin_host::backup_adapter_id(&config.database.plugin);
    let plugin_units = if include_plugin_databases && !matches!(state, SchemaState::Uninitialized) {
        bookclerk_plugin_host::export_registered_plugin_units(&ext, config, &db)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?
    } else {
        Vec::new()
    };
    let req = BackupRequest {
        files_dir: config.paths().files_dir.clone(),
        schema_state: state,
        reason: BackupReason::Manual,
        to_version: 0,
        include_plugin_databases,
        consistent_backup_read: true,
        backend_at_capture,
        max_result_rows: caps.max_result_rows,
        max_result_bytes: caps.max_result_bytes,
        max_atomic_result_bytes: caps.max_atomic_result_bytes,
        plugin_units,
        adapter: Some(ext.library_backup_ops()),
        handles: Some(ext.library_unit_handles(caps.clone())),
        in_process: false,
    };
    let outcome = backup_library(&db, &req)
        .await?
        .ok_or_else(|| anyhow::anyhow!("database is uninitialized; nothing to back up"))?;
    let mut archive = None;
    if let Some(dest) = path {
        if is_tar_gz(&dest) {
            archive_backup(&config.paths().files_dir, &outcome.manifest.id, &dest)?;
            archive = Some(dest.display().to_string());
        } else {
            anyhow::bail!("--path must be a .tar.gz archive for a recovery point");
        }
    }
    let payload = json!({
        "id": outcome.manifest.id,
        "dir": outcome.dir.display().to_string(),
        "schema_state": outcome.manifest.schema_state,
        "reason": outcome.manifest.reason,
        "sql_contract_version": outcome.manifest.sql_contract_version,
        "units": outcome.manifest.units.len(),
        "archive": archive,
    });
    emit(format, &payload, || {
        println!("backup {}", outcome.manifest.id);
    })
}

/// Lists catalog recovery points by time.
async fn run_backup_list(config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    let entries = list_backups(&config.paths().files_dir)?;
    let payload = json!(entries
        .iter()
        .map(|e| json!({
            "id": e.manifest.id,
            "created_at": e.manifest.created_at,
            "schema_state": e.manifest.schema_state,
            "reason": e.manifest.reason,
        }))
        .collect::<Vec<_>>());
    emit(format, &payload, || {
        if entries.is_empty() {
            println!("no backups");
        }
        for entry in &entries {
            println!(
                "{}  {}  {}",
                entry.manifest.created_at, entry.manifest.id, entry.manifest.schema_state
            );
        }
    })
}

/// Verifies a recovery-point id or archive without restoring.
async fn run_backup_verify(
    config: &Config,
    format: OutputFormat,
    from: String,
) -> anyhow::Result<()> {
    let files_dir = config.paths().files_dir.clone();
    let (repo_root, id, is_archive, _unpack) = resolve_for_use(&files_dir, &from)?;
    let repo = if is_archive {
        BackupRepository::open_root(&repo_root)?
    } else {
        BackupRepository::open(&repo_root)?
    };
    let validated = verify_recovery_point(&repo, &id)?;
    let payload = json!({
        "id": validated.manifest.id,
        "schema_state": validated.manifest.schema_state,
        "units": validated.manifest.units.len(),
        "objects": validated.manifest.referenced_objects().len(),
        "ok": true,
    });
    emit(format, &payload, || {
        println!("verified {}", validated.manifest.id);
    })
}

/// Prune automatic pre-migrate recovery points; never deletes manuals.
async fn run_backup_prune(config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    let removed = prune_automatic_backups(&config.paths().files_dir)?;
    let payload = json!({ "removed_automatic": removed });
    emit(format, &payload, || {
        println!("pruned {removed} automatic recovery points");
    })
}

/// Restores schema and data from a recovery point.
async fn run_restore(config: &Config, format: OutputFormat, from: String) -> anyhow::Result<()> {
    let files_dir = config.paths().files_dir.clone();
    let (repo_root, id, is_archive, _unpack) = resolve_for_use(&files_dir, &from)?;

    let (db, caps, ext) = open_unmigrated_with_guest(config).await?;
    // The verified adapter decides, not the `[database].plugin` spelling: a
    // canonical PluginKey selector names D1 as well as the bare `d1` token.
    let d1 = is_d1(&ext);
    refuse_pinned_d1_database(d1, std::env::var_os(D1_DATABASE_ID_ENV).is_some())?;
    if !caps.supports_atomic_unit_restore() {
        anyhow::bail!(
            "database adapter does not advertise atomicUnitRestore; restore is unsupported"
        );
    }
    ensure_restore_target_is_replaceable(&db)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    // Where each plugin binding lives now: the library restore below puts
    // back the captured registry, which names the units at capture time.
    let live_bindings = bookclerk_plugin_host::capture_live_binding_units(ext.as_ref(), &db)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    let rebind = std::sync::Arc::new(LibraryRebind::new(config, d1));
    // Only D1 restores into a new unit this host can repoint; without a
    // rebind, any other adapter that tries is refused before it writes.
    let handles = if d1 {
        ext.library_unit_handles_with_rebind(caps.clone(), rebind.clone())
    } else {
        ext.library_unit_handles(caps.clone())
    };
    let opts = CanonicalRestoreOpts {
        adapter: Some(ext.library_backup_ops()),
        handles: Some(handles),
        ..CanonicalRestoreOpts::from_caps(&caps)?
    };
    let repo = if is_archive {
        BackupRepository::open_root(&repo_root)?
    } else {
        BackupRepository::open(&repo_root)?
    };
    let plan = if is_archive {
        restore_backup_in_repo(&db, &repo, &id, &opts).await?
    } else {
        restore_backup(&db, &repo_root, &id, &opts).await?
    };
    let rebound = rebind.rebound();
    if !plan.plugin_units.is_empty() {
        match &rebound {
            // The library now lives in a new unit: plugin units are recorded in
            // its registry, so reconnect to it first.
            Some((config, previous)) => {
                let cutover = |err: anyhow::Error| {
                    anyhow::anyhow!(
                        "the library was restored into D1 database {} and config.toml now \
                         names it (the previous database {previous} was kept), but restoring \
                         plugin databases failed: {err}",
                        config.database.d1.database_id
                    )
                };
                let (db, _, _) = open_unmigrated_with_guest(config).await.map_err(cutover)?;
                restore_plugins(config, &db, &repo, &plan.plugin_units, &live_bindings)
                    .await
                    .map_err(cutover)?;
            }
            None => {
                restore_plugins(config, &db, &repo, &plan.plugin_units, &live_bindings).await?;
            }
        }
    }
    let rebound_json = rebound.as_ref().map(|(config, previous)| {
        json!({
            "database_id": config.database.d1.database_id,
            "previous_database_id": previous,
        })
    });
    let payload = json!({
        "schema_state": plan.manifest.schema_state,
        "sql_contract_version": plan.manifest.sql_contract_version,
        "units": plan.manifest.units.len(),
        "from": from,
        "recovery_point": id,
        "partial_bundle_atomicity": "per-unit; not transactional across databases",
        "rebound_library": rebound_json,
    });
    emit(format, &payload, || {
        println!("restored {} from {from}", plan.manifest.schema_state);
        if let Some((config, previous)) = &rebound {
            println!(
                "the library now lives in D1 database {}; config.toml was updated. The \
                 previous database {previous} was kept: delete it once you no longer need it.",
                config.database.d1.database_id
            );
        }
    })
}

/// Environment variable that overrides `[database.d1].database_id` on every
/// load, so a restore cannot repoint the library through `config.toml`.
const D1_DATABASE_ID_ENV: &str = "BOOKCLERK_D1_DATABASE_ID";

/// Environment variable that overrides `[database].plugin` on every load.
const DATABASE_PLUGIN_ENV: &str = "BOOKCLERK_DATABASE_PLUGIN";

/// Environment variable that overrides `[database.d1].account_id`; any set
/// UTF-8 value, blank included, replaces the file's (see
/// `apply_env_overrides`).
const D1_ACCOUNT_ID_ENV: &str = "BOOKCLERK_D1_ACCOUNT_ID";

/// Whether the library's resolved database adapter is the verified
/// first-party D1 guest.
///
/// # Arguments
///
/// * `ext` - the active database adapter the library opened through.
fn is_d1(ext: &bookclerk_plugin_host::ExternalDatabase) -> bool {
    ext.first_party_kind() == Some(bookclerk_config::DatabasePluginKind::D1)
}

/// Refuses a D1 restore while [`D1_DATABASE_ID_ENV`] pins the database.
///
/// A D1 restore lands in a new database and records its id in
/// `config.toml`; the variable would win on the next load and point the
/// library back at the old database.
///
/// # Arguments
///
/// * `d1` - whether the library's resolved adapter is D1 (see [`is_d1`]).
/// * `pinned` - whether [`D1_DATABASE_ID_ENV`] is set in the environment.
///
/// # Errors
///
/// When the library uses D1 and the variable is set.
fn refuse_pinned_d1_database(d1: bool, pinned: bool) -> anyhow::Result<()> {
    if d1 && pinned {
        anyhow::bail!(
            "{D1_DATABASE_ID_ENV} is set: a D1 restore writes into a new database and records \
             its id in config.toml, which this variable would override. Unset it (keep \
             [database.d1].database_id in config.toml) and run the restore again"
        );
    }
    Ok(())
}

/// Repoints the library at the new unit a staged restore committed into.
///
/// Only D1 restores into a new unit: the new database id is written to
/// `[database.d1].database_id` in `config.toml` the moment the adapter
/// commits, so the library never names a half-restored database. The
/// previous database is kept for the operator to delete.
struct LibraryRebind {
    /// Configuration the restore started from.
    config: Config,
    /// Whether the resolved adapter is D1, the only one this host repoints.
    d1: bool,
    /// The `[database].plugin` selector the restore opened its adapter
    /// with, when it came from `config.toml`; a different value in the file
    /// at rebind time means the file no longer selects that adapter. `None`
    /// when [`DATABASE_PLUGIN_ENV`] chose the adapter, since the file does
    /// not decide it then.
    file_plugin: Option<String>,
    /// The `[database.d1].account_id` the restore wrote the new database
    /// into, when it came from `config.toml`; a different value in the file
    /// at rebind time means the new database id would be paired with
    /// another account. `None` when [`D1_ACCOUNT_ID_ENV`] chose the account.
    file_account: Option<String>,
    /// The configuration written after a rebind, and the database id it
    /// replaced.
    rebound: std::sync::Mutex<Option<(Config, String)>>,
}

impl LibraryRebind {
    /// A rebind for the library configured by `config`, whose resolved
    /// adapter is D1 when `d1` is set.
    fn new(config: &Config, d1: bool) -> Self {
        // The baseline is the selector the adapter was opened with, not a
        // fresh read: the file may already have changed since it was loaded.
        // As in `apply_env_overrides`, only a non-blank value overrides.
        let overridden =
            std::env::var(DATABASE_PLUGIN_ENV).is_ok_and(|value| !value.trim().is_empty());
        let file_plugin = (!overridden).then(|| config.database.plugin.clone());
        let file_account = file_account(config, std::env::var(D1_ACCOUNT_ID_ENV));
        Self {
            config: config.clone(),
            d1,
            file_plugin,
            file_account,
            rebound: std::sync::Mutex::new(None),
        }
    }

    /// The configuration after a rebind and the replaced database id, if a
    /// commit landed in a new unit.
    fn rebound(&self) -> Option<(Config, String)> {
        self.rebound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// The `[database.d1].account_id` a rebind holds the file to, or `None`
/// when [`D1_ACCOUNT_ID_ENV`] overrides it.
///
/// As in `apply_env_overrides`, only a value that reads as UTF-8 overrides
/// the file; a non-UTF-8 value is ignored there, so the file still decides.
///
/// # Arguments
///
/// * `config` - the configuration the restore started from.
/// * `env` - [`D1_ACCOUNT_ID_ENV`] as `std::env::var` read it.
fn file_account(config: &Config, env: Result<String, std::env::VarError>) -> Option<String> {
    env.is_err().then(|| config.database.d1.account_id.clone())
}

#[async_trait::async_trait]
impl bookclerk_library::UnitRebind for LibraryRebind {
    async fn rebind(&self, unit_ref: &str) -> bookclerk_library::Result<()> {
        let refuse = |why: String| bookclerk_library::LibraryError::Schema(why);
        if !self.d1 {
            return Err(refuse(format!(
                "database plugin `{}` restored the library into a new unit `{unit_ref}`, \
                 which this host can repoint only for D1",
                self.config.database.plugin
            )));
        }
        if std::env::var_os(D1_DATABASE_ID_ENV).is_some() {
            return Err(refuse(format!(
                "the library was restored into D1 database {unit_ref}, but \
                 {D1_DATABASE_ID_ENV} overrides config.toml; set it to \"{unit_ref}\""
            )));
        }
        let mut config = self.config.clone();
        let previous = std::mem::replace(&mut config.database.d1.database_id, unit_ref.into());
        let file = config.paths().config_file.clone();
        let unwritten = |err: String| {
            refuse(format!(
                "the library was restored into D1 database {unit_ref}, but {} could not be \
                 updated ({err}); set [database.d1].database_id = \"{unit_ref}\" by hand",
                file.display()
            ))
        };
        // Change only the database id in the file as it is now: it may have
        // been edited while the restore ran, and the loaded configuration
        // carries environment overrides that do not belong in it.
        let mut on_disk = if file.exists() {
            Config::from_toml_file(&file).map_err(|err| unwritten(err.to_string()))?
        } else {
            config.clone()
        };
        if let Some(started) = &self.file_plugin {
            if on_disk.database.plugin != *started {
                return Err(unwritten(format!(
                    "its [database].plugin changed from `{started}` to `{}` while the \
                     restore ran",
                    on_disk.database.plugin
                )));
            }
        }
        if let Some(started) = &self.file_account {
            if on_disk.database.d1.account_id != *started {
                return Err(unwritten(format!(
                    "its [database.d1].account_id changed from `{started}` to `{}` while \
                     the restore ran",
                    on_disk.database.d1.account_id
                )));
            }
        }
        on_disk.database.d1.database_id = unit_ref.into();
        on_disk
            .write_toml_file(&file)
            .map_err(|err| unwritten(err.to_string()))?;
        *self
            .rebound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((config, previous));
        Ok(())
    }
}

/// Restore plugin units onto the active adapter, replacing each binding in
/// the unit `live` named before the library restore.
async fn restore_plugins(
    config: &Config,
    db: &DatabaseConnection,
    repo: &BackupRepository,
    units: &[bookclerk_library::BackupUnit],
    live: &bookclerk_plugin_host::LiveBindingUnits,
) -> anyhow::Result<()> {
    let registry = bookclerk_plugin_host::load_external_database(config).await?;
    let ext = registry.active().ok_or_else(|| {
        anyhow::anyhow!("no active database plugin — stage and enable [database].plugin")
    })?;
    bookclerk_plugin_host::restore_plugin_backup_units(ext.as_ref(), config, db, repo, units, live)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))
}

/// Resolve `--from` to a repository root and recovery-point id.
fn resolve_for_use(
    files_dir: &Path,
    from: &str,
) -> anyhow::Result<(PathBuf, String, bool, UnpackCleanup)> {
    match resolve_backup_spec(files_dir, from)? {
        BackupResolve::Id(id) => Ok((files_dir.to_path_buf(), id, false, UnpackCleanup(None))),
        BackupResolve::Archive(archive) => {
            let unpack_root = files_dir.join("backups").join(format!(
                ".unpack-{}",
                chrono::Utc::now().format("%Y%m%dT%H%M%S%.fZ")
            ));
            extract_backup_archive(&archive, &unpack_root)?;
            let repo = BackupRepository::open_root(&unpack_root)?;
            let manifests = repo.list_manifests();
            let id = manifests
                .last()
                .map(|m| m.id.clone())
                .ok_or_else(|| anyhow::anyhow!("backup archive contains no recovery point"))?;
            Ok((
                unpack_root.clone(),
                id,
                true,
                UnpackCleanup(Some(unpack_root)),
            ))
        }
    }
}

/// Applies ups or last-reversible downs toward `target`.
async fn run_migrate(
    config: &Config,
    format: OutputFormat,
    target: i64,
    include_plugin_databases: bool,
) -> anyhow::Result<()> {
    let (db, caps) = open_unmigrated(config).await?;
    let state = current_schema_state(&db).await?;
    let walk = bookclerk_plugin_host::migrate_library_schema(
        config,
        target,
        apply_opts(config, &db, &state, include_plugin_databases, &caps).await?,
    )
    .await?;
    let (db, _) = open_unmigrated(config).await?;
    let after = current_schema_state(&db).await?;
    let payload = json!({
        "from": walk.from,
        "requested_to": walk.requested_to,
        "stopped_at": walk.stopped_at,
        "blocked": walk.blocked,
        "after_state": after.display(),
    });
    if walk.blocked || frozen_or_zero(&after) != target {
        emit(format, &payload, || {
            eprintln!(
                "stopped at schema {} (requested {target}); restore a backup if this binary cannot start",
                walk.stopped_at
            );
        })?;
        anyhow::bail!(
            "schema is still at {} (target {target}); restore a backup",
            walk.stopped_at
        );
    }
    emit(format, &payload, || {
        println!("schema {} -> {}", walk.from, walk.stopped_at);
    })
}

/// Frozen revision, or `0` when the database is uninitialized or unreleased.
fn frozen_or_zero(state: &SchemaState) -> i64 {
    state.frozen_version().unwrap_or(0)
}

/// True when `path` looks like a gzipped tar archive.
fn is_tar_gz(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    name.ends_with(".tar.gz") || name.ends_with(".tgz")
}

/// Deletes a temporary archive unpack directory when the CLI command ends.
struct UnpackCleanup(Option<PathBuf>);
impl Drop for UnpackCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
#[allow(clippy::missing_docs_in_private_items)]
mod tests {
    use super::*;

    #[test]
    fn version_display_never_says_schema_zero_for_unreleased() {
        let unreleased = SchemaState::Unreleased {
            base_version: 0,
            checksum: "abc".into(),
        };
        assert_eq!(unreleased.display(), "unreleased@base0+abc");
        assert_ne!(unreleased.display(), "0");
        assert_eq!(SchemaState::Uninitialized.display(), "uninitialized");
    }

    /// A D1 library configuration in a temp files directory.
    fn d1_library(dir: &std::path::Path) -> Config {
        std::fs::write(
            dir.join("config.toml"),
            "[database]\nplugin = \"d1\"\n\n[database.d1]\n\
             account_id = \"0123456789abcdef0123456789abcdef\"\n\
             database_id = \"old-db\"\n",
        )
        .unwrap();
        Config::load(Some(dir.to_path_buf()), None).unwrap()
    }

    #[tokio::test]
    async fn a_d1_rebind_records_the_new_database_in_config_toml() {
        use bookclerk_library::UnitRebind as _;
        let dir = tempfile::tempdir().unwrap();
        let config = d1_library(dir.path());
        let rebind = LibraryRebind::new(&config, true);
        assert!(rebind.rebound().is_none());
        if std::env::var_os(D1_DATABASE_ID_ENV).is_some() {
            // The pin refuses by design; covered by the refusal test.
            return;
        }
        rebind.rebind("new-db").await.unwrap();
        let written = Config::from_toml_file(&dir.path().join("config.toml")).unwrap();
        assert_eq!(written.database.d1.database_id, "new-db");
        let (after, previous) = rebind.rebound().unwrap();
        assert_eq!(previous, "old-db");
        assert_eq!(after.database.d1.database_id, "new-db");
    }

    #[tokio::test]
    async fn a_rebind_refuses_a_non_d1_adapter() {
        use bookclerk_library::UnitRebind as _;
        let dir = tempfile::tempdir().unwrap();
        let config = d1_library(dir.path());
        let err = LibraryRebind::new(&config, false)
            .rebind("new-db")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("only for D1"), "{err}");
        let kept = Config::from_toml_file(&dir.path().join("config.toml")).unwrap();
        assert_eq!(kept.database.d1.database_id, "old-db");
    }

    #[tokio::test]
    async fn a_rebind_refuses_when_config_toml_changed_its_adapter() {
        use bookclerk_library::UnitRebind as _;
        if std::env::var_os(D1_DATABASE_ID_ENV).is_some()
            || std::env::var(DATABASE_PLUGIN_ENV).is_ok_and(|v| !v.trim().is_empty())
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let config = d1_library(dir.path());
        let rebind = LibraryRebind::new(&config, true);
        std::fs::write(
            dir.path().join("config.toml"),
            "[database]\nplugin = \"sqlite\"\n",
        )
        .unwrap();
        let err = rebind.rebind("new-db").await.unwrap_err();
        assert!(err.to_string().contains("changed from `d1`"), "{err}");
        assert!(err.to_string().contains("new-db"), "{err}");
        assert!(rebind.rebound().is_none());
    }

    #[test]
    fn only_a_readable_account_override_frees_the_file_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = d1_library(dir.path());
        config.database.d1.account_id = "from-file".into();
        let unset = file_account(&config, Err(std::env::VarError::NotPresent));
        assert_eq!(unset.as_deref(), Some("from-file"));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            let garbled = std::ffi::OsString::from_vec(vec![0xff, 0xfe]);
            let ignored = file_account(&config, Err(std::env::VarError::NotUnicode(garbled)));
            assert_eq!(ignored.as_deref(), Some("from-file"));
        }
        assert_eq!(file_account(&config, Ok("acct".into())), None);
        assert_eq!(file_account(&config, Ok(String::new())), None);
    }

    #[tokio::test]
    async fn a_rebind_refuses_when_config_toml_changed_its_d1_account() {
        use bookclerk_library::UnitRebind as _;
        if std::env::var_os(D1_DATABASE_ID_ENV).is_some()
            || std::env::var(D1_ACCOUNT_ID_ENV).is_ok()
            || std::env::var(DATABASE_PLUGIN_ENV).is_ok_and(|v| !v.trim().is_empty())
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let config = d1_library(dir.path());
        let rebind = LibraryRebind::new(&config, true);
        std::fs::write(
            dir.path().join("config.toml"),
            "[database]\nplugin = \"d1\"\n\n[database.d1]\n\
             account_id = \"fedcba9876543210fedcba9876543210\"\n\
             database_id = \"old-db\"\n",
        )
        .unwrap();
        let err = rebind.rebind("new-db").await.unwrap_err();
        assert!(err.to_string().contains("account_id changed"), "{err}");
        let kept = Config::from_toml_file(&dir.path().join("config.toml")).unwrap();
        assert_eq!(kept.database.d1.database_id, "old-db");
        assert!(err.to_string().contains("new-db"), "{err}");
        assert!(rebind.rebound().is_none());
    }

    #[test]
    fn a_pinned_d1_database_id_refuses_restore() {
        let err = refuse_pinned_d1_database(true, true).unwrap_err();
        assert!(err.to_string().contains(D1_DATABASE_ID_ENV), "{err}");
        refuse_pinned_d1_database(true, false).unwrap();
        refuse_pinned_d1_database(false, true).unwrap();
    }
}
