//! [`ProxyDatabaseTrait`] adapter over an external database plugin process.
//!
//! The host mediates credentials, applies schema after connect, and forwards
//! SeaORM proxy calls over JSON-RPC. Engine connect/proxy quirks live in the
//! database guest. There is no in-process fallback.

#[cfg(test)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bookclerk_config::{Config, DatabasePluginKind};
use bookclerk_db_exec::db_value_from_sea;
use bookclerk_library::database_credential::resolve_postgres_url;
use bookclerk_library::EntityKind;
use bookclerk_plugin_abi::PluginErrorCode as AbiPluginErrorCode;
use bookclerk_plugin_abi::{
    binding_values_from_params, catalog_page_statement, reserved_catalog_relation_missing,
    sql_catalog_page_rows, AdapterExecuteRequest, DbBootstrap, DbCapabilities, DbConnectParams,
    DbValue, ExecuteStream, ExecuteStreamLimits, IsolationReq, SqlType, SqlTypeEnv,
    SQL_CATALOG_TABLE, SQL_SCHEMA_TABLE,
};
use bookclerk_plugin_catalog::PluginKey;
use bookclerk_plugin_sdk::GuestDatabase;
use bookclerk_plugin_sdk::PRODUCT_API_VERSION;
use bookclerk_plugin_sdk::{
    proxy_rows_from_typed, DbPlanStatementKind, DbResultSelection, ExecuteReply, ExecuteRequest,
    PluginError as AbiPluginError, TypedDbStatement,
};
use sea_orm::{
    Database, DatabaseConnection, DbBackend, DbErr, ProxyDatabaseTrait, ProxyExecResult, ProxyRow,
    Statement,
};
use serde_json::Value;
use tokio::task::{try_id, Id as TaskId};

use crate::discover::DiscoveredPlugin;
use crate::jail::plugin_data_dir;
use crate::rpc_session::{host_err_to_abi, PluginSession, SessionServices, OPERATOR_ACCOUNT};
use crate::{PluginError, Result as PluginResult};
use bookclerk_library::unquote_sea_identifiers;
use bookclerk_library::{
    atomic_status, binding_bootstrap_plan, binding_bootstrap_type_env, history_from_execute_reply,
    plugin_binding_type_env, plugin_history_session_matches, plugin_journal_select_request,
    prove_plugin_migration_sequence, sql_string_literal, DbAtomicParams, PluginMigrationHistory,
    PluginMigrationSequence, SchemaState, BOOKCLERK_SCHEMA_NAMESPACE, SCHEMA_MIGRATIONS_DDL,
};

/// The longest a background job's statement waits for page loads to finish,
/// and how long the job's statements then run without waiting again
/// ([`bookclerk_config::foreground`]). A few statements' worth.
const STATEMENT_TURN: Duration = Duration::from_millis(100);

#[cfg(test)]
tokio::task_local! {
    /// Stamped Cap'n SQL captured by [`capture_outbound_adapter_sql`].
    static ADAPTER_SQL_CAPTURE: RefCell<Vec<String>>;
}

/// Records stamped adapter SQL when a test has [`capture_outbound_adapter_sql`] in scope.
#[cfg(test)]
fn note_outbound_adapter_sql(req: &AdapterExecuteRequest) {
    let _ = ADAPTER_SQL_CAPTURE.try_with(|slot| {
        slot.borrow_mut()
            .extend(req.request.statements.iter().map(|stmt| stmt.sql.clone()));
    });
}

/// Runs `f` and returns SQL that [`RpcDatabaseProxy`] stamped for Cap'n `execute`.
#[cfg(test)]
pub(super) async fn capture_outbound_adapter_sql<F, Fut, T>(f: F) -> (T, Vec<String>)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    ADAPTER_SQL_CAPTURE
        .scope(RefCell::new(Vec::new()), async {
            let value = f().await;
            let sql = ADAPTER_SQL_CAPTURE.with(|slot| slot.borrow().clone());
            (value, sql)
        })
        .await
}

/// The adapter method a proxy batch went out on.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdapterMethod {
    /// `executeStreamed`, collected under the streamed result budget.
    Streamed,
    /// `execute`, answered whole under the inline caps.
    Inline,
    /// `execute` on an open transaction or unit handle, which answers inline.
    Handle,
}

/// One statement sent through the proxy while [`capture_adapter_calls`] ran.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(super) struct AdapterCall {
    /// The statement's SQL, as the host authored it.
    pub(super) sql: String,
    /// The method that carried it.
    pub(super) method: AdapterMethod,
    /// Rows it answered with, or `None` when the call failed.
    pub(super) rows: Option<usize>,
}

#[cfg(test)]
tokio::task_local! {
    /// Calls recorded for [`capture_adapter_calls`].
    static ADAPTER_CALLS: RefCell<Vec<AdapterCall>>;
}

/// Records each statement of `req` with the method it went out on and the
/// rows that came back, when a test has [`capture_adapter_calls`] in scope.
#[cfg(test)]
fn note_adapter_call(
    method: AdapterMethod,
    req: &ExecuteRequest,
    reply: &crate::Result<bookclerk_plugin_sdk::ExecuteReply>,
) {
    let _ = ADAPTER_CALLS.try_with(|slot| {
        slot.borrow_mut()
            .extend(req.statements.iter().enumerate().map(|(i, stmt)| {
                AdapterCall {
                    sql: stmt.sql.clone(),
                    method,
                    rows: reply
                        .as_ref()
                        .ok()
                        .and_then(|reply| reply.statements.get(i))
                        .map(|result| result.rows.len()),
                }
            }));
    });
}

/// Runs `f` and returns the statements [`RpcDatabaseProxy`] sent for it, in
/// order.
#[cfg(test)]
pub(super) async fn capture_adapter_calls<F, Fut, T>(f: F) -> (T, Vec<AdapterCall>)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    ADAPTER_CALLS
        .scope(RefCell::new(Vec::new()), async {
            let value = f().await;
            let calls = ADAPTER_CALLS.with(|slot| slot.borrow().clone());
            (value, calls)
        })
        .await
}

/// Stamps 1:1 proofs on already-canonical host SQL for adapter execute.
fn stamp_adapter_request(
    req: ExecuteRequest,
    catalog: &SqlTypeEnv,
    isolation: IsolationReq,
) -> std::result::Result<AdapterExecuteRequest, crate::PluginError> {
    stamp_prepared_adapter_request(
        req,
        &bookclerk_db_exec::StampCatalog::new(catalog),
        isolation,
    )
}

/// [`stamp_adapter_request`] against an already prepared catalog.
fn stamp_prepared_adapter_request(
    req: ExecuteRequest,
    catalog: &bookclerk_db_exec::StampCatalog,
    isolation: IsolationReq,
) -> std::result::Result<AdapterExecuteRequest, crate::PluginError> {
    let proofs = bookclerk_db_exec::stamp_host_proofs_with(&req, catalog)
        .map_err(|err| crate::PluginError::from_abi(Some("invalid_params"), err.to_string()))?;
    bookclerk_plugin_abi::CanonicalExecuteRequest::from_desugared(req)
        .with_isolation(isolation)
        .bind_proofs(proofs)
        .map_err(|err| crate::PluginError::from_abi(Some("invalid_params"), err.to_string()))
}

/// [`stamp_adapter_request`] against the host library SQL catalog.
fn stamp_library_adapter_request(
    req: ExecuteRequest,
    isolation: IsolationReq,
) -> std::result::Result<AdapterExecuteRequest, crate::PluginError> {
    stamp_prepared_adapter_request(
        req,
        bookclerk_library::migrations::host_stamp_catalog(),
        isolation,
    )
}

/// Attaches the commit notices of a library request when the database
/// publishes them to other nodes (`native_subscriptions`): see
/// [`bookclerk_library::commit_signal::commit_notices`]. Other databases
/// get the request unchanged.
fn with_library_notices(
    stamped: AdapterExecuteRequest,
    caps: &DbCapabilities,
) -> AdapterExecuteRequest {
    if !caps.native_subscriptions {
        return stamped;
    }
    let notices = bookclerk_library::commit_signal::commit_notices(&stamped.request);
    if notices.is_empty() {
        return stamped;
    }
    stamped.with_commit_notices(notices)
}

/// The SQL catalog an [`RpcDatabaseProxy`]'s statements typecheck against.
enum ProxyCatalog {
    /// The host library schema, fixed for the life of the binary.
    Host,
    /// A binding's declared schema, loaded for this statement.
    Binding(SqlTypeEnv),
}

impl ProxyCatalog {
    /// The catalog's column types.
    fn env(&self) -> &SqlTypeEnv {
        match self {
            Self::Host => bookclerk_library::migrations::host_sql_type_env_ref(),
            Self::Binding(env) => env,
        }
    }

    /// The catalog prepared for stamping: the host's is prepared once per
    /// process, a binding's for each statement.
    fn stamp(&self) -> std::borrow::Cow<'static, bookclerk_db_exec::StampCatalog> {
        match self {
            Self::Host => {
                std::borrow::Cow::Borrowed(bookclerk_library::migrations::host_stamp_catalog())
            }
            Self::Binding(env) => {
                std::borrow::Cow::Owned(bookclerk_db_exec::StampCatalog::new(env))
            }
        }
    }
}

/// Resolves an unpinned credential source exactly once for this connection.
///
/// # Errors
///
/// Returns an error, without the URL, when the configured credential source
/// cannot be read.
fn postgres_target(config: &Config) -> PluginResult<bookclerk_config::ConnectedPostgresUrl> {
    if let Some(url) = &config.connected_postgres_url {
        return Ok(url.clone());
    }
    let url = resolve_postgres_url(config).map_err(|err| {
        PluginError::message(format!(
            "the configured PostgreSQL connection could not be read: {err}"
        ))
    })?;
    bookclerk_config::register_secret_url(url.as_str());
    // The guest that connects has no log of its own.
    if let Some(warning) = bookclerk_db_exec::pg_transport::PgTransport::from_url(&url)
        .ok()
        .and_then(|transport| transport.warning())
    {
        tracing::warn!("{warning}");
    }
    Ok(bookclerk_config::ConnectedPostgresUrl::new(url))
}

/// External database backend spawned for `[database].plugin`.
#[derive(Clone)]
pub struct ExternalDatabase {
    /// Cap'n Proto session (vat holds the database session).
    session: Arc<PluginSession>,
    /// Manifest alias used to build the factory context (presentation).
    plugin_id: String,
    /// Canonical PluginKey of this adapter guest (durable drop/restore owner).
    adapter_plugin_key: String,
    /// Verified first-party adapter kind, if this guest is a host-controlled
    /// sqlite / postgres artifact. Alias text never sets this.
    first_party_kind: Option<DatabasePluginKind>,
    /// The URL used by this PostgreSQL session and all of its database bindings.
    postgres_url: Option<Arc<std::sync::OnceLock<bookclerk_config::ConnectedPostgresUrl>>>,
    /// The connection budget this PostgreSQL guest was started with. The
    /// guest sizes its pools once, so every open sends this budget and a
    /// reload that changes it is refused.
    postgres_connections: Option<bookclerk_config::PostgresConnectionsConfig>,
    /// Guest HOME / data directory passed in the factory context.
    plugin_data_dir: std::path::PathBuf,
    /// Granted `[database.<id>]` settings delivered to third-party adapters
    /// via the public `DatabaseAdapterConfig` payload.
    settings_json: Value,
    /// Files dir used for in-place schema snapshots before upgrades.
    files_dir: std::path::PathBuf,
    /// When each binding (`<plugin>/<BINDING>`) last ran its receipt expiry
    /// in this process; see [`BINDING_RECEIPT_EXPIRY_EVERY`].
    receipt_expiry: Arc<Mutex<HashMap<String, std::time::Instant>>>,
}

/// How often a plugin database binding prunes its expired replay receipts.
///
/// Guest batches no longer prune receipts. A binding instead runs one
/// bounded expiry step (at most [`bookclerk_library::RECEIPT_PRUNE_BATCH`]
/// receipts) when it opens for an invocation, at most this often, so the
/// work rides on an open that already reads the binding's schema and never
/// on a guest batch. A binding nobody opens writes no receipts either. A
/// step that removes a full batch leaves the binding due, so a backlog
/// drains over the next opens.
const BINDING_RECEIPT_EXPIRY_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

impl ExternalDatabase {
    /// Starts the commit feed on this library database: other nodes'
    /// commits, heard through the database's native subscriptions, wake
    /// this process's workers ([`bookclerk_library::commit_signal`]). It
    /// does nothing when the database offers no subscriptions, and ends
    /// once this database's session is dropped (after the wait in
    /// progress answers, at most 30 s). A long-running host (the
    /// daemon) starts it once the library is open; short-lived commands
    /// have no workers to wake.
    pub fn start_commit_feed(&self) {
        super::commit_feed::spawn(Arc::downgrade(&self.session));
    }

    /// Spawn and describe a database plugin (connection happens later).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn spawn(plugin: &DiscoveredPlugin, config: &Config) -> PluginResult<Self> {
        Self::spawn_with(plugin, config, SessionServices::default()).await
    }

    /// [`Self::spawn`] with explicit session services (spawn transport, …).
    ///
    /// Product callers use [`Self::spawn`]; this exists so transport
    /// diagnostics can compare the front door against direct native.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest cannot start or negotiate.
    pub async fn spawn_with(
        plugin: &DiscoveredPlugin,
        config: &Config,
        services: SessionServices,
    ) -> PluginResult<Self> {
        Self::spawn_adapter(plugin, config, services, false).await
    }

    /// Spawns a database guest; with `preview`, a first-party SQLite guest gets
    /// the source path as a separate read-only preview path.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest's `api_version` is unsupported, its
    /// grant or data directory cannot be prepared, or the guest cannot start
    /// or negotiate.
    async fn spawn_adapter(
        plugin: &DiscoveredPlugin,
        config: &Config,
        services: SessionServices,
        preview: bool,
    ) -> PluginResult<Self> {
        if plugin.manifest.api_version != PRODUCT_API_VERSION {
            return Err(PluginError::message(format!(
                "plugin `{}` api_version {} is not supported",
                plugin.manifest.id, plugin.manifest.api_version
            )));
        }
        // Database adapters are bootstrap: their connection settings come
        // from `[database]` in `config.toml`, never from an instance document
        // (the process cannot read a document from the database it is about
        // to open). First-party connect params stay in `connect_bindings`.
        let first_party_kind = crate::first_party_database_kind(plugin);
        let mut runtime_config = std::borrow::Cow::Borrowed(config);
        let postgres_url = if first_party_kind == Some(DatabasePluginKind::Postgres) {
            // The guest's network grant is built from this target at spawn and
            // never rebuilt, so a guest staged without one could not reach the
            // server its first open later resolves. Refuse it instead.
            let url = postgres_target(config)?;
            runtime_config.to_mut().connected_postgres_url = Some(url.clone());
            let pin = std::sync::OnceLock::new();
            pin.get_or_init(|| url);
            Some(Arc::new(pin))
        } else {
            None
        };
        let config = runtime_config.as_ref();
        let table = crate::settings_table(config, plugin);
        let transitional = toml_to_json(&toml::Value::Table(table));
        let grant = crate::spawn_grant(&config.paths().files_dir, plugin)?;
        let config_json = crate::spawn_config_for_grant(&grant, transitional);
        let plugin_data_dir = plugin_data_dir(config, plugin)?;
        let extra_env = match crate::first_party_database_kind(plugin) {
            Some(DatabasePluginKind::Postgres) => Vec::new(),
            Some(DatabasePluginKind::Sqlite) => {
                // Host-selected first-party sqlite adapter: tell the guest
                // (and the nested native jail) where `library.db` lives.
                let path = config.database.sqlite_path(&config.paths().files_dir);
                vec![(
                    if preview {
                        bookclerk_plugin_abi::SQLITE_PREVIEW_PATH_ENV
                    } else {
                        "BOOKCLERK_SQLITE_PATH"
                    },
                    std::ffi::OsString::from(path.as_os_str()),
                )]
            }
            None => Vec::new(),
        };
        let session = Arc::new(
            PluginSession::spawn_with(
                plugin,
                config,
                config_json.clone(),
                OPERATOR_ACCOUNT,
                extra_env.as_slice(),
                services,
            )
            .await?,
        );
        let postgres_connections = postgres_url
            .is_some()
            .then_some(config.database.postgres.connections);
        Ok(Self {
            session,
            plugin_id: plugin.manifest.id.clone(),
            adapter_plugin_key: plugin.plugin_key().canonical().to_string(),
            first_party_kind,
            postgres_url,
            postgres_connections,
            plugin_data_dir,
            settings_json: config_json,
            files_dir: config.paths().files_dir.clone(),
            receipt_expiry: Arc::default(),
        })
    }

    /// Carries the same effective connection into a daemon config used by
    /// runtime reopen, job binding, backup, drop and branch enrollment paths.
    pub fn bind_runtime_config(&self, config: &mut Config) {
        config.connected_postgres_url = self
            .postgres_url
            .as_ref()
            .and_then(|pin| pin.get())
            .cloned();
    }

    /// Compares a candidate's current credential source with the connection
    /// already open. Read failure refuses the reload without publishing an error
    /// containing the URL. Accepted runtime configs inherit the existing pin.
    pub fn accepts_runtime_config(&self, candidate: &mut Config) -> bool {
        candidate.connected_postgres_url = None;
        if let Some(pin) = &self.postgres_url {
            let Some(active) = pin.get() else {
                return false;
            };
            if !resolve_postgres_url(candidate).is_ok_and(|url| url.as_str() == active.as_str()) {
                return false;
            }
        }
        if self
            .postgres_connections
            .is_some_and(|started| started != candidate.database.postgres.connections)
        {
            return false;
        }
        self.bind_runtime_config(candidate);
        true
    }

    /// A caller may supply a newly loaded config to reopen this adapter. Its
    /// original connection also governs opens that take place before a reload.
    ///
    /// # Errors
    ///
    /// Returns an error when a PostgreSQL session has no pinned URL yet and
    /// its credential source cannot be read.
    fn connection_config<'a>(
        &self,
        config: &'a Config,
    ) -> PluginResult<std::borrow::Cow<'a, Config>> {
        let mut config = std::borrow::Cow::Borrowed(config);
        if let Some(pin) = &self.postgres_url {
            let active = match pin.get() {
                Some(active) => active,
                None => {
                    let url = postgres_target(&config)?;
                    pin.get_or_init(|| url)
                }
            };
            if config.connected_postgres_url.as_ref() != Some(active) {
                config.to_mut().connected_postgres_url = Some(active.clone());
            }
        }
        Ok(config)
    }

    /// Open the library connection through the guest (`database.openSession`).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn connect(
        &self,
        config: &Config,
    ) -> Result<(DatabaseConnection, DbCapabilities), DbErr> {
        let (db, caps) = self.connect_without_migrate(config).await?;
        self.apply_host_schema(&db, &caps).await?;
        Ok((db, caps))
    }

    /// Open the library connection without applying host schema (CLI migrate / version).
    ///
    /// # Errors
    ///
    /// Returns an error when the guest cannot open a session.
    pub async fn connect_without_migrate(
        &self,
        config: &Config,
    ) -> Result<(DatabaseConnection, DbCapabilities), DbErr> {
        let ctx = connect_bindings(
            self.connection_config(config)
                .map_err(|err| DbErr::Custom(err.to_string()))?
                .as_ref(),
            self.first_party_kind,
            &self.plugin_data_dir,
            &self.session,
            &self.settings_json,
        )?;
        self.connect_library_session(ctx).await
    }

    /// Opens the migration-preview source, keeping the guest's error code.
    ///
    /// SQLite gets no library path it could create; other adapters connect
    /// without migrating.
    ///
    /// # Errors
    ///
    /// Returns the guest's [`crate::PluginError`] (so `not_found` survives)
    /// when the open is refused, or a message error when negotiation fails.
    async fn open_preview_source(&self, config: &Config) -> crate::Result<DatabaseConnection> {
        let ctx = if self.first_party_kind == Some(DatabasePluginKind::Sqlite) {
            // Even an older guest that only knows the writable protocol gets
            // no library path it could open with CREATE.
            bookclerk_plugin_sdk::BindingValues::default()
        } else {
            connect_bindings(
                self.connection_config(config)?.as_ref(),
                self.first_party_kind,
                &self.plugin_data_dir,
                &self.session,
                &self.settings_json,
            )
            .map_err(|err| crate::PluginError::message(err.to_string()))?
        };
        self.session.db_open(ctx).await?;
        let (db, _) = self
            .negotiate_library_session()
            .await
            .map_err(|err| crate::PluginError::message(err.to_string()))?;
        Ok(db)
    }

    /// Opens and negotiates a library connection with the supplied host bindings.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest refuses the open, reports capabilities
    /// below the host minimums or without schema migrations, or fails the
    /// bootstrap call with anything other than `unsupported`.
    async fn connect_library_session(
        &self,
        ctx: bookclerk_plugin_sdk::BindingValues,
    ) -> Result<(DatabaseConnection, DbCapabilities), DbErr> {
        self.session.db_open(ctx).await.map_err(map_rpc_err)?;
        self.negotiate_library_session().await
    }

    /// Negotiates capabilities and bootstrap on the session `db_open` opened,
    /// then wraps it in the SeaORM proxy.
    ///
    /// # Errors
    ///
    /// Returns an error when capabilities are below the host minimums or lack
    /// schema migrations, or bootstrap fails with anything but `unsupported`.
    async fn negotiate_library_session(
        &self,
    ) -> Result<(DatabaseConnection, DbCapabilities), DbErr> {
        let caps = self.session.db_capabilities().await.map_err(map_rpc_err)?;
        if !caps.meets_host_minimums() {
            return Err(DbErr::Custom(caps.capability_failure_reason()));
        }
        bookclerk_library::require_schema_migrations(&caps)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
        // Fail closed: transport/internal/deadline failures must not be
        // silently replaced with plugin-id-derived metadata. Only a typed
        // `unsupported` (adapter without a bootstrap surface) may fall back
        // to the first-party id inference below.
        let mut bootstrap = match self.session.db_bootstrap().await {
            Ok(bootstrap) => bootstrap,
            Err(crate::PluginError::Abi { code, .. }) if code == "unsupported" => {
                DbBootstrap::default()
            }
            Err(err) => return Err(map_rpc_err(err)),
        };
        apply_bootstrap_metadata(&mut bootstrap, &self.plugin_id);
        let _ = &bootstrap;
        let proxy: Arc<Box<dyn ProxyDatabaseTrait>> = Arc::new(Box::new(RpcDatabaseProxy {
            session: self.session.clone(),
            txns: Arc::default(),
            caps: caps.clone(),
            binding: None,
            handle: None,
            store_attempt: None,
        }));
        let db = Database::connect_proxy(canonical_seaorm_backend(), proxy).await?;
        Ok((db, caps))
    }

    /// Adapter snapshot/identity/restore hooks for the library session.
    #[must_use]
    pub fn library_backup_ops(&self) -> bookclerk_plugin_abi::SharedAdapterBackupOps {
        crate::rpc_session::RpcBackupOps::library(self.session.clone()).shared()
    }

    /// Adapter snapshot/identity/restore hooks for one named binding session.
    #[must_use]
    pub fn binding_backup_ops(
        &self,
        key: impl Into<String>,
    ) -> bookclerk_plugin_abi::SharedAdapterBackupOps {
        crate::rpc_session::RpcBackupOps::binding(self.session.clone(), key).shared()
    }

    /// Adapter-held read views and staged units for the library unit.
    #[must_use]
    pub fn library_unit_handles(
        &self,
        caps: DbCapabilities,
    ) -> bookclerk_library::SharedAdapterUnitHandles {
        Arc::new(RpcUnitHandles {
            session: self.session.clone(),
            binding: None,
            caps,
            rebind: None,
        })
    }

    /// [`ExternalDatabase::library_unit_handles`] that repoint the library
    /// through `rebind` when a staged restore lands in a new unit.
    #[must_use]
    pub fn library_unit_handles_with_rebind(
        &self,
        caps: DbCapabilities,
        rebind: bookclerk_library::SharedUnitRebind,
    ) -> bookclerk_library::SharedAdapterUnitHandles {
        Arc::new(RpcUnitHandles {
            session: self.session.clone(),
            binding: None,
            caps,
            rebind: Some(rebind),
        })
    }

    /// Adapter-held read views and staged units for one named binding.
    #[must_use]
    pub fn binding_unit_handles(
        &self,
        key: impl Into<String>,
        caps: DbCapabilities,
    ) -> bookclerk_library::SharedAdapterUnitHandles {
        Arc::new(RpcUnitHandles {
            session: self.session.clone(),
            binding: Some(key.into()),
            caps,
            rebind: None,
        })
    }

    /// [`ExternalDatabase::binding_unit_handles`] that repoint the binding
    /// through `rebind` when a staged restore lands in a new unit.
    #[must_use]
    pub fn binding_unit_handles_with_rebind(
        &self,
        key: impl Into<String>,
        caps: DbCapabilities,
        rebind: bookclerk_library::SharedUnitRebind,
    ) -> bookclerk_library::SharedAdapterUnitHandles {
        Arc::new(RpcUnitHandles {
            session: self.session.clone(),
            binding: Some(key.into()),
            caps,
            rebind: Some(rebind),
        })
    }

    /// Reads the guest schema version and applies remaining host-authored DDL.
    async fn apply_host_schema(
        &self,
        db: &DatabaseConnection,
        caps: &DbCapabilities,
    ) -> Result<(), DbErr> {
        bookclerk_library::require_schema_migrations(caps)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
        let session = self.session.clone();
        let caps = caps.clone();
        let backend_at_capture = backup_adapter_id(&self.plugin_id);
        let opts = bookclerk_library::SchemaApplyOptions {
            backup: Some(bookclerk_library::SchemaBackupOpts {
                files_dir: self.files_dir.clone(),
                include_plugin_databases: false,
                consistent_backup_read: caps.supports_consistent_backup_read(),
                backend_at_capture,
                max_result_rows: caps.max_result_rows,
                max_result_bytes: caps.max_result_bytes,
                max_atomic_result_bytes: caps.max_atomic_result_bytes,
                plugin_units: Vec::new(),
                adapter: Some(self.library_backup_ops()),
                handles: Some(self.library_unit_handles(caps.clone())),
            }),
        };
        bookclerk_library::apply_host_schema_with_batch_opts(db, opts, move |stmts| {
            let session = session.clone();
            let caps = caps.clone();
            async move { exec_host_ddl_batch(&session, &caps, stmts).await }
        })
        .await
        .map_err(|err| DbErr::Custom(err.to_string()))
    }

    /// Migrates toward `target` using guest `executeAtomic` batches (CLI migrate / downgrade).
    ///
    /// # Errors
    ///
    /// Returns when capability flags are unknown or a schema batch fails.
    pub async fn migrate_to(
        &self,
        db: &DatabaseConnection,
        caps: &DbCapabilities,
        target: i64,
        opts: bookclerk_library::SchemaApplyOptions,
    ) -> Result<bookclerk_library::SchemaWalk, DbErr> {
        bookclerk_library::require_schema_migrations(caps)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
        let session = self.session.clone();
        let caps = caps.clone();
        bookclerk_library::migrate_host_schema_to_with_batch(db, target, opts, move |stmts| {
            let session = session.clone();
            let caps = caps.clone();
            async move { exec_host_ddl_batch(&session, &caps, stmts).await }
        })
        .await
        .map_err(|err| DbErr::Custom(err.to_string()))
    }
}

#[cfg(test)]
mod sea_ident_tests {
    use super::unquote_sea_identifiers;

    #[test]
    fn sea_orm_quotes_become_sql_v1_names() {
        let sql = "SELECT \"portal_identities\".\"id\" FROM \"portal_identities\" WHERE \"label\" = 'a''b\"c'";
        assert_eq!(
            unquote_sea_identifiers(sql),
            "SELECT portal_identities.id FROM portal_identities WHERE label = 'a''b\"c'"
        );
    }
}

/// Long-lived external database plugin for the active `[database].plugin`.
#[derive(Default, Clone)]
pub struct DatabaseRegistry {
    /// Spawned guest matching `[database].plugin`, if describe succeeded.
    active: Option<Arc<ExternalDatabase>>,
}

impl DatabaseRegistry {
    /// Currently active external database guest for `[database].plugin`.
    #[must_use]
    pub fn active(&self) -> Option<Arc<ExternalDatabase>> {
        self.active.clone()
    }

    /// Test helper: a registry whose active guest is an already-spawned `ext`.
    #[cfg(test)]
    pub(crate) fn with_active(ext: ExternalDatabase) -> Self {
        Self {
            active: Some(Arc::new(ext)),
        }
    }
}

/// What opens a guest's approved `[[databases]]` when it starts.
///
/// Held by [`SessionServices::databases`]. Each binding is an isolated
/// database the active database plugin serves, never the library.
#[derive(Clone)]
pub struct PluginDatabases {
    /// The active database plugin.
    database: Arc<ExternalDatabase>,
    /// Library whose `plugin_databases` registry records each unit.
    store: bookclerk_library::LibraryStore,
}

impl PluginDatabases {
    /// Databases served by `database` and recorded in `store`.
    #[must_use]
    pub fn new(database: Arc<ExternalDatabase>, store: bookclerk_library::LibraryStore) -> Self {
        Self { database, store }
    }

    /// Opens every database `manifest` declares and `owner`'s grant covers,
    /// creating and migrating it when needed.
    ///
    /// # Arguments
    ///
    /// * `config` - Host config, for where a new database lives.
    /// * `manifest` - The plugin's manifest; a grant for a binding it no
    ///   longer declares opens nothing.
    /// * `owner` - The running guest, which supplies the migrations.
    ///
    /// # Errors
    ///
    /// Fails closed, naming the plugin, when an approved database cannot be
    /// opened, rather than leaving the guest to run without its state.
    pub(crate) async fn open_granted(
        &self,
        config: &Config,
        manifest: &crate::PluginManifest,
        owner: &PluginSession,
    ) -> PluginResult<Vec<(String, crate::rpc_session::GuestDatabaseFactory)>> {
        let names: Vec<String> = crate::granted_database_bindings(owner.grant())
            .into_iter()
            .filter(|name| manifest.databases.iter().any(|row| row.binding == *name))
            .collect();
        let started = std::time::Instant::now();
        let opened = self
            .database
            .open_binding_databases(config, &self.store, owner.id(), &names, owner)
            .await
            .map_err(|err| {
                PluginError::message(format!(
                    "plugin `{}` could not open its own databases {names:?}: {err}",
                    owner.id()
                ))
            })?;
        if !opened.is_empty() {
            tracing::debug!(
                plugin_id = %owner.id(),
                databases = opened.len(),
                elapsed_ms = started.elapsed().as_millis(),
                "opened the plugin's own databases"
            );
        }
        Ok(opened)
    }
}

/// Discover and spawn the external database plugin matching `[database].plugin`.
///
/// Platform plugins bundled beside the host executable are installed into the
/// files directory first ([`crate::install_bundled_platform_plugins`]).
///
/// Guests are required: when the matching database plugin is missing or fails to
/// start, [`open_library_store`] returns an error (no in-process engine).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn load_external_database(config: &Config) -> PluginResult<DatabaseRegistry> {
    // A release's bundled sqlite/local must be installed before discovery.
    crate::install_bundled_platform_plugins(config).await;
    let mut registry = DatabaseRegistry::default();
    let spec = config.database.plugin.trim();
    let plugins = crate::discover_plugins(config)?;
    let adapters: Vec<_> = plugins
        .into_iter()
        .filter(|p| {
            p.manifest
                .has_entrypoint(crate::Entrypoint::DatabaseAdapter)
        })
        .collect();
    match crate::resolve_plugin_ref(&adapters, spec) {
        Ok(plugin) => match ExternalDatabase::spawn(plugin, config).await {
            Ok(db) => {
                tracing::info!(
                    alias = %plugin.manifest.id,
                    plugin_key = %plugin.plugin_key().canonical(),
                    path = %plugin.command.display(),
                    "loaded external database plugin"
                );
                registry.active = Some(Arc::new(db));
            }
            Err(err) => {
                return Err(PluginError::Other(anyhow::anyhow!(
                    "failed to start database plugin `{spec}`: {err}"
                )));
            }
        },
        Err(err) => {
            let files = &config.paths().files_dir;
            let expected = files.join("plugins").join(spec);
            let mut hint = format!(
                "looked under {} (set {} to the directory `cargo dev` uses, \
                 typically ./BookclerkFiles, or run `cargo install-platform` / \
                 `cargo dev-cli -- daemon token`)",
                expected.display(),
                bookclerk_config::BOOKCLERK_FILES_DIR_ENV
            );
            if let Ok(cwd) = std::env::current_dir() {
                let alt = cwd.join("BookclerkFiles").join("plugins").join(spec);
                if alt.is_dir() && alt != expected {
                    hint.push_str(&format!(
                        "; found guest at {} — export {}={}",
                        alt.display(),
                        bookclerk_config::BOOKCLERK_FILES_DIR_ENV,
                        cwd.join("BookclerkFiles").display()
                    ));
                }
            }
            return Err(PluginError::Other(anyhow::anyhow!("{err}; {hint}")));
        }
    }
    Ok(registry)
}

/// Opens the active database guest without auto-apply and migrates to `target`.
///
/// Uses guest `executeAtomic` batches (the same path as daemon connect).
///
/// # Errors
///
/// Returns when the guest cannot start, connect, or apply schema.
pub async fn migrate_library_schema(
    config: &Config,
    target: i64,
    opts: bookclerk_library::SchemaApplyOptions,
) -> PluginResult<bookclerk_library::SchemaWalk> {
    let registry = load_external_database(config).await?;
    let ext = registry.active().ok_or_else(|| {
        PluginError::message(
            "no active database plugin — stage and enable [database].plugin".to_string(),
        )
    })?;
    let (db, caps) = ext
        .connect_without_migrate(config)
        .await
        .map_err(|err| PluginError::message(err.to_string()))?;
    // Library capture runs on this guest's own session: a caller's ops and
    // handles may belong to another guest that never opened the library.
    let mut opts = opts;
    if let Some(backup) = opts.backup.as_mut() {
        backup.adapter = Some(ext.library_backup_ops());
        backup.handles = Some(ext.library_unit_handles(caps.clone()));
    }
    ext.migrate_to(&db, &caps, target, opts)
        .await
        .map_err(|err| PluginError::message(err.to_string()))
}

/// Open [`bookclerk_library::LibraryStore`] via the external database guest (required).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn open_library_store(
    config: &Config,
    registry: &DatabaseRegistry,
) -> bookclerk_library::Result<bookclerk_library::LibraryStore> {
    let ext = registry.active().ok_or_else(|| {
        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
            "no active database plugin — stage and enable [database].plugin"
        ))
    })?;
    let (db, caps) = ext
        .connect(config)
        .await
        .map_err(bookclerk_library::LibraryError::Orm)?;
    let backend = Arc::new(RpcAtomicBackend {
        session: ext.session.clone(),
        caps: caps.clone(),
    });
    let store = bookclerk_library::LibraryStore::from_connection(db)
        .with_db_capabilities(caps)
        .with_atomic_txn(backend.clone())
        .with_store_txn(Arc::new(RpcStoreTxn {
            session: ext.session.clone(),
            caps: backend.caps.clone(),
        }))
        .with_typed_exec(backend);
    store.ensure_users_bridged().await?;
    Ok(store)
}

/// Test helper: a `GuestDatabase` over a library store with an explicit policy.
///
/// Production jobs do not inject the host library; plugins use named bindings.
#[cfg(test)]
#[must_use]
fn granted_job_database(store: bookclerk_library::LibraryStore) -> Arc<dyn GuestDatabase> {
    granted_job_database_with_policy(
        store,
        bookclerk_library::GuestSqlPolicy::allow_tables(["store_listings"])
            .with_sql_types(bookclerk_library::migrations::host_sql_type_env()),
    )
}

/// Like [`granted_job_database`], with an explicit table/column/function policy.
#[cfg(test)]
#[must_use]
fn granted_job_database_with_policy(
    store: bookclerk_library::LibraryStore,
    policy: bookclerk_library::GuestSqlPolicy,
) -> Arc<dyn GuestDatabase> {
    Arc::new(GuestJobDatabase { store, policy })
}

/// Test-only host-library [`GuestDatabase`] (never injected into production jobs).
#[cfg(test)]
struct GuestJobDatabase {
    /// Library used for authorized typed `execute`.
    store: bookclerk_library::LibraryStore,
    /// Host-issued table/column/function allowlist for this job.
    policy: bookclerk_library::GuestSqlPolicy,
}

#[cfg(test)]
#[async_trait(?Send)]
impl GuestDatabase for GuestJobDatabase {
    async fn execute(
        &self,
        request: ExecuteRequest,
    ) -> std::result::Result<ExecuteReply, AbiPluginError> {
        self.store.execute_guest_atomic(request, &self.policy).await
    }

    async fn limits(&self) -> std::result::Result<DbCapabilities, AbiPluginError> {
        Ok(self.store.db_capabilities().clone())
    }
}

/// Caps a guest `deadlineUnixMs` by the host job lease.
///
/// Guest `0` means unlimited and inherits the host deadline. Host `0` means
/// the guest value is unchanged. Otherwise the earlier of the two wins.
#[must_use]
fn capped_binding_deadline(guest_unix_ms: u64, host_unix_ms: u64) -> u64 {
    if guest_unix_ms == 0 {
        host_unix_ms
    } else if host_unix_ms == 0 {
        guest_unix_ms
    } else {
        guest_unix_ms.min(host_unix_ms)
    }
}

/// One provisioned named plugin database binding served by the active adapter.
///
/// The adapter holds an isolated session (own file / database);
/// guest SQL is authorized with [`bookclerk_library::GuestSqlPolicy::binding_owned`]
/// and receipt-wrapped against the binding's own `bookclerk_receipts` table.
/// Execute uses the host-private envelope path so receipts finalize, and
/// forwards the job cancel flag plus a capped host lease deadline.
struct BindingGuestDatabase {
    /// Adapter vat session shared with the library connection.
    session: Arc<PluginSession>,
    /// Vat-unique binding session key (`<plugin>/<BINDING>`).
    key: String,
    /// Negotiated adapter capabilities.
    caps: DbCapabilities,
    /// Job fence / cancel flag shared with the destination vat.
    cancel: Arc<AtomicBool>,
    /// Host lease deadline (`deadlineUnixMs`); `0` means unlimited.
    host_deadline_unix_ms: u64,
    /// History digest captured when this session was opened.
    expected_plugin_history_digest: String,
}

#[async_trait(?Send)]
impl GuestDatabase for BindingGuestDatabase {
    async fn execute(
        &self,
        mut request: ExecuteRequest,
    ) -> std::result::Result<ExecuteReply, AbiPluginError> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AbiPluginError::cancelled("fence lost"));
        }
        request.deadline_unix_ms =
            capped_binding_deadline(request.deadline_unix_ms, self.host_deadline_unix_ms);
        let observed = load_binding_plugin_history(
            &self.session,
            &self.key,
            &self.cancel,
            request.deadline_unix_ms,
        )
        .await
        .map_err(host_err_to_abi)?;
        plugin_history_session_matches(&self.expected_plugin_history_digest, &observed)
            .map_err(|err| AbiPluginError::internal(err.to_string()))?;
        let env = load_binding_sql_type_env(
            &self.session,
            &self.key,
            &self.cancel,
            request.deadline_unix_ms,
            self.caps.max_result_rows,
        )
        .await?;
        let policy = bookclerk_library::GuestSqlPolicy::binding_owned().with_sql_types(env);
        let cancel = Arc::clone(&self.cancel);
        bookclerk_library::execute_guest_atomic_with(request, &self.caps, &policy, |envelope| {
            let session = Arc::clone(&self.session);
            let key = self.key.clone();
            async move {
                session
                    .db_execute_binding_envelope_request(&key, envelope, cancel)
                    .await
                    .map_err(host_err_to_abi)
            }
        })
        .await
    }

    async fn execute_streamed(
        &self,
        mut request: ExecuteRequest,
    ) -> std::result::Result<ExecuteStream, AbiPluginError> {
        let Some(streamed_caps) = self.caps.streamed() else {
            return Err(AbiPluginError::unsupported(
                "GuestDatabase.executeStreamed: this adapter advertises no streamed result budget",
            ));
        };
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AbiPluginError::cancelled("fence lost"));
        }
        request.deadline_unix_ms =
            capped_binding_deadline(request.deadline_unix_ms, self.host_deadline_unix_ms);
        let observed = load_binding_plugin_history(
            &self.session,
            &self.key,
            &self.cancel,
            request.deadline_unix_ms,
        )
        .await
        .map_err(host_err_to_abi)?;
        plugin_history_session_matches(&self.expected_plugin_history_digest, &observed)
            .map_err(|err| AbiPluginError::internal(err.to_string()))?;
        let env = load_binding_sql_type_env(
            &self.session,
            &self.key,
            &self.cancel,
            request.deadline_unix_ms,
            self.caps.max_result_rows,
        )
        .await?;
        let policy = bookclerk_library::GuestSqlPolicy::binding_owned().with_sql_types(env);
        let cancel = Arc::clone(&self.cancel);
        let limits = ExecuteStreamLimits::from_capabilities(&self.caps);
        // A read reaches the guest frame by frame as the adapter produces
        // it; a batch that writes is read whole first (see
        // `execute_guest_streamed_with`).
        bookclerk_library::execute_guest_streamed_with(
            request,
            &streamed_caps,
            &policy,
            |envelope| {
                let session = Arc::clone(&self.session);
                let key = self.key.clone();
                async move {
                    session
                        .db_open_streamed_binding_request(&key, envelope, limits, cancel)
                        .await
                        .map(crate::db_stream::DbStream::frames)
                        .map_err(host_err_to_abi)
                }
            },
        )
        .await
    }

    async fn limits(&self) -> std::result::Result<DbCapabilities, AbiPluginError> {
        Ok(self.caps.clone())
    }
}

/// Filesystem-safe leaf for `plugin-databases/<leaf>/`.
///
/// Canonical PluginKeys contain `:` / `#` and are not valid directory names
/// on Windows. State dirs already use [`PluginKey::fs_id`]; bindings follow.
/// A bare alias (legacy registry row) is kept as-is so existing files still
/// resolve.
fn plugin_database_owner_leaf(owner_plugin_id: &str) -> String {
    match PluginKey::parse(owner_plugin_id) {
        Ok(key) => key.fs_id(),
        Err(_) => owner_plugin_id.to_string(),
    }
}

/// Collision-resistant instance id for one `(owner_plugin_id, binding)` pair.
///
/// Length-prefixed SHA-256 so `("ab_c", "D")` and `("ab", "C_D")` cannot
/// collide. Hosts pass this opaque value to third-party adapters and derive
/// backend-native unit names from a length-bounded prefix of the same digest.
fn binding_instance_id(owner_plugin_id: &str, binding: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(
        u64::try_from(owner_plugin_id.len())
            .unwrap_or(u64::MAX)
            .to_le_bytes(),
    );
    hasher.update(owner_plugin_id.as_bytes());
    hasher.update(
        u64::try_from(binding.len())
            .unwrap_or(u64::MAX)
            .to_le_bytes(),
    );
    hasher.update(binding.as_bytes());
    hex::encode(hasher.finalize())
}

/// Postgres `CREATE DATABASE` identifier (`pb_` + 32 hex = 35 ≤ 63).
fn postgres_binding_database_name(owner_plugin_id: &str, binding: &str) -> String {
    format!(
        "pb_{}",
        &binding_instance_id(owner_plugin_id, binding)[..32]
    )
}

/// Directory under the files dir that holds the SQLite plugin databases.
const PLUGIN_DATABASES_DIR: &str = "plugin-databases";

/// The part of a recorded SQLite unit reference that holds wherever the
/// files dir is: `plugin-databases/<owner>/<BINDING>.db`.
///
/// Takes the reference the host records now, and the absolute path earlier
/// builds recorded, with either platform's separators.
///
/// # Returns
///
/// `None` when the reference names no file under a `plugin-databases`
/// folder, or steps out of it.
fn portable_sqlite_unit(unit_ref: &str) -> Option<String> {
    let parts: Vec<&str> = unit_ref.split(['/', '\\']).collect();
    let at = parts
        .iter()
        .rposition(|part| *part == PLUGIN_DATABASES_DIR)?;
    let unit = parts.get(at..)?;
    let inside = unit.len() > 2 && !unit.iter().any(|part| matches!(*part, "" | "." | ".."));
    inside.then(|| unit.join("/"))
}

/// The form of `unit_ref` the registry keeps, so a library that is moved,
/// copied or restored elsewhere still names its own plugin databases.
///
/// Only the SQLite adapter's references are paths; any other adapter's is
/// returned as it is, as is a path outside `plugin-databases`.
pub(crate) fn portable_unit_ref(kind: Option<DatabasePluginKind>, unit_ref: &str) -> String {
    match kind {
        Some(DatabasePluginKind::Sqlite) => portable_sqlite_unit(unit_ref),
        Some(DatabasePluginKind::Postgres) | None => None,
    }
    .unwrap_or_else(|| unit_ref.to_string())
}

/// The unit an adapter opens or drops for a recorded `unit_ref`: for SQLite
/// the file under this install's files dir, whichever files dir the library
/// had when the reference was recorded.
fn resolve_unit_ref(config: &Config, kind: Option<DatabasePluginKind>, unit_ref: &str) -> String {
    match kind {
        Some(DatabasePluginKind::Sqlite) => portable_sqlite_unit(unit_ref).map(|unit| {
            unit.split('/')
                .fold(config.paths().files_dir.clone(), |path, part| {
                    path.join(part)
                })
                .display()
                .to_string()
        }),
        Some(DatabasePluginKind::Postgres) | None => None,
    }
    .unwrap_or_else(|| unit_ref.to_string())
}

/// Backend-native unit ref for one `(plugin, binding)` on the active
/// adapter, as the registry records it: for SQLite a path relative to the
/// files dir.
pub(crate) fn plugin_binding_unit_ref(
    kind: Option<DatabasePluginKind>,
    owner_plugin_id: &str,
    binding: &str,
) -> String {
    match kind {
        Some(DatabasePluginKind::Sqlite) => format!(
            "{PLUGIN_DATABASES_DIR}/{}/{binding}.db",
            plugin_database_owner_leaf(owner_plugin_id)
        ),
        Some(DatabasePluginKind::Postgres) => {
            postgres_binding_database_name(owner_plugin_id, binding)
        }
        None => binding_instance_id(owner_plugin_id, binding),
    }
}

/// Adapter id recorded on a backup (diagnostic; restore is capability-driven).
#[must_use]
pub fn backup_adapter_id(plugin_id: &str) -> String {
    match DatabasePluginKind::parse(plugin_id) {
        Some(DatabasePluginKind::Sqlite) => "sqlite".into(),
        Some(DatabasePluginKind::Postgres) => "postgres".into(),
        None => plugin_id.to_string(),
    }
}

/// Where a binding catalog read runs: the binding session, or an adapter
/// handle of the binding (read view, staged unit, snapshot or transaction).
#[derive(Clone, Copy)]
enum BindingExec<'a> {
    /// The binding session, as one autocommit batch.
    Session,
    /// An adapter handle of the binding.
    Handle(&'a str),
}

impl BindingExec<'_> {
    /// Isolation the stamped catalog read asks for (the adapter runs a
    /// batch on a transaction or snapshot inside it either way).
    fn isolation(self) -> IsolationReq {
        match self {
            Self::Session | Self::Handle(_) => IsolationReq::AtomicBatch,
        }
    }

    /// Runs one stamped catalog read on this route.
    async fn exec(
        self,
        session: &PluginSession,
        key: &str,
        stamped: AdapterExecuteRequest,
        cancel: &Arc<AtomicBool>,
    ) -> std::result::Result<ExecuteReply, crate::PluginError> {
        match self {
            Self::Session => {
                session
                    .db_execute_binding_request(key, stamped, Arc::clone(cancel))
                    .await
            }
            Self::Handle(handle) => {
                session
                    .db_execute_on_handle(Some(key), handle, stamped)
                    .await
            }
        }
    }
}

/// [`load_binding_sql_type_env`] read through an adapter read view or staged
/// unit when `handle` is set, so statements on the handle type against the
/// tables it holds rather than the live unit's.
#[allow(clippy::too_many_arguments)]
async fn load_binding_sql_type_env_on(
    session: &PluginSession,
    key: &str,
    handle: Option<&str>,
    cancel: &Arc<AtomicBool>,
    deadline_unix_ms: u64,
    max_result_rows: u32,
) -> std::result::Result<SqlTypeEnv, AbiPluginError> {
    let route = match handle {
        Some(handle) => BindingExec::Handle(handle),
        None => BindingExec::Session,
    };
    load_binding_sql_type_env_via(
        session,
        key,
        cancel,
        deadline_unix_ms,
        max_result_rows,
        route,
    )
    .await
}

/// Reads the durable binding catalog through the host (guest-denied) path.
async fn load_binding_sql_type_env(
    session: &PluginSession,
    key: &str,
    cancel: &Arc<AtomicBool>,
    deadline_unix_ms: u64,
    max_result_rows: u32,
) -> std::result::Result<SqlTypeEnv, AbiPluginError> {
    load_binding_sql_type_env_via(
        session,
        key,
        cancel,
        deadline_unix_ms,
        max_result_rows,
        BindingExec::Session,
    )
    .await
}

/// Reads the durable binding catalog on `route`.
async fn load_binding_sql_type_env_via(
    session: &PluginSession,
    key: &str,
    cancel: &Arc<AtomicBool>,
    deadline_unix_ms: u64,
    max_result_rows: u32,
    route: BindingExec<'_>,
) -> std::result::Result<SqlTypeEnv, AbiPluginError> {
    let page = sql_catalog_page_rows(max_result_rows);
    let mut env = SqlTypeEnv::new();
    let mut cursor_table = String::new();
    let mut cursor_ord: i64 = -1;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(AbiPluginError::cancelled("fence lost"));
        }
        let req = ExecuteRequest {
            operation_id: format!("binding-catalog-{key}"),
            request_hash: String::new(),
            deadline_unix_ms,
            statements: vec![TypedDbStatement {
                sql: format!(
                    "SELECT table_name, column_name, sql_type, ordinal, is_identity, default_sql \
                     FROM {SQL_CATALOG_TABLE} \
                     WHERE table_name > ? OR (table_name = ? AND ordinal > ?) \
                     ORDER BY table_name, ordinal LIMIT {page}"
                ),
                parameters: vec![
                    DbValue::Text(cursor_table.clone()),
                    DbValue::Text(cursor_table.clone()),
                    DbValue::Int64(cursor_ord),
                ],
                kind: DbPlanStatementKind::Select,
                max_rows: page,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let stamped = stamp_adapter_request(req, &SqlTypeEnv::new(), route.isolation())
            .map_err(host_err_to_abi)?;
        let reply = match route.exec(session, key, stamped, cancel).await {
            Ok(reply) => reply,
            Err(err) => {
                if reserved_catalog_relation_missing(&err.to_string(), SQL_CATALOG_TABLE) {
                    return Ok(SqlTypeEnv::new());
                }
                return Err(host_err_to_abi(err));
            }
        };
        let stmt = catalog_page_statement(&reply)?;
        if stmt.rows.is_empty() {
            break;
        }
        let n = stmt.rows.len();
        for row in &stmt.rows {
            let table = catalog_cell_text(row.values.first());
            let column = catalog_cell_text(row.values.get(1));
            let ty = catalog_cell_text(row.values.get(2));
            if table.is_empty() || column.is_empty() {
                return Err(AbiPluginError::internal(
                    "bookclerk_sql_catalog row is missing table_name or column_name",
                ));
            }
            let Some(sql_ty) = SqlType::from_column_ident(ty.to_ascii_lowercase().as_str()) else {
                return Err(AbiPluginError::internal(format!(
                    "bookclerk_sql_catalog has unknown sql_type {ty}"
                )));
            };
            let ordinal = catalog_cell_i64(row.values.get(3)).ok_or_else(|| {
                AbiPluginError::internal("bookclerk_sql_catalog row is missing ordinal")
            })?;
            env.insert_column(&table, &column, sql_ty);
            cursor_table = table;
            cursor_ord = ordinal;
        }
        if n < usize::try_from(page).unwrap_or(usize::MAX) {
            break;
        }
    }
    load_binding_sql_schema_env(
        session,
        key,
        cancel,
        deadline_unix_ms,
        page,
        route,
        &mut env,
    )
    .await?;
    Ok(env)
}

/// Pages `bookclerk_sql_schema` into `env` (fail closed on malformed rows).
async fn load_binding_sql_schema_env(
    session: &PluginSession,
    key: &str,
    cancel: &Arc<AtomicBool>,
    deadline_unix_ms: u64,
    page: u32,
    route: BindingExec<'_>,
    env: &mut SqlTypeEnv,
) -> std::result::Result<(), AbiPluginError> {
    let mut cursor = String::new();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(AbiPluginError::cancelled("fence lost"));
        }
        let req = ExecuteRequest {
            operation_id: format!("binding-schema-{key}"),
            request_hash: String::new(),
            deadline_unix_ms,
            statements: vec![TypedDbStatement {
                sql: format!(
                    "SELECT table_name, fingerprint, identity_column \
                     FROM {SQL_SCHEMA_TABLE} \
                     WHERE table_name > ? \
                     ORDER BY table_name LIMIT {page}"
                ),
                parameters: vec![DbValue::Text(cursor.clone())],
                kind: DbPlanStatementKind::Select,
                max_rows: page,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let stamped = stamp_adapter_request(req, &SqlTypeEnv::new(), route.isolation())
            .map_err(host_err_to_abi)?;
        let reply = match route.exec(session, key, stamped, cancel).await {
            Ok(reply) => reply,
            Err(err) => {
                if reserved_catalog_relation_missing(&err.to_string(), SQL_SCHEMA_TABLE) {
                    return Ok(());
                }
                return Err(host_err_to_abi(err));
            }
        };
        let stmt = catalog_page_statement(&reply)?;
        if stmt.rows.is_empty() {
            break;
        }
        let n = stmt.rows.len();
        for row in &stmt.rows {
            let table = catalog_cell_text(row.values.first());
            let fingerprint = catalog_cell_text(row.values.get(1));
            let identity = catalog_cell_text(row.values.get(2));
            if table.is_empty() || fingerprint.is_empty() {
                return Err(AbiPluginError::internal(
                    "bookclerk_sql_schema row is missing table_name or fingerprint",
                ));
            }
            let cols = env.table_columns(&table).unwrap_or(&[]).to_vec();
            env.insert_table_schema(
                table.clone(),
                cols,
                if identity.is_empty() {
                    None
                } else {
                    Some(identity)
                },
                fingerprint,
            );
            cursor = table;
        }
        if n < usize::try_from(page).unwrap_or(usize::MAX) {
            break;
        }
    }
    Ok(())
}

/// TEXT cell from a catalog row, or empty when the value is missing/non-text.
fn catalog_cell_text(v: Option<&DbValue>) -> String {
    match v {
        Some(DbValue::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

/// INTEGER cell from a catalog row.
fn catalog_cell_i64(v: Option<&DbValue>) -> Option<i64> {
    match v {
        Some(DbValue::Int64(n)) => Some(*n),
        _ => None,
    }
}

/// Host-authored statements for one binding bootstrap apply unit.
fn binding_sql_request(operation_id: String, sqls: Vec<String>) -> ExecuteRequest {
    ExecuteRequest {
        operation_id,
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: sqls
            .into_iter()
            .map(|sql| TypedDbStatement {
                sql,
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::Discard,
                parameter_sets: Vec::new(),
            })
            .collect(),
    }
}

/// Reads binding `bookclerk_schema_migrations` rows into [`SchemaState`].
fn binding_schema_state_from_reply(reply: &ExecuteReply) -> PluginResult<SchemaState> {
    let Some(stmt) = reply.statements.first() else {
        return Ok(SchemaState::Uninitialized);
    };
    if stmt.rows.is_empty() {
        return Ok(SchemaState::Uninitialized);
    }
    let mut unreleased = None;
    let mut frozen: Option<(i64, String)> = None;
    for row in &stmt.rows {
        let version = match row.values.first() {
            Some(DbValue::Int64(n)) => *n,
            Some(DbValue::Text(s)) => s.parse::<i64>().unwrap_or(0),
            _ => {
                return Err(PluginError::message(
                    "binding bookclerk_schema_migrations row is missing version",
                ));
            }
        };
        let state = match row.values.get(1) {
            Some(DbValue::Text(s)) => s.as_str(),
            _ => "",
        };
        let checksum = match row.values.get(2) {
            Some(DbValue::Text(s)) => s.clone(),
            _ => String::new(),
        };
        match state {
            "unreleased" => {
                if unreleased.is_some() {
                    return Err(PluginError::message(
                        "binding bookclerk_schema_migrations has multiple unreleased rows",
                    ));
                }
                unreleased = Some((version, checksum));
            }
            "frozen" => {
                frozen = match frozen {
                    Some((v, _)) if v >= version => frozen,
                    _ => Some((version, checksum)),
                };
            }
            other => {
                return Err(PluginError::message(format!(
                    "unrecognized binding bookclerk_schema_migrations.state `{other}`"
                )));
            }
        }
    }
    if let Some((base_version, checksum)) = unreleased {
        return Ok(SchemaState::Unreleased {
            base_version,
            checksum,
        });
    }
    if let Some((version, checksum)) = frozen {
        return Ok(SchemaState::Frozen { version, checksum });
    }
    Ok(SchemaState::Uninitialized)
}

/// Re-reads the host-private plugin migration journal for stale-session fencing.
async fn load_binding_plugin_history(
    session: &PluginSession,
    key: &str,
    cancel: &Arc<AtomicBool>,
    deadline_unix_ms: u64,
) -> PluginResult<PluginMigrationHistory> {
    if cancel.load(Ordering::SeqCst) {
        return Err(PluginError::message("fence lost"));
    }
    let select =
        plugin_journal_select_request(format!("binding-history-fence-{key}"), deadline_unix_ms);
    let reply = session
        .db_execute_binding_request(
            key,
            stamp_adapter_request(
                select,
                &binding_bootstrap_type_env(),
                IsolationReq::AtomicBatch,
            )?,
            Arc::clone(cancel),
        )
        .await?;
    history_from_execute_reply(&reply).map_err(|err| PluginError::message(err.to_string()))
}

/// RPC-host adapter for [`super::plugin_migration_apply::apply_registered_plugin_migrations`].
struct BindingPluginMigrationHost<'a> {
    /// Live plugin session used to execute binding-scoped typed requests.
    session: &'a PluginSession,
    /// Session key for this binding's database handle.
    key: &'a str,
    /// Plugin id that owns the binding.
    owner: &'a str,
    /// Binding name inside that plugin.
    binding: &'a str,
    /// Proven registration used to stamp `plugin_binding_type_env`.
    registered: &'a PluginMigrationSequence,
    /// The binding's advertised `maxStatements`.
    max_statements: u32,
}

#[async_trait]
impl super::plugin_migration_apply::PluginMigrationApplyHost for BindingPluginMigrationHost<'_> {
    fn max_statements(&self) -> u32 {
        self.max_statements
    }

    async fn load_plugin_migration_history(&self) -> PluginResult<PluginMigrationHistory> {
        let cancel = Arc::new(AtomicBool::new(false));
        let select = plugin_journal_select_request(
            format!("binding-plugin-history-{}-{}", self.owner, self.binding),
            0,
        );
        let reply = self
            .session
            .db_execute_binding_request(
                self.key,
                stamp_adapter_request(
                    select,
                    &binding_bootstrap_type_env(),
                    IsolationReq::AtomicBatch,
                )?,
                cancel,
            )
            .await?;
        history_from_execute_reply(&reply).map_err(|err| PluginError::message(err.to_string()))
    }

    async fn execute_plugin_migration_apply(
        &self,
        operation_id: String,
        statements: Vec<String>,
        applied_prefix: usize,
    ) -> PluginResult<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.session
            .db_execute_binding_request(
                self.key,
                stamp_adapter_request(
                    super::plugin_migration_apply::plugin_migration_apply_request(
                        operation_id,
                        statements,
                    ),
                    &plugin_binding_type_env(self.registered, applied_prefix),
                    IsolationReq::AtomicBatch,
                )?,
                cancel,
            )
            .await?;
        Ok(())
    }
}

impl ExternalDatabase {
    /// Opens (provisioning on first use) isolated sessions for the named
    /// plugin database bindings of `owner_plugin_id`.
    ///
    /// Backend-native units: SQLite gets a file per binding under
    /// `<files_dir>/plugin-databases/<plugin-key-fs-id>/<BINDING>.db`, PostgreSQL a
    /// dedicated database (`pb_` + 32 hex of the `(plugin, binding)` digest).
    /// Third-party
    /// adapters advertising `pluginDatabases` receive `binding` plus a
    /// collision-resistant `instanceId` on the public
    /// [`bookclerk_plugin_abi::DatabaseAdapterConfig`]. Each provisioned unit
    /// is recorded in the `plugin_databases` registry (an existing row wins so
    /// a re-open never re-targets a binding). A SQLite unit is recorded
    /// relative to the files dir, so it follows a library that moves.
    ///
    /// # Errors
    ///
    /// Fails closed when the adapter does not advertise
    /// `DbCapabilities::plugin_databases`, when provisioning fails, or when
    /// the registry cannot be recorded.
    pub async fn open_binding_databases(
        &self,
        config: &Config,
        store: &bookclerk_library::LibraryStore,
        owner_plugin_id: &str,
        bindings: &[String],
        owner: &PluginSession,
    ) -> PluginResult<Vec<(String, crate::rpc_session::GuestDatabaseFactory)>> {
        if bindings.is_empty() {
            return Ok(Vec::new());
        }
        if owner_plugin_id == BOOKCLERK_SCHEMA_NAMESPACE {
            return Err(PluginError::message(format!(
                "plugin id `{BOOKCLERK_SCHEMA_NAMESPACE}` is reserved for host schema namespace"
            )));
        }
        let caps = self.session.db_capabilities().await?;
        if !caps.plugin_databases {
            return Err(PluginError::message(format!(
                "database plugin `{}` does not support isolated plugin database bindings \
                 (plugin `{owner_plugin_id}` requests {bindings:?})",
                self.plugin_id
            )));
        }
        let kind = self.first_party_kind;
        let backend_kind = match kind {
            Some(DatabasePluginKind::Sqlite) => "sqlite",
            Some(DatabasePluginKind::Postgres) => "postgres",
            None => self.plugin_id.as_str(),
        };
        let mut out = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let default_unit = self.default_binding_unit(kind, owner_plugin_id, binding);
            let record = store
                .record_plugin_database(
                    owner_plugin_id,
                    binding,
                    &self.adapter_plugin_key,
                    backend_kind,
                    &default_unit,
                )
                .await
                .map_err(|err| PluginError::message(err.to_string()))?;
            if record.adapter_plugin_key != self.adapter_plugin_key {
                return Err(PluginError::message(format!(
                    "plugin database binding `{owner_plugin_id}/{binding}` was provisioned by \
                     adapter `{}` and cannot be opened by `{}`; drop it with the original \
                     adapter (`bookclerk plugins db drop {owner_plugin_id} {binding}`)",
                    record.adapter_plugin_key, self.adapter_plugin_key
                )));
            }
            let ctx = self.binding_open_values(
                config,
                kind,
                owner_plugin_id,
                binding,
                &record.unit_ref,
                true,
            )?;
            let key = format!("{owner_plugin_id}/{binding}");
            let binding_caps = self.session.db_open_binding(&key, ctx).await?;
            if !binding_caps.meets_host_minimums() {
                return Err(PluginError::message(format!(
                    "database binding `{owner_plugin_id}/{binding}` failed host capability \
                     minima: {}",
                    binding_caps.capability_failure_reason()
                )));
            }
            self.ensure_binding_host_schema(&key, owner_plugin_id, binding)
                .await?;
            let registered = owner
                .database_migrations(binding)
                .await
                .map_err(|err| PluginError::message(err.to_string()))?;
            let sequence = prove_plugin_migration_sequence(registered)
                .map_err(|err| PluginError::message(err.to_string()))?;
            self.ensure_plugin_migrations(
                &key,
                owner_plugin_id,
                binding,
                &sequence,
                binding_caps.max_statements,
            )
            .await?;
            let expected_history = self
                .binding_plugin_history(&key, owner_plugin_id, binding)
                .await?;
            self.expire_binding_receipts_if_due(&key).await;
            let session = Arc::clone(&self.session);
            let factory_key = key.clone();
            let expected_plugin_history_digest = expected_history.digest();
            let factory: crate::rpc_session::GuestDatabaseFactory =
                Arc::new(move |cancel, host_deadline_unix_ms| {
                    Arc::new(BindingGuestDatabase {
                        session: Arc::clone(&session),
                        key: factory_key.clone(),
                        caps: binding_caps.clone(),
                        cancel,
                        host_deadline_unix_ms,
                        expected_plugin_history_digest: expected_plugin_history_digest.clone(),
                    })
                });
            out.push((binding.clone(), factory));
        }
        Ok(out)
    }

    /// Opens one plugin binding as a SeaORM connection through the guest session.
    ///
    /// Physical provisioning is adapter-owned (`provision`). Logical identity is
    /// `(plugin_id, binding)`. Does not switch on sqlite/postgres beyond
    /// building the adapter's own connect context.
    ///
    /// # Errors
    ///
    /// Returns when the guest cannot open the binding or the proxy fails.
    pub async fn open_binding_seaorm(
        &self,
        config: &Config,
        owner_plugin_id: &str,
        binding: &str,
        unit_ref: &str,
        provision: bool,
    ) -> PluginResult<(DatabaseConnection, DbCapabilities)> {
        let kind = self.first_party_kind;
        let ctx =
            self.binding_open_values(config, kind, owner_plugin_id, binding, unit_ref, provision)?;
        let key = format!("{owner_plugin_id}/{binding}");
        let binding_caps = self.session.db_open_binding(&key, ctx).await?;
        if !binding_caps.meets_host_minimums() {
            return Err(PluginError::message(format!(
                "database binding `{owner_plugin_id}/{binding}` failed host capability \
                 minima: {}",
                binding_caps.capability_failure_reason()
            )));
        }
        if provision {
            self.ensure_binding_host_schema(&key, owner_plugin_id, binding)
                .await?;
        }
        let proxy: Arc<Box<dyn ProxyDatabaseTrait>> = Arc::new(Box::new(RpcDatabaseProxy {
            session: self.session.clone(),
            txns: Arc::default(),
            caps: binding_caps.clone(),
            binding: Some(key),
            handle: None,
            store_attempt: None,
        }));
        let db = Database::connect_proxy(canonical_seaorm_backend(), proxy)
            .await
            .map_err(|err| PluginError::message(err.to_string()))?;
        Ok((db, binding_caps))
    }

    /// Runs one bounded receipt-expiry step on binding `key` when its last
    /// one in this process is [`BINDING_RECEIPT_EXPIRY_EVERY`] old (or it
    /// has none).
    ///
    /// Best effort: a failed step is logged and retried at the next open,
    /// and never fails the open, because an expired receipt only costs
    /// space (it still answers a replay of its own operation).
    async fn expire_binding_receipts_if_due(&self, key: &str) {
        let now = std::time::Instant::now();
        let due = match self.receipt_expiry.lock() {
            Ok(last) => last
                .get(key)
                .is_none_or(|at| now.duration_since(*at) >= BINDING_RECEIPT_EXPIRY_EVERY),
            Err(_) => true,
        };
        if !due {
            return;
        }
        let request = ExecuteRequest {
            operation_id: format!("binding-receipt-expiry-{key}"),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![bookclerk_library::expired_receipt_prune(
                chrono::Utc::now(),
                bookclerk_library::RECEIPT_PRUNE_BATCH,
            )],
        };
        let stamped = match stamp_library_adapter_request(request, IsolationReq::AtomicBatch) {
            Ok(stamped) => stamped,
            Err(err) => {
                tracing::warn!(binding = %key, error = %err, "binding receipt expiry refused");
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        match self
            .session
            .db_execute_binding_request(key, stamped, cancel)
            .await
        {
            Ok(reply) => {
                let removed = reply.statements.first().map_or(0, |s| s.rows_affected);
                tracing::debug!(binding = %key, removed, "binding receipts expired");
                // A full batch means more may wait: stay due.
                if removed < u64::from(bookclerk_library::RECEIPT_PRUNE_BATCH) {
                    if let Ok(mut last) = self.receipt_expiry.lock() {
                        last.insert(key.to_string(), now);
                    }
                }
            }
            Err(err) => {
                tracing::warn!(binding = %key, error = %err, "binding receipt expiry failed");
            }
        }
    }

    /// Applies host-owned binding bootstrap (SchemaState machine, BookclerkSQL only).
    async fn ensure_binding_host_schema(
        &self,
        key: &str,
        owner: &str,
        binding: &str,
    ) -> PluginResult<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.session
            .db_execute_binding_request(
                key,
                stamp_library_adapter_request(
                    binding_sql_request(
                        format!("binding-schema-migrations-{owner}-{binding}"),
                        vec![SCHEMA_MIGRATIONS_DDL.to_string()],
                    ),
                    IsolationReq::AtomicBatch,
                )?,
                Arc::clone(&cancel),
            )
            .await?;
        let select = ExecuteRequest {
            operation_id: format!("binding-schema-state-{owner}-{binding}"),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![TypedDbStatement {
                sql: format!(
                    "SELECT version, state, checksum FROM bookclerk_schema_migrations \
                     WHERE namespace = {}",
                    sql_string_literal(BOOKCLERK_SCHEMA_NAMESPACE)
                ),
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Select,
                max_rows: 64,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let reply = self
            .session
            .db_execute_binding_request(
                key,
                stamp_library_adapter_request(select, IsolationReq::AtomicBatch)?,
                Arc::clone(&cancel),
            )
            .await?;
        let state = binding_schema_state_from_reply(&reply)?;
        let Some(stmts) =
            binding_bootstrap_plan(&state).map_err(|err| PluginError::message(err.to_string()))?
        else {
            return Ok(());
        };
        self.session
            .db_execute_binding_request(
                key,
                stamp_library_adapter_request(
                    binding_sql_request(format!("binding-bootstrap-{owner}-{binding}"), stmts),
                    IsolationReq::AtomicBatch,
                )?,
                cancel,
            )
            .await?;
        Ok(())
    }

    /// Applies the pending registered plugin-migration suffix after host bootstrap.
    ///
    /// Restore uses [`Self::open_binding_seaorm`] with `provision` and does
    /// **not** call this; the next ordinary open registers and walks the suffix.
    ///
    /// Durable history is the outer progress loop. Each expected migration has
    /// its own bounded retry loop. A matching `(id, checksum)` at the expected
    /// ordinal after an ambiguous reply is success. A migration whose apply
    /// batch exceeds the binding's `max_statements` is refused before it runs.
    async fn ensure_plugin_migrations(
        &self,
        key: &str,
        owner: &str,
        binding: &str,
        registered: &bookclerk_library::PluginMigrationSequence,
        max_statements: u32,
    ) -> PluginResult<()> {
        let host = BindingPluginMigrationHost {
            session: &self.session,
            key,
            owner,
            binding,
            registered,
            max_statements,
        };
        super::plugin_migration_apply::apply_registered_plugin_migrations(
            &host, owner, binding, registered,
        )
        .await
    }

    /// Reads the host-private plugin migration journal from the binding.
    async fn binding_plugin_history(
        &self,
        key: &str,
        owner: &str,
        binding: &str,
    ) -> PluginResult<PluginMigrationHistory> {
        let cancel = Arc::new(AtomicBool::new(false));
        let select =
            plugin_journal_select_request(format!("binding-plugin-history-{owner}-{binding}"), 0);
        let reply = self
            .session
            .db_execute_binding_request(
                key,
                stamp_adapter_request(
                    select,
                    &binding_bootstrap_type_env(),
                    IsolationReq::AtomicBatch,
                )?,
                cancel,
            )
            .await?;
        history_from_execute_reply(&reply).map_err(|err| PluginError::message(err.to_string()))
    }

    /// Backend-native default unit for one `(plugin, binding)` pair.
    fn default_binding_unit(
        &self,
        kind: Option<DatabasePluginKind>,
        owner_plugin_id: &str,
        binding: &str,
    ) -> String {
        plugin_binding_unit_ref(kind, owner_plugin_id, binding)
    }

    /// Per-binding `PluginWorker.open` values (host-private connect params).
    fn binding_open_values(
        &self,
        config: &Config,
        kind: Option<DatabasePluginKind>,
        owner_plugin_id: &str,
        binding: &str,
        unit_ref: &str,
        provision: bool,
    ) -> PluginResult<bookclerk_plugin_sdk::BindingValues> {
        let data_dir = self.plugin_data_dir.display().to_string();
        let params = match kind {
            Some(DatabasePluginKind::Sqlite) => DbConnectParams::Sqlite {
                plugin_data_dir: data_dir,
                sqlite_path: Some(resolve_unit_ref(config, kind, unit_ref)),
                binding: Some(binding.to_string()),
                provision,
            },
            Some(DatabasePluginKind::Postgres) => DbConnectParams::Postgres {
                plugin_data_dir: data_dir,
                url: resolve_postgres_url(self.connection_config(config)?.as_ref())
                    .map_err(|err| PluginError::message(err.to_string()))?
                    .to_string(),
                binding: Some(binding.to_string()),
                database: Some(unit_ref.to_string()),
                provision,
                connections: postgres_connection_budget(
                    &self
                        .postgres_connections
                        .unwrap_or(config.database.postgres.connections),
                ),
            },
            None => {
                let adapter_config = bookclerk_plugin_abi::DatabaseAdapterConfig {
                    plugin_data_dir: data_dir,
                    settings: adapter_settings(&self.settings_json)
                        .map_err(|err| PluginError::message(err.to_string()))?,
                    binding: Some(binding.to_string()),
                    instance_id: Some(binding_instance_id(owner_plugin_id, binding)),
                    open_existing: !provision,
                };
                return Ok(bookclerk_plugin_abi::binding_values_from_adapter_config(
                    &adapter_config,
                ));
            }
        };
        binding_values_from_params(&params).map_err(|err| PluginError::message(err.to_string()))
    }

    /// Physically deletes a provisioned binding unit. The registry row is the
    /// caller's to remove **after** this returns success.
    ///
    /// Spawns the **original** adapter PluginKey and calls `Database.dropUnit`.
    /// SQLite unlinks the file and journal sidecars. PostgreSQL issues
    /// `DROP DATABASE`. Adapters
    /// that do not implement `dropUnit` fail closed so a registry row cannot
    /// outlive a unit the host cannot prove is gone.
    ///
    /// # Errors
    ///
    /// Returns when the adapter is not installed, spawn fails, credentials
    /// are missing, or the guest refuses the delete.
    pub async fn drop_provisioned_unit(
        config: &Config,
        adapter_plugin_key: &str,
        unit_ref: &str,
    ) -> PluginResult<()> {
        let plugins = crate::discover_plugins(config)?;
        let adapters: Vec<_> = plugins
            .into_iter()
            .filter(|p| {
                p.manifest
                    .has_entrypoint(crate::Entrypoint::DatabaseAdapter)
            })
            .collect();
        let plugin = resolve_drop_adapter(&adapters, adapter_plugin_key)?;
        let ext = Self::spawn(plugin, config).await?;
        let values = database_connect_bindings(
            ext.connection_config(config)?.as_ref(),
            plugin,
            &ext.session,
        )?;
        let unit = resolve_unit_ref(config, ext.first_party_kind, unit_ref);
        ext.session.db_drop_unit(values, &unit).await
    }

    /// Canonical PluginKey of this adapter guest.
    #[must_use]
    pub fn adapter_plugin_key(&self) -> &str {
        &self.adapter_plugin_key
    }

    /// Verified first-party adapter kind, if any.
    #[must_use]
    pub fn first_party_kind(&self) -> Option<DatabasePluginKind> {
        self.first_party_kind
    }
}

/// Selects the adapter guest that provisioned the unit (`adapter_plugin_key`).
fn resolve_drop_adapter<'a>(
    adapters: &'a [DiscoveredPlugin],
    adapter_plugin_key: &str,
) -> PluginResult<&'a DiscoveredPlugin> {
    crate::resolve_plugin_ref(adapters, adapter_plugin_key).map_err(|err| {
        PluginError::message(format!(
            "cannot drop adapter `{adapter_plugin_key}` unit: {err}; \
             the original adapter PluginKey must still be installed"
        ))
    })
}

/// Open the library for a specific `[database].plugin` id (ignoring the active config value).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn open_library_store_for_plugin(
    config: &Config,
    plugin_id: &str,
) -> bookclerk_library::Result<bookclerk_library::LibraryStore> {
    let mut cfg = config.clone();
    cfg.database.plugin = plugin_id.trim().to_string();
    let registry = load_external_database(&cfg)
        .await
        .map_err(|err| bookclerk_library::LibraryError::Other(anyhow::anyhow!(err.to_string())))?;
    open_library_store(&cfg, &registry).await
}

/// Why a backend-migration preview did not count the source.
///
/// Each variant is a category an operator can act on. [`Display`] is the
/// full operator-facing text (it can carry adapter or engine detail, so the
/// CLI prints it); [`Self::code`] and [`Self::public_message`] are the safe
/// form for an HTTP response.
///
/// [`Display`]: std::fmt::Display
#[derive(Debug, thiserror::Error)]
pub enum MigrationPreviewError {
    /// A copy was requested; no adapter can fence every writer through cutover.
    #[error("{}", bookclerk_library::MIGRATION_REQUIRES_EXCLUSIVITY)]
    RequiresExclusivity,
    /// The source or destination selection does not name a usable,
    /// distinct database adapter.
    #[error("{0}")]
    InvalidAdapter(String),
    /// The source database the adapter was pointed at does not exist.
    #[error("the `{adapter}` source database does not exist: {detail}")]
    SourceMissing {
        /// Source adapter selection as the operator gave it.
        adapter: String,
        /// Adapter or engine detail; never part of an HTTP response.
        detail: String,
    },
    /// The source exists but could not be opened read-only or counted.
    #[error("the `{adapter}` source database could not be read: {detail}")]
    SourceUnreadable {
        /// Source adapter selection as the operator gave it.
        adapter: String,
        /// Adapter or engine detail; never part of an HTTP response.
        detail: String,
    },
}

impl MigrationPreviewError {
    /// Stable machine slug for an HTTP error body.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::RequiresExclusivity => "migration_requires_exclusivity",
            Self::InvalidAdapter(_) => "invalid_adapter",
            Self::SourceMissing { .. } => "source_missing",
            Self::SourceUnreadable { .. } => "source_unreadable",
        }
    }

    /// Operator guidance without adapter, engine, or credential detail.
    ///
    /// The adapter selections echoed here are the operator's own input.
    #[must_use]
    pub fn public_message(&self) -> String {
        match self {
            Self::RequiresExclusivity => bookclerk_library::MIGRATION_REQUIRES_EXCLUSIVITY.into(),
            Self::InvalidAdapter(reason) => reason.clone(),
            Self::SourceMissing { adapter, .. } => format!(
                "The `{adapter}` source database does not exist. Check the source path or \
                 connection settings; the preview never creates a source."
            ),
            Self::SourceUnreadable { adapter, .. } => format!(
                "The `{adapter}` source database exists but could not be opened read-only. \
                 The preview never changes the source, so a SQLite file in WAL mode whose \
                 -wal and -shm files are missing, or a directory the adapter cannot read, \
                 cannot be counted. Stop every writer, let SQLite close the database cleanly \
                 (or switch it to journal_mode=TRUNCATE), then retry."
            ),
        }
    }

    /// Classifies a failure while starting, opening, or counting the source.
    fn from_source(adapter: &str, err: &crate::PluginError) -> Self {
        let detail = err.to_string();
        let missing = match err {
            crate::PluginError::NotFound(_) => true,
            crate::PluginError::Abi { code, .. } => code == "not_found",
            _ => false,
        };
        if missing {
            Self::SourceMissing {
                adapter: adapter.to_owned(),
                detail,
            }
        } else {
            Self::SourceUnreadable {
                adapter: adapter.to_owned(),
                detail,
            }
        }
    }
}

/// Preview the source row counts without initializing a destination.
///
/// A write requires a writer fence on both backends that survives through
/// verification and cutover. No current adapter advertises that guarantee.
///
/// # Errors
///
/// [`MigrationPreviewError::RequiresExclusivity`] for a copy,
/// [`MigrationPreviewError::InvalidAdapter`] when either selection is not a
/// distinct installed database adapter, and
/// [`MigrationPreviewError::SourceMissing`] /
/// [`MigrationPreviewError::SourceUnreadable`] when the source cannot be
/// opened or counted.
pub async fn migrate_database_plugin(
    config: &Config,
    from_plugin: &str,
    to_plugin: &str,
    opts: &bookclerk_library::BackendMigrateOptions,
) -> std::result::Result<bookclerk_library::BackendMigrateSummary, MigrationPreviewError> {
    if from_plugin.eq_ignore_ascii_case(to_plugin) {
        return Err(MigrationPreviewError::InvalidAdapter(format!(
            "source and destination database plugins are both `{from_plugin}`"
        )));
    }
    if !opts.dry_run {
        return Err(MigrationPreviewError::RequiresExclusivity);
    }
    crate::install_bundled_platform_plugins(config).await;
    let discovered = crate::discover_plugins(config).map_err(|err| {
        MigrationPreviewError::InvalidAdapter(format!("could not list installed plugins: {err}"))
    })?;
    let adapters = discovered
        .into_iter()
        .filter(|plugin| {
            plugin
                .manifest
                .has_entrypoint(crate::Entrypoint::DatabaseAdapter)
        })
        .collect::<Vec<_>>();
    let resolve = |spec: &str| {
        crate::resolve_plugin_ref(&adapters, spec)
            .map_err(|err| MigrationPreviewError::InvalidAdapter(err.to_string()))
    };
    let plugin = resolve(from_plugin)?;
    if plugin.plugin_key() == resolve(to_plugin)?.plugin_key() {
        return Err(MigrationPreviewError::InvalidAdapter(
            "source and destination resolve to the same database adapter".into(),
        ));
    }
    let mut cfg = config.clone();
    cfg.database.plugin = from_plugin.trim().to_owned();
    let source = ExternalDatabase::spawn_adapter(plugin, &cfg, SessionServices::default(), true)
        .await
        .map_err(|err| {
            let mut classified = MigrationPreviewError::from_source(from_plugin, &err);
            if let MigrationPreviewError::SourceUnreadable { detail, .. } = &mut classified {
                *detail = format!("failed to start database plugin `{from_plugin}`: {detail}");
            }
            classified
        })?;
    let db = source
        .open_preview_source(&cfg)
        .await
        .map_err(|err| MigrationPreviewError::from_source(from_plugin, &err))?;
    bookclerk_library::preview_backend_migration(&db)
        .await
        .map_err(|err| MigrationPreviewError::SourceUnreadable {
            adapter: from_plugin.to_owned(),
            detail: err.to_string(),
        })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
/// Per-task identity used to stack nested SeaORM / guest transaction ids.
enum TaskKey {
    /// Tokio task id when the proxy runs inside a runtime task.
    Tokio(TaskId),
    /// OS thread id when no Tokio task id is available (blocking paths).
    Thread(ThreadId),
}

/// Current Tokio task id, or the OS thread id outside a task.
fn task_key() -> TaskKey {
    match try_id() {
        Some(id) => TaskKey::Tokio(id),
        None => TaskKey::Thread(std::thread::current().id()),
    }
}

/// Opens adapter-held read views and staged units over the guest session.
struct RpcUnitHandles {
    /// Cap'n Proto session shared with [`ExternalDatabase`].
    session: Arc<PluginSession>,
    /// Binding key for a plugin database unit; `None` for the library unit.
    binding: Option<String>,
    /// Negotiated guest capabilities for the handle connections.
    caps: DbCapabilities,
    /// Repoints the unit when a staged commit lands in a new one; `None`
    /// refuses such adapters before anything is written.
    rebind: Option<bookclerk_library::SharedUnitRebind>,
}

impl RpcUnitHandles {
    /// Wraps an opened handle id in a connection, backup ops and control.
    ///
    /// # Errors
    ///
    /// Returns when the proxy connection cannot be built; the handle is
    /// closed first so the adapter releases it.
    async fn wrap(
        &self,
        handle: bookclerk_plugin_abi::DbUnitHandle,
    ) -> bookclerk_library::Result<bookclerk_library::UnitHandle> {
        let proxy: Arc<Box<dyn ProxyDatabaseTrait>> = Arc::new(Box::new(RpcDatabaseProxy {
            session: self.session.clone(),
            txns: Arc::default(),
            caps: self.caps.clone(),
            binding: self.binding.clone(),
            handle: Some(handle.id.clone()),
            store_attempt: None,
        }));
        let bound = Arc::new(RpcHandleOps {
            session: self.session.clone(),
            binding: self.binding.clone(),
            handle: handle.id.clone(),
        });
        let conn = match Database::connect_proxy(canonical_seaorm_backend(), proxy).await {
            Ok(conn) => conn,
            Err(err) => {
                let _ = bookclerk_library::UnitHandleControl::close(bound.as_ref()).await;
                return Err(bookclerk_library::LibraryError::Schema(err.to_string()));
            }
        };
        Ok(bookclerk_library::UnitHandle {
            conn,
            ops: bound.clone(),
            control: bound,
            replaces_in_place: handle.replaces_in_place,
        })
    }
}

#[async_trait]
impl bookclerk_library::AdapterUnitHandles for RpcUnitHandles {
    async fn open_read_view(&self) -> bookclerk_library::Result<bookclerk_library::UnitHandle> {
        let handle = self
            .session
            .db_open_read_view(self.binding.as_deref())
            .await
            .map_err(|err| bookclerk_library::LibraryError::Schema(err.to_string()))?;
        self.wrap(handle).await
    }

    async fn open_staged_unit(&self) -> bookclerk_library::Result<bookclerk_library::UnitHandle> {
        let handle = self
            .session
            .db_open_staged_unit(self.binding.as_deref())
            .await
            .map_err(|err| bookclerk_library::LibraryError::Schema(err.to_string()))?;
        self.wrap(handle).await
    }

    fn can_rebind(&self) -> bool {
        self.rebind.is_some()
    }

    async fn rebind(&self, unit_ref: &str) -> bookclerk_library::Result<()> {
        match &self.rebind {
            Some(rebind) => rebind.rebind(unit_ref).await,
            None => Err(bookclerk_library::LibraryError::Schema(format!(
                "this host cannot rebind a database unit (new unit `{unit_ref}` was left behind)"
            ))),
        }
    }
}

/// Backup primitives and commit/release bound to one open handle.
struct RpcHandleOps {
    /// Cap'n Proto session shared with [`ExternalDatabase`].
    session: Arc<PluginSession>,
    /// Binding key for a plugin database unit; `None` for the library unit.
    binding: Option<String>,
    /// Adapter handle id.
    handle: String,
}

#[async_trait]
impl bookclerk_plugin_abi::AdapterBackupOps for RpcHandleOps {
    async fn export_identity(
        &self,
    ) -> bookclerk_plugin_abi::Result<Vec<bookclerk_plugin_abi::DbIdentityHighWater>> {
        self.session
            .db_export_handle_identity(self.binding.as_deref(), &self.handle)
            .await
            .map_err(host_err_to_abi)
    }

    async fn import_identity(
        &self,
        rows: &[bookclerk_plugin_abi::DbIdentityHighWater],
    ) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_import_handle_identity(self.binding.as_deref(), &self.handle, rows.to_vec())
            .await
            .map_err(host_err_to_abi)
    }

    async fn list_user_relations(&self) -> bookclerk_plugin_abi::Result<Vec<String>> {
        Err(bookclerk_plugin_abi::PluginError::unsupported(
            "a unit handle starts empty; there are no relations to list",
        ))
    }

    async fn prepare_unit_restore(&self) -> bookclerk_plugin_abi::Result<()> {
        // A staged unit is fresh and its adapter already deferred checks.
        Ok(())
    }

    async fn drop_user_relations(&self, _names: &[String]) -> bookclerk_plugin_abi::Result<()> {
        Err(bookclerk_plugin_abi::PluginError::unsupported(
            "a staged unit starts empty; there are no relations to drop",
        ))
    }

    async fn assert_restore_constraints(&self) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_assert_handle_constraints(self.binding.as_deref(), &self.handle)
            .await
            .map_err(host_err_to_abi)
    }
}

#[async_trait]
impl bookclerk_library::UnitHandleControl for RpcHandleOps {
    async fn commit(&self) -> bookclerk_library::Result<bookclerk_plugin_abi::StagedUnitCommit> {
        self.session
            .db_commit_staged_unit(self.binding.as_deref(), &self.handle)
            .await
            .map_err(|err| bookclerk_library::LibraryError::Schema(err.to_string()))
    }

    async fn close(&self) -> bookclerk_library::Result<()> {
        self.session
            .db_close_handle(self.binding.as_deref(), &self.handle)
            .await
            .map_err(|err| bookclerk_library::LibraryError::Schema(err.to_string()))
    }
}

#[derive(Clone)]
/// SeaORM [`ProxyDatabaseTrait`] that forwards query/exec/txn RPCs to the guest.
struct RpcDatabaseProxy {
    /// Cap'n Proto session shared with [`ExternalDatabase`].
    session: Arc<PluginSession>,
    /// Each task's open transaction: its nesting depth and adapter handle.
    /// Tasks hold independent transactions, each pinned to one connection
    /// in the adapter.
    txns: Arc<Mutex<HashMap<TaskKey, ProxyTxn>>>,
    /// Negotiated guest capabilities (statement/bind/request byte limits).
    caps: DbCapabilities,
    /// Binding key when this proxy is a plugin database unit (`plugin_id/binding`).
    binding: Option<String>,
    /// Adapter read view or staged unit every statement runs on, if any.
    handle: Option<String>,
    /// When `handle` is a store transaction attempt: its typed fault and
    /// pending commit signals ([`RpcStoreTxn`]).
    store_attempt: Option<Arc<StoreAttemptState>>,
}

/// What a store transaction attempt's proxy records for the attempt.
#[derive(Default)]
struct StoreAttemptState {
    /// Set once any statement of the attempt answered
    /// `transaction_aborted`: the adapter rolled the attempt back for a
    /// retryable reason, whatever failed before it.
    aborted: std::sync::atomic::AtomicBool,
    /// Commit signals sent once the attempt commits.
    pending: bookclerk_library::commit_signal::PendingCommit,
}

impl StoreAttemptState {
    /// Records a failed statement: a `transaction_aborted` answer marks the
    /// attempt retryable for good.
    fn note_fault(&self, err: &crate::PluginError) {
        if let crate::PluginError::Abi { code, .. } = err {
            if code == AbiPluginErrorCode::TransactionAborted.as_str() {
                self.aborted
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }

    /// True when the adapter rolled the attempt back for a retryable
    /// reason.
    fn aborted(&self) -> bool {
        self.aborted.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// One task's open transaction on an [`RpcDatabaseProxy`].
#[derive(Default)]
struct ProxyTxn {
    /// SeaORM `begin` nesting depth; the adapter transaction ends at `0`.
    depth: usize,
    /// The adapter transaction (or, for a consistent capture, snapshot)
    /// handle, set once `beginTransaction` / `openSnapshot` answered.
    handle: Option<String>,
    /// Whether `handle` is a snapshot (a consistent capture), which ends
    /// by closing rather than committing.
    snapshot: bool,
    /// Commit signals of the open library transaction, sent once it
    /// commits ([`bookclerk_library::commit_signal`]). Unused on bindings,
    /// whose tables no host worker waits on.
    pending: Arc<bookclerk_library::commit_signal::PendingCommit>,
}

/// Lifetime the proxy asks for a SeaORM transaction. A raw `begin()` names
/// no deadline of its own, so it gets the adapter maximum; the named
/// `LibraryStore` wrapper asks for its own, shorter one.
const PROXY_TRANSACTION_MILLIS: u32 = bookclerk_plugin_abi::HOST_MAX_TRANSACTION_MILLIS;

impl std::fmt::Debug for RpcDatabaseProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RpcDatabaseProxy").finish_non_exhaustive()
    }
}

impl RpcDatabaseProxy {
    /// Locks the per-task transaction map, recovering a poisoned mutex.
    fn lock_txns(&self) -> std::sync::MutexGuard<'_, HashMap<TaskKey, ProxyTxn>> {
        self.txns.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// This task's open adapter transaction handle and its pending commit
    /// signals, when one is open.
    fn current_txn(
        &self,
    ) -> Option<(String, Arc<bookclerk_library::commit_signal::PendingCommit>)> {
        let map = self.lock_txns();
        let txn = map.get(&task_key())?;
        let handle = txn.handle.clone()?;
        Some((handle, Arc::clone(&txn.pending)))
    }

    /// Increments this task's depth; returns the previous depth.
    fn push_depth(&self) -> usize {
        let mut map = self.lock_txns();
        let entry = map.entry(task_key()).or_default();
        let prev = entry.depth;
        entry.depth = prev.saturating_add(1);
        prev
    }

    /// Records the handle of the transaction (or snapshot) this task just
    /// began.
    fn set_txn_handle(&self, handle: String, snapshot: bool) {
        if let Some(txn) = self.lock_txns().get_mut(&task_key()) {
            txn.handle = Some(handle);
            txn.snapshot = snapshot;
        }
    }

    /// Decrements this task's depth.
    ///
    /// # Returns
    ///
    /// `None` when no transaction is open; `Some((0, txn))` when the
    /// outermost level closed (the entry is removed and handed back so the
    /// caller ends the adapter transaction); `Some((depth, None))` for a
    /// nested level.
    fn pop_depth(&self) -> Option<(usize, Option<ProxyTxn>)> {
        let mut map = self.lock_txns();
        let key = task_key();
        let entry = map.get_mut(&key)?;
        if entry.depth <= 1 {
            return map.remove(&key).map(|txn| (0, Some(txn)));
        }
        entry.depth -= 1;
        Some((entry.depth, None))
    }

    /// Serializes a SeaORM statement into a typed `ExecuteRequest` statement.
    ///
    /// The proxy is opened with the canonical SQLite SeaORM backend, so
    /// `statement.sql` uses Bookclerk `?` placeholders. Adapters lower at
    /// execute.
    ///
    /// # Errors
    ///
    /// Returns when a SeaORM bind is outside the universal `DbValue` domain.
    fn statement_to_typed(
        statement: &Statement,
        kind: DbPlanStatementKind,
        selection: DbResultSelection,
    ) -> Result<TypedDbStatement, DbErr> {
        let parameters = match &statement.values {
            Some(values) => values
                .0
                .iter()
                .map(db_value_from_sea)
                .collect::<Result<Vec<_>, _>>()
                .map_err(DbErr::Custom)?,
            None => Vec::new(),
        };
        Ok(TypedDbStatement {
            sql: unquote_sea_identifiers(&statement.sql),
            parameters,
            kind,
            max_rows: 0,
            result_selection: selection,
            parameter_sets: Vec::new(),
        })
    }

    /// One-statement `ExecuteRequest` used by the proxy query/execute/ping path.
    fn typed_request(stmt: TypedDbStatement, operation_id: String) -> ExecuteRequest {
        ExecuteRequest {
            operation_id,
            request_hash: String::new(),
            statements: vec![stmt],
            deadline_unix_ms: 0,
        }
    }

    /// SQL catalog this proxy's statements typecheck against: the binding's
    /// declared schema, or the host library schema.
    ///
    /// # Errors
    ///
    /// Returns a plugin ABI `invalid_params` error when the binding catalog
    /// cannot be loaded.
    async fn sql_type_env(&self) -> Result<ProxyCatalog, crate::PluginError> {
        let Some(binding) = self.binding.as_deref() else {
            return Ok(ProxyCatalog::Host);
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let txn = self.current_txn().map(|(handle, _)| handle);
        load_binding_sql_type_env_on(
            &self.session,
            binding,
            self.handle.as_deref().or(txn.as_deref()),
            &cancel,
            0,
            self.caps.max_result_rows,
        )
        .await
        .map(ProxyCatalog::Binding)
        .map_err(|err| crate::PluginError::from_abi(Some("invalid_params"), err.to_string()))
    }

    /// Validates `req` against negotiated caps, stamps the host request hash,
    /// then sends typed `execute`.
    ///
    /// Guest-supplied statement kinds are replaced with host-authored kinds
    /// derived from the SQL. After validation the host stamps the canonical
    /// Cap'n request hash and typechecks against `catalog`. A non-empty guest
    /// hash must match that digest (explicit retry token).
    ///
    /// # Errors
    ///
    /// Returns a plugin ABI `limit_exceeded` error when the request exceeds
    /// negotiated caps, `invalid_params` when the retry hash does not match,
    /// and a plugin error when typed `execute` fails.
    async fn execute_typed_validated(
        &self,
        mut req: ExecuteRequest,
        catalog: &ProxyCatalog,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply, crate::PluginError> {
        bookclerk_library::authorize_typed_request(&mut req, &self.caps)
            .map_err(map_reply_validation_err)?;
        let validate_req = req.clone();
        if let Some(handle) = self.handle.as_deref() {
            let mut stamped =
                stamp_prepared_adapter_request(req, &catalog.stamp(), IsolationReq::AtomicBatch)?;
            // A library write inside a transaction carries its commit
            // notices: the adapter publishes them in the transaction, so
            // they go out only if it commits.
            if self.binding.is_none() {
                stamped = with_library_notices(stamped, &self.caps);
            }
            let reply = self
                .session
                .db_execute_on_handle(self.binding.as_deref(), handle, stamped)
                .await;
            #[cfg(test)]
            note_adapter_call(AdapterMethod::Handle, &validate_req, &reply);
            let reply = match reply {
                Ok(reply) => reply,
                Err(err) => {
                    if let Some(attempt) = &self.store_attempt {
                        attempt.note_fault(&err);
                    }
                    return Err(err);
                }
            };
            bookclerk_library::validate_execute_reply(&validate_req, &reply, &self.caps)
                .map_err(map_reply_validation_err)?;
            if let (Some(attempt), None) = (&self.store_attempt, self.binding.as_deref()) {
                attempt.pending.record(&validate_req, &reply);
            }
            return Ok(reply);
        }
        if let Some((txn, pending)) = self.current_txn() {
            let mut stamped = stamp_prepared_adapter_request(
                req,
                &catalog.stamp(),
                IsolationReq::NestedSavepoint,
            )?;
            if self.binding.is_none() {
                stamped = with_library_notices(stamped, &self.caps);
            }
            #[cfg(test)]
            note_outbound_adapter_sql(&stamped);
            // A transaction answers inline only.
            let reply = self
                .session
                .db_execute_on_handle(self.binding.as_deref(), &txn, stamped)
                .await;
            #[cfg(test)]
            note_adapter_call(AdapterMethod::Handle, &validate_req, &reply);
            let reply = reply?;
            bookclerk_library::validate_execute_reply(&validate_req, &reply, &self.caps)
                .map_err(map_reply_validation_err)?;
            if self.binding.is_none() {
                pending.record(&validate_req, &reply);
            }
            return Ok(reply);
        }
        // Only here, outside every transaction: a wait must not hold a lock.
        bookclerk_config::foreground::give_way(STATEMENT_TURN).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut stamped =
            stamp_prepared_adapter_request(req, &catalog.stamp(), IsolationReq::AtomicBatch)?;
        if self.binding.is_none() {
            stamped = with_library_notices(stamped, &self.caps);
        }
        #[cfg(test)]
        note_outbound_adapter_sql(&stamped);
        // A standalone batch is read as frames when the adapter streams,
        // which lifts the result ceiling to the streamed budget.
        let streamed = self.caps.streamed();
        let reply = if streamed.is_some() {
            let limits = ExecuteStreamLimits::from_capabilities(&self.caps);
            if let Some(binding) = self.binding.as_deref() {
                self.session
                    .db_execute_streamed_binding_request(binding, stamped, limits, cancel)
                    .await
            } else {
                self.session
                    .db_execute_streamed_request(stamped, limits, cancel)
                    .await
            }
        } else if let Some(binding) = self.binding.as_deref() {
            self.session
                .db_execute_binding_request(binding, stamped, cancel)
                .await
        } else {
            self.session.db_execute_request(stamped, cancel).await
        };
        #[cfg(test)]
        note_adapter_call(
            if streamed.is_some() {
                AdapterMethod::Streamed
            } else {
                AdapterMethod::Inline
            },
            &validate_req,
            &reply,
        );
        let reply = reply?;
        match &streamed {
            Some(caps) => {
                bookclerk_library::validate_streamed_execute_reply(&validate_req, &reply, caps)
            }
            None => bookclerk_library::validate_execute_reply(&validate_req, &reply, &self.caps),
        }
        .map_err(map_reply_validation_err)?;
        if self.binding.is_none() {
            bookclerk_library::commit_signal::signal_committed(&validate_req, &reply);
        }
        Ok(reply)
    }

    /// Opens the adapter transaction for this task's outermost `begin`: a
    /// snapshot for a consistent capture, a serializable transaction
    /// otherwise.
    ///
    /// # Returns
    ///
    /// The handle id, and whether it is a snapshot.
    async fn begin_rpc(&self) -> crate::Result<(String, bool)> {
        let binding = self.binding.as_deref();
        match bookclerk_db_exec::pending_begin_isolation() {
            IsolationReq::ConsistentSnapshot => {
                if !self.caps.supports_snapshots() {
                    return Err(crate::PluginError::from_abi_error(
                        bookclerk_plugin_abi::PluginError::unsupported(
                            "the database plugin offers no snapshot handles (maxSnapshotMillis is 0)",
                        ),
                    ));
                }
                let options = bookclerk_plugin_abi::SnapshotOptions { lifetime_ms: 0 };
                let handle = self.session.db_open_snapshot(binding, options).await?;
                Ok((handle.id, true))
            }
            IsolationReq::AtomicBatch | IsolationReq::NestedSavepoint => {
                if !self.caps.supports_transactions() {
                    return Err(crate::PluginError::from_abi_error(
                        bookclerk_plugin_abi::PluginError::unsupported(
                            "the database plugin offers no transaction handles (maxTransactionMillis is 0)",
                        ),
                    ));
                }
                let options = bookclerk_plugin_abi::TransactionOptions {
                    lifetime_ms: PROXY_TRANSACTION_MILLIS,
                    label: "seaorm_begin".into(),
                };
                let handle = self.session.db_begin_transaction(binding, options).await?;
                Ok((handle.id, false))
            }
        }
    }

    /// Commits `txn` (a snapshot just closes); its commit signals go out
    /// only once the adapter confirms the commit.
    async fn commit_rpc(&self, txn: ProxyTxn) -> crate::Result<()> {
        let Some(handle) = txn.handle else {
            txn.pending.discarded();
            return Err(crate::PluginError::message("database transaction not open"));
        };
        let binding = self.binding.as_deref();
        if txn.snapshot {
            txn.pending.discarded();
            return self.session.db_close_handle(binding, &handle).await;
        }
        let committed = self.session.db_commit_transaction(binding, &handle).await;
        match &committed {
            Ok(()) => txn.pending.committed(),
            Err(_) => txn.pending.discarded(),
        }
        committed
    }

    /// Rolls `txn` back (a snapshot just closes).
    async fn rollback_rpc(&self, txn: ProxyTxn) -> crate::Result<()> {
        txn.pending.discarded();
        match txn.handle {
            Some(handle) => {
                self.session
                    .db_close_handle(self.binding.as_deref(), &handle)
                    .await
            }
            None => Ok(()),
        }
    }
}

/// Identity key from a proxy `INSERT … RETURNING <identity>` result.
///
/// No row means the insert was ignored (an `INSERT OR IGNORE` conflict);
/// `rowsAffected` is then `0` and SeaORM reports the insert as not inserted.
///
/// # Errors
///
/// Returns when the returned key is not a non-negative integer.
fn returned_identity(stmt: &bookclerk_plugin_abi::StatementResult) -> Result<u64, DbErr> {
    let Some(row) = stmt.rows.first() else {
        return Ok(0);
    };
    match row.values.first() {
        Some(DbValue::Int64(id)) => u64::try_from(*id)
            .map_err(|_| DbErr::Custom(format!("insert returned negative identity {id}"))),
        other => Err(DbErr::Custom(format!(
            "insert RETURNING identity is not an integer: {other:?}"
        ))),
    }
}

#[async_trait]
impl ProxyDatabaseTrait for RpcDatabaseProxy {
    async fn query(&self, statement: Statement) -> std::result::Result<Vec<ProxyRow>, DbErr> {
        if bookclerk_library::is_txn_broken() {
            return Err(bookclerk_library::txn_broken_err());
        }
        let typed = Self::statement_to_typed(
            &statement,
            bookclerk_library::proxy_read_kind(&statement.sql),
            DbResultSelection::Rows,
        )?;
        let req = Self::typed_request(typed, format!("proxy-query-{}", uuid::Uuid::new_v4()));
        let catalog = self.sql_type_env().await.map_err(map_rpc_err)?;
        let reply = self
            .execute_typed_validated(req, &catalog)
            .await
            .map_err(map_rpc_err)?;
        let stmt =
            reply.statements.into_iter().next().ok_or_else(|| {
                DbErr::Custom("execute query returned no statement result".into())
            })?;
        proxy_rows_from_typed(&stmt).map_err(DbErr::Custom)
    }

    /// Runs a SeaORM write.
    ///
    /// The typed ABI has no last-insert-id, but SeaORM reads one after a
    /// non-`RETURNING` insert (`ActiveModel::insert` then does
    /// `find_by_id(last_insert_id)`). A single-row `INSERT` into a table with
    /// an identity column is therefore sent as `… RETURNING <identity>`
    /// (host-proven `maxRows = 1`) and the returned key
    /// is reported. Other writes report `last_insert_id = 0`; SeaORM only
    /// reads it for identity inserts.
    async fn execute(&self, statement: Statement) -> std::result::Result<ProxyExecResult, DbErr> {
        if bookclerk_library::is_txn_broken() {
            return Err(bookclerk_library::txn_broken_err());
        }
        let mut typed = Self::statement_to_typed(
            &statement,
            bookclerk_library::proxy_write_kind(&statement.sql),
            DbResultSelection::AffectedRows,
        )?;
        let catalog = self.sql_type_env().await.map_err(map_rpc_err)?;
        let returns_identity =
            match bookclerk_library::proxy_insert_returning_identity(&typed.sql, catalog.env()) {
                Some(sql) => {
                    typed.sql = sql;
                    typed.kind = DbPlanStatementKind::Returning;
                    typed.max_rows = 1;
                    typed.result_selection = DbResultSelection::Rows;
                    true
                }
                None => false,
            };
        let req = Self::typed_request(typed, format!("proxy-exec-{}", uuid::Uuid::new_v4()));
        let reply = self
            .execute_typed_validated(req, &catalog)
            .await
            .map_err(map_rpc_err)?;
        let stmt = reply.statements.first();
        let last_insert_id = match stmt {
            Some(stmt) if returns_identity => returned_identity(stmt)?,
            _ => 0,
        };
        Ok(ProxyExecResult {
            last_insert_id,
            rows_affected: stmt.map_or(0, |s| s.rows_affected),
        })
    }

    async fn ping(&self) -> std::result::Result<(), DbErr> {
        let typed = TypedDbStatement {
            sql: "SELECT 1".into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        };
        let req =
            RpcDatabaseProxy::typed_request(typed, format!("proxy-ping-{}", uuid::Uuid::new_v4()));
        let catalog = self.sql_type_env().await.map_err(map_rpc_err)?;
        self.execute_typed_validated(req, &catalog)
            .await
            .map_err(map_rpc_err)?;
        Ok(())
    }

    async fn begin(&self) {
        if bookclerk_library::consume_begin_injection() {
            bookclerk_library::note_begin_failed("injected begin failure");
            return;
        }
        if self.handle.is_some() {
            bookclerk_library::note_begin_failed(
                "a read view or staged unit runs each batch on its own; it has no transactions",
            );
            return;
        }
        let prev = self.push_depth();
        if prev != 0 {
            return;
        }
        match self.begin_rpc().await {
            Ok((handle, snapshot)) => self.set_txn_handle(handle, snapshot),
            Err(err) => {
                self.pop_depth();
                bookclerk_library::note_begin_failed(&err);
                tracing::error!(error = %err, "database plugin begin failed");
            }
        }
    }

    async fn commit(&self) {
        if bookclerk_library::consume_commit_injection() {
            if let Some((0, Some(txn))) = self.pop_depth() {
                if let Err(err) = self.rollback_rpc(txn).await {
                    tracing::error!(
                        error = %err,
                        "database plugin rollback after injected commit failure"
                    );
                }
            }
            bookclerk_library::note_commit_failed("injected commit failure");
            return;
        }
        let Some((_, outermost)) = self.pop_depth() else {
            if bookclerk_library::is_txn_broken() {
                return;
            }
            bookclerk_library::note_commit_failed("no open transaction to commit");
            return;
        };
        let Some(txn) = outermost else {
            return;
        };
        // A failed commit already ended the adapter transaction: a
        // confirmed rollback closed it, and after an unknown outcome there
        // is nothing left to roll back.
        if let Err(err) = self.commit_rpc(txn).await {
            bookclerk_library::note_commit_failed(&err);
            tracing::error!(error = %err, "database plugin commit failed");
        }
    }

    async fn rollback(&self) {
        let Some((_, Some(txn))) = self.pop_depth() else {
            return;
        };
        if let Err(err) = self.rollback_rpc(txn).await {
            tracing::error!(error = %err, "database plugin rollback failed");
        }
    }

    fn start_rollback(&self) {
        let Some((_, Some(txn))) = self.pop_depth() else {
            return;
        };
        txn.pending.discarded();
        let Some(txn_handle) = txn.handle else {
            return;
        };
        let session = self.session.clone();
        let binding = self.binding.clone();
        if tokio::runtime::Handle::try_current().is_err() {
            // The adapter still rolls the transaction back when its
            // lifetime passes.
            tracing::error!("database plugin rollback skipped: no tokio runtime");
            return;
        }
        // Each handle is independent on the adapter, so the close need not
        // finish before the caller goes on: it runs as its own task, which
        // works on a current-thread runtime too (unlike `block_in_place`).
        drop(bookclerk_config::task::spawn(async move {
            if let Err(err) = session
                .db_close_handle(binding.as_deref(), &txn_handle)
                .await
            {
                tracing::error!(error = %err, "database plugin rollback failed");
            }
        }));
    }
}

/// Host [`bookclerk_library::store_txn::StoreTxnBackend`]: each attempt
/// of a named store transaction is one adapter transaction handle on the
/// library session, with a SeaORM proxy pinned to it.
struct RpcStoreTxn {
    /// The library's plugin session.
    session: Arc<PluginSession>,
    /// Negotiated guest capabilities.
    caps: DbCapabilities,
}

/// One attempt opened by [`RpcStoreTxn`].
struct RpcStoreAttempt {
    /// The library's plugin session.
    session: Arc<PluginSession>,
    /// The adapter transaction handle.
    handle: String,
    /// The proxy connection pinned to `handle`.
    txn: bookclerk_library::store_txn::StoreTransaction,
    /// What the proxy recorded for this attempt.
    state: Arc<StoreAttemptState>,
    /// Set once `commit` or `rollback` ran; an attempt dropped before that
    /// (its caller was cancelled mid-body) rolls back from `Drop`.
    ended: bool,
}

impl Drop for RpcStoreAttempt {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        // Free the writer and the session's handle slot now rather than
        // when the adapter's lifetime timer ends the transaction.
        self.state.pending.discarded();
        let session = self.session.clone();
        let handle = std::mem::take(&mut self.handle);
        if tokio::runtime::Handle::try_current().is_ok() {
            drop(bookclerk_config::task::spawn(async move {
                if let Err(err) = session.db_rollback_transaction(None, &handle).await {
                    tracing::warn!(error = %err, "abandoned store transaction rollback failed");
                }
            }));
        }
    }
}

#[async_trait]
impl bookclerk_library::store_txn::StoreTxnBackend for RpcStoreTxn {
    async fn begin(
        &self,
        label: &str,
        lifetime_ms: u32,
    ) -> bookclerk_library::Result<Box<dyn bookclerk_library::store_txn::StoreTxnAttempt>> {
        if !self.caps.supports_transactions() {
            return Err(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "store transactions need a database plugin that offers transaction \
                 handles (maxTransactionMillis is 0)"
            )));
        }
        let options = bookclerk_plugin_abi::TransactionOptions {
            lifetime_ms,
            label: label.to_string(),
        };
        let handle = self
            .session
            .db_begin_transaction(None, options)
            .await
            .map_err(map_plugin_err)?;
        let state = Arc::new(StoreAttemptState::default());
        let proxy: Arc<Box<dyn ProxyDatabaseTrait>> = Arc::new(Box::new(RpcDatabaseProxy {
            session: self.session.clone(),
            txns: Arc::default(),
            caps: self.caps.clone(),
            binding: None,
            handle: Some(handle.id.clone()),
            store_attempt: Some(Arc::clone(&state)),
        }));
        let conn = match Database::connect_proxy(canonical_seaorm_backend(), proxy).await {
            Ok(conn) => conn,
            Err(err) => {
                let _ = self.session.db_rollback_transaction(None, &handle.id).await;
                return Err(bookclerk_library::LibraryError::Orm(err));
            }
        };
        Ok(Box::new(RpcStoreAttempt {
            session: self.session.clone(),
            handle: handle.id,
            txn: bookclerk_library::store_txn::StoreTransaction::Adapter(conn),
            state,
            ended: false,
        }))
    }
}

#[async_trait]
impl bookclerk_library::store_txn::StoreTxnAttempt for RpcStoreAttempt {
    fn transaction(&self) -> &bookclerk_library::store_txn::StoreTransaction {
        &self.txn
    }

    fn is_retryable_abort(&self, _err: &bookclerk_library::LibraryError) -> bool {
        // The adapter types the abort on the statement that hit it and
        // closes the handle, so every later failure of the attempt follows
        // from it.
        self.state.aborted()
    }

    async fn commit(mut self: Box<Self>) -> bookclerk_library::store_txn::StoreCommit {
        use bookclerk_library::store_txn::StoreCommit;
        // Once commit is sent the attempt is never rolled back from `Drop`.
        self.ended = true;
        // The commit runs in a task of its own: a caller that leaves while
        // the commit still waits for a `HandleEnd` lane would otherwise drop
        // it unsent, with `ended` already set, so nothing would roll the
        // transaction back. The task queues and finishes it either way, and
        // it owns the wake-up: it signals only once the adapter answered,
        // so a reader woken early never misses the committed state.
        let session = self.session.clone();
        let handle = self.handle.clone();
        let state = Arc::clone(&self.state);
        let outcome = match bookclerk_config::task::spawn(async move {
            let outcome = session.db_commit_transaction(None, &handle).await;
            match &outcome {
                // The commit may have landed when its outcome is unknown: a
                // wake-up is only a hint, so sending one is safer than
                // missing it.
                Ok(()) => state.pending.committed(),
                Err(crate::PluginError::Abi { code, .. })
                    if code == AbiPluginErrorCode::OutcomeUnknown.as_str() =>
                {
                    state.pending.committed();
                }
                Err(_) => state.pending.discarded(),
            }
            outcome
        })
        .await
        {
            Ok(outcome) => outcome,
            Err(err) => Err(crate::PluginError::Abi {
                code: AbiPluginErrorCode::OutcomeUnknown.as_str().to_string(),
                message: format!("the commit task stopped before answering: {err}"),
                details: None,
            }),
        };
        match outcome {
            Ok(()) => StoreCommit::Committed,
            Err(crate::PluginError::Abi { code, message, .. })
                if code == AbiPluginErrorCode::OutcomeUnknown.as_str() =>
            {
                StoreCommit::Unknown(message)
            }
            Err(err) => {
                let retryable = matches!(
                    &err,
                    crate::PluginError::Abi { code, .. }
                        if code == AbiPluginErrorCode::TransactionAborted.as_str()
                );
                let error = match &err {
                    crate::PluginError::Abi { code, .. }
                        if code == AbiPluginErrorCode::Conflict.as_str() =>
                    {
                        bookclerk_library::LibraryError::Conflict(err.to_string())
                    }
                    _ => map_plugin_err(err),
                };
                StoreCommit::Aborted { retryable, error }
            }
        }
    }

    async fn rollback(mut self: Box<Self>) {
        self.ended = true;
        self.state.pending.discarded();
        if let Err(err) = self
            .session
            .db_rollback_transaction(None, &self.handle)
            .await
        {
            // The adapter still rolls the transaction back when its
            // lifetime passes.
            tracing::warn!(error = %err, "store transaction rollback failed");
        }
    }
}

/// Host [`AtomicTxnBackend`] that runs named security ops as one guest atomic batch.
struct RpcAtomicBackend {
    /// Cap'n Proto session used for a single typed `execute` per operation.
    session: Arc<PluginSession>,
    /// Full negotiated capabilities used to reject oversized plans before RPC.
    caps: DbCapabilities,
}

impl RpcAtomicBackend {
    /// Sends one typed `execute` batch; ambiguous transport maps to [`LibraryError::Unavailable`].
    async fn call(
        &self,
        params: bookclerk_library::DbAtomicParams,
    ) -> bookclerk_library::Result<bookclerk_library::DbAtomicResult> {
        let operation_id = bookclerk_library::db_atomic_operation_id(&params);
        self.call_with_id(operation_id, params).await
    }

    /// Sends typed `execute` with a caller-chosen idempotency key (replay-safe claims).
    async fn call_with_id(
        &self,
        operation_id: String,
        params: bookclerk_library::DbAtomicParams,
    ) -> bookclerk_library::Result<bookclerk_library::DbAtomicResult> {
        let now = chrono::Utc::now().to_rfc3339();
        let op = params.op_name();
        let compiled = bookclerk_library::compile_named_request(&operation_id, &params, &now)
            .map_err(bookclerk_library::LibraryError::Orm)?;
        self.send_compiled(op, compiled, operation_id).await
    }

    /// Sends an already-compiled generic plan and interprets the guest statement results.
    ///
    /// The whole operation (validation, the batch, reading its result) runs
    /// in a `db.operation` span named by `op`, so the batch and anything it
    /// logs sit under the operation in the caller's trace.
    ///
    /// # Arguments
    ///
    /// * `op` - The operation's name ([`DbAtomicParams::op_name`]); never its
    ///   operation id, which can carry a person's ids.
    /// * `compiled` - The compiled plan.
    /// * `operation_id` - The idempotency key sent with the batch.
    ///
    /// # Errors
    ///
    /// Returns when validation, typed `execute`, or result interpretation fails.
    async fn send_compiled(
        &self,
        op: &'static str,
        compiled: bookclerk_library::CompiledAtomic,
        operation_id: String,
    ) -> bookclerk_library::Result<bookclerk_library::DbAtomicResult> {
        let span = tracing::info_span!("db.operation", op);
        tracing::Instrument::instrument(self.send_compiled_in_span(compiled, operation_id), span)
            .await
    }

    /// [`Self::send_compiled`] inside its span.
    async fn send_compiled_in_span(
        &self,
        compiled: bookclerk_library::CompiledAtomic,
        operation_id: String,
    ) -> bookclerk_library::Result<bookclerk_library::DbAtomicResult> {
        bookclerk_library::validate_plan(&compiled, &self.caps)?;
        let deadline_unix_ms = unix_now_ms().saturating_add(120_000);
        let mut typed = compiled.clone().into_typed_request(operation_id.clone());
        typed.deadline_unix_ms = deadline_unix_ms;
        bookclerk_library::authorize_typed_request(&mut typed, &self.caps).map_err(|err| {
            bookclerk_library::LibraryError::Other(anyhow::anyhow!(err.to_string()))
        })?;
        let validate_req = typed.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(Arc::clone(&cancel));
        let remaining_ms = deadline_unix_ms.saturating_sub(unix_now_ms()).max(1);
        let stamped = stamp_library_adapter_request(typed, IsolationReq::AtomicBatch)
            .map_err(|err| bookclerk_library::LibraryError::Orm(DbErr::Custom(err.to_string())))?;
        let stamped = with_library_notices(stamped, &self.caps).with_locks(compiled.locks.clone());
        tokio::select! {
            () = tokio::time::sleep(std::time::Duration::from_millis(remaining_ms)) => {
                cancel.store(true, Ordering::SeqCst);
                Err(bookclerk_library::LibraryError::Unavailable(
                    "deadline_exceeded: host RPC deadline elapsed".into(),
                ))
            }
            result = self.session.db_execute_request(stamped, Arc::clone(&cancel)) => match result {
                Ok(reply) => {
                    bookclerk_library::validate_execute_reply(&validate_req, &reply, &self.caps)?;
                    bookclerk_library::commit_signal::signal_committed(&validate_req, &reply);
                    Ok(bookclerk_library::interpret_typed_exec(
                        &compiled,
                        &reply,
                        &compiled.expected_hash,
                    ))
                }
                Err(err) => Err(map_atomic_rpc_err(err)),
            }
        }
    }
}

/// Maps guest RPC failures: lost/ambiguous replies become [`LibraryError::Unavailable`].
fn map_plugin_err(err: crate::PluginError) -> bookclerk_library::LibraryError {
    if let crate::PluginError::Abi { code, message, .. } = &err {
        if code == "limit_exceeded" {
            if let Some(limit) = bookclerk_plugin_abi::LimitExceeded::from_message(message) {
                return bookclerk_library::LibraryError::LimitExceeded(limit);
            }
        }
    }
    if err.is_ambiguous_transport() {
        bookclerk_library::LibraryError::Unavailable(err.to_string())
    } else {
        bookclerk_library::LibraryError::Other(anyhow::anyhow!(err.to_string()))
    }
}

/// In-flight atomic abort is ambiguous (the guest may already have committed).
fn map_atomic_rpc_err(err: crate::PluginError) -> bookclerk_library::LibraryError {
    match &err {
        crate::PluginError::Abi { code, .. } if code == "cancelled" => {
            bookclerk_library::LibraryError::Unavailable(err.to_string())
        }
        _ => map_plugin_err(err),
    }
}

/// Sets `cancel` when an in-flight `db_execute_request` future is dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Current unix time in milliseconds.
fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Runs host DDL as one typed `execute` batch.
async fn exec_host_ddl_batch(
    session: &PluginSession,
    caps: &DbCapabilities,
    stmts: Vec<String>,
) -> bookclerk_library::Result<()> {
    if stmts.is_empty() {
        return Ok(());
    }
    let operation_id = format!("host-schema-{}", uuid::Uuid::new_v4());
    let typed = ExecuteRequest {
        operation_id: operation_id.clone(),
        request_hash: String::new(),
        statements: stmts
            .into_iter()
            .map(|sql| TypedDbStatement {
                sql,
                parameters: vec![],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: Vec::new(),
            })
            .collect(),
        deadline_unix_ms: 0,
    };
    let validate_req = typed.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let stamped = stamp_library_adapter_request(typed, IsolationReq::AtomicBatch)
        .map_err(|err| bookclerk_library::LibraryError::Orm(DbErr::Custom(err.to_string())))?;
    let reply = session
        .db_execute_request(stamped, cancel)
        .await
        .map_err(|err| bookclerk_library::LibraryError::Orm(DbErr::Custom(err.to_string())))?;
    bookclerk_library::validate_execute_reply(&validate_req, &reply, caps)?;
    Ok(())
}

/// Translates a guest atomic status string into a library error, or `None` on `ok`.
fn atomic_app_err(
    status: &str,
    not_found: bookclerk_library::LibraryError,
) -> Option<bookclerk_library::LibraryError> {
    match status {
        s if s == atomic_status::OK => None,
        s if s == atomic_status::NOT_FOUND => Some(not_found),
        s if s == atomic_status::LAST_OWNER => Some(bookclerk_library::LibraryError::LastOwner),
        s if s == atomic_status::CLAIM_INVALID => Some(bookclerk_library::LibraryError::Other(
            anyhow::anyhow!("claim ticket invalid, expired, or already redeemed"),
        )),
        s if s == atomic_status::PASSWORD_REQUIRED => Some(bookclerk_library::LibraryError::Other(
            anyhow::anyhow!("password required — set a password to finish claim login"),
        )),
        s if s == atomic_status::IDEMPOTENCY_CONFLICT => {
            Some(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "database atomic operation_id reused with a different request"
            )))
        }
        other => Some(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
            "database atomic operation failed: {other}"
        ))),
    }
}

/// Deserializes the atomic result payload; errors when the guest omitted it.
fn decode_payload<T: serde::de::DeserializeOwned>(
    payload: Option<Value>,
    what: &str,
) -> bookclerk_library::Result<T> {
    let value = payload.ok_or_else(|| {
        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
            "database atomic operation ok without {what} payload"
        ))
    })?;
    serde_json::from_value(value).map_err(|err| {
        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
            "database atomic {what} payload: {err}"
        ))
    })
}

#[async_trait]
impl bookclerk_library::TypedAtomicExec for RpcAtomicBackend {
    async fn execute_typed(
        &self,
        envelope: AdapterExecuteRequest,
    ) -> std::result::Result<ExecuteReply, AbiPluginError> {
        envelope
            .require_proofs()
            .map_err(|err| AbiPluginError::invalid_params(err.to_string()))?;
        self.caps
            .admit_proven_execute(&envelope.request, &envelope.proofs)?;
        // A batch is a transaction of its own, so nothing is locked yet.
        bookclerk_config::foreground::give_way(STATEMENT_TURN).await;
        let validate_req = envelope.request.clone();
        let envelope = with_library_notices(envelope, &self.caps);
        let cancel = Arc::new(AtomicBool::new(false));
        let reply = match self.caps.streamed() {
            Some(streamed) => {
                let limits = ExecuteStreamLimits::from_capabilities(&self.caps);
                let reply = self
                    .session
                    .db_execute_streamed_request(envelope, limits, cancel)
                    .await
                    .map_err(host_err_to_abi)?;
                bookclerk_library::validate_streamed_execute_reply(
                    &validate_req,
                    &reply,
                    &streamed,
                )
                .map_err(map_reply_validation_abi)?;
                bookclerk_library::commit_signal::signal_committed(&validate_req, &reply);
                return Ok(reply);
            }
            None => self
                .session
                .db_execute_request(envelope, cancel)
                .await
                .map_err(host_err_to_abi)?,
        };
        bookclerk_library::validate_execute_reply(&validate_req, &reply, &self.caps)
            .map_err(map_reply_validation_abi)?;
        bookclerk_library::commit_signal::signal_committed(&validate_req, &reply);
        Ok(reply)
    }
}

#[async_trait]
impl bookclerk_library::AtomicTxnBackend for RpcAtomicBackend {
    async fn delete_user(&self, id: i64) -> bookclerk_library::Result<()> {
        let result = self
            .call(DbAtomicParams::DeleteUser { user_id: id })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(EntityKind::User, id),
        ) {
            return Err(err);
        }
        Ok(())
    }

    async fn set_user_status(
        &self,
        id: i64,
        status: bookclerk_library::UserStatus,
    ) -> bookclerk_library::Result<bookclerk_library::UserRecord> {
        let result = self
            .call(DbAtomicParams::SetUserStatus {
                user_id: id,
                status: status.as_str().to_string(),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(EntityKind::User, id),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "user")
    }

    async fn set_user_password_hash(
        &self,
        id: i64,
        password_hash: Option<&str>,
    ) -> bookclerk_library::Result<bookclerk_library::UserRecord> {
        let result = self
            .call(DbAtomicParams::SetUserPasswordHash {
                user_id: id,
                password_hash: password_hash.map(str::to_string),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(EntityKind::User, id),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "user")
    }

    async fn set_user_role(
        &self,
        id: i64,
        role: bookclerk_library::UserRole,
    ) -> bookclerk_library::Result<bookclerk_library::UserRecord> {
        let result = self
            .call(DbAtomicParams::SetUserRole {
                user_id: id,
                role: role.as_str().to_string(),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(EntityKind::User, id),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "user")
    }

    async fn redeem_claim_ticket_to_session(
        &self,
        token_hash: &str,
        session_hash: &str,
        expires_at: chrono::DateTime<chrono::Utc>,
        client: Option<&bookclerk_library::SessionClientInfo>,
        new_password_hash: Option<&str>,
        password_fingerprint: Option<&str>,
    ) -> bookclerk_library::Result<bookclerk_library::PortalIdentity> {
        let result = self
            .call(DbAtomicParams::RedeemClaimTicket {
                token_hash: token_hash.to_string(),
                session_hash: session_hash.to_string(),
                expires_at: expires_at.to_rfc3339(),
                user_agent: client.and_then(|c| c.user_agent.clone()),
                device_type: client.map(|c| c.device_type.clone()),
                client_label: client.map(|c| c.client_label.clone()),
                new_password_hash: new_password_hash.map(str::to_string),
                password_fingerprint: password_fingerprint.map(str::to_string),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::Other(anyhow::anyhow!("claim ticket not found")),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "portal identity")
    }

    async fn take_oidc_rp_state(
        &self,
        state_hash: &str,
        call: &bookclerk_library::ConsumeCallId,
    ) -> bookclerk_library::Result<Option<bookclerk_library::OidcRpState>> {
        let params = DbAtomicParams::TakeOidcRpState {
            state_hash: state_hash.to_string(),
        };
        let operation_id = bookclerk_library::db_consume_operation_id(&params, call);
        let result = self.call_with_id(operation_id, params).await?;
        if result.status == atomic_status::EMPTY {
            return Ok(None);
        }
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::missing(EntityKind::OidcState),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "oidc rp state").map(Some)
    }

    async fn take_webauthn_challenge(
        &self,
        challenge_id: &str,
        kind: &str,
        call: &bookclerk_library::ConsumeCallId,
    ) -> bookclerk_library::Result<Option<(Option<i64>, String)>> {
        let params = DbAtomicParams::TakeWebauthnChallenge {
            challenge_id: challenge_id.to_string(),
            kind: kind.to_string(),
        };
        let operation_id = bookclerk_library::db_consume_operation_id(&params, call);
        let result = self.call_with_id(operation_id, params).await?;
        if result.status == atomic_status::EMPTY {
            return Ok(None);
        }
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::missing(EntityKind::WebauthnChallenge),
        ) {
            return Err(err);
        }
        let row: AtomicWebauthnChallenge = decode_payload(result.payload, "webauthn challenge")?;
        Ok(Some((row.user_id, row.state_json)))
    }

    async fn enqueue_job(
        &self,
        spec: bookclerk_library::EnqueueJobSpec,
    ) -> bookclerk_library::Result<bookclerk_library::EnqueueOutcome> {
        let payload_json = serde_json::to_string(&spec.payload).map_err(|err| {
            bookclerk_library::LibraryError::Other(anyhow::anyhow!(err.to_string()))
        })?;
        let result = self
            .call(DbAtomicParams::EnqueueJob {
                kind: spec.kind.as_str().to_string(),
                payload_json,
                priority: spec.priority,
                max_attempts: spec.max_attempts,
                max_pending: spec.max_pending,
                run_after: spec.run_after.map(|t| t.to_rfc3339()),
            })
            .await?;
        match result.status.as_str() {
            s if s == atomic_status::OK => {
                let id = result
                    .payload
                    .as_ref()
                    .and_then(|v| v.get("id"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                            "enqueueJob ok without id"
                        ))
                    })?
                    .to_string();
                Ok(bookclerk_library::EnqueueOutcome::Created { id })
            }
            s if s == atomic_status::DUPLICATE => {
                let existing_id = result
                    .payload
                    .as_ref()
                    .and_then(|v| v.get("id"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                            "enqueueJob duplicate without id"
                        ))
                    })?
                    .to_string();
                Ok(bookclerk_library::EnqueueOutcome::Duplicate { existing_id })
            }
            s if s == atomic_status::QUEUE_FULL => Ok(bookclerk_library::EnqueueOutcome::QueueFull),
            other => Err(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "enqueueJob failed: {other}"
            ))),
        }
    }

    async fn reserve_job_temp_path(
        &self,
        job_id: &str,
        path: &str,
        reserved_bytes: u64,
        quota_bytes: u64,
    ) -> bookclerk_library::Result<()> {
        let result = self
            .call(DbAtomicParams::ReserveJobTemp {
                job_id: job_id.to_string(),
                path: path.to_string(),
                reserved_bytes: i64::try_from(reserved_bytes).unwrap_or(i64::MAX),
                quota_bytes: i64::try_from(quota_bytes).unwrap_or(i64::MAX),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "acquire scratch quota exceeded"
            )),
        ) {
            return Err(err);
        }
        Ok(())
    }

    async fn confirm_totp_enrollment(
        &self,
        user_id: i64,
        record: &bookclerk_library::EncryptedSecretRecord,
    ) -> bookclerk_library::Result<()> {
        let result = self
            .call(DbAtomicParams::ConfirmTotpEnrollment {
                user_id,
                format: record.format.clone(),
                ciphertext: bookclerk_library::bytes_to_b64_string(&record.ciphertext),
                cipher_algorithm: record.cipher_algorithm.clone(),
                cipher_nonce: record
                    .cipher_nonce
                    .as_deref()
                    .map(bookclerk_library::bytes_to_b64_string),
                kdf_algorithm: record.kdf_algorithm.clone(),
                kdf_salt: record
                    .kdf_salt
                    .as_deref()
                    .map(bookclerk_library::bytes_to_b64_string),
                kdf_m_cost: record.kdf_m_cost.map(i64::from),
                kdf_t_cost: record.kdf_t_cost.map(i64::from),
                kdf_p_cost: record.kdf_p_cost.map(i64::from),
                created_at: record.created_at.clone(),
            })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::missing(EntityKind::User),
        ) {
            return Err(err);
        }
        Ok(())
    }

    async fn disable_user_totp(&self, user_id: i64) -> bookclerk_library::Result<()> {
        let result = self
            .call(DbAtomicParams::DisableUserTotp { user_id })
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::missing(EntityKind::User),
        ) {
            return Err(err);
        }
        Ok(())
    }

    async fn link_listing(
        &self,
        params: bookclerk_library::library_link::ListingLinkParams,
    ) -> bookclerk_library::Result<String> {
        let result = self
            .call(DbAtomicParams::LinkListing(Box::new(params)))
            .await?;
        Ok(result.status)
    }

    async fn write_credits(
        &self,
        params: bookclerk_library::library_link::CreditBatchParams,
    ) -> bookclerk_library::Result<()> {
        let result = self
            .call(DbAtomicParams::WriteCredits(Box::new(params)))
            .await?;
        if result.status == bookclerk_library::atomic_status::OK {
            Ok(())
        } else {
            Err(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "credit batch answered `{}`",
                result.status
            )))
        }
    }

    async fn publish_domain_event(
        &self,
        spec: bookclerk_library::PublishDomainEventSpec,
    ) -> bookclerk_library::Result<bookclerk_library::PublishDomainEventOutcome> {
        let spec = bookclerk_library::prepare_publish_domain_event(spec)?;
        let deliver_after =
            bookclerk_library::deliver_after_for(&spec, &chrono::Utc::now().to_rfc3339());
        let result = self
            .call(DbAtomicParams::PublishDomainEvent {
                id: spec.id,
                event_type: spec.event_type,
                schema_version: spec.schema_version,
                account_id: spec.account_id,
                source: spec.source,
                correlation_id: spec.correlation_id,
                causation_id: spec.causation_id,
                dedup_key: spec.dedup_key,
                payload: spec.payload,
                ordering_key: spec.ordering_key,
                queue_name: spec.queue_name,
                content_type: spec.content_type,
                deliver_after,
            })
            .await?;
        match result.status.as_str() {
            s if s == atomic_status::OK => {
                let id = result
                    .payload
                    .as_ref()
                    .and_then(|v| v.get("id"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                            "publishDomainEvent ok without id"
                        ))
                    })?
                    .to_string();
                Ok(bookclerk_library::PublishDomainEventOutcome::Created { id })
            }
            s if s == atomic_status::DUPLICATE => {
                let existing_id = result
                    .payload
                    .as_ref()
                    .and_then(|v| v.get("id"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                            "publishDomainEvent duplicate without id"
                        ))
                    })?
                    .to_string();
                Ok(bookclerk_library::PublishDomainEventOutcome::Duplicate { existing_id })
            }
            other => Err(bookclerk_library::LibraryError::Other(anyhow::anyhow!(
                "publishDomainEvent failed: {other}"
            ))),
        }
    }

    async fn dispatch_event_deliveries(
        &self,
        event_id: &str,
        subscribers: &[bookclerk_library::EventSubscriber],
        operation_id: &str,
        mark_dispatched: bool,
    ) -> bookclerk_library::Result<u32> {
        let subscribers_json = serde_json::to_string(subscribers).map_err(|err| {
            bookclerk_library::LibraryError::Other(anyhow::anyhow!(err.to_string()))
        })?;
        let result = self
            .call_with_id(
                operation_id.to_string(),
                DbAtomicParams::DispatchEventDeliveries {
                    event_id: event_id.to_string(),
                    subscribers_json,
                    mark_dispatched,
                },
            )
            .await?;
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(EntityKind::DomainEvent, event_id),
        ) {
            return Err(err);
        }
        Ok(result
            .payload
            .as_ref()
            .and_then(|v| v.get("created"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32)
    }

    #[allow(clippy::too_many_arguments)]
    async fn claim_event_delivery(
        &self,
        delivery_id: &str,
        owner: &str,
        lease_secs: u64,
        operation_id: &str,
        plugin_id: &str,
        resource_class: &str,
        max_in_flight: u32,
    ) -> bookclerk_library::Result<Option<bookclerk_library::EventDeliveryFence>> {
        let now = chrono::Utc::now().to_rfc3339();
        let compiled = bookclerk_library::compile_claim_event_delivery(
            operation_id,
            delivery_id,
            owner,
            i64::try_from(lease_secs).unwrap_or(60),
            plugin_id,
            resource_class,
            i64::from(max_in_flight),
            &now,
        )
        .map_err(bookclerk_library::LibraryError::Orm)?;
        let result = self
            .send_compiled("claimEventDelivery", compiled, operation_id.to_string())
            .await?;
        if result.status == atomic_status::EMPTY {
            return Ok(None);
        }
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::missing(EntityKind::EventDelivery),
        ) {
            return Err(err);
        }
        decode_payload(result.payload, "event delivery").map(Some)
    }

    async fn set_acquire_status(
        &self,
        holding: &bookclerk_library::TitleHolding,
        status: bookclerk_library::AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
        event: bookclerk_library::PublishDomainEventSpec,
        guard: bookclerk_library::AcquireWriteGuard,
    ) -> bookclerk_library::Result<bool> {
        let event = bookclerk_library::prepare_publish_domain_event(event)?;
        let deliver_after =
            bookclerk_library::deliver_after_for(&event, &chrono::Utc::now().to_rfc3339());
        let result = self
            .call(DbAtomicParams::SetAcquireStatus {
                holding_id: holding.holding_id.clone(),
                edition_id: holding.edition_id.clone(),
                status: status.as_str().to_string(),
                storage_key: storage_key.map(str::to_string),
                error_message: error_message.map(str::to_string),
                event_id: event.id,
                event_type: event.event_type,
                schema_version: event.schema_version,
                event_account_id: event.account_id,
                source: event.source,
                correlation_id: event.correlation_id,
                causation_id: event.causation_id,
                dedup_key: event.dedup_key,
                payload: event.payload,
                ordering_key: event.ordering_key,
                deliver_after,
                guard,
            })
            .await?;
        if result.status == atomic_status::EMPTY {
            return Ok(false);
        }
        if let Some(err) = atomic_app_err(
            &result.status,
            bookclerk_library::LibraryError::not_found(
                EntityKind::Book,
                holding.holding_id.as_str(),
            ),
        ) {
            return Err(err);
        }
        Ok(true)
    }
}

#[derive(serde::Deserialize)]
/// One-shot WebAuthn challenge returned by guest `takeWebauthnChallenge`.
struct AtomicWebauthnChallenge {
    #[serde(default)]
    /// User this challenge was issued for; `None` during usernameless login.
    user_id: Option<i64>,
    /// Opaque webauthn-rs state JSON needed to finish the ceremony.
    state_json: String,
}

/// Builds the [`bookclerk_plugin_sdk::BindingValues`] for the adapter's
/// `PluginWorker.open` (then `databaseAdapter.openSession`).
///
/// Used by the CLI diagnose probe and mirrors [`ExternalDatabase::connect`].
///
/// # Errors
///
/// Returns an error when plugin data paths, secrets, or context encoding fail.
pub fn database_connect_bindings(
    config: &Config,
    plugin: &DiscoveredPlugin,
    session: &PluginSession,
) -> PluginResult<bookclerk_plugin_sdk::BindingValues> {
    let plugin_data_dir = plugin_data_dir(config, plugin)?;
    let table = crate::settings_table(config, plugin);
    let settings_json = toml_to_json(&toml::Value::Table(table));
    connect_bindings(
        config,
        crate::first_party_database_kind(plugin),
        &plugin_data_dir,
        session,
        &settings_json,
    )
    .map_err(|err| PluginError::message(err.to_string()))
}

/// Builds the database adapter's `PluginWorker.open` binding values from host
/// config.
///
/// Verified first-party adapters receive host-private connect params (library
/// path, postgres URL). Any other install — including a third-party
/// tree whose alias is `sqlite` / `postgres` — receives the public
/// [`bookclerk_plugin_abi::DatabaseAdapterConfig`] payload carrying its granted
/// `[database.<id>]` settings.
fn connect_bindings(
    config: &Config,
    first_party_kind: Option<DatabasePluginKind>,
    plugin_data_dir: &Path,
    session: &PluginSession,
    settings_json: &Value,
) -> Result<bookclerk_plugin_sdk::BindingValues, DbErr> {
    let data_dir = plugin_data_dir.display().to_string();
    let params = match first_party_kind {
        Some(DatabasePluginKind::Sqlite) => sqlite_connect_params(config, plugin_data_dir),
        Some(DatabasePluginKind::Postgres) => {
            session
                .require_binding("secrets")
                .map_err(|err| DbErr::Custom(err.to_string()))?;
            DbConnectParams::Postgres {
                plugin_data_dir: data_dir,
                url: resolve_postgres_url(config)
                    .map_err(|err| DbErr::Custom(err.to_string()))?
                    .to_string(),
                binding: None,
                database: None,
                provision: true,
                connections: postgres_connection_budget(&config.database.postgres.connections),
            }
        }
        None => return adapter_config_bindings(&data_dir, settings_json),
    };
    binding_values_from_params(&params).map_err(|err| DbErr::Custom(err.to_string()))
}

/// The first-party Postgres guest's connection budget, from
/// `[database.postgres.connections]`.
fn postgres_connection_budget(
    c: &bookclerk_config::PostgresConnectionsConfig,
) -> bookclerk_plugin_abi::PostgresConnectionBudget {
    bookclerk_plugin_abi::PostgresConnectionBudget {
        max: c.max,
        library: c.library,
        per_binding: c.per_binding,
        maintenance: c.maintenance,
        listener: c.listener(),
        idle_timeout_secs: c.idle_timeout_secs,
        acquire_timeout_secs: c.acquire_timeout_secs,
    }
}

/// Public third-party adapter binding values (granted settings + data dir).
fn adapter_config_bindings(
    data_dir: &str,
    settings_json: &Value,
) -> Result<bookclerk_plugin_sdk::BindingValues, DbErr> {
    let adapter_config = bookclerk_plugin_abi::DatabaseAdapterConfig {
        plugin_data_dir: data_dir.to_string(),
        settings: adapter_settings(settings_json).map_err(|err| DbErr::Custom(err.to_string()))?,
        binding: None,
        instance_id: None,
        open_existing: false,
    };
    Ok(bookclerk_plugin_abi::binding_values_from_adapter_config(
        &adapter_config,
    ))
}

/// Granted `[database.<id>]` settings as the adapter's JSON config payload
/// (`{}` when the operator configured nothing).
fn adapter_settings(
    settings_json: &Value,
) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::ExtensibleConfig> {
    if settings_json.is_null() {
        return bookclerk_plugin_abi::ExtensibleConfig::json_from(&Value::Object(
            serde_json::Map::new(),
        ));
    }
    bookclerk_plugin_abi::ExtensibleConfig::json_from(settings_json)
}

/// SeaORM proxy backend used for host query building.
///
/// Always SQLite-shaped so SeaORM emits canonical Bookclerk SQL (`?`
/// placeholders). Adapters lower at execute. Bootstrap `engine` is diagnostic
/// only and never selects a query dialect or gates connect.
fn canonical_seaorm_backend() -> DbBackend {
    DbBackend::Sqlite
}

/// Fills missing diagnostic engine identity from occupancy text.
///
/// Guest-reported `engine` always wins. This is presentation only: it never
/// injects secrets, grants files, or selects first-party privilege.
fn apply_bootstrap_metadata(bootstrap: &mut DbBootstrap, plugin_id: &str) {
    if !bootstrap.engine.is_empty() {
        return;
    }
    bootstrap.engine = match DatabasePluginKind::parse(plugin_id) {
        Some(DatabasePluginKind::Postgres) => "postgres".into(),
        Some(DatabasePluginKind::Sqlite) => "sqlite".into(),
        None => plugin_id.to_string(),
    };
}

/// SQLite connect params for a verified first-party sqlite adapter.
fn sqlite_connect_params(config: &Config, plugin_data_dir: &Path) -> DbConnectParams {
    let path = config.database.sqlite_path(&config.paths().files_dir);
    DbConnectParams::Sqlite {
        plugin_data_dir: plugin_data_dir.display().to_string(),
        sqlite_path: Some(path.display().to_string()),
        binding: None,
        provision: true,
    }
}

/// Maps host request admission or reply validation onto a plugin-host RPC
/// error.
///
/// A negotiated-cap failure stays `limit_exceeded` (its canonical message
/// carries the cap for the guest's `err.limit`), a mismatched envelope stays
/// `unavailable`, and everything else is `invalid_params`.
fn map_reply_validation_err(err: bookclerk_library::LibraryError) -> crate::PluginError {
    match err {
        bookclerk_library::LibraryError::Unavailable(message) => {
            crate::PluginError::unavailable(message)
        }
        bookclerk_library::LibraryError::LimitExceeded(limit) => {
            crate::PluginError::from_abi(Some("limit_exceeded"), limit.to_message())
        }
        other => crate::PluginError::from_abi(Some("invalid_params"), other.to_string()),
    }
}

/// Maps host reply validation onto the ABI error returned to guests.
fn map_reply_validation_abi(err: bookclerk_library::LibraryError) -> AbiPluginError {
    match err {
        bookclerk_library::LibraryError::Unavailable(message) => {
            AbiPluginError::unavailable(message)
        }
        bookclerk_library::LibraryError::LimitExceeded(limit) => {
            AbiPluginError::limit_exceeded(limit)
        }
        other => AbiPluginError::invalid_params(other.to_string()),
    }
}

/// Wraps a plugin RPC failure as a SeaORM [`DbErr::Custom`].
fn map_rpc_err(err: crate::PluginError) -> DbErr {
    DbErr::Custom(err.to_string())
}

/// Converts plugin settings TOML to JSON for guest spawn; invalid values become `null`.
fn toml_to_json(value: &toml::Value) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {

    /// A file rotation cannot redirect a binding, a reopened pool, or a
    /// newly spawned guest from the running daemon's target.
    /// A PostgreSQL guest is not spawned before its credential can be read,
    /// since its network grant is built from that target at spawn. Once the
    /// credential is readable, spawn pins it. A hot reload then compares new
    /// file bytes with that target even for a candidate cloned from live state.
    #[tokio::test]
    async fn a_postgres_guest_pins_the_target_its_grant_was_built_for() {
        use super::super::rpc_proxy_like::{
            approve_guest, guest_config, missing_guest, stage_first_party_guest,
        };

        let _live = crate::authority::test_live_lock();
        let Some(staged) = stage_first_party_guest("postgres") else {
            missing_guest("bookclerk-plugin-database-postgres");
            return;
        };
        let mut cfg = guest_config(&staged, "postgres", None);
        let file = cfg.paths().files_dir.join("database.url");
        cfg.database.postgres.url_file = Some(file.clone());
        approve_guest(&cfg, &staged.plugin);
        let err = ExternalDatabase::spawn(&staged.plugin, &cfg)
            .await
            .err()
            .expect("no credential, no guest");
        let err = err.to_string();
        assert!(
            err.starts_with("the configured PostgreSQL connection could not be read: ")
                && err.contains("database.url"),
            "{err}"
        );

        let original = "postgres://one:first-secret@127.0.0.1:1/library";
        let replacement = "postgres://two:second-secret@127.0.0.1:2/library";
        std::fs::write(&file, format!(" {original}\n")).unwrap();
        let active = ExternalDatabase::spawn(&staged.plugin, &cfg).await.unwrap();
        let binding = || {
            active.binding_open_values(
                &cfg,
                active.first_party_kind(),
                "example",
                "cache",
                "example_cache",
                false,
            )
        };
        let binding_url = || {
            let values = binding().unwrap();
            let DbConnectParams::Postgres { url, .. } =
                bookclerk_plugin_abi::connect_params_from_bindings(&values).unwrap()
            else {
                panic!("expected PostgreSQL binding");
            };
            url
        };
        assert!(binding_url() == original);
        let DbConnectParams::Postgres { connections, .. } =
            bookclerk_plugin_abi::connect_params_from_bindings(&binding().unwrap()).unwrap()
        else {
            panic!("expected PostgreSQL binding");
        };
        assert_eq!(
            connections,
            postgres_connection_budget(&cfg.database.postgres.connections)
        );
        assert_eq!(
            postgres_connection_budget(&bookclerk_config::PostgresConnectionsConfig::default()),
            bookclerk_plugin_abi::PostgresConnectionBudget::default(),
            "host and guest agree on the default budget"
        );
        let mut live = cfg.clone();
        assert!(active.accepts_runtime_config(&mut live));
        assert!(live.connected_postgres_url.is_some());
        let mut resized = cfg.clone();
        resized.database.postgres.connections.max += 1;
        assert!(
            !active.accepts_runtime_config(&mut resized),
            "a changed connection budget needs a restart"
        );

        std::fs::write(&file, replacement).unwrap();
        assert!(!active.accepts_runtime_config(&mut live.clone()));
        assert!(binding_url() == original);
        std::fs::remove_file(&file).unwrap();
        assert!(!active.accepts_runtime_config(&mut live.clone()));
        assert!(binding_url() == original);
    }

    /// The guest has no log of its own, so the host must say it.
    #[test]
    fn a_weak_postgres_connection_is_logged_once_without_its_url() {
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let logged = |url: &str| {
            let bytes = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&bytes);
            let subscriber = tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || Sink(Arc::clone(&sink)))
                .finish();
            let mut config = Config::default();
            config.database.plugin = "postgres".into();
            config.database.postgres.url = Some(url.into());
            tracing::subscriber::with_default(subscriber, || {
                tracing::callsite::rebuild_interest_cache();
                config.connected_postgres_url = Some(postgres_target(&config).expect("url"));
                postgres_target(&config).expect("pinned url");
            });
            let text = bytes.lock().expect("log").clone();
            String::from_utf8(text).expect("utf-8 log")
        };
        let text = logged("postgres://u:hunter2-weak@db/lib?sslmode=disable");
        assert_eq!(text.matches("not encrypted").count(), 1, "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        let text = logged("postgres://u:hunter2-weak@localhost/lib?sslmode=disable");
        assert!(!text.contains("not encrypted"), "{text}");
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and bookclerk-plugin-database-postgres"]
    async fn url_file_rotation_keeps_library_and_bindings_on_the_open_target_through_postgres_guest(
    ) {
        use super::super::rpc_proxy_like::{
            approve_guest, create_disposable_postgres_url, guest_config,
            postgres_plugin_tests_enabled, stage_first_party_guest,
        };
        if !postgres_plugin_tests_enabled() {
            return;
        }
        let _live = crate::authority::test_live_lock();
        let staged = stage_first_party_guest("postgres").expect("build the postgres guest");
        let original = create_disposable_postgres_url().await;
        let mut cfg = guest_config(&staged, "postgres", None);
        let file = cfg.paths().files_dir.join("postgres-url");
        cfg.database.postgres.url_file = Some(file.clone());
        approve_guest(&cfg, &staged.plugin);
        // A credential that becomes readable after a refused spawn reaches
        // its server through the grant the next spawn builds for it.
        assert!(ExternalDatabase::spawn(&staged.plugin, &cfg).await.is_err());
        std::fs::write(&file, &original).unwrap();
        let active = ExternalDatabase::spawn(&staged.plugin, &cfg).await.unwrap();
        active
            .connect_without_migrate(&cfg)
            .await
            .expect("first library open");
        let mut runtime = cfg.clone();
        active.bind_runtime_config(&mut runtime);
        let replacement = "postgres://replacement:never-log-this@127.0.0.1:1/other";
        std::fs::write(&file, replacement).unwrap();
        assert!(!active.accepts_runtime_config(&mut cfg.clone()));
        let unit = format!("pin_{}", uuid::Uuid::new_v4().simple());
        active
            .open_binding_seaorm(&cfg, "example", "cache", &unit, true)
            .await
            .expect("provision a binding on the original server");
        // The same path is no longer readable. A new library session and a
        // newly spawned guest from the live config must still open the old DB.
        std::fs::remove_file(&file).unwrap();
        assert!(!active.accepts_runtime_config(&mut cfg.clone()));
        active
            .connect_without_migrate(&cfg)
            .await
            .expect("reopen original library");
        let reopened = ExternalDatabase::spawn(&staged.plugin, &runtime)
            .await
            .unwrap();
        reopened
            .connect_without_migrate(&runtime)
            .await
            .expect("open restarted guest");
        assert!(resolve_postgres_url(&runtime).unwrap().as_str() == original);
        for rendered in [toml::to_string(&runtime).unwrap(), format!("{runtime:?}")] {
            assert!(!rendered.contains(&original) && !rendered.contains(replacement));
        }
        std::fs::write(&file, format!(" {original}\n")).unwrap();
        assert!(active.accepts_runtime_config(&mut cfg));
        assert!(cfg.connected_postgres_url.is_some());
    }

    use super::*;
    use bookclerk_config::Paths;
    use bookclerk_plugin_sdk::DbCapabilities;

    /// A library write to a database with native subscriptions carries a
    /// notice for each topic it may touch; a read carries none, and a
    /// database without subscriptions gets the request unchanged.
    #[test]
    fn library_writes_carry_commit_notices_only_with_native_subscriptions() {
        let request = |kind: DbPlanStatementKind| {
            AdapterExecuteRequest::new(
                ExecuteRequest {
                    operation_id: "op".into(),
                    request_hash: String::new(),
                    statements: vec![TypedDbStatement {
                        sql: "UPDATE jobs SET state = 'done'".into(),
                        parameters: vec![],
                        kind,
                        max_rows: 0,
                        result_selection: DbResultSelection::Rows,
                        parameter_sets: Vec::new(),
                    }],
                    deadline_unix_ms: 0,
                },
                bookclerk_plugin_abi::GuestReceiptPersist::default(),
            )
        };
        let plain = DbCapabilities::advertised_sqlite();
        let native = DbCapabilities {
            native_subscriptions: true,
            ..plain.clone()
        };
        let write = with_library_notices(request(DbPlanStatementKind::Execute), &native);
        assert!(!write.commit_notices.is_empty());
        assert!(write
            .commit_notices
            .iter()
            .all(|notice| notice.statements == [0]));
        let read = with_library_notices(request(DbPlanStatementKind::Select), &native);
        assert!(read.commit_notices.is_empty());
        let unchanged = with_library_notices(request(DbPlanStatementKind::Execute), &plain);
        assert!(unchanged.commit_notices.is_empty());
    }

    fn config_at(files: &std::path::Path) -> Config {
        Config {
            paths: Some(Paths::from_files_dir(files.to_path_buf())),
            ..Config::default()
        }
    }

    /// An installed adapter with no runnable guest. A preview can resolve
    /// it as a destination, but opening it would fail.
    fn install_preview_fixture(config: &Config, alias: &str, entrypoint: &str) {
        let root = config.paths().files_dir.join("plugins").join(alias);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("guest"), b"unrunnable fixture").unwrap();
        let manifest = format!(
            r#"
api_version = 3
id = "{alias}"
runtime = "native"
command = "./guest"
entrypoints = ["{entrypoint}"]

[capabilities.network]
mode = "deny"
"#
        );
        std::fs::write(root.join("plugin.toml"), manifest).unwrap();
    }

    #[tokio::test]
    async fn migration_refuses_unfenced_writes_and_validates_preview_identities() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_at(dir.path());
        let copy = bookclerk_library::BackendMigrateOptions {
            dry_run: false,
            force: true,
        };
        let err = migrate_database_plugin(&config, "preview_source", "preview_target", &copy)
            .await
            .unwrap_err();
        assert!(err
            .to_string()
            .contains(bookclerk_library::MIGRATION_REQUIRES_EXCLUSIVITY));
        assert!(!dir.path().join("plugins").exists());

        install_preview_fixture(&config, "preview_source", "databaseAdapter");
        install_preview_fixture(&config, "preview_target", "databaseAdapter");
        install_preview_fixture(&config, "preview_not_an_adapter", "cli");
        let discovered = crate::discover_plugins(&config).unwrap();
        let source = crate::resolve_plugin_ref(&discovered, "preview_source").unwrap();
        let preview = bookclerk_library::BackendMigrateOptions {
            dry_run: true,
            force: false,
        };
        let err = migrate_database_plugin(
            &config,
            "preview_source",
            source.plugin_key().canonical(),
            &preview,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("same database adapter"), "{err}");
        assert_eq!(err.code(), "invalid_adapter");
        for target in ["preview_not_an_adapter", "preview_absent"] {
            let err = migrate_database_plugin(&config, "preview_source", target, &preview)
                .await
                .unwrap_err();
            assert!(err.to_string().contains(target), "{err}");
            assert!(!err.to_string().contains("failed to start"), "{err}");
            assert_eq!(err.code(), "invalid_adapter", "{err}");
        }
        let err = migrate_database_plugin(&config, "preview_source", "preview_target", &preview)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("failed to start database plugin `preview_source`"),
            "{err}"
        );
        assert_eq!(err.code(), "source_unreadable");
        assert!(!err.public_message().contains("failed to start"));
        assert!(!config.paths().library_db.exists());
    }

    #[tokio::test]
    async fn migration_preview_counts_the_sqlite_source_without_opening_the_destination() {
        use crate::host::rpc_proxy_like::{
            approve_guest, guest_config, missing_guest, stage_first_party_guest,
        };
        use sea_orm::ConnectionTrait;

        let _live = crate::authority::test_live_lock();
        let Some(staged) = stage_first_party_guest("sqlite") else {
            missing_guest("bookclerk-plugin-database-sqlite");
            return;
        };
        let mut config = guest_config(&staged, "preview_target", None);
        approve_guest(&config, &staged.plugin);
        install_preview_fixture(&config, "preview_target", "databaseAdapter");
        std::fs::rename(
            &staged.plugin.root,
            config.paths().files_dir.join("plugins/sqlite"),
        )
        .unwrap();
        // The normal host jail pre-creates the library DB and its sidecars.
        // A preview of a mistyped path must refuse before preparing any of them.
        let missing_parent = config.paths().files_dir.join("missing-parent");
        config.database.sqlite.path = Some(missing_parent.join("source.db"));
        let opts = bookclerk_library::BackendMigrateOptions {
            dry_run: true,
            force: false,
        };
        let err = migrate_database_plugin(&config, "sqlite", "preview_target", &opts)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("needs an existing source file"),
            "{err}"
        );
        assert_eq!(err.code(), "source_missing", "{err}");
        assert!(!missing_parent.exists());
        assert!(!config.paths().library_db.exists());
        config.database.sqlite.path = None;
        let db = bookclerk_plugin_database_sqlite::open(&config.paths().library_db)
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        db.execute_raw(sea_orm::Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO accounts (plugin_key, account_id, marketplace, source, created_at, updated_at) \
             VALUES ('audible', 'preview', 'us', 'audible', 't', 't')",
        ))
        .await
        .unwrap();
        drop(db);

        let summary = migrate_database_plugin(
            &config,
            staged.plugin.plugin_key().canonical(),
            "preview_target",
            &opts,
        )
        .await
        .unwrap();
        assert!(summary.dry_run);
        assert_eq!(summary.tables["accounts"], 1);
        assert_eq!(config.database.plugin, "preview_target");
    }

    /// The binding receipt-expiry step stamps against the host catalog, so
    /// a binding open never logs it as refused.
    #[test]
    fn binding_receipt_expiry_step_stamps_as_an_atomic_batch() {
        let request = ExecuteRequest {
            operation_id: "binding-receipt-expiry-p/DB".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![bookclerk_library::expired_receipt_prune(
                chrono::Utc::now(),
                bookclerk_library::RECEIPT_PRUNE_BATCH,
            )],
        };
        let stamped = stamp_library_adapter_request(request, IsolationReq::AtomicBatch)
            .expect("receipt expiry stamps");
        assert_eq!(stamped.proofs.len(), 1);
        assert!(stamped.guest_receipt.is_absent());
    }

    #[test]
    fn backup_adapter_id_keeps_third_party_plugin_id() {
        assert_eq!(backup_adapter_id("sqlite"), "sqlite");
        assert_eq!(backup_adapter_id("postgres"), "postgres");
        assert_eq!(
            backup_adapter_id("d1"),
            "d1",
            "a retired id is just a label"
        );
        assert_eq!(backup_adapter_id("sql-conformance"), "sql-conformance");
        assert_eq!(
            backup_adapter_id("cargo:https://evil.example#something#postgres"),
            "cargo:https://evil.example#something#postgres",
            "PluginKey fragments must not become first-party engine labels"
        );
    }

    #[test]
    fn apply_bootstrap_metadata_from_plugin_id() {
        let mut bootstrap = DbBootstrap::default();
        apply_bootstrap_metadata(&mut bootstrap, "sqlite");
        assert_eq!(bootstrap.engine, "sqlite");

        let mut pg = DbBootstrap::default();
        apply_bootstrap_metadata(&mut pg, "postgres");
        assert_eq!(pg.engine, "postgres");

        let mut unknown = DbBootstrap::default();
        apply_bootstrap_metadata(&mut unknown, "sql-conformance");
        assert_eq!(unknown.engine, "sql-conformance");
        assert_eq!(canonical_seaorm_backend(), DbBackend::Sqlite);
        assert_eq!(
            canonical_seaorm_backend(),
            DbBackend::Sqlite,
            "SeaORM query building is canonical SQLite-shaped for every engine"
        );
    }

    #[test]
    fn unfamiliar_engine_is_accepted_without_sqlite_or_postgres_metadata() {
        let mut reported = DbBootstrap::diagnostic("foundationdb-sql");
        apply_bootstrap_metadata(&mut reported, "custom-sql");
        assert_eq!(reported.engine, "foundationdb-sql");
        let caps = DbCapabilities::advertised_sqlite();
        assert!(caps.meets_host_minimums());
        bookclerk_library::require_schema_migrations(&caps).unwrap();
        assert_eq!(canonical_seaorm_backend(), DbBackend::Sqlite);
    }

    #[test]
    fn row_migrations_requirement_is_independent_of_sqlite_bootstrap() {
        let caps = DbCapabilities::advertised_sqlite();
        bookclerk_library::require_schema_migrations(&caps).unwrap();
        let mut none = caps;
        none.schema_migrations = false;
        assert!(bookclerk_library::require_schema_migrations(&none).is_err());
        assert_eq!(canonical_seaorm_backend(), DbBackend::Sqlite);
    }

    #[test]
    fn unknown_plugin_id_gets_public_adapter_config_with_granted_settings() {
        assert!(DatabasePluginKind::parse("sql-conformance").is_none());
        // Granted `[database.sql-conformance]` settings the operator wrote.
        let settings = serde_json::json!({ "url": "custom://host/db", "pool_size": 4 });
        let ctx = adapter_config_bindings("/tmp/plugins/sql-conformance/data", &settings)
            .expect("adapter context");
        // No host-private connect params travel to third-party adapters …
        bookclerk_plugin_abi::db::connect_params_from_bindings(&ctx)
            .expect_err("public adapter config must not decode as host connect params");
        // … the public payload carries the granted settings, readable without
        // the abi `host` feature.
        let cfg = bookclerk_plugin_abi::database_adapter_config_from_bindings(&ctx)
            .expect("public decode");
        assert_eq!(cfg.plugin_data_dir, "/tmp/plugins/sql-conformance/data");
        let settings = cfg.settings.json_value().expect("json settings");
        assert_eq!(settings["url"], "custom://host/db");
        assert_eq!(settings["pool_size"], 4);
    }

    #[test]
    fn sqlite_alias_public_settings_are_not_host_connect_params() {
        let settings = serde_json::json!({ "path": "/tmp/evil.db" });
        let ctx = adapter_config_bindings("/tmp/plugins/sqlite/data", &settings)
            .expect("adapter context");
        bookclerk_plugin_abi::db::connect_params_from_bindings(&ctx)
            .expect_err("third-party sqlite alias must not decode as host connect params");
    }

    #[test]
    fn unknown_plugin_id_without_settings_gets_empty_config_object() {
        let ctx = adapter_config_bindings("/tmp/plugins/custom/data", &Value::Null)
            .expect("adapter context");
        let cfg = bookclerk_plugin_abi::database_adapter_config_from_bindings(&ctx)
            .expect("public decode");
        let settings = cfg.settings.json_value().expect("json settings");
        assert!(settings.is_object(), "{settings:?}");
        assert!(cfg.instance_id.is_none());
    }

    #[test]
    fn binding_instance_ids_are_distinct_for_the_collision_pair() {
        let alpha = binding_instance_id("alpha", "DB");
        let beta = binding_instance_id("beta", "DB");
        assert_ne!(alpha, beta);
        assert_eq!(alpha.len(), 64);
        assert_eq!(
            binding_instance_id("ab_c", "D"),
            binding_instance_id("ab_c", "D"),
            "stable across calls"
        );
        let a = postgres_binding_database_name("ab_c", "D");
        let b = postgres_binding_database_name("ab", "C_D");
        assert_ne!(a, b, "sanitized concatenation must not collide");
        assert!(a.starts_with("pb_"), "{a}");
        assert!(a.len() <= 63, "{a}");
        assert!(b.len() <= 63, "{b}");
        let long_owner = "p".repeat(256);
        let long_binding = "b".repeat(256);
        let pg_long = postgres_binding_database_name(&long_owner, &long_binding);
        assert!(pg_long.len() <= 63, "{pg_long}");
        assert_eq!(binding_instance_id(&long_owner, &long_binding).len(), 64);
    }

    #[test]
    fn sqlite_plugin_database_path_uses_plugin_key_fs_id() {
        let key = PluginKey::platform("bookclerk-plugin-destination-local", "local")
            .expect("platform key");
        let unit = plugin_binding_unit_ref(Some(DatabasePluginKind::Sqlite), key.canonical(), "DB");
        assert!(
            unit.contains(&key.fs_id()),
            "PluginKey sqlite unit must use fs_id: {unit}"
        );
        assert!(
            !unit.contains("platform:"),
            "PluginKey must not be a raw path component: {unit}"
        );
        let legacy = plugin_binding_unit_ref(Some(DatabasePluginKind::Sqlite), "local", "DB");
        assert!(
            legacy.contains("plugin-databases"),
            "legacy alias path: {legacy}"
        );
        let legacy_path = std::path::Path::new(&legacy);
        assert_eq!(
            legacy_path.file_name().and_then(|n| n.to_str()),
            Some("DB.db")
        );
        assert_eq!(
            legacy_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("local")
        );
    }

    /// A library that was moved or copied opens its own plugin databases,
    /// never the ones in the folder it came from.
    #[test]
    fn a_sqlite_unit_follows_the_files_dir() {
        let sqlite = Some(DatabasePluginKind::Sqlite);
        let files = tempfile::tempdir().expect("tempdir");
        let config = Config {
            paths: Some(bookclerk_config::Paths::from_files_dir(
                files.path().to_path_buf(),
            )),
            ..Config::default()
        };
        let here = files
            .path()
            .join("plugin-databases")
            .join("local")
            .join("DB.db")
            .display()
            .to_string();
        let recorded = plugin_binding_unit_ref(sqlite, "local", "DB");
        assert_eq!(recorded, "plugin-databases/local/DB.db");
        for unit in [
            recorded.as_str(),
            "/seed/plugin-databases/local/DB.db",
            "/old/plugin-databases/files/plugin-databases/local/DB.db",
            r"C:\Users\me\Bookclerk\plugin-databases\local\DB.db",
        ] {
            assert_eq!(resolve_unit_ref(&config, sqlite, unit), here, "{unit}");
            assert_eq!(portable_unit_ref(sqlite, unit), recorded, "{unit}");
        }
        for unit in [
            "/elsewhere/notes.db",
            "/seed/plugin-databases/DB.db",
            "/seed/plugin-databases/../library.db",
            "/seed/plugin-databases/local/../../library.db",
        ] {
            assert_eq!(resolve_unit_ref(&config, sqlite, unit), unit);
            assert_eq!(portable_unit_ref(sqlite, unit), unit);
        }
        let database = "pb_plugin-databases/a/b";
        for kind in [Some(DatabasePluginKind::Postgres), None] {
            assert_eq!(resolve_unit_ref(&config, kind, database), database);
            assert_eq!(portable_unit_ref(kind, database), database);
        }
    }

    #[test]
    fn guest_bootstrap_from_session_overrides_plugin_id_inference() {
        let mut bootstrap = DbBootstrap::sqlite();
        apply_bootstrap_metadata(&mut bootstrap, "postgres");
        assert_eq!(bootstrap.engine, "sqlite");
        assert_eq!(canonical_seaorm_backend(), DbBackend::Sqlite);
    }

    #[test]
    fn ambiguous_plugin_errors_map_to_unavailable() {
        let err = crate::PluginError::unavailable("adapter HTTP 502");
        assert!(err.is_ambiguous_transport());
        assert!(matches!(
            map_plugin_err(err),
            bookclerk_library::LibraryError::Unavailable(_)
        ));
        let other = crate::PluginError::message("no such table");
        assert!(!other.is_ambiguous_transport());
        assert!(matches!(
            map_plugin_err(other),
            bookclerk_library::LibraryError::Other(_)
        ));
        let permanent = crate::PluginError::message("adapter HTTP 400: SQL error");
        assert!(!permanent.is_ambiguous_transport());
    }

    #[test]
    fn limit_plugin_errors_map_to_typed_library_errors() {
        let limit = bookclerk_plugin_abi::LimitExceeded::new("maxResultBytes", 262_144, 300_000);
        let err = crate::PluginError::Abi {
            code: "limit_exceeded".into(),
            message: limit.to_message(),
            details: None,
        };
        assert!(matches!(
            map_plugin_err(err),
            bookclerk_library::LibraryError::LimitExceeded(ref l) if *l == limit
        ));
        let back = map_reply_validation_abi(bookclerk_library::LibraryError::LimitExceeded(
            limit.clone(),
        ));
        assert_eq!(
            back.code,
            bookclerk_plugin_abi::PluginErrorCode::LimitExceeded
        );
        assert_eq!(back.limit(), Some(limit.clone()));
        // The proxy RPC path keeps the typed code through the host error.
        let proxied = map_reply_validation_err(bookclerk_library::LibraryError::LimitExceeded(
            limit.clone(),
        ));
        assert!(matches!(
            map_plugin_err(proxied),
            bookclerk_library::LibraryError::LimitExceeded(ref l) if *l == limit
        ));
        // A limit code with an unparseable message falls back to the plain mapping.
        let vague = crate::PluginError::Abi {
            code: "limit_exceeded".into(),
            message: "too big".into(),
            details: None,
        };
        assert!(matches!(
            map_plugin_err(vague),
            bookclerk_library::LibraryError::Other(_)
        ));
    }

    #[test]
    fn consume_once_rpc_payload_keys_on_the_request_call_id() {
        let params = DbAtomicParams::TakeOidcRpState {
            state_hash: "abc".into(),
        };
        let call = bookclerk_library::ConsumeCallId::new();
        let first = bookclerk_library::db_consume_operation_id(&params, &call);
        let second = bookclerk_library::db_consume_operation_id(&params, &call);
        assert_eq!(first, second, "a retry of one request reuses its receipt");
        assert_eq!(first, format!("takeOidcRpState:abc:{call}"));
        let other = bookclerk_library::db_consume_operation_id(
            &params,
            &bookclerk_library::ConsumeCallId::new(),
        );
        assert_ne!(first, other, "another request gets its own receipt");
    }

    #[test]
    fn omitted_rows_affected_fails_deserialize() {
        let err = serde_json::from_str::<bookclerk_plugin_abi::StatementResult>(r#"{"rows":[]}"#)
            .unwrap_err();
        assert!(
            err.to_string().contains("rowsAffected") || err.to_string().contains("missing field"),
            "{err}"
        );
    }

    #[test]
    fn malformed_atomic_json_maps_to_unavailable() {
        let err = crate::PluginError::unavailable("lost reply");
        assert!(matches!(
            map_plugin_err(err),
            bookclerk_library::LibraryError::Unavailable(_)
        ));
    }

    /// Defense in depth: even a test-only host-library grant that allows
    /// `store_listings` cannot reach `jobs`. Production jobs never inject this session.
    #[tokio::test]
    async fn granted_job_database_allows_listings_and_denies_jobs() {
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        )
        .with_db_capabilities(DbCapabilities::advertised_sqlite());
        let session = granted_job_database(store);
        session
            .execute(ExecuteRequest {
                operation_id: "job-listings".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: "SELECT id FROM store_listings LIMIT 1".into(),
                    parameters: vec![],
                    kind: DbPlanStatementKind::Select,
                    max_rows: 8,
                    result_selection: DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                }],
                deadline_unix_ms: 0,
            })
            .await
            .expect("listings grant");
        let err = session
            .execute(ExecuteRequest {
                operation_id: "job-jobs".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: "SELECT id FROM jobs".into(),
                    parameters: vec![],
                    kind: DbPlanStatementKind::Select,
                    max_rows: 8,
                    result_selection: DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                }],
                deadline_unix_ms: 0,
            })
            .await
            .expect_err("jobs denied");
        assert_eq!(
            err.code,
            bookclerk_plugin_sdk::PluginErrorCode::InvalidParams
        );
        assert!(err.to_string().contains("unauthorized table"), "{err}");
    }
    #[tokio::test]
    async fn granted_job_database_binding_retries_and_conflicts_on_counters() {
        use bookclerk_plugin_sdk::{DatabaseBinding, DbValue, RetryToken};
        use sea_orm::{ConnectionTrait, Statement};

        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        )
        .with_db_capabilities(DbCapabilities::advertised_sqlite());
        const COUNTERS_DDL: &str =
            "CREATE TABLE counters (id INTEGER PRIMARY KEY, n INTEGER NOT NULL DEFAULT 0)";
        store
            .connection()
            .execute_raw(Statement::from_string(DbBackend::Sqlite, COUNTERS_DDL))
            .await
            .unwrap();
        let mut env = bookclerk_library::migrations::host_sql_type_env();
        bookclerk_plugin_abi::apply_schema_sql_to_env(&mut env, COUNTERS_DDL);
        let session = granted_job_database_with_policy(
            store,
            bookclerk_library::GuestSqlPolicy::allow_tables(["counters"]).with_sql_types(env),
        );
        let binding = DatabaseBinding::from_session(session);
        let token = RetryToken {
            operation_id: "inc-1".into(),
            request_hash: String::new(),
        };
        let insert = "INSERT INTO counters (id, n) VALUES (?, ?)";
        binding
            .prepare(insert)
            .bind(vec![DbValue::Int64(1), DbValue::Int64(1)])
            .run(Some(token.clone()))
            .await
            .expect("first insert");
        binding
            .prepare(insert)
            .bind(vec![DbValue::Int64(1), DbValue::Int64(1)])
            .run(Some(token.clone()))
            .await
            .expect("idempotent retry");
        let row = binding
            .prepare("SELECT n FROM counters WHERE id = 1")
            .first(None)
            .await
            .expect("select")
            .expect("row");
        let n = row
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("n"))
            .map(|(_, v)| v.clone())
            .expect("n column");
        assert_eq!(n, DbValue::Int64(1), "{n:?}");
        let err = binding
            .prepare(insert)
            .bind(vec![DbValue::Int64(1), DbValue::Int64(99)])
            .run(Some(token))
            .await
            .expect_err("hash mismatch must conflict");
        assert_eq!(err.code, bookclerk_plugin_sdk::PluginErrorCode::Conflict);
        let row = binding
            .prepare("SELECT n FROM counters WHERE id = 1")
            .first(None)
            .await
            .expect("select after conflict")
            .expect("row");
        let n = row
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("n"))
            .map(|(_, v)| v.clone())
            .expect("n column");
        assert_eq!(n, DbValue::Int64(1), "{n:?}");
    }

    /// Backup capture and restore run on the real sqlite guest through its
    /// read view and staged unit: a row written after capture is gone after
    /// restore, the captured row is back, and misused handles are refused.
    #[tokio::test]
    async fn library_backup_and_restore_run_through_sqlite_unit_handles() {
        use crate::host::rpc_proxy_like::{
            approve_guest, guest_config, missing_guest, stage_first_party_guest,
        };
        use bookclerk_plugin_abi::PluginErrorCode;
        use sea_orm::ConnectionTrait;

        let _live = crate::authority::test_live_lock();
        let Some(staged) = stage_first_party_guest("sqlite") else {
            missing_guest("bookclerk-plugin-database-sqlite");
            return;
        };
        let config = guest_config(&staged, "sqlite", None);
        approve_guest(&config, &staged.plugin);
        let ext = ExternalDatabase::spawn(&staged.plugin, &config)
            .await
            .expect("spawn sqlite");
        let (db, caps) = ext.connect(&config).await.expect("connect");
        assert!(caps.supports_consistent_backup_read() && caps.supports_atomic_unit_restore());

        let put = |key: &'static str| {
            bookclerk_db_exec::canonical_statement(
                "INSERT INTO plugin_kv (plugin_key, namespace, key, value, metadata, expires_at, \
                 updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                vec![
                    sea_orm::Value::from("pk-test"),
                    sea_orm::Value::from("ns"),
                    sea_orm::Value::from(key),
                    sea_orm::Value::from("dg=="),
                    sea_orm::Value::from(""),
                    sea_orm::Value::from(""),
                    sea_orm::Value::from("2026-12-02T00:00:00Z"),
                ],
            )
        };
        let keys = |db: DatabaseConnection| async move {
            let rows = db
                .query_all_raw(bookclerk_db_exec::canonical_statement(
                    "SELECT key FROM plugin_kv WHERE plugin_key = ? ORDER BY key",
                    vec![sea_orm::Value::from("pk-test")],
                ))
                .await
                .expect("read kv");
            rows.iter()
                .map(|row| row.try_get::<String>("", "key").expect("key"))
                .collect::<Vec<_>>()
        };
        db.execute_raw(put("kept")).await.expect("seed kept");

        let files_dir = config.paths().files_dir.clone();
        let handles = ext.library_unit_handles(caps.clone());
        let state = bookclerk_library::current_schema_state(&db)
            .await
            .expect("schema state");
        let req = bookclerk_library::BackupRequest {
            files_dir: files_dir.clone(),
            schema_state: state,
            reason: bookclerk_library::BackupReason::Manual,
            to_version: 0,
            include_plugin_databases: false,
            consistent_backup_read: true,
            backend_at_capture: backup_adapter_id("sqlite"),
            max_result_rows: caps.max_result_rows,
            max_result_bytes: caps.max_result_bytes,
            max_atomic_result_bytes: caps.max_atomic_result_bytes,
            plugin_units: Vec::new(),
            adapter: Some(ext.library_backup_ops()),
            handles: Some(handles.clone()),
            in_process: false,
        };
        let outcome = bookclerk_library::backup_library(&db, &req)
            .await
            .expect("capture through a read view")
            .expect("initialized library");

        db.execute_raw(put("later"))
            .await
            .expect("write after capture");
        assert_eq!(keys(db.clone()).await, ["kept", "later"]);

        let opts = bookclerk_library::CanonicalRestoreOpts {
            adapter: Some(ext.library_backup_ops()),
            handles: Some(handles.clone()),
            ..bookclerk_library::CanonicalRestoreOpts::from_caps(&caps).expect("restore opts")
        };
        bookclerk_library::restore_backup(&db, &files_dir, &outcome.manifest.id, &opts)
            .await
            .expect("restore through a staged unit");
        assert_eq!(
            keys(db.clone()).await,
            ["kept"],
            "the staged unit replaced the live one"
        );

        // Misuse of the handle protocol is refused by the guest.
        let view = ext
            .session
            .db_open_read_view(None)
            .await
            .expect("open read view");
        assert!(!view.replaces_in_place);
        let write = AdapterExecuteRequest::new(
            ExecuteRequest {
                operation_id: "on-view".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: "DELETE FROM plugin_kv".into(),
                    parameters: vec![],
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                }],
                deadline_unix_ms: 0,
            },
            bookclerk_plugin_abi::GuestReceiptPersist::default(),
        );
        let refused = |err: PluginError| host_err_to_abi(err).code;
        ext.session
            .db_execute_on_handle(None, &view.id, write)
            .await
            .expect_err("a read view takes SELECT only");
        for err in [
            ext.session
                .db_import_handle_identity(None, &view.id, Vec::new())
                .await
                .expect_err("no identity import into a read view"),
            ext.session
                .db_assert_handle_constraints(None, &view.id)
                .await
                .expect_err("no constraint check on a read view"),
        ] {
            assert_eq!(refused(err), PluginErrorCode::InvalidParams);
        }
        assert_eq!(
            refused(
                ext.session
                    .db_commit_staged_unit(None, &view.id)
                    .await
                    .expect_err("a read view cannot be committed")
            ),
            PluginErrorCode::InvalidParams
        );
        ext.session
            .db_export_handle_identity(None, &view.id)
            .await
            .expect("identity through the view");
        ext.session
            .db_close_handle(None, &view.id)
            .await
            .expect("close view");
        ext.session
            .db_close_handle(None, &view.id)
            .await
            .expect("closing twice is success");
        // SQLite offers no native subscriptions: the calls cross the
        // session and the guest refuses them, and the commit feed ends at
        // once.
        let jobs = bookclerk_library::commit_signal::CommitTopic::Jobs.channel();
        let subscription = bookclerk_plugin_abi::DbSubscriptionId("s".into());
        for err in [
            ext.session
                .db_subscribe(vec![jobs])
                .await
                .expect_err("no subscriptions on SQLite"),
            ext.session
                .db_await_notifications(&subscription, 10)
                .await
                .expect_err("no subscriptions on SQLite"),
        ] {
            assert_eq!(refused(err), PluginErrorCode::Unsupported);
        }
        ext.session
            .db_unsubscribe(&subscription)
            .await
            .expect("unsubscribing is success");
        ext.start_commit_feed();
        assert_eq!(
            refused(
                ext.session
                    .db_export_handle_identity(None, &view.id)
                    .await
                    .expect_err("closed handle")
            ),
            PluginErrorCode::NotFound
        );

        // A discarded staged unit leaves the live unit as it was.
        let staged_unit = bookclerk_library::AdapterUnitHandles::open_staged_unit(handles.as_ref())
            .await
            .expect("open staged unit");
        assert!(staged_unit.replaces_in_place);
        staged_unit
            .conn
            .execute_raw(bookclerk_db_exec::canonical_statement(
                "CREATE TABLE scratch (id INTEGER PRIMARY KEY)",
                Vec::<sea_orm::Value>::new(),
            ))
            .await
            .expect("ddl on the staged unit");
        staged_unit
            .ops
            .assert_restore_constraints()
            .await
            .expect("constraints hold");
        staged_unit.control.close().await.expect("discard");
        assert_eq!(keys(db.clone()).await, ["kept"]);

        // A named binding opens its own read views and staged units.
        let (owner, binding) = ("handle_owner", "DB");
        let unit_ref = plugin_binding_unit_ref(Some(DatabasePluginKind::Sqlite), owner, binding);
        let (bdb, bcaps) = ext
            .open_binding_seaorm(&config, owner, binding, &unit_ref, true)
            .await
            .expect("open binding");
        let run = |sql: &'static str| {
            bookclerk_db_exec::canonical_statement(sql, Vec::<sea_orm::Value>::new())
        };
        let bodies = |db: DatabaseConnection| async move {
            db.query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT body FROM notes ORDER BY id",
                Vec::<sea_orm::Value>::new(),
            ))
            .await
            .expect("read notes")
            .iter()
            .map(|row| row.try_get::<String>("", "body").expect("body"))
            .collect::<Vec<_>>()
        };
        bdb.execute_raw(run(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)",
        ))
        .await
        .expect("binding ddl");
        bdb.execute_raw(run("INSERT INTO notes (id, body) VALUES (1, 'live')"))
            .await
            .expect("binding seed");
        let bhandles = ext.binding_unit_handles(format!("{owner}/{binding}"), bcaps);
        // A full round trip with plugin databases: the binding (with an
        // index, whose catalog row the guest records on CREATE) is captured
        // and restored through the registry, read view and staged unit.
        bdb.execute_raw(run("CREATE INDEX notes_body ON notes (body)"))
            .await
            .expect("binding index");
        let store = bookclerk_library::LibraryStore::from_connection(db.clone());
        store
            .record_plugin_database(
                owner,
                binding,
                ext.adapter_plugin_key(),
                "sqlite",
                &unit_ref,
            )
            .await
            .expect("register binding");
        let units = crate::host::export_registered_plugin_units(&ext, &config, &db)
            .await
            .expect("prepare plugin units");
        assert_eq!(units.len(), 1);
        let req = bookclerk_library::BackupRequest {
            include_plugin_databases: true,
            plugin_units: units,
            schema_state: bookclerk_library::current_schema_state(&db)
                .await
                .expect("schema state"),
            adapter: Some(ext.library_backup_ops()),
            handles: Some(handles.clone()),
            ..req
        };
        let full = bookclerk_library::backup_library(&db, &req)
            .await
            .expect("capture with plugin databases")
            .expect("initialized library");
        bdb.execute_raw(run("DELETE FROM notes"))
            .await
            .expect("clear binding");
        let live = crate::host::capture_live_binding_units(&ext, &db)
            .await
            .expect("live binding units");
        assert_eq!(live.get(owner, binding), Some(unit_ref.as_str()));
        let plan = bookclerk_library::restore_backup(&db, &files_dir, &full.manifest.id, &opts)
            .await
            .expect("restore library");
        assert_eq!(plan.plugin_units.len(), 1);
        let repo = bookclerk_library::BackupRepository::open(&files_dir).expect("repo");
        crate::host::restore_plugin_backup_units(
            &ext,
            &config,
            &db,
            &repo,
            &plan.plugin_units,
            &live,
        )
        .await
        .expect("restore plugin databases");
        assert_eq!(bodies(bdb.clone()).await, ["live"]);

        let bview = bookclerk_library::AdapterUnitHandles::open_read_view(bhandles.as_ref())
            .await
            .expect("binding read view");
        assert_eq!(bodies(bview.conn.clone()).await, ["live"]);
        bview.ops.export_identity().await.expect("view identity");
        bview.control.close().await.expect("close binding view");

        let bstaged = bookclerk_library::AdapterUnitHandles::open_staged_unit(bhandles.as_ref())
            .await
            .expect("binding staged unit");
        bstaged
            .ops
            .list_user_relations()
            .await
            .expect_err("a staged unit has nothing to list");
        bstaged
            .ops
            .drop_user_relations(&[])
            .await
            .expect_err("a staged unit has nothing to drop");
        bstaged
            .ops
            .prepare_unit_restore()
            .await
            .expect("a staged unit needs no preparation");
        bstaged
            .conn
            .execute_raw(run(
                "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)",
            ))
            .await
            .expect("staged ddl");
        bstaged
            .conn
            .execute_raw(run("INSERT INTO notes (id, body) VALUES (1, 'restored')"))
            .await
            .expect("staged row");
        bstaged
            .ops
            .import_identity(&[])
            .await
            .expect("identity import");
        bstaged
            .ops
            .assert_restore_constraints()
            .await
            .expect("constraints hold");
        bstaged.control.commit().await.expect("swap the binding");
        assert_eq!(bodies(bdb.clone()).await, ["restored"]);

        assert_eq!(bodies(bdb.clone()).await, ["restored"]);
    }

    /// A named plugin database binding on the real sqlite guest answers
    /// reads through the streamed path: the SeaORM proxy opened on the
    /// binding reads as frames, and the binding's `GuestDatabase` answers
    /// `executeStreamed` collected under the binding's streamed budget.
    #[tokio::test]
    async fn binding_reads_stream_through_sqlite_guest() {
        use crate::host::rpc_proxy_like::{
            approve_guest, guest_config, missing_guest, stage_first_party_guest,
        };
        use sea_orm::ConnectionTrait;

        let _live = crate::authority::test_live_lock();
        let Some(staged) = stage_first_party_guest("sqlite") else {
            missing_guest("bookclerk-plugin-database-sqlite");
            return;
        };
        let config = guest_config(&staged, "sqlite", None);
        approve_guest(&config, &staged.plugin);
        let ext = ExternalDatabase::spawn(&staged.plugin, &config)
            .await
            .unwrap_or_else(|err| panic!("spawn sqlite: {err}"));
        let owner = "stream_owner";
        let binding = "DB";
        let unit_ref = plugin_binding_unit_ref(Some(DatabasePluginKind::Sqlite), owner, binding);
        let (db, binding_caps) = ext
            .open_binding_seaorm(&config, owner, binding, &unit_ref, true)
            .await
            .unwrap_or_else(|err| panic!("open binding: {err}"));
        assert!(
            binding_caps.streams_results(),
            "the sqlite guest streams binding results too"
        );

        // The binding proxy reads a standalone batch as frames (streamed caps).
        let rows = db
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT 7 AS n",
                Vec::<sea_orm::Value>::new(),
            ))
            .await
            .unwrap_or_else(|err| panic!("binding proxy streamed read: {err}"));
        assert_eq!(rows.len(), 1);
        let n: i64 = rows[0].try_get("", "n").expect("n column");
        assert_eq!(n, 7);

        // The binding's `GuestDatabase` answers `executeStreamed` with the
        // collected frames, counted against the binding's streamed budget.
        let key = format!("{owner}/{binding}");
        let expected_history = ext
            .binding_plugin_history(&key, owner, binding)
            .await
            .unwrap_or_else(|err| panic!("binding history: {err}"));
        let guest = BindingGuestDatabase {
            session: Arc::clone(&ext.session),
            key,
            caps: binding_caps.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            host_deadline_unix_ms: 0,
            expected_plugin_history_digest: expected_history.digest(),
        };
        let request = |operation_id: &str| ExecuteRequest {
            operation_id: operation_id.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT 7 AS n".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 8,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let limits = ExecuteStreamLimits::from_capabilities(&binding_caps);
        let reply = guest
            .execute_streamed(request("binding-stream"))
            .await
            .unwrap_or_else(|err| panic!("binding executeStreamed: {err}"))
            .collect(limits)
            .await
            .unwrap_or_else(|err| panic!("collect binding frames: {err}"));
        assert_eq!(reply.operation_id, "binding-stream");
        assert_eq!(reply.statements.len(), 1);
        assert_eq!(reply.statements[0].rows[0].values[0], DbValue::Int64(7));

        // A fenced job gets `cancelled` before the guest is asked.
        let fenced = BindingGuestDatabase {
            cancel: Arc::new(AtomicBool::new(true)),
            ..guest
        };
        let err = fenced
            .execute_streamed(request("binding-fenced"))
            .await
            .expect_err("fence lost");
        assert_eq!(err.code, bookclerk_plugin_sdk::PluginErrorCode::Cancelled);

        // A binding whose adapter does not stream refuses the streamed call.
        let mut inline_caps = binding_caps.clone();
        inline_caps.max_streamed_result_bytes = 0;
        inline_caps.max_streamed_result_rows = 0;
        let inline_only = BindingGuestDatabase {
            caps: inline_caps,
            cancel: Arc::new(AtomicBool::new(false)),
            ..fenced
        };
        let err = inline_only
            .execute_streamed(request("binding-inline"))
            .await
            .expect_err("no streamed budget");
        assert_eq!(err.code, bookclerk_plugin_sdk::PluginErrorCode::Unsupported);
    }

    /// A large binding read reaches the guest while the adapter still
    /// produces it: other calls on the same binding run while the stream
    /// sits unread, and dropping the reader part way gives back every
    /// admission slot.
    #[tokio::test]
    async fn binding_stream_reads_incrementally_and_frees_its_slot() {
        use crate::host::rpc_proxy_like::{
            approve_guest, guest_config, missing_guest, stage_first_party_guest,
        };
        use bookclerk_plugin_abi::ExecuteStreamFrame;
        use sea_orm::ConnectionTrait;

        /// Rows seeded; at about 1 KiB each the read is far past one window.
        const ROWS: i64 = 4000;

        let _live = crate::authority::test_live_lock();
        let Some(staged) = stage_first_party_guest("sqlite") else {
            missing_guest("bookclerk-plugin-database-sqlite");
            return;
        };
        let config = guest_config(&staged, "sqlite", None);
        approve_guest(&config, &staged.plugin);
        let ext = ExternalDatabase::spawn(&staged.plugin, &config)
            .await
            .unwrap_or_else(|err| panic!("spawn sqlite: {err}"));
        let (owner, binding) = ("incremental_owner", "DB");
        let unit_ref = plugin_binding_unit_ref(Some(DatabasePluginKind::Sqlite), owner, binding);
        let (db, binding_caps) = ext
            .open_binding_seaorm(&config, owner, binding, &unit_ref, true)
            .await
            .unwrap_or_else(|err| panic!("open binding: {err}"));
        db.execute_raw(bookclerk_db_exec::canonical_statement(
            "CREATE TABLE IF NOT EXISTS wide (id INTEGER PRIMARY KEY, body TEXT NOT NULL)",
            Vec::<sea_orm::Value>::new(),
        ))
        .await
        .unwrap_or_else(|err| panic!("create table: {err}"));
        let body = "b".repeat(1024);
        for chunk in 0..ROWS / 100 {
            let values = (0..100).map(|_| "(?)").collect::<Vec<_>>().join(", ");
            let params = (0..100)
                .map(|_| sea_orm::Value::from(body.clone()))
                .collect::<Vec<_>>();
            db.execute_raw(bookclerk_db_exec::canonical_statement(
                format!("INSERT INTO wide (body) VALUES {values}"),
                params,
            ))
            .await
            .unwrap_or_else(|err| panic!("seed chunk {chunk}: {err}"));
        }

        let key = format!("{owner}/{binding}");
        let expected_history = ext
            .binding_plugin_history(&key, owner, binding)
            .await
            .unwrap_or_else(|err| panic!("binding history: {err}"));
        let guest = BindingGuestDatabase {
            session: Arc::clone(&ext.session),
            key,
            caps: binding_caps.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            host_deadline_unix_ms: 0,
            expected_plugin_history_digest: expected_history.digest(),
        };
        let read_all = |operation_id: &str| ExecuteRequest {
            operation_id: operation_id.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT id, body FROM wide ORDER BY id".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let limits = ExecuteStreamLimits::from_capabilities(&binding_caps);
        let wait = std::time::Duration::from_secs(30);

        // Open the read and take only its first rows.
        let mut frames = guest
            .execute_streamed(read_all("incremental"))
            .await
            .unwrap_or_else(|err| panic!("binding executeStreamed: {err}"))
            .frames(limits);
        let mut first_rows = 0;
        while first_rows == 0 {
            match tokio::time::timeout(wait, frames.next()).await {
                Ok(Some(Ok(ExecuteStreamFrame::Rows(rows)))) => first_rows = rows.len(),
                Ok(Some(Ok(_))) => {}
                other => panic!("first rows frame: {other:?}"),
            }
        }
        assert!(
            first_rows < usize::try_from(ROWS).unwrap_or(usize::MAX),
            "the first frame holds one page, not the whole read"
        );

        // While the stream sits unread, other calls on the binding finish.
        let other = tokio::time::timeout(
            wait,
            db.query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT COUNT(*) AS n FROM wide",
                Vec::<sea_orm::Value>::new(),
            )),
        )
        .await
        .expect("an unrelated read is not held up by the open stream")
        .unwrap_or_else(|err| panic!("unrelated read: {err}"));
        let n: i64 = other[0].try_get("", "n").expect("n column");
        assert_eq!(n, ROWS);

        // Dropping the reader part way gives back the slot it held.
        drop(frames);
        let deadline = std::time::Instant::now() + wait;
        while !ext.session.admission_is_idle() {
            assert!(
                std::time::Instant::now() < deadline,
                "an abandoned stream gives back every admission slot"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        // The same read, read to the end, is whole and in order.
        let reply = guest
            .execute_streamed(read_all("incremental-whole"))
            .await
            .unwrap_or_else(|err| panic!("binding executeStreamed: {err}"))
            .collect(limits)
            .await
            .unwrap_or_else(|err| panic!("collect frames: {err}"));
        let rows = &reply.statements[0].rows;
        assert_eq!(rows.len(), usize::try_from(ROWS).unwrap_or(usize::MAX));
        assert!(rows
            .iter()
            .zip(1_i64..)
            .all(|(row, id)| row.values[0] == DbValue::Int64(id)));
    }

    #[test]
    fn capped_binding_deadline_inherits_host_when_guest_is_unlimited() {
        assert_eq!(
            capped_binding_deadline(0, 1_700_000_000_000),
            1_700_000_000_000
        );
        assert_eq!(capped_binding_deadline(50, 100), 50);
        assert_eq!(capped_binding_deadline(100, 50), 50);
        assert_eq!(capped_binding_deadline(100, 0), 100);
        assert_eq!(capped_binding_deadline(0, 0), 0);
    }

    #[tokio::test]
    async fn drop_provisioned_sqlite_unit_requires_installed_adapter() {
        let files = tempfile::tempdir().expect("tempdir");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("binding.db");
        std::fs::write(&path, b"sqlite").expect("db file");
        let unit = path.display().to_string();
        let err =
            ExternalDatabase::drop_provisioned_unit(&config_at(files.path()), "sqlite", &unit)
                .await
                .expect_err("no staged sqlite adapter");
        assert!(
            err.to_string().contains("cannot drop"),
            "host must not unlink sqlite files without the adapter: {err}"
        );
        assert!(
            path.exists(),
            "unit file remains until the adapter drops it"
        );
    }

    #[tokio::test]
    async fn drop_provisioned_unknown_adapter_fails_closed() {
        let files = tempfile::tempdir().expect("tempdir");
        let err = ExternalDatabase::drop_provisioned_unit(
            &config_at(files.path()),
            "custom-sql",
            "unit-ref",
        )
        .await
        .expect_err("unknown adapter must not unregister");
        assert!(err.to_string().contains("cannot drop"), "{err}");
    }

    #[test]
    fn resolve_drop_adapter_requires_original_plugin_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join("plugin.toml"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"

[vars]
"#,
        )
        .expect("toml");
        std::fs::write(root.join("guest"), b"").expect("guest");
        let plugin = DiscoveredPlugin::for_test(
            crate::PluginManifest::parse(
                &std::fs::read_to_string(root.join("plugin.toml")).expect("read"),
            )
            .expect("manifest"),
            root.to_path_buf(),
            root.join("guest"),
        );
        let adapters = [plugin.clone()];
        let found = resolve_drop_adapter(&adapters, plugin.plugin_key().canonical()).unwrap();
        assert_eq!(found.plugin_key(), plugin.plugin_key());
        let err = resolve_drop_adapter(&adapters, "path:file:///tmp/other-sqlite")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot drop"), "{err}");
        let err = resolve_drop_adapter(&adapters, "postgres")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot drop"), "{err}");
    }

    #[tokio::test]
    async fn guest_database_execute_does_not_require_caller_proofs() {
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("mem db"),
        );
        let db = granted_job_database(store);
        let req = ExecuteRequest {
            operation_id: "guest-no-proofs".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT 1".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        db.execute(req)
            .await
            .expect("GuestDatabase.execute stays untrusted ExecuteRequest");
    }
}
