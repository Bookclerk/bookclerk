//! SeaORM-backed, async library store.
//!
//! [`LibraryStore`] holds a [`DatabaseConnection`] opened by the database plugin
//! (SQLite / Postgres guest) and drives the majority of CRUD through the
//! typed SeaORM [`entities`](crate::entities) (`Entity::find`, `ActiveModel`,
//! `QueryFilter`). A handful of upserts with COALESCE/precedence semantics are
//! expressed as load-then-merge over the same entities so they stay
//! backend-portable. Timestamps live in the DB as RFC 3339 `TEXT`; records
//! expose `chrono::DateTime<Utc>` and conversions happen at the record boundary.

use crate::EntityKind;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use uuid::Uuid;

use crate::atomic_txn::AtomicTxnBackend;
use crate::entities::{
    account_links, accounts, claim_tickets, encrypted_secrets, ignored_titles, library_work_rows,
    listening_progress, oidc_auth_codes, oidc_clients, oidc_refresh_tokens, oidc_rp_states,
    operator_sessions, portal_identities, portal_sessions, saved_filters, security_audit_events,
    title_request_sources, title_requests, user_invites, user_preferences, users,
    webauthn_challenges, webauthn_credentials,
};
use crate::error::{LibraryError, Result};
use crate::models::{
    user_prefs_key, AccountRecord, AcquireStatus, AcquireStatusCounts, DiscoverLayout,
    GlobalQueueEntry, LibraryLayout, ListeningProgressRecord, OidcClientRecord, PortalIdentity,
    QueueWisher, RequestStatus, StoreSearchLayout, StoredPasskey, TasteChart, TitleRequestRecord,
    TitleRequestSourceRecord, UserPreferences, UserPreferencesEdit, UserRecord, UserRole,
    UserStatus,
};
use crate::store_support::{batch, Bump, LiveTopic};
use crate::wishlist_merge::apply_merged_sources;
use library_model::{holding_from_book, listing_from_book, WorkEnrichment};
use wish_events::WishChange;

/// Handle to the Bookclerk library database.
///
/// Async API over a SeaORM [`DatabaseConnection`]. `DatabaseConnection` is
/// cheaply cloneable (shared connection), so `LibraryStore` is `Clone`.
#[derive(Clone)]
pub struct LibraryStore {
    /// Shared SeaORM connection opened by the database plugin (SQLite / Postgres).
    db: DatabaseConnection,
    /// When set, named security methods run as one guest atomic batch
    /// instead of a local SeaORM transaction.
    atomic: Option<Arc<dyn AtomicTxnBackend>>,
    /// When set, named store transactions run on adapter transaction
    /// handles ([`crate::store_txn`]) instead of a native SeaORM `begin()`.
    pub(crate) store_txn: Option<Arc<dyn crate::store_txn::StoreTxnBackend>>,
    /// When set, granted guest SQL runs as one guest `executeAtomic`.
    typed_exec: Option<Arc<dyn crate::TypedAtomicExec>>,
    /// Negotiated guest `maxBinds` (defaults to the host minimum for in-process tests).
    max_binds: u32,
    /// Negotiated guest `maxStatements`.
    max_statements: u32,
    /// Negotiated guest `maxResultRows`.
    max_result_rows: u32,
    /// Negotiated guest `maxPayloadBytes`.
    max_payload_bytes: u32,
    /// Full negotiated capability advertisement (limits, schema flags, timing).
    caps: Arc<bookclerk_plugin_abi::DbCapabilities>,
    /// Leftover canonical `?` SQL execution target.
    ///
    /// Production plugin-host stays [`bookclerk_db_exec::SqlExecTarget::Canonical`]
    /// so the sqlite-shaped proxy never physically lowers. Native in-process
    /// tests set [`bookclerk_db_exec::SqlExecTarget::InProcess`].
    sql_exec: bookclerk_db_exec::SqlExecTarget,
    /// Identifier of this store opening. A tab reconnecting after a restart or
    /// backend change must replace its page, even when revision numbers happen to match.
    browse_epoch: uuid::Uuid,
    /// Recent page-index refreshes committed on this store, by durable topic revision.
    /// A gap (another node, scope change or eviction) requires a fresh page.
    browse_changes: Arc<std::sync::Mutex<library_index::BrowseHistory>>,
    /// Latest transitive merge of linked books, shared by this open store and its clones.
    #[doc(hidden)]
    pub window_snapshot:
        Arc<tokio::sync::Mutex<Option<Arc<crate::store_support::window_snapshot::WindowSnapshot>>>>,
    /// Where the last bounded delivery-expiry scan stopped, as the
    /// `(created_at, id)` of the last delivery it examined. The next scan
    /// resumes after it, so deliveries that cannot expire yet do not keep a
    /// later expired one from being reached. `None` starts from the oldest.
    /// Shared by clones; a new store starts over.
    expire_cursor: Arc<std::sync::Mutex<Option<(String, String)>>>,
    /// The household's taste titles as last read, kept briefly so the
    /// jobs of one pass read them once
    /// ([`taste_titles::TasteTitlesCache`]). Shared by clones.
    taste_titles_cache: taste_titles::TasteTitlesCache,
}

/// What [`LibraryStore::refine_title_request`] did to a wish.
#[derive(Debug)]
#[doc(hidden)]
pub enum Refined {
    /// The wish needed no change, as read.
    Kept(TitleRequestRecord),
    /// The wish took the new edition's track, as written.
    Changed(TitleRequestRecord),
    /// The wish changed or closed before the write; look it up again.
    Lost,
}

impl std::fmt::Debug for LibraryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryStore").finish_non_exhaustive()
    }
}

impl LibraryStore {
    /// Wrap an already-opened (and migrated) SeaORM connection.
    ///
    /// Prefer the database plugin host (`open_library_store`) or, in tests,
    /// `bookclerk_plugin_database_sqlite::open_memory` — this crate does not
    /// open engine-specific connections.
    #[must_use]
    pub fn from_connection(db: DatabaseConnection) -> Self {
        Self {
            db,
            atomic: None,
            store_txn: None,
            typed_exec: None,
            max_binds: bookclerk_plugin_abi::HOST_MIN_BINDS,
            max_statements: bookclerk_plugin_abi::HOST_MIN_STATEMENTS,
            max_result_rows: bookclerk_plugin_abi::HOST_MIN_RESULT_ROWS,
            max_payload_bytes: bookclerk_plugin_abi::HOST_MIN_PAYLOAD_BYTES,
            caps: Arc::new(bookclerk_plugin_abi::DbCapabilities::host_minimum()),
            sql_exec: bookclerk_db_exec::SqlExecTarget::Canonical,
            expire_cursor: Arc::default(),
            browse_epoch: uuid::Uuid::new_v4(),
            browse_changes: Arc::default(),
            window_snapshot: Arc::default(),
            taste_titles_cache: taste_titles::TasteTitlesCache::default(),
        }
    }

    /// Leftover SQL is physically lowered by the adapter SDK (in-process tests).
    ///
    /// The SDK infers sqlite vs postgres from the opened connection. Production
    /// plugin-host must not call this — leftover SQL stays canonical on the proxy.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    #[doc(hidden)]
    pub fn with_in_process_sql(mut self) -> Self {
        self.sql_exec = bookclerk_db_exec::SqlExecTarget::InProcess;
        self
    }

    /// True when leftover SQL is physically lowered on this store's connection.
    #[must_use]
    #[doc(hidden)]
    pub fn leftover_in_process(&self) -> bool {
        self.sql_exec.lowers()
    }

    /// Attach a guest atomic backend for named security operations.
    ///
    /// Hosts attach this for every database plugin. Tests that open a local
    /// connection leave it unset and run the same commands through
    /// [`crate::execute_db_atomic`].
    #[must_use]
    pub fn with_atomic_txn(mut self, backend: Arc<dyn AtomicTxnBackend>) -> Self {
        self.atomic = Some(backend);
        self
    }

    /// Attach a guest `executeAtomic` backend for granted job SQL.
    ///
    /// Hosts attach this for every database plugin so job sessions do not use
    /// the SeaORM proxy. Tests that open a local connection leave it unset.
    #[must_use]
    pub fn with_typed_exec(mut self, backend: Arc<dyn crate::TypedAtomicExec>) -> Self {
        self.typed_exec = Some(backend);
        self
    }

    /// Records the guest's negotiated bind cap for wake `IN (…)` chunking.
    #[must_use]
    pub fn with_max_binds(mut self, max_binds: u32) -> Self {
        self.max_binds = max_binds.max(bookclerk_plugin_abi::HOST_MIN_BINDS);
        let mut caps = (*self.caps).clone();
        caps.max_binds = self.max_binds;
        self.caps = Arc::new(caps);
        self
    }

    /// Records negotiated statement / result / payload caps from connect.
    #[must_use]
    pub fn with_plan_limits(
        mut self,
        max_statements: u32,
        max_result_rows: u32,
        max_payload_bytes: u32,
    ) -> Self {
        self.max_statements = max_statements.max(bookclerk_plugin_abi::HOST_MIN_STATEMENTS);
        self.max_result_rows = max_result_rows.max(1);
        self.max_payload_bytes = max_payload_bytes.max(1024);
        let mut caps = (*self.caps).clone();
        caps.max_statements = self.max_statements;
        caps.max_result_rows = self.max_result_rows;
        caps.max_payload_bytes = self.max_payload_bytes;
        self.caps = Arc::new(caps);
        self
    }

    /// Whether `other` is this store or a clone of it: the same opened
    /// database, not merely an equal one. A cache built from one store
    /// uses it to tell that the daemon now reads another.
    #[must_use]
    pub fn same_store(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.caps, &other.caps)
    }

    /// Opaque identity of this open store; clones share it, a reopened database gets a new one.
    #[must_use]
    pub fn browse_epoch(&self) -> uuid::Uuid {
        self.browse_epoch
    }

    /// Records the full negotiated [`bookclerk_plugin_abi::DbCapabilities`].
    #[must_use]
    pub fn with_db_capabilities(mut self, caps: bookclerk_plugin_abi::DbCapabilities) -> Self {
        self.max_binds = caps.max_binds.max(bookclerk_plugin_abi::HOST_MIN_BINDS);
        self.max_statements = caps
            .max_statements
            .max(bookclerk_plugin_abi::HOST_MIN_STATEMENTS);
        self.max_result_rows = caps.max_result_rows.max(1);
        self.max_payload_bytes = caps.max_payload_bytes.max(1024);
        self.caps = Arc::new(caps);
        self
    }

    /// Negotiated capability advertisement used for plan validation.
    #[must_use]
    pub fn db_capabilities(&self) -> &bookclerk_plugin_abi::DbCapabilities {
        self.caps.as_ref()
    }

    /// Runs guest-authored SQL after grammar, table-scope, and cap checks.
    ///
    /// Hosts inject this into `JobRunner.job` as the granted
    /// [`bookclerk_plugin_abi::GuestDatabase::execute`] path.
    /// Job sessions pass a host-issued [`GuestSqlPolicy`](bookclerk_plugin_abi::GuestSqlPolicy)
    /// (`books` by default).
    ///
    /// # Errors
    ///
    /// Returns [`bookclerk_plugin_abi::PluginError::invalid_params`] when the
    /// SQL is outside the guest grammar or allowlist, and an engine/transport
    /// error when the batch fails.
    pub async fn execute_guest_atomic(
        &self,
        req: bookclerk_plugin_abi::ExecuteRequest,
        policy: &bookclerk_plugin_abi::GuestSqlPolicy,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>
    {
        let db = self.db.clone();
        let caps = self.db_capabilities().clone();
        let typed_exec = self.typed_exec.clone();
        let exec_caps = caps.clone();
        crate::sql_plan::execute_guest_atomic_with(req, &caps, policy, move |envelope| {
            let db = db.clone();
            let caps = exec_caps.clone();
            let typed_exec = typed_exec.clone();
            async move {
                if let Some(exec) = typed_exec {
                    exec.execute_typed(envelope).await
                } else {
                    // In-process tests (no RPC adapter). Production hosts
                    // always inject [`crate::TypedAtomicExec`]. The adapter
                    // SDK infers sqlite vs postgres from `db`.
                    let deadline = (envelope.request.deadline_unix_ms > 0)
                        .then_some(envelope.request.deadline_unix_ms);
                    bookclerk_db_exec::execute_typed_envelope_on_connection(
                        &db,
                        &envelope,
                        bookclerk_db_exec::ExecCaps::from_capabilities(&caps),
                        bookclerk_db_exec::AtomicSession::from_deadline(deadline)
                            .with_type_env(crate::migrations::host_sql_type_env()),
                    )
                    .await
                    .map_err(plugin_err_from_db)
                }
            }
        })
        .await
    }

    /// Subscribers packed into one dispatch plan (receipt overhead and the
    /// live counter bump are ~13 statements).
    #[must_use]
    pub fn dispatch_chunk_size(&self) -> usize {
        if let Some(n) = crate::store::event_outbox::dispatch_chunk_override() {
            return n.max(1);
        }
        const OVERHEAD: u32 = 13;
        const BINDS_PER_INSERT: u32 = 9;
        let by_stmts = self.max_statements.saturating_sub(OVERHEAD).max(1);
        let by_binds = self.max_binds.saturating_sub(16) / BINDS_PER_INSERT;
        usize::try_from(by_stmts.min(by_binds.max(1))).unwrap_or(1)
    }

    /// Wake delivery page size derived from negotiated `maxBinds`.
    #[must_use]
    pub fn wake_page(&self) -> u64 {
        crate::sql_plan::wake_page_for_max_binds(self.max_binds)
    }

    /// Borrow the underlying SeaORM connection (e.g. for [`crate::secrets`]).
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        &self.db
    }

    /// Alias for [`Self::connection`] — convenience name used by credential modules.
    #[must_use]
    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    /// Write-lock active owner rows so last-owner checks cannot race a concurrent
    /// demote/disable/delete (SQLite reserved lock / Postgres row locks).
    ///
    /// Used by the SeaORM `*_on` txn helpers kept for in-process tests.
    #[allow(dead_code)]
    async fn lock_active_owners<C: ConnectionTrait>(conn: &C) -> Result<()> {
        use sea_orm::sea_query::Expr;
        users::Entity::update_many()
            .col_expr(
                users::Column::UpdatedAt,
                Expr::col(users::Column::UpdatedAt),
            )
            .filter(users::Column::Role.eq(UserRole::Owner.as_str()))
            .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
            .exec(conn)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Counts active `owner` users on `conn` (used by last-owner guards).
    #[allow(dead_code)]
    async fn count_active_owners_on<C: ConnectionTrait>(conn: &C) -> Result<u64> {
        users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Owner.as_str()))
            .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
            .count(conn)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Deletes Operator sessions minted via this user's elevate-to-operator flow.
    async fn delete_elevated_operator_sessions_for_user_on<C: ConnectionTrait>(
        conn: &C,
        user_id: i64,
    ) -> Result<u64> {
        let result = operator_sessions::Entity::delete_many()
            .filter(operator_sessions::Column::ElevatedFromUserId.eq(user_id))
            .exec(conn)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected)
    }

    /// Revoke Operator sessions minted by this user's elevate-to-operator flow.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_elevated_operator_sessions_for_user(&self, user_id: i64) -> Result<u64> {
        Self::delete_elevated_operator_sessions_for_user_on(&self.db, user_id).await
    }

    /// Upsert an account (updates `scan_enabled` on conflict).
    ///
    /// Accounts are keyed by `(plugin_key, account_id)`: the same store id may
    /// exist under two plugins. `source` is the owning plugin's display alias.
    /// Content sources should prefer [`crate::SourceScope::upsert_account`],
    /// which forces both.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn upsert_account(
        &self,
        plugin_key: &str,
        account_id: &str,
        marketplace: &str,
        label: Option<&str>,
        scan_enabled: bool,
        source: &str,
    ) -> Result<AccountRecord> {
        self.upsert_account_inner(
            plugin_key,
            account_id,
            marketplace,
            label,
            scan_enabled,
            source,
            true,
        )
        .await
    }

    /// Ensure an account row exists without overwriting `scan_enabled`.
    ///
    /// Content sources should prefer [`crate::SourceScope::ensure_account`].
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn ensure_account(
        &self,
        plugin_key: &str,
        account_id: &str,
        marketplace: &str,
        label: Option<&str>,
        source: &str,
    ) -> Result<AccountRecord> {
        self.upsert_account_inner(
            plugin_key,
            account_id,
            marketplace,
            label,
            true,
            source,
            false,
        )
        .await
    }

    /// Inserts or updates a store account; optionally overwrites `scan_enabled`.
    #[allow(clippy::too_many_arguments)]
    async fn upsert_account_inner(
        &self,
        plugin_key: &str,
        account_id: &str,
        marketplace: &str,
        label: Option<&str>,
        scan_enabled: bool,
        source: &str,
        update_scan_enabled: bool,
    ) -> Result<AccountRecord> {
        if plugin_key.is_empty() {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "account `{account_id}` needs an owning plugin key"
            )));
        }
        let now = now_str();
        let existing = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;

        if let Some(model) = existing {
            let mut am: accounts::ActiveModel = model.into();
            // The alias is display only; a renamed plugin keeps its rows.
            am.source = Set(source.to_string());
            am.marketplace = Set(marketplace.to_string());
            if let Some(label) = label {
                am.label = Set(Some(label.to_string()));
            }
            if update_scan_enabled {
                am.scan_enabled = Set(i64::from(scan_enabled));
            }
            am.updated_at = Set(now);
            let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
            return Ok(map_account(model));
        }

        let am = accounts::ActiveModel {
            id: NotSet,
            plugin_key: Set(plugin_key.to_string()),
            account_id: Set(account_id.to_string()),
            marketplace: Set(marketplace.to_string()),
            label: Set(label.map(str::to_string)),
            scan_enabled: Set(i64::from(scan_enabled)),
            source: Set(source.to_string()),
            connection_status: Set(String::from("active")),
            created_at: Set(now.clone()),
            updated_at: Set(now),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_account(model))
    }

    /// Remap `from` → `to` account ids within one plugin (books, holdings
    /// and the account row).
    ///
    /// Used when classic Libation stored an email `AccountId` and a later
    /// login/scan discovers Audible `customer_id`. Holdings move to `to`
    /// with `holding_removed` / `holding_added` events before the old
    /// account row, whose foreign key would otherwise drop them, is deleted.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn remap_account_id(&self, plugin_key: &str, from: &str, to: &str) -> Result<()> {
        if from == to {
            return Ok(());
        }
        let Some(from_acct) = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(from))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(());
        };

        let to_acct = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(to))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let now = now_str();

        match to_acct {
            None => {
                // Copy the account row under the new id.
                let am = accounts::ActiveModel {
                    id: NotSet,
                    plugin_key: Set(plugin_key.to_string()),
                    account_id: Set(to.to_string()),
                    marketplace: Set(from_acct.marketplace.clone()),
                    label: Set(from_acct.label.clone()),
                    scan_enabled: Set(from_acct.scan_enabled),
                    source: Set(from_acct.source.clone()),
                    connection_status: Set(from_acct.connection_status.clone()),
                    created_at: Set(from_acct.created_at.clone()),
                    updated_at: Set(now.clone()),
                };
                am.insert(&self.db).await.map_err(LibraryError::Orm)?;
            }
            Some(to_model) => {
                // Prefer the old label when the canonical row has none.
                if to_model.label.is_none() && from_acct.label.is_some() {
                    let mut am: accounts::ActiveModel = to_model.into();
                    am.label = Set(from_acct.label.clone());
                    am.updated_at = Set(now.clone());
                    am.update(&self.db).await.map_err(LibraryError::Orm)?;
                }
            }
        }

        self.move_account_holdings(plugin_key, from, to).await?;

        // Then drop the old account row.
        accounts::Entity::delete_many()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(from))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Remap any existing alias account ids onto `canonical_id`, then upsert.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn reconcile_account_id(
        &self,
        plugin_key: &str,
        canonical_id: &str,
        aliases: &[&str],
        marketplace: &str,
        label: Option<&str>,
        scan_enabled: bool,
        source: &str,
    ) -> Result<AccountRecord> {
        for alias in aliases {
            if *alias != canonical_id {
                self.remap_account_id(plugin_key, alias, canonical_id)
                    .await?;
            }
        }
        self.upsert_account(
            plugin_key,
            canonical_id,
            marketplace,
            label,
            scan_enabled,
            source,
        )
        .await
    }

    /// Loads one account by `(plugin_key, account_id)`, if present.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_account(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Option<AccountRecord>> {
        Ok(accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_account))
    }

    /// Every account row with this store id, across plugins.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails.
    pub async fn find_accounts_by_id(&self, account_id: &str) -> Result<Vec<AccountRecord>> {
        Ok(accounts::Entity::find()
            .filter(accounts::Column::AccountId.eq(account_id))
            .order_by_asc(accounts::Column::PluginKey)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_account)
            .collect())
    }

    /// Resolves one account by store id, failing closed when two plugins own
    /// that id.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when the id is ambiguous.
    pub async fn get_account_unique(&self, account_id: &str) -> Result<Option<AccountRecord>> {
        let mut rows = self.find_accounts_by_id(account_id).await?;
        match rows.len() {
            0 => Ok(None),
            1 => Ok(rows.pop()),
            _ => Err(ambiguous_account(account_id, &rows)),
        }
    }

    /// Lists all store accounts in the library database.
    ///
    ///
    /// # Returns
    ///
    /// `Result<Vec<AccountRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn list_accounts(&self) -> Result<Vec<AccountRecord>> {
        Ok(accounts::Entity::find()
            .order_by_asc(accounts::Column::AccountId)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_account)
            .collect())
    }

    /// List the accounts of one storefront plugin, ordered by account id.
    ///
    /// The filter runs in the query, so the read is bounded by that
    /// plugin's accounts rather than the whole library's.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - Canonical plugin key whose accounts to read.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn list_accounts_for_plugin(&self, plugin_key: &str) -> Result<Vec<AccountRecord>> {
        Ok(accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .order_by_asc(accounts::Column::AccountId)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_account)
            .collect())
    }

    /// Count library identity rows (SQL `COUNT`, not a full fetch).
    ///
    /// Same cardinality as [`Self::count_accounts`]. Prefer this when the caller
    /// only needs a number for an operator-facing summary.
    ///
    /// A peer writer on the same SQLite file (TRUNCATE journal) can make this
    /// read return `SQLITE_BUSY`. The read is repeated until the lock clears
    /// or the attempt budget is spent.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn count_identities(&self) -> Result<i64> {
        lock_retry::retry_read_lock(|| async {
            let count = accounts::Entity::find()
                .count(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            Ok(count as i64)
        })
        .await
    }

    /// Count account rows (SQL `COUNT`, not a full fetch).
    ///
    /// Uses [`Self::count_identities`], including its wait for a peer SQLite lock.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn count_accounts(&self) -> Result<i64> {
        self.count_identities().await
    }

    /// Every account whose id or nickname (`label`) matches, case-insensitive.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn find_accounts(&self, identifier: &str) -> Result<Vec<AccountRecord>> {
        Ok(self
            .list_accounts()
            .await?
            .into_iter()
            .filter(|a| {
                a.account_id.eq_ignore_ascii_case(identifier)
                    || a.label
                        .as_ref()
                        .is_some_and(|l| l.eq_ignore_ascii_case(identifier))
            })
            .collect())
    }

    /// Resolve one account by id or nickname (`label`), case-insensitive.
    ///
    /// `plugin_key` narrows the match to one plugin. Without it, a needle that
    /// matches accounts of two plugins fails closed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when the needle is ambiguous.
    pub async fn find_account(
        &self,
        identifier: &str,
        plugin_key: Option<&str>,
    ) -> Result<Option<AccountRecord>> {
        let mut rows = self.find_accounts(identifier).await?;
        if let Some(key) = plugin_key {
            rows.retain(|a| a.plugin_key == key);
        }
        match rows.len() {
            0 => Ok(None),
            1 => Ok(rows.pop()),
            _ => Err(ambiguous_account(identifier, &rows)),
        }
    }

    /// Toggle whether an account is included in automatic library scans.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_scan_enabled(
        &self,
        plugin_key: &str,
        account_id: &str,
        scan_enabled: bool,
    ) -> Result<()> {
        let model = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Account, account_id))?;
        let mut am: accounts::ActiveModel = model.into();
        am.scan_enabled = Set(i64::from(scan_enabled));
        am.updated_at = Set(now_str());
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Sets whether scheduled scans include an account that is still
    /// connected, as the person it belongs to asked.
    ///
    /// One batch checks the link, writes the switch and tells open Accounts
    /// pages, so an account unlinked meanwhile is left alone.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - The portal identity the account must be linked to.
    ///
    /// # Returns
    ///
    /// False, with nothing changed, when the account is revoked, gone or not
    /// linked to the identity: its scanning stays off until it is connected
    /// again.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    pub async fn set_connected_scan_enabled(
        &self,
        identity_id: i64,
        plugin_key: &str,
        account_id: &str,
        scan_enabled: bool,
    ) -> Result<bool> {
        let linked = sea_orm::sea_query::Query::select()
            .column(account_links::Column::AccountId)
            .from(account_links::Entity)
            .and_where(account_links::Column::IdentityId.eq(identity_id))
            .and_where(account_links::Column::PluginKey.eq(plugin_key))
            .to_owned();
        let update = accounts::Entity::update_many()
            .col_expr(
                accounts::Column::ScanEnabled,
                sea_orm::sea_query::Expr::value(i64::from(scan_enabled)),
            )
            .col_expr(
                accounts::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_str()),
            )
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .filter(accounts::Column::AccountId.in_subquery(linked))
            .filter(accounts::Column::ConnectionStatus.ne("revoked"));
        let changed = self
            .exec_bumped(update, LiveTopic::Accounts, Bump::Always)
            .await?;
        Ok(changed > 0)
    }

    /// Mark bookstore credentials active again (after reconnect).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn mark_connection_active(&self, plugin_key: &str, account_id: &str) -> Result<()> {
        let model = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Account, account_id))?;
        let mut am: accounts::ActiveModel = model.into();
        am.connection_status = Set(String::from("active"));
        am.scan_enabled = Set(1);
        am.updated_at = Set(now_str());
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Delete all `encrypted_secrets` rows for an account (source auth + Widevine CDM).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_account_secrets(&self, plugin_key: &str, account_id: &str) -> Result<()> {
        crate::secrets::delete_secrets_for_account(&self.db, plugin_key, account_id).await
    }

    /// Mark bookstore credentials revoked, remove the account's holdings
    /// (with `holding_removed` for each), forget its sync token and its
    /// owner's answer about the Widevine device service, without
    /// deleting the account, its flat library rows or acquired files.
    ///
    /// The account no longer reaches the store, so the library no longer
    /// holds its titles through it. A later reconnect starts a full scan
    /// pass (no sync token), which adds the holdings back.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn revoke_credentials(&self, plugin_key: &str, account_id: &str) -> Result<()> {
        let model = accounts::Entity::find()
            .filter(accounts::Column::PluginKey.eq(plugin_key))
            .filter(accounts::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Account, account_id))?;
        let mut am: accounts::ActiveModel = model.into();
        am.scan_enabled = Set(0);
        am.connection_status = Set(String::from("revoked"));
        am.updated_at = Set(now_str());
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        self.forget_cdm_consent(plugin_key, account_id).await?;
        self.bump_live_topic(LiveTopic::Accounts).await?;
        self.remove_account_holdings(plugin_key, account_id, HoldingSelection::All)
            .await?;
        self.reset_scan_state(plugin_key, account_id).await?;
        Ok(())
    }

    /// Create or fetch a portal identity for `(provider, external_user_id)`.
    ///
    /// Ensures a first-party [`UserRecord`] (role `member`) is linked via
    /// `portal_identities.user_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn upsert_portal_identity(
        &self,
        provider: &str,
        external_user_id: &str,
        label: Option<&str>,
    ) -> Result<crate::models::PortalIdentity> {
        let existing = portal_identities::Entity::find()
            .filter(portal_identities::Column::Provider.eq(provider))
            .filter(portal_identities::Column::ExternalUserId.eq(external_user_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if let Some(model) = existing {
            let mut model = model;
            if label.is_some() && model.label.is_none() {
                let mut am: portal_identities::ActiveModel = model.clone().into();
                am.label = Set(label.map(str::to_string));
                model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
            }
            if model.user_id.is_none() {
                model = self.bridge_portal_identity_to_user(model).await?;
            }
            return Ok(map_portal_identity(model));
        }
        let user = self.create_user(UserRole::Member, label, None).await?;
        let am = portal_identities::ActiveModel {
            id: NotSet,
            provider: Set(provider.to_string()),
            external_user_id: Set(external_user_id.to_string()),
            label: Set(label.map(str::to_string)),
            user_id: Set(Some(user.id)),
            created_at: Set(now_str()),
            picture_url: Set(None),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_portal_identity(model))
    }

    /// Create a first-party user.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn create_user(
        &self,
        role: UserRole,
        display_name: Option<&str>,
        password_hash: Option<&str>,
    ) -> Result<UserRecord> {
        self.create_user_with_login(role, display_name, None, password_hash)
            .await
    }

    /// Create a first-party user with optional local login_name and email.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn create_user_with_login(
        &self,
        role: UserRole,
        display_name: Option<&str>,
        login_name: Option<&str>,
        password_hash: Option<&str>,
    ) -> Result<UserRecord> {
        self.create_user_with_profile(role, display_name, login_name, None, password_hash)
            .await
    }

    /// Create a first-party user with login, email, and optional password hash.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn create_user_with_profile(
        &self,
        role: UserRole,
        display_name: Option<&str>,
        login_name: Option<&str>,
        email: Option<&str>,
        password_hash: Option<&str>,
    ) -> Result<UserRecord> {
        let now = now_str();
        let am = users::ActiveModel {
            id: NotSet,
            role: Set(role.as_str().to_string()),
            status: Set(UserStatus::Active.as_str().to_string()),
            display_name: Set(display_name.map(str::to_string)),
            login_name: Set(normalize_login_name(login_name)),
            email: Set(crate::email::normalize_user_email(email)?),
            password_hash: Set(password_hash.map(str::to_string)),
            security_version: Set(0),
            created_at: Set(now.clone()),
            updated_at: Set(now),
            last_seen_at: Set(None),
            avatar_source: Set(None),
            totp_enabled: Set(0),
            email_verified_at: Set(None),
        };
        let id = self
            .insert_bumped(users::Entity::insert(am), LiveTopic::Users)
            .await?;
        self.get_user(id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))
    }

    /// Writes a loaded user's changed columns and bumps the users topic in
    /// one batch, then reads the row back.
    ///
    /// # Errors
    ///
    /// Returns the write or read error, or [`LibraryError::NotFound`] when
    /// the user is gone.
    async fn update_user_bumped(&self, am: users::ActiveModel, id: i64) -> Result<UserRecord> {
        let update = users::Entity::update(am)
            .validate()
            .map_err(LibraryError::Orm)?;
        self.exec_bumped(update, LiveTopic::Users, Bump::Always)
            .await?;
        self.get_user(id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))
    }

    /// Look up a first-party user by id.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user(&self, id: i64) -> Result<Option<UserRecord>> {
        Ok(users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_user))
    }

    /// Look up by local login_name (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user_by_login_name(&self, login_name: &str) -> Result<Option<UserRecord>> {
        let Some(key) = normalize_login_name(Some(login_name)) else {
            return Ok(None);
        };
        Ok(users::Entity::find()
            .filter(users::Column::LoginName.eq(key))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_user))
    }

    /// Look up by email (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user_by_email(&self, email: &str) -> Result<Option<UserRecord>> {
        let Some(key) = crate::email::normalize_email_lookup(Some(email)) else {
            return Ok(None);
        };
        Ok(users::Entity::find()
            .filter(users::Column::Email.eq(key))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_user))
    }

    /// Raw password hash for verification (never expose via API).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user_password_hash(&self, id: i64) -> Result<Option<String>> {
        Ok(users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .and_then(|m| m.password_hash))
    }

    /// List all first-party users (admin tooling).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_users(&self) -> Result<Vec<UserRecord>> {
        Ok(users::Entity::find()
            .order_by_asc(users::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_user)
            .collect())
    }

    /// Presence, listening, and storefront links for administrator user lists.
    ///
    /// `online` means any non-expired portal session. `listening` is the newest
    /// unfinished progress row with `last_listened_at` within
    /// `listening_within` (typical UI window: ~30 minutes). Used by
    /// `GET /api/users`. Session activity (`last_active_at`) comes from
    /// unexpired `portal_sessions.last_used_at`. Durable last-seen lives on
    /// `users.last_seen_at` (survives logout) and is refreshed with session
    /// use at most once per minute.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_user_presence_extras(
        &self,
        listening_within: chrono::Duration,
    ) -> Result<std::collections::HashMap<i64, crate::models::UserPresenceExtras>> {
        use crate::models::{UserIntegrationHint, UserListeningHint, UserPresenceExtras};
        use std::collections::HashMap;

        let now = Utc::now();
        let now_s = now_str();
        let listening_cutoff = now - listening_within;

        let identities = portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.is_not_null())
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;

        let mut identity_to_user: HashMap<i64, i64> = HashMap::new();
        let mut user_identity_ids: HashMap<i64, Vec<i64>> = HashMap::new();
        for identity in &identities {
            let Some(user_id) = identity.user_id else {
                continue;
            };
            identity_to_user.insert(identity.id, user_id);
            user_identity_ids
                .entry(user_id)
                .or_default()
                .push(identity.id);
        }

        let mut out: HashMap<i64, UserPresenceExtras> = HashMap::new();
        for user_id in user_identity_ids.keys() {
            out.insert(
                *user_id,
                UserPresenceExtras {
                    online: false,
                    listening: None,
                    integrations: Vec::new(),
                    last_active_at: None,
                },
            );
        }

        let sessions = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::ExpiresAt.gt(now_s.as_str()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        for session in sessions {
            let Some(user_id) = identity_to_user.get(&session.identity_id).copied() else {
                continue;
            };
            let extras = out.entry(user_id).or_insert_with(|| UserPresenceExtras {
                online: false,
                listening: None,
                integrations: Vec::new(),
                last_active_at: None,
            });
            extras.online = true;
            let active = parse_dt_opt(session.last_used_at.as_deref())
                .or_else(|| parse_dt_opt(Some(session.created_at.as_str())));
            if let Some(at) = active {
                if extras.last_active_at.map(|prev| at > prev).unwrap_or(true) {
                    extras.last_active_at = Some(at);
                }
            }
        }

        let identity_ids: Vec<i64> = identity_to_user.keys().copied().collect();
        if !identity_ids.is_empty() {
            let links = account_links::Entity::find()
                .filter(account_links::Column::IdentityId.is_in(identity_ids.clone()))
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let account_ids: Vec<String> = links.iter().map(|l| l.account_id.clone()).collect();
            let accounts = if account_ids.is_empty() {
                Vec::new()
            } else {
                accounts::Entity::find()
                    .filter(accounts::Column::AccountId.is_in(account_ids))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?
            };
            let label_by_account: HashMap<(String, String), Option<String>> = accounts
                .into_iter()
                .map(|a| ((a.plugin_key, a.account_id), a.label))
                .collect();
            for link in links {
                let Some(user_id) = identity_to_user.get(&link.identity_id).copied() else {
                    continue;
                };
                let extras = out.entry(user_id).or_insert_with(|| UserPresenceExtras {
                    online: false,
                    listening: None,
                    integrations: Vec::new(),
                    last_active_at: None,
                });
                let hint = UserIntegrationHint {
                    source: link.source,
                    account_id: link.account_id.clone(),
                    label: label_by_account
                        .get(&(link.plugin_key.clone(), link.account_id.clone()))
                        .cloned()
                        .flatten(),
                };
                if !extras
                    .integrations
                    .iter()
                    .any(|i| i.source == hint.source && i.account_id == hint.account_id)
                {
                    extras.integrations.push(hint);
                }
            }

            let progress = listening_progress::Entity::find()
                .filter(listening_progress::Column::IdentityId.is_in(identity_ids))
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            // The work each user's latest hint is about.
            let mut listening_work: HashMap<i64, String> = HashMap::new();
            for row in progress {
                if row.is_finished != 0 {
                    continue;
                }
                let Some(identity_id) = row.identity_id else {
                    continue;
                };
                let Some(at) = parse_dt_opt(row.last_listened_at.as_deref()) else {
                    continue;
                };
                if at < listening_cutoff {
                    continue;
                }
                let Some(user_id) = identity_to_user.get(&identity_id).copied() else {
                    continue;
                };
                let extras = out.entry(user_id).or_insert_with(|| UserPresenceExtras {
                    online: false,
                    listening: None,
                    integrations: Vec::new(),
                    last_active_at: None,
                });
                let replace = extras
                    .listening
                    .as_ref()
                    .map(|prev| at > prev.last_listened_at)
                    .unwrap_or(true);
                if replace {
                    extras.listening = Some(UserListeningHint {
                        title: None,
                        provider: row.provider,
                        last_listened_at: at,
                    });
                    listening_work.insert(user_id, row.work_id);
                }
            }
            // The hint's title is its work's, read for every user at once.
            let work_ids: Vec<String> = listening_work
                .values()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let works = self.works_by_ids(&work_ids).await?;
            for (user_id, work_id) in listening_work {
                if let Some(hint) = out.get_mut(&user_id).and_then(|e| e.listening.as_mut()) {
                    hint.title = works.get(&work_id).map(|w| w.title.clone());
                }
            }
        }

        Ok(out)
    }

    /// Delete a first-party user and personal data.
    ///
    /// Removes portal identities, account links, wishlist rows, claim tickets,
    /// sessions, and prefs for the user. Acquired library books are retained.
    /// Refuses to delete the last active owner. Publishes `wishlist_removed`
    /// for each open wish removed with the user, so
    /// Discover stops counting it for everyone else.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_user(&self, id: i64) -> Result<()> {
        let identities: Vec<i64> = self
            .list_portal_identities_for_user(id)
            .await?
            .into_iter()
            .map(|i| i.id)
            .collect();
        let wishes = title_requests::Entity::find()
            .filter(title_requests::Column::IdentityId.is_in(identities))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        // Read whole before the delete: their events name the books.
        let wishes = self.hydrate_requests(wishes).await?;
        if let Some(atomic) = &self.atomic {
            atomic.delete_user(id).await?;
        } else {
            crate::db_atomic::delete_user(&self.db, id).await?;
        }
        // The user's player passwords and cards are swept after the plan,
        // which stays within the smallest adapter's `maxStatements`.
        // Until then they cannot sign in: a card is read through its
        // session row and a password through its user, both deleted.
        self.sweep_ended_player_rows().await?;
        // And the user's recovery codes and pending recovery: each is read
        // only alongside its user's row, which is gone, and user ids are
        // never reused.
        self.drop_recovery_codes_of_deleted_user(id).await?;
        // So are the pieces of a Discover feed stored in pieces: the plan
        // deleted the feed row that named them.
        self.drop_unnamed_feed_parts(&DiscoverSubject::User(id).key())
            .await?;
        // And the generations of their taste and its pieces, for the same
        // reason.
        self.drop_orphan_taste_generations(&DiscoverSubject::User(id).key())
            .await?;
        for wish in wishes {
            self.after_wish_change_of(
                &wish.uuid,
                wish.identity_id,
                Some(WishChange::Removed),
                Some(&wish),
                personal_events::ChangeOrigin::Host,
            )
            .await;
        }
        Ok(())
    }

    /// Deletes a user and related portal rows inside an open transaction; refuses the last owner.
    #[allow(dead_code)]
    pub(crate) async fn delete_user_on<C: ConnectionTrait>(txn: &C, id: i64) -> Result<()> {
        Self::lock_active_owners(txn).await?;
        let model = users::Entity::find_by_id(id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let current = map_user(model);
        if matches!(current.role, UserRole::Owner)
            && matches!(current.status, UserStatus::Active)
            && Self::count_active_owners_on(txn).await? <= 1
        {
            return Err(LibraryError::LastOwner);
        }

        let identities = portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.eq(id))
            .all(txn)
            .await
            .map_err(LibraryError::Orm)?;

        for identity in &identities {
            account_links::Entity::delete_many()
                .filter(account_links::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            title_requests::Entity::delete_many()
                .filter(title_requests::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            claim_tickets::Entity::delete_many()
                .filter(claim_tickets::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            let card_sessions = sea_orm::sea_query::Query::select()
                .column(portal_sessions::Column::Id)
                .from(portal_sessions::Entity)
                .and_where(portal_sessions::Column::IdentityId.eq(identity.id))
                .to_owned();
            crate::entities::player_card_tokens::Entity::delete_many()
                .filter(
                    crate::entities::player_card_tokens::Column::SessionId
                        .in_subquery(card_sessions.clone()),
                )
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            crate::entities::player_cards::Entity::delete_many()
                .filter(crate::entities::player_cards::Column::SessionId.in_subquery(card_sessions))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            portal_sessions::Entity::delete_many()
                .filter(portal_sessions::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            listening_progress::Entity::delete_many()
                .filter(listening_progress::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
            user_preferences::Entity::delete_many()
                .filter(user_preferences::Column::IdentityId.eq(identity.id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
        }

        // Elevated origin must not become a normal Operator session.
        Self::delete_elevated_operator_sessions_for_user_on(txn, id).await?;
        // Impersonation pointer: clear only (session remains a real Operator).
        {
            use sea_orm::sea_query::Expr;
            operator_sessions::Entity::update_many()
                .col_expr(
                    operator_sessions::Column::ImpersonatingUserId,
                    Expr::value(Option::<i64>::None),
                )
                .filter(operator_sessions::Column::ImpersonatingUserId.eq(id))
                .exec(txn)
                .await
                .map_err(LibraryError::Orm)?;
        }

        oidc_refresh_tokens::Entity::delete_many()
            .filter(oidc_refresh_tokens::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        oidc_auth_codes::Entity::delete_many()
            .filter(oidc_auth_codes::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        webauthn_credentials::Entity::delete_many()
            .filter(webauthn_credentials::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        webauthn_challenges::Entity::delete_many()
            .filter(webauthn_challenges::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        // Their second factor, and the tokens of their patron links.
        encrypted_secrets::Entity::delete_many()
            .filter(
                encrypted_secrets::Column::Kind
                    .is_in([crate::secret_kind::TOTP, crate::secret_kind::PATRON_CARD]),
            )
            .filter(encrypted_secrets::Column::AccountType.eq(crate::secret_account_type::USER))
            .filter(encrypted_secrets::Column::AccountId.eq(id.to_string()))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        oidc_rp_states::Entity::delete_many()
            .filter(oidc_rp_states::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::user_title_state::Entity::delete_many()
            .filter(crate::entities::user_title_state::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::user_work_tags::Entity::delete_many()
            .filter(crate::entities::user_work_tags::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::playback_queue::Entity::delete_many()
            .filter(crate::entities::playback_queue::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::playback_furthest::Entity::delete_many()
            .filter(crate::entities::playback_furthest::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::edition_progress::Entity::delete_many()
            .filter(crate::entities::edition_progress::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::playback_sessions::Entity::delete_many()
            .filter(crate::entities::playback_sessions::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::listening_slots::Entity::delete_many()
            .filter(crate::entities::listening_slots::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::listening_settings::Entity::delete_many()
            .filter(crate::entities::listening_settings::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::bookmarks::Entity::delete_many()
            .filter(crate::entities::bookmarks::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::player_passwords::Entity::delete_many()
            .filter(crate::entities::player_passwords::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;

        portal_identities::Entity::delete_many()
            .filter(portal_identities::Column::UserId.eq(id))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;

        user_preferences::Entity::delete_many()
            .filter(user_preferences::Column::SubjectKey.eq(user_prefs_key(id)))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        // What they said about their taste is theirs, and goes with them.
        crate::entities::discover_taste_axis_choices::Entity::delete_many()
            .filter(
                crate::entities::discover_taste_axis_choices::Column::SubjectKey
                    .eq(user_prefs_key(id)),
            )
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::discover_taste_exclusions::Entity::delete_many()
            .filter(
                crate::entities::discover_taste_exclusions::Column::SubjectKey
                    .eq(user_prefs_key(id)),
            )
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        crate::entities::discover_taste_settings::Entity::delete_many()
            .filter(
                crate::entities::discover_taste_settings::Column::SubjectKey.eq(user_prefs_key(id)),
            )
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;

        users::Entity::delete_by_id(id)
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Set user status (`active` / `disabled`).
    ///
    /// Refuses to disable the last active owner.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_user_status(&self, id: i64, status: UserStatus) -> Result<UserRecord> {
        if let Some(atomic) = &self.atomic {
            return atomic.set_user_status(id, status).await;
        }
        crate::db_atomic::set_user_status(&self.db, id, status).await
    }

    /// Sets user status inside an open transaction; disabling the last owner fails.
    #[allow(dead_code)]
    pub(crate) async fn set_user_status_on<C: ConnectionTrait>(
        txn: &C,
        id: i64,
        status: UserStatus,
    ) -> Result<UserRecord> {
        Self::lock_active_owners(txn).await?;
        let model = users::Entity::find_by_id(id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let current = map_user(model.clone());
        if matches!(status, UserStatus::Disabled)
            && matches!(current.role, UserRole::Owner)
            && matches!(current.status, UserStatus::Active)
            && Self::count_active_owners_on(txn).await? <= 1
        {
            return Err(LibraryError::LastOwner);
        }
        let mut am: users::ActiveModel = model.into();
        am.status = Set(status.as_str().to_string());
        am.updated_at = Set(now_str());
        let model = am.update(txn).await.map_err(LibraryError::Orm)?;
        if matches!(status, UserStatus::Disabled) {
            Self::delete_elevated_operator_sessions_for_user_on(txn, id).await?;
        }
        Ok(map_user(model))
    }

    /// Set display name (does not bump security_version).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_user_display_name(
        &self,
        id: i64,
        display_name: Option<&str>,
    ) -> Result<UserRecord> {
        let model = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let mut am: users::ActiveModel = model.into();
        am.display_name = Set(display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string));
        am.updated_at = Set(now_str());
        self.update_user_bumped(am, id).await
    }

    /// Set or clear Argon2id password hash; bumps `security_version`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_user_password_hash(
        &self,
        id: i64,
        password_hash: Option<&str>,
    ) -> Result<UserRecord> {
        if let Some(atomic) = &self.atomic {
            return atomic.set_user_password_hash(id, password_hash).await;
        }
        crate::db_atomic::set_user_password_hash(&self.db, id, password_hash).await
    }

    /// Sets or clears the Argon2id password hash inside an open transaction and bumps `security_version`.
    #[allow(dead_code)]
    pub(crate) async fn set_user_password_hash_on<C: ConnectionTrait>(
        txn: &C,
        id: i64,
        password_hash: Option<&str>,
    ) -> Result<UserRecord> {
        let model = users::Entity::find_by_id(id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let next_sv = model.security_version.saturating_add(1);
        let mut am: users::ActiveModel = model.into();
        am.password_hash = Set(password_hash.map(str::to_string));
        am.security_version = Set(next_sv);
        am.updated_at = Set(now_str());
        let model = am.update(txn).await.map_err(LibraryError::Orm)?;
        Self::delete_elevated_operator_sessions_for_user_on(txn, id).await?;
        Ok(map_user(model))
    }

    /// Set login_name (unique); does not bump security_version.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_user_login_name(
        &self,
        id: i64,
        login_name: Option<&str>,
    ) -> Result<UserRecord> {
        let model = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let mut am: users::ActiveModel = model.into();
        am.login_name = Set(normalize_login_name(login_name));
        am.updated_at = Set(now_str());
        self.update_user_bumped(am, id).await
    }

    /// Set contact email (unique when set); does not bump security_version.
    ///
    /// A different address is no longer verified, and the old address's
    /// pending verification link stops working. The same address writes
    /// nothing, so it keeps its verification.
    ///
    /// The write applies only while the stored address is still the one
    /// read here, so a stale request cannot pair an address with a
    /// verification issued for another.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Conflict`] when the address changed since it was
    /// read (the caller reloads and retries); another error when the
    /// address is invalid, already used, or the write fails.
    pub async fn set_user_email(&self, id: i64, email: Option<&str>) -> Result<UserRecord> {
        use sea_orm::sea_query::Expr;
        let model = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let email = crate::email::normalize_user_email(email)?;
        if model.email == email {
            return Ok(map_user(model));
        }
        let update = users::Entity::update_many()
            .col_expr(users::Column::Email, Expr::value(email))
            .col_expr(
                users::Column::EmailVerifiedAt,
                Expr::value(Option::<String>::None),
            )
            .col_expr(users::Column::UpdatedAt, Expr::value(now_str()))
            .filter(users::Column::Id.eq(id));
        let update = match model.email {
            Some(read) => update.filter(users::Column::Email.eq(read)),
            None => update.filter(users::Column::Email.is_null()),
        };
        if self
            .exec_bumped(update, LiveTopic::Users, Bump::Always)
            .await?
            == 0
        {
            return Err(LibraryError::Conflict(
                "the email address changed meanwhile; reload and try again".into(),
            ));
        }
        self.get_user(id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))
    }

    /// Set the user's picture source (`monogram` / `gravatar` / `upload` / `sso:{id}` / auto).
    ///
    /// `None` or empty stores auto-resolve (upload, then last-used SSO, then Gravatar).
    ///
    /// # Errors
    ///
    /// Returns an error when the user is missing or the write fails.
    pub async fn set_user_avatar_source(
        &self,
        id: i64,
        source: Option<&str>,
    ) -> Result<UserRecord> {
        let model = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let mut am: users::ActiveModel = model.into();
        am.avatar_source = Set(source
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string));
        am.updated_at = Set(now_str());
        self.update_user_bumped(am, id).await
    }

    /// Store or clear the HTTPS picture URL on a portal identity.
    ///
    /// Missing identities are ignored so callers can run this after a failed
    /// lookup without an extra round-trip.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    pub async fn set_portal_identity_picture(
        &self,
        provider: &str,
        external_user_id: &str,
        picture_url: Option<&str>,
    ) -> Result<()> {
        let Some(existing) = self.get_portal_identity(provider, external_user_id).await? else {
            return Ok(());
        };
        let next = picture_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if existing.picture_url == next {
            return Ok(());
        }
        let model = portal_identities::Entity::find_by_id(existing.id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::missing(EntityKind::PortalIdentity))?;
        let mut am: portal_identities::ActiveModel = model.into();
        am.picture_url = Set(next);
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// IdP pictures linked to `user_id`, with last portal-session activity.
    ///
    /// Identities without a `picture_url` are omitted. `last_used_at` is the
    /// latest session `last_used_at` or `created_at` for that identity.
    ///
    /// # Errors
    ///
    /// Returns an error when the query fails.
    pub async fn list_user_sso_pictures(
        &self,
        user_id: i64,
    ) -> Result<Vec<crate::models::UserSsoPicture>> {
        let identities = portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.eq(user_id))
            .order_by_asc(portal_identities::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let mut out = Vec::new();
        for model in identities {
            let Some(picture_url) = model
                .picture_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
            else {
                continue;
            };
            let sessions = portal_sessions::Entity::find()
                .filter(portal_sessions::Column::IdentityId.eq(model.id))
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let last_used_at = sessions
                .iter()
                .filter_map(|s| s.last_used_at.as_deref().or(Some(s.created_at.as_str())))
                .max()
                .map(parse_dt);
            out.push(crate::models::UserSsoPicture {
                identity_id: model.id,
                provider: model.provider,
                picture_url,
                last_used_at,
            });
        }
        Ok(out)
    }

    /// Delete all portal sessions for identities linked to `user_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_sessions_for_user(&self, user_id: i64) -> Result<u64> {
        let identities = portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.eq(user_id))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let mut total = 0u64;
        for identity in identities {
            let result = portal_sessions::Entity::delete_many()
                .filter(portal_sessions::Column::IdentityId.eq(identity.id))
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            total = total.saturating_add(result.rows_affected);
        }
        Ok(total)
    }

    /// Insert a user invite (store hash only).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_user_invite(
        &self,
        token_hash: &str,
        role: UserRole,
        login_name: Option<&str>,
        display_name: Option<&str>,
        expires_at: chrono::DateTime<Utc>,
        created_by: &str,
    ) -> Result<crate::models::UserInviteRecord> {
        let am = user_invites::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            role: Set(role.as_str().to_string()),
            login_name: Set(normalize_login_name(login_name)),
            display_name: Set(display_name.map(str::to_string)),
            expires_at: Set(expires_at.to_rfc3339()),
            redeemed_at: Set(None),
            created_by: Set(created_by.to_string()),
            created_at: Set(now_str()),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_user_invite(model))
    }

    /// Atomically redeem a user invite.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn redeem_user_invite(
        &self,
        token_hash: &str,
    ) -> Result<crate::models::UserInviteRecord> {
        use sea_orm::sea_query::Expr;

        let now = now_str();
        let result = user_invites::Entity::update_many()
            .col_expr(user_invites::Column::RedeemedAt, Expr::value(now.clone()))
            .filter(user_invites::Column::TokenHash.eq(token_hash))
            .filter(user_invites::Column::RedeemedAt.is_null())
            .filter(user_invites::Column::ExpiresAt.gt(now))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if result.rows_affected != 1 {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "invite invalid, expired, or already redeemed"
            )));
        }
        let model = user_invites::Entity::find()
            .filter(user_invites::Column::TokenHash.eq(token_hash))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::Other(anyhow::anyhow!("invite missing after redeem")))?;
        Ok(map_user_invite(model))
    }

    /// Set user role (`owner` / `administrator` / `member`).
    ///
    /// Refuses to demote the last active owner.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_user_role(&self, id: i64, role: UserRole) -> Result<UserRecord> {
        let user = match &self.atomic {
            Some(atomic) => atomic.set_user_role(id, role).await?,
            None => crate::db_atomic::set_user_role(&self.db, id, role).await?,
        };
        // A role decides whether a scope applies at all, so a change is a
        // visibility change: a taste or feed built under the earlier role
        // reads as stale and is not shown. The counter moves after the
        // role is stored; a taste published in between was built under
        // the earlier role and reads as stale from here on.
        self.bump_taste_inputs(taste_inputs::TasteInputKey::Scope)
            .await?;
        // The user's open Discover page reloads under the new role.
        self.bump_live_topic(crate::store_support::LiveTopic::Discover)
            .await?;
        Ok(user)
    }

    /// Sets user role inside an open transaction; demoting the last active owner fails.
    #[allow(dead_code)]
    pub(crate) async fn set_user_role_on<C: ConnectionTrait>(
        txn: &C,
        id: i64,
        role: UserRole,
    ) -> Result<UserRecord> {
        Self::lock_active_owners(txn).await?;
        let model = users::Entity::find_by_id(id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, id))?;
        let current = map_user(model.clone());
        if !matches!(role, UserRole::Owner)
            && matches!(current.role, UserRole::Owner)
            && matches!(current.status, UserStatus::Active)
            && Self::count_active_owners_on(txn).await? <= 1
        {
            return Err(LibraryError::LastOwner);
        }
        let role_changed = current.role != role;
        let mut am: users::ActiveModel = model.into();
        am.role = Set(role.as_str().to_string());
        am.updated_at = Set(now_str());
        let model = am.update(txn).await.map_err(LibraryError::Orm)?;
        if role_changed {
            Self::delete_elevated_operator_sessions_for_user_on(txn, id).await?;
        }
        Ok(map_user(model))
    }

    /// Count administrators (includes disabled).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_administrators(&self) -> Result<u64> {
        users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Administrator.as_str()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Count administrators with status `active`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_active_administrators(&self) -> Result<u64> {
        users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Administrator.as_str()))
            .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Count owners (includes disabled) — bootstrap / inventory.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_owners(&self) -> Result<u64> {
        users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Owner.as_str()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Count owners with status `active` (last-owner demote/disable/delete guard).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_active_owners(&self) -> Result<u64> {
        users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Owner.as_str()))
            .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Backfill `portal_identities.user_id` and remap prefs `portal:{id}` → `user:{id}`.
    ///
    /// Safe to call repeatedly after migrations. Does not link CLI-created store
    /// accounts that have no `account_links` (avoids widening access).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn ensure_users_bridged(&self) -> Result<usize> {
        let orphans = portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.is_null())
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let mut bridged = 0usize;
        for model in orphans {
            self.bridge_portal_identity_to_user(model).await?;
            bridged += 1;
        }
        // Remap legacy portal prefs keys when identity already has a user.
        let prefs = user_preferences::Entity::find()
            .filter(user_preferences::Column::SubjectKey.like("portal:%"))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        for pref in prefs {
            let Some(identity_id) = pref.identity_id else {
                continue;
            };
            let Some(identity) = portal_identities::Entity::find_by_id(identity_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            let Some(user_id) = identity.user_id else {
                continue;
            };
            let new_key = crate::models::user_prefs_key(user_id);
            if pref.subject_key == new_key {
                continue;
            }
            // Skip if target key already exists.
            if user_preferences::Entity::find()
                .filter(user_preferences::Column::SubjectKey.eq(&new_key))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .is_some()
            {
                continue;
            }
            let mut am: user_preferences::ActiveModel = pref.into();
            am.subject_key = Set(new_key);
            am.update(&self.db).await.map_err(LibraryError::Orm)?;
        }
        Ok(bridged)
    }

    /// Creates a member user and attaches it when the portal identity has no `user_id` yet.
    async fn bridge_portal_identity_to_user(
        &self,
        model: portal_identities::Model,
    ) -> Result<portal_identities::Model> {
        if model.user_id.is_some() {
            return Ok(model);
        }
        let user = self
            .create_user(UserRole::Member, model.label.as_deref(), None)
            .await?;
        let mut am: portal_identities::ActiveModel = model.into();
        am.user_id = Set(Some(user.id));
        am.update(&self.db).await.map_err(LibraryError::Orm)
    }

    /// Ensure a `local` portal identity exists for a first-party user.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn ensure_local_portal_identity(
        &self,
        user_id: i64,
        label: Option<&str>,
    ) -> Result<crate::models::PortalIdentity> {
        let external = format!("user:{user_id}");
        if let Some(existing) = self.get_portal_identity("local", &external).await? {
            return Ok(existing);
        }
        let am = portal_identities::ActiveModel {
            id: NotSet,
            provider: Set(String::from("local")),
            external_user_id: Set(external),
            label: Set(label.map(str::to_string)),
            user_id: Set(Some(user_id)),
            created_at: Set(now_str()),
            picture_url: Set(None),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_portal_identity(model))
    }

    /// Loads a portal identity by primary key, if present.
    ///
    /// # Arguments
    ///
    /// * `provider` - External provider id.
    /// * `external_user_id` - User id at the external provider.
    ///
    /// # Returns
    ///
    /// `Result<Option<crate::models::PortalIdentity>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_portal_identity(
        &self,
        provider: &str,
        external_user_id: &str,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        Ok(portal_identities::Entity::find()
            .filter(portal_identities::Column::Provider.eq(provider))
            .filter(portal_identities::Column::ExternalUserId.eq(external_user_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_portal_identity))
    }

    /// Look up portal identity by row id.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_portal_identity_by_id(
        &self,
        id: i64,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        Ok(portal_identities::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_portal_identity))
    }

    /// Loads portal identities keyed by id (missing ids are omitted).
    ///
    /// # Arguments
    ///
    /// * `ids` - Portal identity primary keys to fetch.
    ///
    /// # Errors
    ///
    /// Returns an error when the query fails.
    async fn portal_identities_by_ids(
        &self,
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, PortalIdentity>> {
        let mut unique = ids.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let rows = library_model::find_chunked_by(self, &unique, 1, |part| {
            portal_identities::Entity::find()
                .filter(portal_identities::Column::Id.is_in(part.iter().copied()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|m| {
                let mapped = map_portal_identity(m);
                (mapped.id, mapped)
            })
            .collect())
    }

    /// Loads first-party users keyed by id (missing ids are omitted).
    ///
    /// # Arguments
    ///
    /// * `ids` - First-party user primary keys to fetch.
    ///
    /// # Errors
    ///
    /// Returns an error when the query fails.
    async fn users_by_ids(
        &self,
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, UserRecord>> {
        let mut unique = ids.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let rows = library_model::find_chunked_by(self, &unique, 1, |part| {
            users::Entity::find().filter(users::Column::Id.is_in(part.iter().copied()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|m| {
                let mapped = map_user(m);
                (mapped.id, mapped)
            })
            .collect())
    }

    /// Insert a claim ticket (store only the hash).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_claim_ticket(
        &self,
        token_hash: &str,
        identity_id: Option<i64>,
        expires_at: chrono::DateTime<Utc>,
        created_by: &str,
    ) -> Result<crate::models::ClaimTicketRecord> {
        let am = claim_tickets::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            identity_id: Set(identity_id),
            expires_at: Set(expires_at.to_rfc3339()),
            redeemed_at: Set(None),
            created_by: Set(created_by.to_string()),
            created_at: Set(now_str()),
            emailed_to: Set(None),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_claim_ticket(model))
    }

    /// Loads a claim ticket row by its token hash, if present.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex digest of the opaque token.
    ///
    /// # Returns
    ///
    /// `Result<Option<crate::models::ClaimTicketRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_claim_ticket_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<crate::models::ClaimTicketRecord>> {
        Ok(claim_tickets::Entity::find()
            .filter(claim_tickets::Column::TokenHash.eq(token_hash))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_claim_ticket))
    }

    /// List unredeemed, unexpired claim tickets (newest first).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_open_claim_tickets(&self) -> Result<Vec<crate::models::ClaimTicketRecord>> {
        let now = now_str();
        Ok(claim_tickets::Entity::find()
            .filter(claim_tickets::Column::RedeemedAt.is_null())
            .filter(claim_tickets::Column::ExpiresAt.gt(now))
            .order_by_desc(claim_tickets::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_claim_ticket)
            .collect())
    }

    /// Atomically mark a claim ticket redeemed.
    ///
    /// Uses a single `UPDATE … WHERE redeemed_at IS NULL AND expires_at > now` so
    /// concurrent redeemers cannot both succeed.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn redeem_claim_ticket(
        &self,
        token_hash: &str,
    ) -> Result<crate::models::ClaimTicketRecord> {
        use sea_orm::sea_query::Expr;

        let now = now_str();
        let result = claim_tickets::Entity::update_many()
            .col_expr(claim_tickets::Column::RedeemedAt, Expr::value(now.clone()))
            .filter(claim_tickets::Column::TokenHash.eq(token_hash))
            .filter(claim_tickets::Column::RedeemedAt.is_null())
            .filter(claim_tickets::Column::ExpiresAt.gt(now))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if result.rows_affected != 1 {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "claim ticket invalid, expired, or already redeemed"
            )));
        }
        self.get_claim_ticket_by_hash(token_hash)
            .await?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!("claim ticket missing after atomic redeem"))
            })
    }

    /// Consume a claim ticket, optionally set an unset local password, and mint
    /// a portal session in one transaction.
    ///
    /// `new_password_hash` is assigned only while the ticket-bound local user
    /// still has no password. A failed consume rolls back password and session
    /// writes. Missing password for an unset local user aborts without consuming
    /// the ticket.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex digest of the claim ticket.
    /// * `session_hash` - SHA-256 hex digest of the new portal session token.
    /// * `expires_at` - RFC 3339 expiry for the minted session.
    /// * `client` - Optional client metadata stored on the session row.
    /// * `new_password_hash` - Argon2id hash to set when the local user has none.
    /// * `password_fingerprint` - Stable HMAC of the plaintext password for
    ///   atomic-execute idempotency; ignored by the mutation SQL.
    ///
    /// # Returns
    ///
    /// The portal identity bound to the consumed ticket.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the ticket is invalid/consumed, a required
    /// invite password is missing, or the database operation fails.
    pub async fn redeem_claim_ticket_to_session(
        &self,
        token_hash: &str,
        session_hash: &str,
        expires_at: chrono::DateTime<Utc>,
        client: Option<&crate::SessionClientInfo>,
        new_password_hash: Option<&str>,
        password_fingerprint: Option<&str>,
    ) -> Result<crate::models::PortalIdentity> {
        if let Some(atomic) = &self.atomic {
            return atomic
                .redeem_claim_ticket_to_session(
                    token_hash,
                    session_hash,
                    expires_at,
                    client,
                    new_password_hash,
                    password_fingerprint,
                )
                .await;
        }
        crate::db_atomic::redeem_claim_ticket_to_session(
            &self.db,
            token_hash,
            session_hash,
            expires_at,
            client,
            new_password_hash,
            password_fingerprint,
        )
        .await
    }

    /// Consumes an unredeemed, unexpired claim ticket and mints a portal session in one transaction.
    #[allow(dead_code)]
    pub(crate) async fn redeem_claim_ticket_to_session_on<C: ConnectionTrait>(
        txn: &C,
        token_hash: &str,
        session_hash: &str,
        expires_at: chrono::DateTime<Utc>,
        client: Option<&crate::SessionClientInfo>,
        new_password_hash: Option<&str>,
    ) -> Result<crate::models::PortalIdentity> {
        use sea_orm::sea_query::Expr;

        let now = now_str();
        let consumed = claim_tickets::Entity::update_many()
            .col_expr(claim_tickets::Column::RedeemedAt, Expr::value(now.clone()))
            .filter(claim_tickets::Column::TokenHash.eq(token_hash))
            .filter(claim_tickets::Column::RedeemedAt.is_null())
            .filter(claim_tickets::Column::ExpiresAt.gt(now.clone()))
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        if consumed.rows_affected != 1 {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "claim ticket invalid, expired, or already redeemed"
            )));
        }
        let ticket = claim_tickets::Entity::find()
            .filter(claim_tickets::Column::TokenHash.eq(token_hash))
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!("claim ticket missing after atomic redeem"))
            })?;
        let identity_id = ticket.identity_id.ok_or_else(|| {
            LibraryError::Other(anyhow::anyhow!("claim ticket is not bound to an identity"))
        })?;
        let identity_model = portal_identities::Entity::find_by_id(identity_id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!("portal identity missing for claim ticket"))
            })?;
        let identity = map_portal_identity(identity_model);
        if identity.provider == "local" {
            if let Some(user_id) = identity.user_id {
                let user = users::Entity::find_by_id(user_id)
                    .one(txn)
                    .await
                    .map_err(LibraryError::Orm)?
                    .ok_or_else(|| LibraryError::not_found(EntityKind::User, user_id))?;
                if user.password_hash.is_none() {
                    let Some(hash) = new_password_hash else {
                        return Err(LibraryError::Other(anyhow::anyhow!(
                            "password required — set a password to finish claim login"
                        )));
                    };
                    let next_sv = user.security_version.saturating_add(1);
                    let mut am: users::ActiveModel = user.into();
                    am.password_hash = Set(Some(hash.to_string()));
                    am.security_version = Set(next_sv);
                    am.updated_at = Set(now_str());
                    am.update(txn).await.map_err(LibraryError::Orm)?;
                    Self::delete_elevated_operator_sessions_for_user_on(txn, user_id).await?;
                }
            }
        }
        let session_now = now_str();
        let session = portal_sessions::ActiveModel {
            id: NotSet,
            token_hash: Set(session_hash.to_string()),
            identity_id: Set(identity.id),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(session_now.clone()),
            last_used_at: Set(Some(session_now.clone())),
            user_agent: Set(client.and_then(|c| c.user_agent.clone())),
            device_type: Set(client.map(|c| c.device_type.clone())),
            client_label: Set(client.map(|c| c.client_label.clone())),
            kind: Set(crate::models::PortalSessionKind::Browser
                .as_str()
                .to_string()),
        };
        session.insert(txn).await.map_err(LibraryError::Orm)?;
        if let Some(user_id) = identity.user_id {
            Self::set_user_last_seen_on(txn, user_id, &session_now).await?;
        }
        Ok(identity)
    }

    /// Create a portal session (hash only).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_portal_session(
        &self,
        token_hash: &str,
        identity_id: i64,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        self.insert_portal_session_with_client(token_hash, identity_id, expires_at, None)
            .await
    }

    /// Create a portal session with optional client metadata.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_portal_session_with_client(
        &self,
        token_hash: &str,
        identity_id: i64,
        expires_at: chrono::DateTime<Utc>,
        client: Option<&crate::SessionClientInfo>,
    ) -> Result<()> {
        let now = now_str();
        let am = portal_sessions::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            identity_id: Set(identity_id),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now.clone()),
            last_used_at: Set(Some(now.clone())),
            user_agent: Set(client.and_then(|c| c.user_agent.clone())),
            device_type: Set(client.map(|c| c.device_type.clone())),
            client_label: Set(client.map(|c| c.client_label.clone())),
            kind: Set(crate::models::PortalSessionKind::Browser
                .as_str()
                .to_string()),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Self::set_last_seen_for_identity_on(&self.db, identity_id, &now).await?;
        Ok(())
    }

    /// Creates a clerk sign-in session: a token a clerk presents
    /// as `Authorization: Bookclerk-Clerk`, never as a cookie.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex of the token (the token is never stored).
    /// * `identity_id` - The user's portal identity.
    /// * `expires_at` - First expiry; each use moves it forward
    ///   ([`Self::get_clerk_session_identity`]).
    /// * `label` - The name the clerk gave itself, shown in the
    ///   user's session list.
    /// * `scope` - What the person approved: a library card
    ///   (`clerk` session) or a patron link (`person_sync` session).
    ///
    /// # Returns
    ///
    /// The new session's row id.
    ///
    /// # Errors
    ///
    /// Returns an error when the insert fails.
    pub async fn insert_clerk_session(
        &self,
        token_hash: &str,
        identity_id: i64,
        expires_at: chrono::DateTime<Utc>,
        label: &str,
        scope: bookclerk_node_proto::ClerkScope,
    ) -> Result<i64> {
        let now = now_str();
        let kind = card_session_kind(scope);
        let am = portal_sessions::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            identity_id: Set(identity_id),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now.clone()),
            last_used_at: Set(Some(now.clone())),
            user_agent: Set(None),
            device_type: Set(Some(String::from("clerk"))),
            client_label: Set(Some(label.to_string())),
            kind: Set(kind.as_str().to_string()),
        };
        let row = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Self::set_last_seen_for_identity_on(&self.db, identity_id, &now).await?;
        Ok(row.id)
    }

    /// Deletes a clerk sign-in session (a library card or a patron link)
    /// by token hash: the clerk signing itself out. A browser session with
    /// that hash is left alone.
    ///
    /// # Errors
    ///
    /// Returns an error when the delete fails.
    pub async fn delete_clerk_session(&self, token_hash: &str) -> Result<bool> {
        let result = portal_sessions::Entity::delete_many()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .filter(portal_sessions::Column::Kind.is_in([
                crate::models::PortalSessionKind::Clerk.as_str(),
                crate::models::PortalSessionKind::PersonSync.as_str(),
            ]))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// Delete a portal session by token hash (logout / revoke).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_session(&self, token_hash: &str) -> Result<bool> {
        let result = portal_sessions::Entity::delete_many()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// List portal sessions for an identity (id, created_at, expires_at).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_portal_sessions_for_identity(
        &self,
        identity_id: i64,
    ) -> Result<Vec<(i64, String, String)>> {
        Ok(self
            .list_portal_session_records_for_identity(identity_id)
            .await?
            .into_iter()
            .map(|r| (r.id, r.created_at, r.expires_at))
            .collect())
    }

    /// List portal sessions with client metadata for session management UIs.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_portal_session_records_for_identity(
        &self,
        identity_id: i64,
    ) -> Result<Vec<crate::models::PortalSessionRecord>> {
        let now = now_str();
        Ok(portal_sessions::Entity::find()
            .filter(portal_sessions::Column::IdentityId.eq(identity_id))
            .filter(portal_sessions::Column::ExpiresAt.gt(now))
            .order_by_desc(portal_sessions::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(|r| {
                // The column's CHECK admits only known kinds.
                let kind = crate::models::PortalSessionKind::parse(&r.kind)?;
                Some(crate::models::PortalSessionRecord {
                    id: r.id,
                    token_hash: r.token_hash,
                    created_at: r.created_at,
                    expires_at: r.expires_at,
                    last_used_at: r.last_used_at,
                    user_agent: r.user_agent,
                    device_type: r.device_type,
                    client_label: r.client_label,
                    kind,
                })
            })
            .collect())
    }

    /// Delete a portal session by id only if it belongs to `identity_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_session_by_id_for_identity(
        &self,
        id: i64,
        identity_id: i64,
    ) -> Result<bool> {
        let result = portal_sessions::Entity::delete_many()
            .filter(portal_sessions::Column::Id.eq(id))
            .filter(portal_sessions::Column::IdentityId.eq(identity_id))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// Count account_links referencing `account_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_account_links_for_account(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<u64> {
        account_links::Entity::find()
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Resolve a valid browser (cookie) session to its identity.
    ///
    /// Refreshes `portal_sessions.last_used_at` and `users.last_seen_at` at most
    /// once per minute so administrator presence can tell active from idle
    /// without a write on every request. `last_seen_at` is kept after logout.
    /// A library card is not a browser session and resolves to
    /// nothing here.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_portal_session_identity(
        &self,
        token_hash: &str,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        self.session_identity(token_hash, crate::models::PortalSessionKind::Browser, None)
            .await
    }

    /// Resolve a valid clerk sign-in session to its identity.
    ///
    /// Like [`Self::get_portal_session_identity`], but only for a `client`
    /// session, and each touch (at most once a minute) also moves its expiry
    /// to `idle` from now, so a client in use stays signed in and one left
    /// unused for `idle` is signed out.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_clerk_session_identity(
        &self,
        token_hash: &str,
        idle: chrono::Duration,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        self.session_identity(
            token_hash,
            crate::models::PortalSessionKind::Clerk,
            Some(idle),
        )
        .await
    }

    /// Resolves a live patron link session (`person_sync`) to its
    /// identity, sliding its expiry as [`Self::get_clerk_session_identity`]
    /// does for a library card. Only the clerk socket takes a patron link;
    /// every other route a card may use resolves with
    /// [`Self::get_clerk_session_identity`], which never answers one.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex of the token.
    /// * `idle` - How long the session stays signed in from this use.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the touch fails.
    pub async fn get_person_sync_session_identity(
        &self,
        token_hash: &str,
        idle: chrono::Duration,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        self.session_identity(
            token_hash,
            crate::models::PortalSessionKind::PersonSync,
            Some(idle),
        )
        .await
    }

    /// The person a library card is signed in as right now, read without
    /// touching the session: a `clerk` session with that token hash that
    /// has not expired, whose identity names a user who exists and is not
    /// disabled.
    ///
    /// A copy download asks this on every request
    /// (`bookclerk_control_plane::authorize_copy`); it does not keep the
    /// card signed in, which only the card's own use does
    /// ([`Self::get_clerk_session_identity`]).
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex of the card's token.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn clerk_session_person(&self, token_hash: &str) -> Result<Option<i64>> {
        let Some(session) = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .filter(
                portal_sessions::Column::Kind.eq(crate::models::PortalSessionKind::Clerk.as_str()),
            )
            .filter(portal_sessions::Column::ExpiresAt.gt(now_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let Some(user_id) = self
            .get_portal_identity_by_id(session.identity_id)
            .await?
            .and_then(|identity| identity.user_id)
        else {
            return Ok(None);
        };
        Ok(self
            .get_user(user_id)
            .await?
            .filter(|user| !matches!(user.status, crate::models::UserStatus::Disabled))
            .map(|_| user_id))
    }

    /// Resolves a live session of one kind, touching it at most once a
    /// minute and, with `slide`, moving its expiry to `slide` from now.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the touch fails.
    async fn session_identity(
        &self,
        token_hash: &str,
        kind: crate::models::PortalSessionKind,
        slide: Option<chrono::Duration>,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        let now = now_str();
        let Some(session) = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .filter(portal_sessions::Column::Kind.eq(kind.as_str()))
            .filter(portal_sessions::Column::ExpiresAt.gt(&now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        self.touch_session_identity(session, slide).await
    }

    /// The identity of a live session row, touching the row at most once a
    /// minute and, with `slide`, moving its expiry to `slide` from now.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the touch fails.
    pub(crate) async fn touch_session_identity(
        &self,
        session: portal_sessions::Model,
        slide: Option<chrono::Duration>,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        let now = now_str();
        let identity_id = session.identity_id;
        let should_touch = match parse_dt_opt(session.last_used_at.as_deref()) {
            None => true,
            Some(at) => Utc::now() - at >= PORTAL_SESSION_LAST_USED_MIN_INTERVAL,
        };
        if should_touch {
            let mut am: portal_sessions::ActiveModel = session.into();
            am.last_used_at = Set(Some(now.clone()));
            if let Some(idle) = slide {
                am.expires_at = Set((Utc::now() + idle).to_rfc3339());
            }
            am.update(&self.db).await.map_err(LibraryError::Orm)?;
        }
        let identity = self.get_portal_identity_by_id(identity_id).await?;
        if should_touch {
            if let Some(user_id) = identity.as_ref().and_then(|row| row.user_id) {
                Self::set_user_last_seen_on(&self.db, user_id, &now).await?;
            }
        }
        Ok(identity)
    }

    /// Writes `users.last_seen_at` for the user bound to a portal identity.
    ///
    /// # Errors
    ///
    /// Returns an error when the identity or user update fails.
    async fn set_last_seen_for_identity_on<C: ConnectionTrait>(
        txn: &C,
        identity_id: i64,
        at: &str,
    ) -> Result<()> {
        let Some(identity) = portal_identities::Entity::find_by_id(identity_id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(());
        };
        let Some(user_id) = identity.user_id else {
            return Ok(());
        };
        Self::set_user_last_seen_on(txn, user_id, at).await
    }

    /// Persists durable last-seen without bumping `users.updated_at`.
    ///
    /// # Errors
    ///
    /// Returns an error when the user lookup or update fails.
    async fn set_user_last_seen_on<C: ConnectionTrait>(
        txn: &C,
        user_id: i64,
        at: &str,
    ) -> Result<()> {
        let Some(model) = users::Entity::find_by_id(user_id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(());
        };
        let mut am: users::ActiveModel = model.into();
        am.last_seen_at = Set(Some(at.to_string()));
        am.update(txn).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Create a durable operator session (hash only).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_operator_session(
        &self,
        token_hash: &str,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        self.insert_operator_session_with_client(token_hash, expires_at, None)
            .await
    }

    /// Create a durable operator session with optional client metadata.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_operator_session_with_client(
        &self,
        token_hash: &str,
        expires_at: chrono::DateTime<Utc>,
        client: Option<&crate::SessionClientInfo>,
    ) -> Result<()> {
        let now = now_str();
        let am = operator_sessions::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now.clone()),
            last_used_at: Set(Some(now)),
            elevated_from_user_id: Set(None),
            impersonating_user_id: Set(None),
            user_agent: Set(client.and_then(|c| c.user_agent.clone())),
            device_type: Set(client.map(|c| c.device_type.clone())),
            client_label: Set(client.map(|c| c.client_label.clone())),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Create an elevated operator session (Administrator reauth → short TTL).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_elevated_operator_session(
        &self,
        token_hash: &str,
        expires_at: chrono::DateTime<Utc>,
        elevated_from_user_id: i64,
    ) -> Result<()> {
        self.insert_elevated_operator_session_with_client(
            token_hash,
            expires_at,
            elevated_from_user_id,
            None,
        )
        .await
    }

    /// Create an elevated operator session with optional client metadata.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn insert_elevated_operator_session_with_client(
        &self,
        token_hash: &str,
        expires_at: chrono::DateTime<Utc>,
        elevated_from_user_id: i64,
        client: Option<&crate::SessionClientInfo>,
    ) -> Result<()> {
        let now = now_str();
        let am = operator_sessions::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now.clone()),
            last_used_at: Set(Some(now)),
            elevated_from_user_id: Set(Some(elevated_from_user_id)),
            impersonating_user_id: Set(None),
            user_agent: Set(client.and_then(|c| c.user_agent.clone())),
            device_type: Set(client.map(|c| c.device_type.clone())),
            client_label: Set(client.map(|c| c.client_label.clone())),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Look up a valid operator session (touches `last_used_at`).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_operator_session(
        &self,
        token_hash: &str,
    ) -> Result<Option<crate::models::OperatorSessionRecord>> {
        let now = now_str();
        let Some(session) = operator_sessions::Entity::find()
            .filter(operator_sessions::Column::TokenHash.eq(token_hash))
            .filter(operator_sessions::Column::ExpiresAt.gt(&now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        if let Some(origin_id) = session.elevated_from_user_id {
            let origin_ok = match users::Entity::find_by_id(origin_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            {
                Some(u) => {
                    let rec = map_user(u);
                    matches!(rec.role, UserRole::Owner) && matches!(rec.status, UserStatus::Active)
                }
                None => false,
            };
            if !origin_ok {
                operator_sessions::Entity::delete_by_id(session.id)
                    .exec(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?;
                return Ok(None);
            }
        }
        let id = session.id;
        let expires_at = session.expires_at.clone();
        let created_at = session.created_at.clone();
        let elevated_from_user_id = session.elevated_from_user_id;
        let impersonating_user_id = session.impersonating_user_id;
        let user_agent = session.user_agent.clone();
        let device_type = session.device_type.clone();
        let client_label = session.client_label.clone();
        let mut am: operator_sessions::ActiveModel = session.into();
        am.last_used_at = Set(Some(now.clone()));
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(Some(crate::models::OperatorSessionRecord {
            id,
            expires_at: parse_dt(&expires_at),
            created_at: parse_dt(&created_at),
            last_used_at: Some(parse_dt(&now)),
            elevated_from_user_id,
            impersonating_user_id,
            user_agent,
            device_type,
            client_label,
        }))
    }

    /// Return whether a hashed operator session is still valid (and touch last_used).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn operator_session_valid(&self, token_hash: &str) -> Result<bool> {
        Ok(self.get_operator_session(token_hash).await?.is_some())
    }

    /// Set or clear impersonation on an operator session.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_operator_session_impersonating(
        &self,
        token_hash: &str,
        user_id: Option<i64>,
    ) -> Result<crate::models::OperatorSessionRecord> {
        let now = now_str();
        let session = operator_sessions::Entity::find()
            .filter(operator_sessions::Column::TokenHash.eq(token_hash))
            .filter(operator_sessions::Column::ExpiresAt.gt(&now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::missing(EntityKind::OperatorSession))?;
        let mut am: operator_sessions::ActiveModel = session.into();
        am.impersonating_user_id = Set(user_id);
        am.last_used_at = Set(Some(now));
        let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(crate::models::OperatorSessionRecord {
            id: model.id,
            expires_at: parse_dt(&model.expires_at),
            created_at: parse_dt(&model.created_at),
            last_used_at: model.last_used_at.as_deref().map(parse_dt),
            elevated_from_user_id: model.elevated_from_user_id,
            impersonating_user_id: model.impersonating_user_id,
            user_agent: model.user_agent,
            device_type: model.device_type,
            client_label: model.client_label,
        })
    }

    /// Delete an operator session by token hash (logout / revoke).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_operator_session(&self, token_hash: &str) -> Result<bool> {
        let result = operator_sessions::Entity::delete_many()
            .filter(operator_sessions::Column::TokenHash.eq(token_hash))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// Delete an operator session by row id.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_operator_session_by_id(&self, id: i64) -> Result<bool> {
        let result = operator_sessions::Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// Delete expired operator sessions (bounded cleanup).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn prune_expired_operator_sessions(&self) -> Result<u64> {
        let now = now_str();
        let result = operator_sessions::Entity::delete_many()
            .filter(operator_sessions::Column::ExpiresAt.lte(now))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected)
    }

    /// List active operator sessions (newest first) for remote sign-out UI.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_operator_sessions(
        &self,
    ) -> Result<Vec<crate::models::OperatorSessionRecord>> {
        let now = now_str();
        let rows = operator_sessions::Entity::find()
            .filter(operator_sessions::Column::ExpiresAt.gt(now))
            .order_by_desc(operator_sessions::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(rows
            .into_iter()
            .map(|r| crate::models::OperatorSessionRecord {
                id: r.id,
                expires_at: parse_dt(&r.expires_at),
                created_at: parse_dt(&r.created_at),
                last_used_at: r.last_used_at.as_deref().map(parse_dt),
                elevated_from_user_id: r.elevated_from_user_id,
                impersonating_user_id: r.impersonating_user_id,
                user_agent: r.user_agent,
                device_type: r.device_type,
                client_label: r.client_label,
            })
            .collect())
    }

    /// First portal identity linked to a first-party user (for impersonation scoping).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn first_portal_identity_for_user(
        &self,
        user_id: i64,
    ) -> Result<Option<crate::models::PortalIdentity>> {
        Ok(portal_identities::Entity::find()
            .filter(portal_identities::Column::UserId.eq(user_id))
            .order_by_asc(portal_identities::Column::Id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_portal_identity))
    }

    /// All portal identities linked to a first-party user, read in keyset
    /// pages within the database plugin's result limit.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_portal_identities_for_user(
        &self,
        user_id: i64,
    ) -> Result<Vec<crate::models::PortalIdentity>> {
        let select =
            portal_identities::Entity::find().filter(portal_identities::Column::UserId.eq(user_id));
        Ok(
            keyset::read_keyset(self, select, &[portal_identities::Column::Id])
                .await?
                .into_iter()
                .map(map_portal_identity)
                .collect(),
        )
    }

    /// Link `(provider, external_user_id)` to an existing user (SSO / invite_only).
    ///
    /// Creates the identity row when missing. Refuses to steal an identity already
    /// bound to a different user.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn link_portal_identity_to_user(
        &self,
        provider: &str,
        external_user_id: &str,
        user_id: i64,
        label: Option<&str>,
    ) -> Result<crate::models::PortalIdentity> {
        if let Some(existing) = self.get_portal_identity(provider, external_user_id).await? {
            if let Some(bound) = existing.user_id {
                if bound != user_id {
                    return Err(LibraryError::Other(anyhow::anyhow!(
                        "identity already linked to another user"
                    )));
                }
            } else {
                let model = portal_identities::Entity::find_by_id(existing.id)
                    .one(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?
                    .ok_or_else(|| LibraryError::missing(EntityKind::PortalIdentity))?;
                let mut am: portal_identities::ActiveModel = model.into();
                am.user_id = Set(Some(user_id));
                if label.is_some() {
                    am.label = Set(label.map(str::to_string));
                }
                let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
                return Ok(map_portal_identity(model));
            }
            return Ok(existing);
        }
        let am = portal_identities::ActiveModel {
            id: NotSet,
            provider: Set(provider.to_string()),
            external_user_id: Set(external_user_id.to_string()),
            label: Set(label.map(str::to_string)),
            user_id: Set(Some(user_id)),
            created_at: Set(now_str()),
            picture_url: Set(None),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(map_portal_identity(model))
    }

    /// Insert a short-lived OIDC RP authorize state row.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_oidc_rp_state(
        &self,
        state_hash: &str,
        provider_id: &str,
        pkce_verifier: &str,
        nonce: &str,
        purpose: &str,
        user_id: Option<i64>,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let _ = self.prune_expired_oidc_rp_states().await;
        if self.count_oidc_rp_states().await? >= 256 {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "too many pending OIDC login attempts"
            )));
        }
        let am = oidc_rp_states::ActiveModel {
            id: NotSet,
            state_hash: Set(state_hash.to_string()),
            provider_id: Set(provider_id.to_string()),
            pkce_verifier: Set(pkce_verifier.to_string()),
            nonce: Set(nonce.to_string()),
            purpose: Set(purpose.to_string()),
            user_id: Set(user_id),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now_str()),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Consume (delete) an OIDC RP state by hash if it has not expired.
    ///
    /// Find + delete run in one transaction so concurrent callbacks cannot both
    /// observe the same unused state. `call` is the HTTP request's id: an
    /// attempt whose reply is lost is retried under it and replays the
    /// payload, while another request presenting the same state gets `None`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails, including
    /// [`LibraryError::Unavailable`] once the retries are spent.
    pub async fn take_oidc_rp_state(
        &self,
        state_hash: &str,
        call: &crate::ConsumeCallId,
    ) -> Result<Option<(String, String, String, String, Option<i64>)>> {
        lock_retry::retry_lost_consume(|| async {
            if let Some(atomic) = &self.atomic {
                return atomic.take_oidc_rp_state(state_hash, call).await;
            }
            crate::db_atomic::take_oidc_rp_state(&self.db, state_hash, call).await
        })
        .await
    }

    /// Deletes and returns one-shot OIDC RP state by hash; `None` if missing or already taken.
    #[allow(dead_code)]
    pub(crate) async fn take_oidc_rp_state_on<C: ConnectionTrait>(
        txn: &C,
        state_hash: &str,
    ) -> Result<Option<(String, String, String, String, Option<i64>)>> {
        let now = now_str();
        let Some(model) = oidc_rp_states::Entity::find()
            .filter(oidc_rp_states::Column::StateHash.eq(state_hash))
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let deleted = oidc_rp_states::Entity::delete_by_id(model.id)
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        if deleted.rows_affected != 1 {
            return Ok(None);
        }
        if model.expires_at.as_str() <= now.as_str() {
            return Ok(None);
        }
        Ok(Some((
            model.provider_id,
            model.pkce_verifier,
            model.nonce,
            model.purpose,
            model.user_id,
        )))
    }

    /// Store a WebAuthn credential for a user.
    ///
    /// # Arguments
    ///
    /// * `user_id` - First-party user who owns the passkey.
    /// * `credential_id` - Base64url credential id.
    /// * `passkey_json` - Serialized `webauthn_rs` passkey.
    /// * `name` - Label shown in Settings; empty becomes `None`.
    ///
    /// # Errors
    ///
    /// Returns an error when the insert fails (including unique credential id).
    pub async fn insert_webauthn_credential(
        &self,
        user_id: i64,
        credential_id: &str,
        passkey_json: &str,
        name: Option<&str>,
    ) -> Result<()> {
        let name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let am = webauthn_credentials::ActiveModel {
            id: NotSet,
            user_id: Set(user_id),
            credential_id: Set(credential_id.to_string()),
            passkey_json: Set(passkey_json.to_string()),
            name: Set(name),
            created_at: Set(now_str()),
            last_used_at: Set(None),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Passkeys registered to a user.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_webauthn_credentials(&self, user_id: i64) -> Result<Vec<StoredPasskey>> {
        Ok(webauthn_credentials::Entity::find()
            .filter(webauthn_credentials::Column::UserId.eq(user_id))
            .order_by_asc(webauthn_credentials::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|m| StoredPasskey {
                id: m.id,
                credential_id: m.credential_id,
                passkey_json: m.passkey_json,
                name: m.name,
            })
            .collect())
    }

    /// Count passkeys for a user.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_webauthn_credentials(&self, user_id: i64) -> Result<u64> {
        webauthn_credentials::Entity::find()
            .filter(webauthn_credentials::Column::UserId.eq(user_id))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Look up a passkey by credential id.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_webauthn_credential_by_cred_id(
        &self,
        credential_id: &str,
    ) -> Result<Option<(i64, i64, String)>> {
        Ok(webauthn_credentials::Entity::find()
            .filter(webauthn_credentials::Column::CredentialId.eq(credential_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|m| (m.id, m.user_id, m.passkey_json)))
    }

    /// Replace passkey JSON after a successful assertion (counter update).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn update_webauthn_credential(&self, id: i64, passkey_json: &str) -> Result<()> {
        let model = webauthn_credentials::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::missing(EntityKind::Passkey))?;
        let mut am: webauthn_credentials::ActiveModel = model.into();
        am.passkey_json = Set(passkey_json.to_string());
        am.last_used_at = Set(Some(now_str()));
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Delete a passkey owned by `user_id`, and the user's recovery codes
    /// in the same write when it was their last second factor.
    ///
    /// # Returns
    ///
    /// Whether the passkey existed.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_webauthn_credential(&self, user_id: i64, id: i64) -> Result<bool> {
        let operation_id = format!("webauthn-delete-{user_id}-{}", Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(
                &operation_id,
                vec![
                    batch::exec(
                        "DELETE FROM webauthn_credentials WHERE id = ? AND user_id = ?",
                        vec![batch::int(id), batch::int(user_id)],
                    ),
                    // Recovery codes go with the last second factor, in the
                    // same write, so no code outlives it.
                    batch::exec(
                        &format!(
                            "DELETE FROM recovery_codes WHERE user_id = ? AND NOT {}",
                            recovery_codes::HAS_SECOND_FACTOR
                        ),
                        vec![batch::int(user_id), batch::int(user_id)],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Set whether this user has a confirmed TOTP authenticator.
    ///
    /// # Arguments
    ///
    /// * `user_id` - First-party user id.
    /// * `enabled` - `true` after a successful enroll confirm; `false` on
    ///   disable, which also drops the recovery codes when no passkey remains.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the user does not exist.
    pub async fn set_user_totp_enabled(&self, user_id: i64, enabled: bool) -> Result<()> {
        let operation_id = format!("user-totp-enabled-{}", Uuid::new_v4());
        let mut statements = vec![batch::exec(
            "UPDATE users SET totp_enabled = ?, updated_at = ? WHERE id = ?",
            vec![
                batch::int(i64::from(enabled)),
                batch::text(&now_str()),
                batch::int(user_id),
            ],
        )];
        if !enabled {
            // Turning the authenticator off drops recovery codes in the
            // same write when no passkey remains.
            statements.push(batch::exec(
                &format!(
                    "DELETE FROM recovery_codes WHERE user_id = ? AND NOT {}",
                    recovery_codes::HAS_SECOND_FACTOR
                ),
                vec![batch::int(user_id), batch::int(user_id)],
            ));
        }
        statements.push(crate::store_support::bump_if_any(
            LiveTopic::Users,
            batch::query(
                "SELECT 1 FROM users WHERE id = ?",
                vec![batch::int(user_id)],
                1,
            ),
        ));
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            return Err(LibraryError::missing(EntityKind::User));
        }
        Ok(())
    }

    /// Sets `users.totp_enabled` inside an open transaction.
    pub(crate) async fn set_user_totp_enabled_on<C: ConnectionTrait>(
        txn: &C,
        user_id: i64,
        enabled: bool,
    ) -> Result<()> {
        let model = users::Entity::find_by_id(user_id)
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::missing(EntityKind::User))?;
        let mut am: users::ActiveModel = model.into();
        am.totp_enabled = Set(i64::from(enabled));
        am.updated_at = Set(now_str());
        am.update(txn).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Promote a pending TOTP secret to primary and set `totp_enabled` in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the user does not exist.
    pub async fn confirm_totp_enrollment(&self, user_id: i64, secret_b32: &str) -> Result<()> {
        let record = crate::secrets::build_sealed_record(
            secret_b32.as_bytes(),
            crate::secrets::secret_kind::TOTP,
            "local",
            crate::secrets::secret_account_type::USER,
            &user_id.to_string(),
            "primary",
        )?;
        if let Some(atomic) = &self.atomic {
            return atomic.confirm_totp_enrollment(user_id, &record).await;
        }
        crate::db_atomic::confirm_totp_enrollment(&self.db, user_id, &record).await
    }

    /// Promote a sealed TOTP secret to `primary` and set `totp_enabled` inside an open transaction.
    #[allow(dead_code)]
    pub(crate) async fn confirm_totp_enrollment_on<C: ConnectionTrait>(
        txn: &C,
        user_id: i64,
        record: &crate::secrets::EncryptedSecretRecord,
    ) -> Result<()> {
        crate::secrets::upsert_secret_on(txn, record).await?;
        crate::secrets::delete_secret_on(
            txn,
            crate::secrets::secret_kind::TOTP,
            Some("local"),
            crate::secrets::secret_account_type::USER,
            Some(&user_id.to_string()),
            "pending",
        )
        .await?;
        Self::set_user_totp_enabled_on(txn, user_id, true).await?;
        Ok(())
    }

    /// Delete TOTP secrets and clear `totp_enabled` in one transaction,
    /// together with the user's recovery codes when no passkey remains.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the user does not exist.
    pub async fn disable_user_totp(&self, user_id: i64) -> Result<()> {
        if let Some(atomic) = &self.atomic {
            return atomic.disable_user_totp(user_id).await;
        }
        crate::db_atomic::disable_user_totp(&self.db, user_id).await
    }

    /// Delete TOTP secrets and clear `totp_enabled` inside an open transaction.
    #[allow(dead_code)]
    pub(crate) async fn disable_user_totp_on<C: ConnectionTrait>(
        txn: &C,
        user_id: i64,
    ) -> Result<()> {
        crate::secrets::delete_secret_on(
            txn,
            crate::secrets::secret_kind::TOTP,
            Some("local"),
            crate::secrets::secret_account_type::USER,
            Some(&user_id.to_string()),
            "primary",
        )
        .await?;
        crate::secrets::delete_secret_on(
            txn,
            crate::secrets::secret_kind::TOTP,
            Some("local"),
            crate::secrets::secret_account_type::USER,
            Some(&user_id.to_string()),
            "pending",
        )
        .await?;
        Self::set_user_totp_enabled_on(txn, user_id, false).await?;
        Ok(())
    }

    /// Insert a WebAuthn ceremony state.
    ///
    /// At most [`MAX_PENDING_CHALLENGES`] ceremonies of named users wait at
    /// once, and as many that name none. Anyone can begin one that names no
    /// user, so those are counted apart: one more drops the oldest of them,
    /// and never keeps a named user's ceremony out.
    ///
    /// # Arguments
    ///
    /// * `challenge_id` - The ceremony's id, sent back to finish it.
    /// * `user_id` - The user it is for, or `None` when the answer will say.
    /// * `kind` - Which ceremony it is; only the same kind finishes it.
    /// * `state_json` - The ceremony's private state.
    /// * `expires_at` - When it stops being accepted.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails, or when too many
    /// ceremonies of named users are waiting.
    pub async fn insert_webauthn_challenge(
        &self,
        challenge_id: &str,
        user_id: Option<i64>,
        kind: &str,
        state_json: &str,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let _ = self.prune_expired_webauthn_challenges().await;
        if user_id.is_none() {
            self.drop_oldest_unnamed_challenges().await?;
        } else if self.count_named_webauthn_challenges().await? >= MAX_PENDING_CHALLENGES {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "too many pending WebAuthn challenges"
            )));
        }
        let am = webauthn_challenges::ActiveModel {
            id: NotSet,
            challenge_id: Set(challenge_id.to_string()),
            user_id: Set(user_id),
            kind: Set(kind.to_string()),
            state_json: Set(state_json.to_string()),
            expires_at: Set(expires_at.to_rfc3339()),
            created_at: Set(now_str()),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Consume a WebAuthn ceremony by id (transactional delete-and-return).
    ///
    /// `call` is the HTTP request's id: an attempt whose reply is lost is
    /// retried under it and replays the payload, while another request
    /// presenting the same challenge gets `None`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails, including
    /// [`LibraryError::Unavailable`] once the retries are spent.
    pub async fn take_webauthn_challenge(
        &self,
        challenge_id: &str,
        kind: &str,
        call: &crate::ConsumeCallId,
    ) -> Result<Option<(Option<i64>, String)>> {
        lock_retry::retry_lost_consume(|| async {
            if let Some(atomic) = &self.atomic {
                return atomic
                    .take_webauthn_challenge(challenge_id, kind, call)
                    .await;
            }
            crate::db_atomic::take_webauthn_challenge(&self.db, challenge_id, kind, call).await
        })
        .await
    }

    /// Deletes and returns a one-shot WebAuthn challenge; `None` if missing or already taken.
    #[allow(dead_code)]
    pub(crate) async fn take_webauthn_challenge_on<C: ConnectionTrait>(
        txn: &C,
        challenge_id: &str,
        kind: &str,
    ) -> Result<Option<(Option<i64>, String)>> {
        let now = now_str();
        let Some(model) = webauthn_challenges::Entity::find()
            .filter(webauthn_challenges::Column::ChallengeId.eq(challenge_id))
            .filter(webauthn_challenges::Column::Kind.eq(kind))
            .one(txn)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let deleted = webauthn_challenges::Entity::delete_by_id(model.id)
            .exec(txn)
            .await
            .map_err(LibraryError::Orm)?;
        if deleted.rows_affected != 1 {
            return Ok(None);
        }
        if model.expires_at.as_str() <= now.as_str() {
            return Ok(None);
        }
        Ok(Some((model.user_id, model.state_json)))
    }

    /// Drop expired OIDC RP states (bounded cleanup).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn prune_expired_oidc_rp_states(&self) -> Result<u64> {
        let now = now_str();
        let result = oidc_rp_states::Entity::delete_many()
            .filter(oidc_rp_states::Column::ExpiresAt.lte(now))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected)
    }

    /// Drop expired WebAuthn challenges (bounded cleanup).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn prune_expired_webauthn_challenges(&self) -> Result<u64> {
        let now = now_str();
        let result = webauthn_challenges::Entity::delete_many()
            .filter(webauthn_challenges::Column::ExpiresAt.lte(now))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected)
    }

    /// Count pending OIDC RP states (for public-begin caps).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_oidc_rp_states(&self) -> Result<u64> {
        oidc_rp_states::Entity::find()
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Makes room for one more ceremony that names no user: keeps the newest
    /// [`MAX_PENDING_CHALLENGES`] less one of them and deletes the rest.
    async fn drop_oldest_unnamed_challenges(&self) -> Result<()> {
        use crate::column_read::SelectColumnExt as _;
        let kept = webauthn_challenges::Entity::find()
            .filter(webauthn_challenges::Column::UserId.is_null())
            .order_by_desc(webauthn_challenges::Column::Id)
            .limit(MAX_PENDING_CHALLENGES - 1)
            .into_column::<i64, _>(webauthn_challenges::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let full = u64::try_from(kept.len()).is_ok_and(|n| n >= MAX_PENDING_CHALLENGES - 1);
        let Some(oldest) = kept.last().filter(|_| full) else {
            return Ok(());
        };
        webauthn_challenges::Entity::delete_many()
            .filter(webauthn_challenges::Column::UserId.is_null())
            .filter(webauthn_challenges::Column::Id.lt(*oldest))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Count pending WebAuthn challenges of named users (for their cap).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn count_named_webauthn_challenges(&self) -> Result<u64> {
        webauthn_challenges::Entity::find()
            .filter(webauthn_challenges::Column::UserId.is_not_null())
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Created-at of a still-valid portal session (recent-auth checks).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn portal_session_created_at(
        &self,
        token_hash: &str,
    ) -> Result<Option<chrono::DateTime<Utc>>> {
        let now = now_str();
        let Some(session) = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .filter(portal_sessions::Column::ExpiresAt.gt(now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(Some(parse_dt(&session.created_at)))
    }

    /// Overwrite `created_at` for a portal session (tests / recent-auth fixtures).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_portal_session_created_at(
        &self,
        token_hash: &str,
        created_at: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let Some(model) = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        let mut am: portal_sessions::ActiveModel = model.into();
        am.created_at = Set(created_at.to_rfc3339());
        am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(true)
    }

    /// Appends one security audit event row.
    ///
    /// # Arguments
    ///
    /// * `actor` - Actor label.
    /// * `action` - Audit action verb.
    /// * `detail_json` - `detail_json` argument for this call.
    ///
    /// # Returns
    ///
    /// `Result<crate::models::SecurityAuditEvent>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn insert_security_audit_event(
        &self,
        actor: &str,
        action: &str,
        detail_json: Option<&str>,
    ) -> Result<crate::models::SecurityAuditEvent> {
        let am = security_audit_events::ActiveModel {
            id: NotSet,
            at: Set(now_str()),
            actor: Set(actor.to_string()),
            action: Set(action.to_string()),
            detail_json: Set(detail_json.map(str::to_string)),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(crate::models::SecurityAuditEvent {
            id: model.id,
            at: parse_dt(&model.at),
            actor: model.actor,
            action: model.action,
            detail_json: model.detail_json,
        })
    }

    /// Insert a new OIDC client (public clients may omit secret hash).
    ///
    /// Custom (operator) clients pass `plugin_id = None` and typically
    /// `enabled = true`. Plugin-owned templates pass the plugin id and start
    /// disabled.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_oidc_client(
        &self,
        client_id: &str,
        client_secret_hash: Option<&str>,
        redirect_uris: &[String],
        name: Option<&str>,
        issue_refresh_token: bool,
        allowed_scopes: &[String],
        enabled: bool,
        plugin_id: Option<&str>,
    ) -> Result<OidcClientRecord> {
        self.insert_oidc_client_row(
            client_id,
            client_secret_hash,
            redirect_uris,
            name,
            issue_refresh_token,
            allowed_scopes,
            enabled,
            plugin_id,
            None,
        )
        .await
    }

    /// [`Self::insert_oidc_client`], with the plugin setting the redirect
    /// URIs' origin was read from.
    ///
    /// # Errors
    ///
    /// Returns an error when the row cannot be encoded or inserted.
    #[allow(clippy::too_many_arguments)]
    async fn insert_oidc_client_row(
        &self,
        client_id: &str,
        client_secret_hash: Option<&str>,
        redirect_uris: &[String],
        name: Option<&str>,
        issue_refresh_token: bool,
        allowed_scopes: &[String],
        enabled: bool,
        plugin_id: Option<&str>,
        origin_config_key: Option<&str>,
    ) -> Result<OidcClientRecord> {
        let uris = serde_json::to_string(redirect_uris)
            .map_err(|e| LibraryError::Other(anyhow::anyhow!("redirect_uris json: {e}")))?;
        let scopes = serde_json::to_string(&normalize_oidc_scopes(allowed_scopes))
            .map_err(|e| LibraryError::Other(anyhow::anyhow!("allowed_scopes json: {e}")))?;
        let plugin = plugin_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let am = oidc_clients::ActiveModel {
            id: NotSet,
            client_id: Set(client_id.to_string()),
            client_secret_hash: Set(client_secret_hash.map(str::to_string)),
            redirect_uris_json: Set(uris),
            name: Set(name.map(str::to_string)),
            created_at: Set(now_str()),
            issue_refresh_token: Set(i64::from(issue_refresh_token)),
            allowed_scopes_json: Set(scopes),
            enabled: Set(i64::from(enabled)),
            plugin_id: Set(plugin),
            origin_config_key: Set(origin_config_key.map(str::to_string)),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(oidc_client_from_model(model))
    }

    /// Insert a plugin-owned OIDC client when missing; refresh redirect URIs when present.
    ///
    /// New rows start **disabled**. Existing rows owned by the **same** PluginKey
    /// keep `enabled`, name, scopes, and secret, except that an enabled client is
    /// disabled when its plugin moves it: when its redirect URIs gain a callback
    /// path they did not have, or their origin comes from another setting. The
    /// operator enables a client after reviewing where it sends people. A new
    /// value of the same setting keeps it enabled, because the operator set it.
    /// Collisions with custom (operator) clients or another key's `client_id`
    /// are hard errors, also when both plugins have the same alias — this never
    /// mutates an unowned row.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when `client_id` is already owned by a
    /// custom client or another plugin.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_plugin_oidc_client(
        &self,
        client_id: &str,
        plugin_id: &str,
        name: &str,
        origin_config_key: &str,
        redirect_uris: &[String],
        issue_refresh_token: bool,
        allowed_scopes: &[String],
    ) -> Result<OidcClientRecord> {
        if let Some(existing) = self.get_oidc_client(client_id).await? {
            let owner = existing
                .plugin_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match owner {
                None => {
                    return Err(LibraryError::Conflict(format!(
                        "OIDC client_id `{client_id}` is a custom operator client; \
                         plugin `{plugin_id}` cannot take it over"
                    )));
                }
                Some(owner) if owner != plugin_id => {
                    return Err(LibraryError::Conflict(format!(
                        "OIDC client_id `{client_id}` is owned by plugin `{owner}`, \
                         not `{plugin_id}`"
                    )));
                }
                Some(_) => {}
            }
            let uris = serde_json::to_string(redirect_uris)
                .map_err(|e| LibraryError::Other(anyhow::anyhow!("redirect_uris json: {e}")))?;
            let model = oidc_clients::Entity::find()
                .filter(oidc_clients::Column::ClientId.eq(client_id))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .ok_or_else(|| LibraryError::Other(anyhow::anyhow!("oidc client vanished")))?;
            let moved = model.origin_config_key.as_deref() != Some(origin_config_key)
                || gains_callback_path(&existing.redirect_uris, redirect_uris);
            let mut am: oidc_clients::ActiveModel = model.into();
            am.redirect_uris_json = Set(uris);
            am.origin_config_key = Set(Some(origin_config_key.to_string()));
            if existing.enabled && moved {
                tracing::warn!(
                    plugin = %plugin_id,
                    client_id = %client_id,
                    "disabled an OIDC client whose plugin changed where it sends people; \
                     review its redirect URIs before enabling it again"
                );
                am.enabled = Set(0);
            }
            let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
            return Ok(oidc_client_from_model(model));
        }
        let scopes = if allowed_scopes.is_empty() {
            default_oidc_scopes()
        } else {
            allowed_scopes.to_vec()
        };
        self.insert_oidc_client_row(
            client_id,
            None,
            redirect_uris,
            Some(name),
            issue_refresh_token,
            &scopes,
            false,
            Some(plugin_id),
            Some(origin_config_key),
        )
        .await
    }

    /// Update an existing OIDC client without changing the secret unless `secret_hash` is `Some`.
    ///
    /// Pass `Some(None)` as `secret_hash` to clear the secret (public PKCE). Pass `None` to keep.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_oidc_client(
        &self,
        client_id: &str,
        redirect_uris: &[String],
        name: Option<&str>,
        issue_refresh_token: bool,
        allowed_scopes: &[String],
        enabled: bool,
        secret_hash: Option<Option<String>>,
    ) -> Result<Option<OidcClientRecord>> {
        let Some(existing) = oidc_clients::Entity::find()
            .filter(oidc_clients::Column::ClientId.eq(client_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let uris = serde_json::to_string(redirect_uris)
            .map_err(|e| LibraryError::Other(anyhow::anyhow!("redirect_uris json: {e}")))?;
        let scopes = serde_json::to_string(&normalize_oidc_scopes(allowed_scopes))
            .map_err(|e| LibraryError::Other(anyhow::anyhow!("allowed_scopes json: {e}")))?;
        let mut am: oidc_clients::ActiveModel = existing.into();
        am.redirect_uris_json = Set(uris);
        am.name = Set(name.map(str::to_string));
        am.issue_refresh_token = Set(i64::from(issue_refresh_token));
        am.allowed_scopes_json = Set(scopes);
        am.enabled = Set(i64::from(enabled));
        if let Some(hash) = secret_hash {
            am.client_secret_hash = Set(hash);
        }
        let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(Some(oidc_client_from_model(model)))
    }

    /// Replace the stored client-secret hash (or clear it).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn set_oidc_client_secret(
        &self,
        client_id: &str,
        client_secret_hash: Option<&str>,
    ) -> Result<Option<OidcClientRecord>> {
        let Some(existing) = oidc_clients::Entity::find()
            .filter(oidc_clients::Column::ClientId.eq(client_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let mut am: oidc_clients::ActiveModel = existing.into();
        am.client_secret_hash = Set(client_secret_hash.map(str::to_string));
        let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(Some(oidc_client_from_model(model)))
    }

    /// Delete a registered OIDC client by `client_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_oidc_client(&self, client_id: &str) -> Result<bool> {
        let res = oidc_clients::Entity::delete_many()
            .filter(oidc_clients::Column::ClientId.eq(client_id))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(res.rows_affected > 0)
    }

    /// List registered OIDC clients, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_oidc_clients(&self) -> Result<Vec<OidcClientRecord>> {
        let rows = oidc_clients::Entity::find()
            .order_by_asc(oidc_clients::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(rows.into_iter().map(oidc_client_from_model).collect())
    }

    /// Loads a registered OIDC client by `client_id`, if present.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_oidc_client(&self, client_id: &str) -> Result<Option<OidcClientRecord>> {
        let Some(model) = oidc_clients::Entity::find()
            .filter(oidc_clients::Column::ClientId.eq(client_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(Some(oidc_client_from_model(model)))
    }

    /// Persists a hashed OIDC authorization code with PKCE metadata.
    ///
    /// # Arguments
    ///
    /// * `code_hash` - SHA-256 hex digest of the authorization code.
    /// * `client_id` - OIDC client_id.
    /// * `user_id` - First-party user id.
    /// * `redirect_uri` - OAuth redirect URI.
    /// * `code_challenge` - PKCE code_challenge.
    /// * `code_challenge_method` - PKCE method (`S256` or `plain`).
    /// * `scope` - OAuth scope string.
    /// * `expires_at` - Expiry timestamp.
    ///
    /// # Returns
    ///
    /// `Result<()>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_oidc_auth_code(
        &self,
        code_hash: &str,
        client_id: &str,
        user_id: i64,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        scope: &str,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let am = oidc_auth_codes::ActiveModel {
            id: NotSet,
            code_hash: Set(code_hash.to_string()),
            client_id: Set(client_id.to_string()),
            user_id: Set(user_id),
            redirect_uri: Set(redirect_uri.to_string()),
            code_challenge: Set(code_challenge.to_string()),
            code_challenge_method: Set(code_challenge_method.to_string()),
            scope: Set(scope.to_string()),
            expires_at: Set(expires_at.to_rfc3339()),
            consumed_at: Set(None),
            created_at: Set(now_str()),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Reads an unconsumed, unexpired auth code without consuming it; returns
    /// (client_id, user_id, redirect_uri, challenge, method, scope). For a
    /// caller that records what the code grants before it consumes the code,
    /// so a failed write leaves the code usable for a retry.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn peek_oidc_auth_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<(String, i64, String, String, String, String)>> {
        let row = oidc_auth_codes::Entity::find()
            .filter(oidc_auth_codes::Column::CodeHash.eq(code_hash))
            .filter(oidc_auth_codes::Column::ConsumedAt.is_null())
            .filter(oidc_auth_codes::Column::ExpiresAt.gt(now_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map(|row| {
            (
                row.client_id,
                row.user_id,
                row.redirect_uri,
                row.code_challenge,
                row.code_challenge_method,
                row.scope,
            )
        }))
    }

    /// Atomically consume an auth code; returns (client_id, user_id, redirect_uri, challenge, method, scope).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn consume_oidc_auth_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<(String, i64, String, String, String, String)>> {
        use sea_orm::sea_query::Expr;

        let now = now_str();
        let Some(row) = oidc_auth_codes::Entity::find()
            .filter(oidc_auth_codes::Column::CodeHash.eq(code_hash))
            .filter(oidc_auth_codes::Column::ConsumedAt.is_null())
            .filter(oidc_auth_codes::Column::ExpiresAt.gt(&now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let result = oidc_auth_codes::Entity::update_many()
            .col_expr(oidc_auth_codes::Column::ConsumedAt, Expr::value(now))
            .filter(oidc_auth_codes::Column::Id.eq(row.id))
            .filter(oidc_auth_codes::Column::ConsumedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if result.rows_affected != 1 {
            return Ok(None);
        }
        Ok(Some((
            row.client_id,
            row.user_id,
            row.redirect_uri,
            row.code_challenge,
            row.code_challenge_method,
            row.scope,
        )))
    }

    /// Persists a hashed OIDC refresh token.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex digest of the opaque token.
    /// * `client_id` - OIDC client_id.
    /// * `user_id` - First-party user id.
    /// * `scope` - OAuth scope string.
    /// * `expires_at` - Expiry timestamp.
    ///
    /// # Returns
    ///
    /// `Result<()>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn insert_oidc_refresh_token(
        &self,
        token_hash: &str,
        client_id: &str,
        user_id: i64,
        scope: &str,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let am = oidc_refresh_tokens::ActiveModel {
            id: NotSet,
            token_hash: Set(token_hash.to_string()),
            client_id: Set(client_id.to_string()),
            user_id: Set(user_id),
            scope: Set(scope.to_string()),
            expires_at: Set(expires_at.to_rfc3339()),
            revoked_at: Set(None),
            created_at: Set(now_str()),
        };
        am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Loads a refresh token row by hash, if present.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex digest of the opaque token.
    ///
    /// # Returns
    ///
    /// `Result<Option<(String, i64, String)>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_oidc_refresh_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<(String, i64, String)>> {
        let now = now_str();
        let Some(row) = oidc_refresh_tokens::Entity::find()
            .filter(oidc_refresh_tokens::Column::TokenHash.eq(token_hash))
            .filter(oidc_refresh_tokens::Column::RevokedAt.is_null())
            .filter(oidc_refresh_tokens::Column::ExpiresAt.gt(now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(Some((row.client_id, row.user_id, row.scope)))
    }

    /// Marks a refresh token revoked; returns whether a row was updated.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - SHA-256 hex digest of the opaque token.
    ///
    /// # Returns
    ///
    /// `Result<bool>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn revoke_oidc_refresh_token(&self, token_hash: &str) -> Result<bool> {
        use sea_orm::sea_query::Expr;
        let result = oidc_refresh_tokens::Entity::update_many()
            .col_expr(
                oidc_refresh_tokens::Column::RevokedAt,
                Expr::value(now_str()),
            )
            .filter(oidc_refresh_tokens::Column::TokenHash.eq(token_hash))
            .filter(oidc_refresh_tokens::Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// List recent security audit events (newest first).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_security_audit_events(
        &self,
        limit: u64,
    ) -> Result<Vec<crate::models::SecurityAuditEvent>> {
        Ok(security_audit_events::Entity::find()
            .order_by_desc(security_audit_events::Column::Id)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|m| crate::models::SecurityAuditEvent {
                id: m.id,
                at: parse_dt(&m.at),
                actor: m.actor,
                action: m.action,
                detail_json: m.detail_json,
            })
            .collect())
    }

    /// Link a bookstore account to a portal identity.
    ///
    /// Account links are exclusive: one `(plugin_key, account_id)` may belong
    /// to only one identity (`idx_account_links_account_exclusive`).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn link_account(
        &self,
        identity_id: i64,
        plugin_key: &str,
        account_id: &str,
        source: &str,
    ) -> Result<crate::models::AccountLinkRecord> {
        let existing = account_links::Entity::find()
            .filter(account_links::Column::IdentityId.eq(identity_id))
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if let Some(model) = existing {
            return Ok(map_account_link(model));
        }
        if let Some(other) = account_links::Entity::find()
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        {
            if other.identity_id != identity_id {
                return Err(LibraryError::Other(anyhow::anyhow!(
                    "account `{account_id}` is already linked to another user"
                )));
            }
        }
        let am = account_links::ActiveModel {
            id: NotSet,
            identity_id: Set(identity_id),
            plugin_key: Set(plugin_key.to_string()),
            account_id: Set(account_id.to_string()),
            source: Set(source.to_string()),
            created_at: Set(now_str()),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        self.bump_taste_inputs(taste_inputs::TasteInputKey::Evidence)
            .await?;
        self.bump_live_topic(LiveTopic::Accounts).await?;
        Ok(map_account_link(model))
    }

    /// Lists store accounts linked to a portal identity, read in keyset pages
    /// within the database plugin's result limit.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - Portal identity id.
    ///
    /// # Returns
    ///
    /// `Result<Vec<crate::models::AccountLinkRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn list_account_links(
        &self,
        identity_id: i64,
    ) -> Result<Vec<crate::models::AccountLinkRecord>> {
        let select =
            account_links::Entity::find().filter(account_links::Column::IdentityId.eq(identity_id));
        Ok(
            keyset::read_keyset(self, select, &[account_links::Column::Id])
                .await?
                .into_iter()
                .map(map_account_link)
                .collect(),
        )
    }

    /// Remove an account link row (does not delete the account).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn unlink_account(
        &self,
        identity_id: i64,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<()> {
        let res = account_links::Entity::delete_many()
            .filter(account_links::Column::IdentityId.eq(identity_id))
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if res.rows_affected == 0 {
            return Err(LibraryError::not_found(EntityKind::Account, account_id));
        }
        self.bump_taste_inputs(taste_inputs::TasteInputKey::Evidence)
            .await?;
        self.bump_live_topic(LiveTopic::Accounts).await?;
        Ok(())
    }

    /// Records a title an account holds, as a library sync lists it: the
    /// listing it describes, resolved into works, expressions and editions,
    /// the account's holding of it, the listing's store text and the fields
    /// it offers its work.
    ///
    /// The listing is derived from `book` ([`listing_from_book`]); a scan
    /// that has the plugin's structured record uses
    /// [`Self::upsert_scanned_title`] instead.
    ///
    /// # Returns
    ///
    /// The account's title, as acquire reads it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when `book` has no plugin key or
    /// fails listing validation, [`LibraryError::NotFound`] when the
    /// holding was removed again before it could be read back, or the
    /// database error.
    pub async fn upsert_book(&self, book: &NewBook) -> Result<AcquireTitle> {
        let book = decoded_book(book);
        require_plugin_key(&book)?;
        let listing = listing_from_book(&book).map_err(|err| invalid_listing(&book, &err))?;
        let title = ScannedTitle::from(book.into_owned());
        // Only a scan says whether the store still lets the account
        // download the title: any other write (an imported copy, a test
        // fixture) reports none, so the write keeps the stored access even
        // when a scan commits between this call's read and its write.
        let holding = bookclerk_resolve::HoldingDraft {
            access: None,
            ..scanned_holding(&title.book, &title)
        };
        self.record_held_title(&listing, &title.book, &title, &holding)
            .await
    }

    /// Updates a title's store text and the fields it offers its work,
    /// without asserting that its account holds it.
    ///
    /// For metadata from elsewhere (enrichment), which must not bring back
    /// a holding a scan or a revoke removed: the listing is linked as a
    /// catalog listing when it is not stored yet.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when `book` has no plugin key or
    /// fails listing validation, or the database error.
    pub async fn update_book_metadata(&self, book: &NewBook) -> Result<()> {
        let book = decoded_book(book);
        require_plugin_key(&book)?;
        let listing = listing_from_book(&book).map_err(|err| invalid_listing(&book, &err))?;
        let plan = self.record_catalog_listing(&listing).await?;
        self.record_listing_detail(&plan.listing.id, &crate::ListingDetail::of_new_book(&book))
            .await?;
        self.fill_work_from_book(
            &plan.listing.edition_id,
            &WorkEnrichment::of_new_book(&book),
        )
        .await?;
        // A taste reads the listing's text and its work's, and no library
        // event announces a change to either alone.
        self.refresh_taste_rows_of_listings(std::slice::from_ref(&plan.listing.id))
            .await?;
        Ok(())
    }

    /// Records a scanned title: the listing its plugin's structured record
    /// describes (or, without one, the listing `title.book` describes), the
    /// account's holding of it, its store text and the fields it offers
    /// its work.
    ///
    /// The listing is filed under the book's plugin, whatever plugin key it
    /// carries.
    ///
    /// # Returns
    ///
    /// The account's title, as acquire reads it.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_book`].
    pub async fn upsert_scanned_title(&self, title: &ScannedTitle) -> Result<AcquireTitle> {
        let book = decoded_book(&title.book);
        require_plugin_key(&book)?;
        let listing = match &title.listing {
            Some(listing) => {
                let mut listing = listing.clone();
                listing.key.plugin_key.clone_from(&book.plugin_key);
                listing
            }
            None => listing_from_book(&book).map_err(|err| invalid_listing(&book, &err))?,
        };
        self.record_held_title(&listing, &book, title, &scanned_holding(&book, title))
            .await
    }

    /// Records a page of scanned titles as [`Self::upsert_scanned_title`]
    /// records each one, with every title's listing resolved as one page
    /// (`record_listing_page_with_details`), so titles the library already
    /// holds as the store describes them cost no reads of their own.
    ///
    /// A title that fails listing validation or cannot be resolved is
    /// logged and skipped, so one bad title does not stop the rest of a
    /// scan; the next scan tries it again.
    ///
    /// # Returns
    ///
    /// How many of `titles` were recorded.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when a title has no plugin key;
    /// nothing is written then.
    pub async fn upsert_scanned_titles(&self, titles: &[ScannedTitle]) -> Result<usize> {
        let mut items = Vec::with_capacity(titles.len());
        let mut details = Vec::with_capacity(titles.len());
        for title in titles {
            let book = decoded_book(&title.book);
            require_plugin_key(&book)?;
            let listing = match &title.listing {
                Some(listing) => {
                    let mut listing = listing.clone();
                    listing.key.plugin_key.clone_from(&book.plugin_key);
                    listing
                }
                None => match listing_from_book(&book) {
                    Ok(listing) => listing,
                    Err(err) => {
                        tracing::warn!(
                            product_id = %book.product_id,
                            plugin_key = %book.plugin_key,
                            error = %err,
                            "library title not resolved into the library model"
                        );
                        continue;
                    }
                },
            };
            items.push((
                listing,
                scanned_holding(&book, title),
                scanned_work_fields(&book, title),
            ));
            details.push(scanned_listing_detail(&book, title));
        }
        Ok(self
            .record_listing_page_with_details(&items, &details)
            .await)
    }

    /// Records `listing` as held by `book`'s account, with `book`'s store
    /// text and the fields it offers its work, and reads the title back.
    /// `title` adds what the scan knew beyond `book`: the store's explicit
    /// flag, its synopsis and its cover; `holding` is the holding written (its access
    /// is `None` when the write is not a scan).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the holding is gone before it
    /// is read back, or the database error.
    async fn record_held_title(
        &self,
        listing: &bookclerk_resolve::Listing,
        book: &NewBook,
        title: &ScannedTitle,
        holding: &bookclerk_resolve::HoldingDraft,
    ) -> Result<AcquireTitle> {
        let plan = self.record_listing(listing, holding).await?;
        let detail = scanned_listing_detail(book, title);
        let covered = self.gains_cover(&plan.listing.id, &detail).await?;
        self.record_listing_detail(&plan.listing.id, &detail)
            .await?;
        self.fill_work_from_book(&plan.listing.edition_id, &scanned_work_fields(book, title))
            .await?;
        // A taste reads the listing's text and its work's, and no library
        // event announces a change to either alone.
        self.refresh_taste_rows_of_listings(std::slice::from_ref(&plan.listing.id))
            .await?;
        if covered {
            self.refresh_covered_works(std::slice::from_ref(&plan.listing.edition_id))
                .await?;
        }
        self.acquire_title(
            &plan.listing.key.plugin_key,
            &book.account_id,
            &plan.listing.key.marketplace,
            &plan.listing.key.product_id,
        )
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::Book, &book.product_id))
    }
    /// The title `account_id` holds that `title_id` names: its holding id,
    /// the store's product id, or an ASIN or ISBN of its edition.
    ///
    /// Prefers a holding id match, then a product id, then an ASIN, then
    /// an ISBN. When two plugins hold the same account id and both match
    /// at the same priority, the lookup fails closed; pass the plugin key
    /// through [`Self::held_title_in`] instead.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when the match is ambiguous, or
    /// the database error.
    pub async fn held_title(
        &self,
        title_id: &str,
        account_id: &str,
    ) -> Result<Option<AcquireTitle>> {
        self.held_title_in(None, title_id, account_id).await
    }

    /// [`Self::held_title`] narrowed to one plugin key when `plugin_key` is
    /// set.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when the match is ambiguous, or
    /// the database error.
    pub async fn held_title_in(
        &self,
        plugin_key: Option<&str>,
        title_id: &str,
        account_id: &str,
    ) -> Result<Option<AcquireTitle>> {
        let mut matches: Vec<AcquireTitle> = self
            .acquire_titles_named(Some(account_id), title_id)
            .await?
            .into_iter()
            .filter(|title| title.account_id == account_id)
            .filter(|title| plugin_key.is_none_or(|key| title.plugin_key == key))
            .collect();
        matches.sort_by(|a, b| {
            title_match_priority(a, title_id)
                .cmp(&title_match_priority(b, title_id))
                .then_with(|| a.plugin_key.cmp(&b.plugin_key))
        });
        let mut iter = matches.into_iter();
        let Some(best) = iter.next() else {
            return Ok(None);
        };
        if let Some(next) = iter.next() {
            if title_match_priority(&next, title_id) == title_match_priority(&best, title_id)
                && next.plugin_key != best.plugin_key
            {
                return Err(LibraryError::Conflict(format!(
                    "title `{title_id}` on account `{account_id}` is owned by both `{}` and `{}`; pass the plugin key",
                    best.plugin_key, next.plugin_key
                )));
            }
        }
        Ok(Some(best))
    }

    /// True when any account holds a title (SQL `EXISTS`-style read, not a
    /// full fetch).
    ///
    /// A peer writer on the same SQLite file (TRUNCATE journal) can make this
    /// read return `SQLITE_BUSY`. The read is repeated until the lock clears
    /// or the attempt budget is spent.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn has_held_titles(&self) -> Result<bool> {
        lock_retry::retry_read_lock(|| async {
            let found = crate::entities::holdings::Entity::find()
                .filter(crate::entities::holdings::Column::HolderKind.eq("account"))
                .limit(1)
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            Ok(!found.is_empty())
        })
        .await
    }

    /// Records user-defined fields (tags, ratings, finished) for every
    /// person linked to the account that holds the title, on the title's
    /// work, without touching scan metadata.
    ///
    /// Each person keeps their own state, so members sharing the account
    /// do not overwrite one another's; an account no person is linked to
    /// records nothing.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the account holds no title
    /// `title_id` names, [`LibraryError::Conflict`] when the name is
    /// ambiguous, or the database error.
    pub async fn update_user_fields(
        &self,
        title_id: &str,
        account_id: &str,
        fields: &UserBookFields,
    ) -> Result<()> {
        let title = self
            .held_title(title_id, account_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Book, title_id))?;
        let users = self
            .users_linked_to_account(&title.plugin_key, &title.account_id)
            .await?;
        if users.is_empty() {
            return Ok(());
        }
        let Some(work_id) = self
            .works_of_editions(BTreeSet::from([title.edition_id.clone()]))
            .await?
            .remove(&title.edition_id)
        else {
            return Ok(());
        };
        for user_id in users {
            self.set_user_title_state(user_id, &work_id, fields).await?;
        }
        Ok(())
    }

    /// Records the companion PDF state of the title `account_id` holds
    /// that `title_id` names (see [`Self::held_title`]), as
    /// [`Self::set_holding_pdf_status`] records it for that holding.
    ///
    /// # Arguments
    ///
    /// * `title_id` - Holding id, product id, ASIN or ISBN of the title.
    /// * `account_id` - Store account id.
    /// * `status` - The new PDF state.
    /// * `pdf_storage_key` - Object-storage key for the companion PDF.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the account holds no such
    /// title, [`LibraryError::Conflict`] when the name is ambiguous, or the
    /// database error.
    pub async fn set_pdf_status(
        &self,
        title_id: &str,
        account_id: &str,
        status: AcquireStatus,
        pdf_storage_key: Option<&str>,
    ) -> Result<()> {
        let title = self
            .held_title(title_id, account_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Book, title_id))?;
        self.write_pdf_status(
            &title.edition_id,
            &title.holding_id,
            status,
            pdf_storage_key,
        )
        .await
    }

    /// Records the companion PDF state holding `holding_id` (`holdings.id`:
    /// an account's, or a branch's node holding,
    /// [`Self::title_of_holding`]) wrote for the edition its listing sells.
    ///
    /// Once the PDF is acquired, only the holding that acquired it changes
    /// it while that holding exists.
    ///
    /// # Arguments
    ///
    /// * `holding_id` - The holding that wrote the state.
    /// * `status` - The new PDF state.
    /// * `pdf_storage_key` - Object-storage key for the companion PDF.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when no account or node holding
    /// has that id, or the database error.
    pub async fn set_holding_pdf_status(
        &self,
        holding_id: &str,
        status: AcquireStatus,
        pdf_storage_key: Option<&str>,
    ) -> Result<()> {
        let title = self
            .title_of_holding(holding_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Book, holding_id))?;
        self.write_pdf_status(
            &title.edition_id,
            &title.holding_id,
            status,
            pdf_storage_key,
        )
        .await
    }

    /// Records holding `holding_id`'s companion PDF state on edition
    /// `edition_id`'s row as one batch
    /// ([`acquire_state_sql::pdf_status_statements`]): the edition row's
    /// lock, the row when the edition has none, then the guarded PDF
    /// columns.
    ///
    /// # Errors
    ///
    /// Returns the batch's error.
    #[doc(hidden)]
    pub async fn write_pdf_status(
        &self,
        edition_id: &str,
        holding_id: &str,
        status: AcquireStatus,
        pdf_storage_key: Option<&str>,
    ) -> Result<()> {
        let now = now_str();
        let statements = acquire_state_sql::pdf_status_statements(
            edition_id,
            holding_id,
            status,
            pdf_storage_key,
            &now,
        )
        .into_iter()
        .map(|(sql, binds)| crate::store_support::batch::exec(&sql, binds))
        .collect();
        self.execute_host_batch(crate::store_support::batch::request(
            &format!("pdf-status-{}", Uuid::new_v4()),
            statements,
        ))
        .await
        .map(drop)
    }

    /// Returns whether (`title_id`, `account_id`) is on the ignore list.
    ///
    /// # Arguments
    ///
    /// * `title_id` - Product id / ASIN / ISBN used as the title key.
    /// * `account_id` - Store account id.
    ///
    /// # Returns
    ///
    /// `Result<bool>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn is_ignored(&self, title_id: &str, account_id: &str) -> Result<bool> {
        let Some((plugin_key, product_id)) = self.ignore_key(title_id, account_id).await? else {
            return Ok(false);
        };
        Ok(ignored_titles::Entity::find()
            .filter(ignored_titles::Column::PluginKey.eq(plugin_key))
            .filter(ignored_titles::Column::AccountId.eq(account_id))
            .filter(ignored_titles::Column::ProductId.eq(product_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_some())
    }

    /// Adds or removes a title from the per-account ignore list.
    ///
    /// # Arguments
    ///
    /// * `title_id` - Product id / ASIN / ISBN used as the title key.
    /// * `account_id` - Store account id.
    /// * `ignored` - When true, add to the ignore list; when false, remove.
    /// * `reason` - Optional operator note for why the title is ignored.
    ///
    /// # Returns
    ///
    /// `Result<()>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn set_ignored(
        &self,
        title_id: &str,
        account_id: &str,
        ignored: bool,
        reason: Option<&str>,
    ) -> Result<()> {
        let Some((plugin_key, product_id)) = self.ignore_key(title_id, account_id).await? else {
            return Err(LibraryError::not_found(
                EntityKind::Book,
                format!("{title_id} of account {account_id}"),
            ));
        };
        if ignored {
            let existing = ignored_titles::Entity::find()
                .filter(ignored_titles::Column::PluginKey.eq(plugin_key.as_str()))
                .filter(ignored_titles::Column::AccountId.eq(account_id))
                .filter(ignored_titles::Column::ProductId.eq(product_id.as_str()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            if let Some(model) = existing {
                let mut am: ignored_titles::ActiveModel = model.into();
                am.reason = Set(reason.map(str::to_string));
                am.update(&self.db).await.map_err(LibraryError::Orm)?;
            } else {
                let am = ignored_titles::ActiveModel {
                    plugin_key: Set(plugin_key),
                    account_id: Set(account_id.to_string()),
                    product_id: Set(product_id),
                    reason: Set(reason.map(str::to_string)),
                    created_at: Set(now_str()),
                };
                am.insert(&self.db).await.map_err(LibraryError::Orm)?;
            }
        } else {
            ignored_titles::Entity::delete_many()
                .filter(ignored_titles::Column::PluginKey.eq(plugin_key))
                .filter(ignored_titles::Column::AccountId.eq(account_id))
                .filter(ignored_titles::Column::ProductId.eq(product_id))
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
        }
        Ok(())
    }

    /// Resolve the `(plugin_key, product_id)` ignore key for a title. An
    /// unknown title has no owning plugin and cannot be ignored.
    async fn ignore_key(
        &self,
        title_id: &str,
        account_id: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(self
            .held_title(title_id, account_id)
            .await?
            .map(|title| (title.plugin_key, title.product_id)))
    }

    /// Records the acquire state of the title `account_id` holds that
    /// `title_id` names (see [`Self::held_title`]), as
    /// [`Self::set_holding_acquire_status`] records it for that holding.
    ///
    /// # Arguments
    ///
    /// * `title_id` - Holding id, product id, ASIN or ISBN of the title.
    /// * `account_id` - Store account id.
    /// * `status` - Acquire or request status value.
    /// * `storage_key` - Object-storage key for the primary audio artifact.
    /// * `error_message` - Optional failure message to persist.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the account holds no such
    /// title (or it stops holding the edition before the write),
    /// [`LibraryError::Conflict`] when the name is ambiguous, or the
    /// database error.
    pub async fn set_acquire_status(
        &self,
        title_id: &str,
        account_id: &str,
        status: AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        let title = self
            .held_title(title_id, account_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Book, title_id))?;
        self.write_title_acquire_status(&title, status, storage_key, error_message)
            .await
    }

    /// Records the acquire state holding `holding_id` (`holdings.id`: an
    /// account's, or a branch's node holding whose offered copy this
    /// library took) wrote for the edition its listing sells.
    ///
    /// The edition's `edition_acquisitions` row (read with
    /// [`Self::edition_acquisition`]) and the state's event, which names
    /// the holding, are written in one batch; an edition another holding
    /// acquired keeps its state while that holding exists.
    ///
    /// # Arguments
    ///
    /// * `holding_id` - The holding that wrote the state.
    /// * `status` - The new acquire state.
    /// * `storage_key` - Object-storage key for the primary audio artifact.
    /// * `error_message` - Optional failure message to persist.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when no account or node holding
    /// has that id ([`Self::title_of_holding`]) or it no longer holds the
    /// edition, or the database error.
    pub async fn set_holding_acquire_status(
        &self,
        holding_id: &str,
        status: AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        let title = self
            .title_of_holding(holding_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::Book, holding_id))?;
        self.write_title_acquire_status(&title, status, storage_key, error_message)
            .await
    }

    /// Releases edition `title`'s acquired state (writes not acquired
    /// through holding `title`) only while that holding acquired it and no
    /// destination holds a stored copy other than the `losing` copy as it
    /// was read, decided in the
    /// write's batch ([`crate::AcquireWriteGuard::ReleaseUnstored`]).
    ///
    /// # Returns
    ///
    /// True when the edition was released.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the holding no longer holds
    /// the edition, or the database error.
    #[doc(hidden)]
    pub async fn release_unstored_title(
        &self,
        title: &AcquireTitle,
        losing: Option<crate::LosingCopy>,
    ) -> Result<bool> {
        self.write_title_acquire_status_guarded(
            title,
            AcquireStatus::NotAcquired,
            None,
            None,
            crate::AcquireWriteGuard::ReleaseUnstored { losing },
        )
        .await
    }

    /// Writes `title`'s acquire state through [`Self::write_acquire_status`].
    #[doc(hidden)]
    pub async fn write_title_acquire_status(
        &self,
        title: &AcquireTitle,
        status: AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        self.write_title_acquire_status_guarded(
            title,
            status,
            storage_key,
            error_message,
            crate::AcquireWriteGuard::Plain,
        )
        .await
        .map(drop)
    }

    /// Writes `title`'s acquire state under `guard` through
    /// [`Self::write_acquire_status`].
    ///
    /// # Returns
    ///
    /// False when `guard` kept the write from applying.
    async fn write_title_acquire_status_guarded(
        &self,
        title: &AcquireTitle,
        status: AcquireStatus,
        storage_key: Option<&str>,
        error_message: Option<&str>,
        guard: crate::AcquireWriteGuard,
    ) -> Result<bool> {
        let holding = TitleHolding {
            edition_id: title.edition_id.clone(),
            holding_id: title.holding_id.clone(),
        };
        self.write_acquire_status(
            event_outbox::AcquireStatusWrite {
                holding: &holding,
                title: event_outbox::AcquireEventTitle::of_title(title),
                status,
                storage_key,
                error_message,
            },
            guard,
        )
        .await
    }

    /// Apply one acquire state write in one batch: the named atomic
    /// operation, sent to the database plugin on a host and run on the
    /// store's own connection for a store opened without an atomic
    /// backend (local tools and tests), so both apply the same plan.
    ///
    /// # Returns
    ///
    /// False when the write's guard kept it from applying (a release of an
    /// edition another copy still holds), else true.
    async fn write_acquire_status(
        &self,
        write: event_outbox::AcquireStatusWrite<'_>,
        guard: crate::AcquireWriteGuard,
    ) -> Result<bool> {
        let event = event_outbox::acquire_status_event(
            write.title,
            &write.holding.edition_id,
            write.status,
            write.storage_key,
            write.error_message,
        )?;
        let local;
        let atomic: &dyn AtomicTxnBackend = match &self.atomic {
            Some(atomic) => atomic.as_ref(),
            None => {
                local = crate::in_process_atomic::InProcessSqliteAtomic::on(self.db.clone());
                &local
            }
        };
        atomic
            .set_acquire_status(
                write.holding,
                write.status,
                write.storage_key,
                write.error_message,
                event,
                guard,
            )
            .await
    }

    /// Bulk-update acquire status (classic `set-status --force`).
    ///
    /// Walks every account holding (only `account`'s when set) and writes
    /// `status` for each title, keeping its edition's storage key. When
    /// `asins` is non-empty, only titles whose holding id, product id, ISBN
    /// or ASIN one of them names (ignoring ASCII case) are written.
    ///
    /// # Returns
    ///
    /// How many titles were written.
    ///
    /// # Errors
    ///
    /// Returns the first read or write error; titles written before it
    /// stay written.
    pub async fn bulk_set_acquire_status(
        &self,
        account: Option<&str>,
        asins: &[String],
        status: AcquireStatus,
    ) -> Result<u32> {
        let mut updated = 0u32;
        let mut after: Option<String> = None;
        loop {
            let page = self
                .acquire_titles_page(account, after.as_deref(), 64)
                .await?;
            for title in &page.titles {
                if account.is_some_and(|account| title.account_id != account) {
                    continue;
                }
                let named = |id: &str| asins.iter().any(|a| a.eq_ignore_ascii_case(id));
                if !asins.is_empty()
                    && !named(&title.holding_id)
                    && !named(&title.product_id)
                    && !title.isbn.as_deref().is_some_and(named)
                    && !title.asin.as_deref().is_some_and(named)
                {
                    continue;
                }
                let storage_key = title.storage_key.clone();
                self.write_title_acquire_status(title, status, storage_key.as_deref(), None)
                    .await?;
                updated = updated.saturating_add(1);
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        Ok(updated)
    }

    /// List saved quick-filter expressions.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_saved_filters(&self) -> Result<Vec<SavedFilterRecord>> {
        Ok(saved_filters::Entity::find()
            .order_by_asc(saved_filters::Column::Name)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_saved_filter)
            .collect())
    }

    /// Inserts or replaces a named saved library filter query.
    ///
    /// # Arguments
    ///
    /// * `name` - Logical name (filter, secret, …).
    /// * `query` - Saved filter query string.
    ///
    /// # Returns
    ///
    /// `Result<SavedFilterRecord>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn upsert_saved_filter(&self, name: &str, query: &str) -> Result<SavedFilterRecord> {
        let now = now_str();
        let existing = saved_filters::Entity::find()
            .filter(saved_filters::Column::Name.eq(name))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let model = if let Some(model) = existing {
            let mut am: saved_filters::ActiveModel = model.into();
            am.query = Set(query.to_string());
            am.updated_at = Set(now);
            am.update(&self.db).await.map_err(LibraryError::Orm)?
        } else {
            let am = saved_filters::ActiveModel {
                id: NotSet,
                name: Set(name.to_string()),
                query: Set(query.to_string()),
                created_at: Set(now.clone()),
                updated_at: Set(now),
            };
            am.insert(&self.db).await.map_err(LibraryError::Orm)?
        };
        Ok(map_saved_filter(model))
    }

    /// Loads a saved filter by name, if present.
    ///
    /// # Arguments
    ///
    /// * `name` - Logical name (filter, secret, …).
    ///
    /// # Returns
    ///
    /// `Result<Option<SavedFilterRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_saved_filter(&self, name: &str) -> Result<Option<SavedFilterRecord>> {
        Ok(saved_filters::Entity::find()
            .filter(saved_filters::Column::Name.eq(name))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_saved_filter))
    }

    /// Deletes a saved filter by name.
    ///
    /// # Arguments
    ///
    /// * `name` - Logical name (filter, secret, …).
    ///
    /// # Returns
    ///
    /// `Result<()>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn delete_saved_filter(&self, name: &str) -> Result<()> {
        let res = saved_filters::Entity::delete_many()
            .filter(saved_filters::Column::Name.eq(name))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if res.rows_affected == 0 {
            return Err(LibraryError::not_found(EntityKind::SavedFilter, name));
        }
        Ok(())
    }

    /// Counts the library's held works per acquire status in a grouped
    /// read of the page index (`library_work_rows`), where each work has the
    /// furthest state any of its editions reached; the groups are read in
    /// pages sized to the database plugin's `maxResultRows`.
    ///
    /// # Returns
    ///
    /// The count for each [`AcquireStatus`] and the total. A row with a
    /// status this build does not know is counted in the total only.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn count_works_by_status(&self) -> Result<AcquireStatusCounts> {
        /// One group of the read, decoded by column name: the host database
        /// proxy does not keep the select order, so a positional tuple
        /// read could swap the columns.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct StatusCount {
            /// The group's `acquire_status` wire string.
            acquire_status: String,
            /// Works in the group.
            n: i64,
        }
        lock_retry::retry_read_lock(|| async {
            // The groups are read in pages of at most one reply's rows,
            // each starting after the last status of the one before.
            let page = keyset::result_page(self);
            let mut rows: Vec<StatusCount> = Vec::new();
            loop {
                let mut query = library_work_rows::Entity::find()
                    .select_only()
                    .column(library_work_rows::Column::AcquireStatus)
                    .column_as(library_work_rows::Column::WorkId.count(), "n")
                    .filter(library_work_rows::Column::HoldingCount.gt(0));
                if let Some(last) = rows.last() {
                    query = query.filter(
                        library_work_rows::Column::AcquireStatus.gt(last.acquire_status.clone()),
                    );
                }
                let groups = query
                    .group_by(library_work_rows::Column::AcquireStatus)
                    .order_by_asc(library_work_rows::Column::AcquireStatus)
                    .limit(page)
                    .into_model::<StatusCount>()
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?;
                let full = u64::try_from(groups.len()).unwrap_or(u64::MAX) >= page;
                rows.extend(groups);
                if !full {
                    break;
                }
            }
            let mut counts = AcquireStatusCounts::default();
            for StatusCount {
                acquire_status: status,
                n,
            } in rows
            {
                counts.total += n;
                match AcquireStatus::parse(&status) {
                    Some(AcquireStatus::NotAcquired) => counts.not_acquired += n,
                    Some(AcquireStatus::Queued) => counts.queued += n,
                    Some(AcquireStatus::Downloading) => counts.downloading += n,
                    Some(AcquireStatus::Acquired) => counts.acquired += n,
                    Some(AcquireStatus::Error) => counts.error += n,
                    None => {}
                }
            }
            Ok(counts)
        })
        .await
    }

    /// Inserts or updates listening progress for a title.
    ///
    /// # Arguments
    ///
    /// * `row` - `row` argument for this call.
    ///
    /// # Returns
    ///
    /// `Result<ListeningProgressRecord>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn upsert_listening_progress(
        &self,
        row: &NewListeningProgress,
    ) -> Result<ListeningProgressRecord> {
        let now = now_str();
        let existing = listening_progress::Entity::find()
            .filter(listening_progress::Column::Provider.eq(row.provider.as_str()))
            .filter(listening_progress::Column::ExternalUserId.eq(row.external_user_id.as_str()))
            .filter(listening_progress::Column::ExternalItemId.eq(row.external_item_id.as_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let model = if let Some(existing) = existing {
            let coalesce = |new: Option<String>, old: Option<String>| new.or(old);
            let mut am: listening_progress::ActiveModel = existing.clone().into();
            am.identity_id = Set(row.identity_id.or(existing.identity_id));
            am.work_id = Set(row.work_id.clone());
            am.edition_id = Set(coalesce(
                row.edition_id.clone(),
                existing.edition_id.clone(),
            ));
            am.progress = Set(row.progress);
            am.current_time_seconds = Set(row.current_time_seconds);
            am.duration_seconds = Set(row.duration_seconds);
            am.is_finished = Set(i64::from(row.is_finished));
            am.last_listened_at = Set(row
                .last_listened_at
                .map(|d| d.to_rfc3339())
                .or(existing.last_listened_at.clone()));
            am.updated_at = Set(now);
            am.update(&self.db).await.map_err(LibraryError::Orm)?
        } else {
            let am = listening_progress::ActiveModel {
                id: NotSet,
                identity_id: Set(row.identity_id),
                provider: Set(row.provider.clone()),
                external_user_id: Set(row.external_user_id.clone()),
                work_id: Set(row.work_id.clone()),
                edition_id: Set(row.edition_id.clone()),
                external_item_id: Set(row.external_item_id.clone()),
                progress: Set(row.progress),
                current_time_seconds: Set(row.current_time_seconds),
                duration_seconds: Set(row.duration_seconds),
                is_finished: Set(i64::from(row.is_finished)),
                last_listened_at: Set(row.last_listened_at.map(|d| d.to_rfc3339())),
                updated_at: Set(now),
            };
            am.insert(&self.db).await.map_err(LibraryError::Orm)?
        };
        Ok(map_listening(model))
    }

    /// Loads listening progress for one identity and book.
    ///
    /// # Arguments
    ///
    /// * `provider` - External provider id.
    /// * `external_user_id` - User id at the external provider.
    /// * `external_item_id` - `external_item_id` argument for this call.
    ///
    /// # Returns
    ///
    /// `Result<Option<ListeningProgressRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_listening_progress(
        &self,
        provider: &str,
        external_user_id: &str,
        external_item_id: &str,
    ) -> Result<Option<ListeningProgressRecord>> {
        Ok(listening_progress::Entity::find()
            .filter(listening_progress::Column::Provider.eq(provider))
            .filter(listening_progress::Column::ExternalUserId.eq(external_user_id))
            .filter(listening_progress::Column::ExternalItemId.eq(external_item_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_listening))
    }

    /// Lists listening progress rows for an identity.
    ///
    /// # Arguments
    ///
    /// * `external_user_id` - User id at the external provider.
    ///
    /// # Returns
    ///
    /// `Result<Vec<ListeningProgressRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn list_listening_progress(
        &self,
        external_user_id: Option<&str>,
    ) -> Result<Vec<ListeningProgressRecord>> {
        let mut query = listening_progress::Entity::find();
        if let Some(uid) = external_user_id {
            query = query.filter(listening_progress::Column::ExternalUserId.eq(uid));
        }
        let mut rows: Vec<ListeningProgressRecord> = query
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_listening)
            .collect();
        // ORDER BY COALESCE(last_listened_at, updated_at) DESC.
        rows.sort_by(|a, b| {
            let ka = a.last_listened_at.unwrap_or(a.updated_at);
            let kb = b.last_listened_at.unwrap_or(b.updated_at);
            kb.cmp(&ka)
        });
        Ok(rows)
    }

    /// Creates a wishlist / title-request row.
    ///
    /// # Arguments
    ///
    /// * `req` - Insert / update request payload.
    ///
    /// # Returns
    ///
    /// `Result<TitleRequestRecord>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn create_title_request(&self, req: &NewTitleRequest) -> Result<TitleRequestRecord> {
        self.create_title_request_for(req, None, personal_events::ChangeOrigin::Import)
            .await
    }

    /// Creates a wishlist / title-request row for a known work.
    ///
    /// A wish that names a store edition the server looked up is for that
    /// listing's work: its resolution in the shared pool, with no holding.
    /// Without one, the wish's text and identifiers find or make the work
    /// ([`Self::work_for_wish`]).
    ///
    /// # Arguments
    ///
    /// * `req` - Insert / update request payload.
    /// * `work` - The work (and edition) of a pooled listing the wish
    ///   names, or `None` to resolve it from `req`.
    /// * `origin` - Who wished, for the event.
    ///
    /// # Returns
    ///
    /// The new wish, or the caller's open wish for the same work.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn create_title_request_for(
        &self,
        req: &NewTitleRequest,
        work: Option<&WishWork>,
        origin: personal_events::ChangeOrigin<'_>,
    ) -> Result<TitleRequestRecord> {
        let book = work.map_or(WishBook::Described, WishBook::Known);
        self.create_wish(req, book, origin).await
    }

    /// Creates a wishlist row for `book`, as
    /// [`Self::create_title_request_for`] says.
    ///
    /// A wish for a [`WishBook::Unplaced`] book is always a row of its own:
    /// its title may match a wish for another recording of the work, and
    /// which one was meant is not known until a store placed it. The drain
    /// that places it folds it into that wish when they are the same.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    async fn create_wish(
        &self,
        req: &NewTitleRequest,
        book: WishBook<'_>,
        origin: personal_events::ChangeOrigin<'_>,
    ) -> Result<TitleRequestRecord> {
        let decoded;
        let req = if req.needs_html_entity_decode() {
            decoded = {
                let mut r = req.clone();
                r.decode_html_entities();
                r
            };
            &decoded
        } else {
            req
        };
        let now = now_str();
        let uuid = req
            .uuid
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        // The wish names its work; wishing twice for one work in one kind
        // of recording is one wish.
        let (work_id, edition_id) = match &book {
            WishBook::Known(work) => (work.work_id.clone(), work.edition_id.clone()),
            WishBook::Described | WishBook::Unplaced(_) => {
                self.work_for_wish(&crate::TitleQuery {
                    title: &req.title,
                    authors: req.authors.as_deref(),
                    asin: req.asin.as_deref(),
                    isbn: req.isbn.as_deref(),
                    series: None,
                    series_index: None,
                })
                .await?
            }
        };
        // A refinement another request won is looked up again: the wish
        // may now name another track, and this one needs a wish of its own.
        // A wish that names an edition (an ASIN or ISBN) whose track the
        // library does not know (no edition placed yet, or one naming no
        // recording) is not a wish for any recording: its track is unknown
        // until intake pools the edition, so it joins only a wish whose
        // edition names no track either, never one for a named recording
        // nor another wish whose edition is not placed yet (its recording
        // may differ).
        let names_identifier = req.asin.as_deref().is_some_and(|a| !a.trim().is_empty())
            || req.isbn.as_deref().is_some_and(|i| !i.trim().is_empty());
        let provisional = names_identifier
            && match edition_id.as_deref() {
                None => true,
                Some(edition) => !self
                    .wish_tracks(&[edition.to_string()])
                    .await?
                    .contains_key(edition),
            };
        // An identifier that did reach an edition places the book after all.
        let unplaced = matches!(book, WishBook::Unplaced(_)) && edition_id.is_none();
        for _ in 0..3 {
            if unplaced {
                break;
            }
            let found = if provisional {
                self.find_open_trackless_wish(req.identity_id, &work_id)
                    .await?
            } else {
                self.find_open_wishlist(req.identity_id, &work_id, edition_id.as_deref())
                    .await?
            };
            let Some(existing) = found else {
                break;
            };
            // The wish was chosen as it read; another request may have
            // given it a track since, and then it is no longer trackless.
            if provisional && !self.title_request_is_as_read(&existing).await? {
                continue;
            }
            let existing = match self
                .refine_title_request(&existing, edition_id.as_deref())
                .await?
            {
                Refined::Kept(existing) => existing,
                Refined::Changed(existing) => {
                    self.after_wish_change(
                        &existing.uuid,
                        existing.identity_id,
                        Some(WishChange::Updated),
                        origin,
                    )
                    .await;
                    existing
                }
                Refined::Lost => continue,
            };
            return self
                .backfill_title_request_cover(&existing, req.cover_url.as_deref())
                .await;
        }

        // Written with the row, so no other wish takes it for a wish for any
        // recording in between.
        let named_as = match book {
            WishBook::Unplaced(name) => Some(
                serde_json::to_string(&[name]).map_err(|err| LibraryError::Other(err.into()))?,
            ),
            WishBook::Known(_) | WishBook::Described => None,
        };
        let am = title_requests::ActiveModel {
            id: NotSet,
            uuid: Set(uuid),
            identity_id: Set(req.identity_id),
            work_id: Set(work_id),
            edition_id: Set(edition_id),
            notes: Set(req.notes.clone()),
            status: Set(req.status.as_str().to_string()),
            preferred_source: NotSet,
            resolved_edition_id: Set(req.resolved_edition_id.clone()),
            cover_url: Set(req.cover_url.clone()),
            named_as: Set(named_as),
            created_at: Set(now.clone()),
            updated_at: Set(now),
        };
        let model = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
        let change = WishChange::between(RequestStatus::Cancelled, req.status);
        self.after_wish_change(&model.uuid, model.identity_id, change, origin)
            .await;
        self.get_title_request_by_id(model.id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, model.uuid))
    }

    /// Upsert per-storefront snapshots for a wishlist row, then return the merged record.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn upsert_title_request_sources(
        &self,
        title_request_id: i64,
        sources: &[NewTitleRequestSource],
    ) -> Result<TitleRequestRecord> {
        let now = now_str();
        // Whether a snapshot's series, genres or synopsis changed: the text
        // a wished work is embedded from when the work itself lacks them.
        let mut text_changed = false;
        for src in sources {
            let decoded;
            let src = if src.needs_html_entity_decode() {
                decoded = {
                    let mut s = src.clone();
                    s.decode_html_entities();
                    s
                };
                &decoded
            } else {
                src
            };
            let source = src.source.trim().to_ascii_lowercase();
            let product_id = src.product_id.trim();
            if source.is_empty() || product_id.is_empty() {
                continue;
            }
            let existing = title_request_sources::Entity::find()
                .filter(title_request_sources::Column::TitleRequestId.eq(title_request_id))
                .filter(title_request_sources::Column::Source.eq(&source))
                .filter(title_request_sources::Column::ProductId.eq(product_id))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            if let Some(model) = existing {
                let before = (
                    model.series.clone(),
                    model.categories.clone(),
                    model.description.clone(),
                );
                let am = merged_source_active(model, src, &now);
                let stored = am.update(&self.db).await.map_err(LibraryError::Orm)?;
                text_changed |= before != (stored.series, stored.categories, stored.description);
            } else {
                let am = title_request_sources::ActiveModel {
                    id: NotSet,
                    title_request_id: Set(title_request_id),
                    source: Set(source),
                    product_id: Set(product_id.to_string()),
                    title: Set(trim_opt(src.title.as_deref())),
                    subtitle: Set(trim_opt(src.subtitle.as_deref())),
                    authors: Set(trim_opt(src.authors.as_deref())),
                    narrators: Set(trim_opt(src.narrators.as_deref())),
                    series: Set(trim_opt(src.series.as_deref())),
                    series_index: Set(trim_opt(src.series_index.as_deref())),
                    asin: Set(trim_opt(src.asin.as_deref())),
                    isbn: Set(trim_opt(src.isbn.as_deref())),
                    description: Set(trim_opt(src.description.as_deref())),
                    publisher: Set(trim_opt(src.publisher.as_deref())),
                    length_minutes: Set(src.length_minutes),
                    published_at: Set(trim_opt(src.published_at.as_deref())),
                    categories: Set(trim_opt(src.categories.as_deref())),
                    language: Set(trim_opt(src.language.as_deref())),
                    cover_url: Set(trim_opt(src.cover_url.as_deref())),
                    url: Set(trim_opt(src.url.as_deref())),
                    price_cents: Set(src.price_cents),
                    currency: Set(trim_opt(src.currency.as_deref())),
                    price_label: Set(trim_opt(src.price_label.as_deref())),
                    list_price_cents: Set(src.list_price_cents),
                    list_price_label: Set(trim_opt(src.list_price_label.as_deref())),
                    member_price_cents: Set(src.member_price_cents),
                    member_price_label: Set(trim_opt(src.member_price_label.as_deref())),
                    observed_at: Set(Some(now.clone())),
                    listing_id: Set(src.listing_id.clone()),
                    created_at: Set(now.clone()),
                    updated_at: Set(now.clone()),
                };
                let stored = am.insert(&self.db).await.map_err(LibraryError::Orm)?;
                text_changed |= stored.series.is_some()
                    || stored.categories.is_some()
                    || stored.description.is_some();
            }
        }
        if text_changed {
            // What a wish knows of its book is part of what a taste is built
            // from: one built before this reads as stale, and one being
            // built is not published.
            self.bump_taste_inputs(taste_inputs::TasteInputKey::Evidence)
                .await?;
        }
        let mut row = self
            .get_title_request_by_id(title_request_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, title_request_id))?;
        // Persist merged identity fields onto the parent when still blank.
        if let Some(model) = title_requests::Entity::find_by_id(title_request_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        {
            let mut am: title_requests::ActiveModel = model.clone().into();
            let mut dirty = false;
            if model
                .cover_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                if let Some(c) = row
                    .cover_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    am.cover_url = Set(Some(c.to_string()));
                    dirty = true;
                }
            }
            if dirty {
                am.updated_at = Set(now_str());
                am.update(&self.db).await.map_err(LibraryError::Orm)?;
                row = self
                    .get_title_request_by_id(title_request_id)
                    .await?
                    .unwrap_or(row);
            }
        }
        Ok(row)
    }

    /// Lists per-storefront snapshots for a title request.
    ///
    /// # Arguments
    ///
    /// * `title_request_id` - `title_request_id` argument for this call.
    ///
    /// # Returns
    ///
    /// `Result<Vec<TitleRequestSourceRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn list_title_request_sources(
        &self,
        title_request_id: i64,
    ) -> Result<Vec<TitleRequestSourceRecord>> {
        Ok(title_request_sources::Entity::find()
            .filter(title_request_sources::Column::TitleRequestId.eq(title_request_id))
            .order_by_asc(title_request_sources::Column::Source)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_source)
            .collect())
    }

    /// Loads one wishlist title request and attaches merged storefront sources.
    async fn get_title_request_by_id(&self, id: i64) -> Result<Option<TitleRequestRecord>> {
        let Some(model) = title_requests::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(self.hydrate_requests(vec![model]).await?.pop())
    }

    /// Turns stored wish rows into records: each wish's title and authors
    /// from its work, its storefront sources merged in, and the card key
    /// derived from both. Works, credits and sources are read in chunked
    /// bulk lookups, not per wish.
    ///
    /// # Arguments
    ///
    /// * `models` - Stored wish rows, in the order to return them.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn hydrate_requests(
        &self,
        models: Vec<title_requests::Model>,
    ) -> Result<Vec<TitleRequestRecord>> {
        if models.is_empty() {
            return Ok(Vec::new());
        }
        let work_ids: Vec<String> = models
            .iter()
            .map(|m| m.work_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let works = self.works_by_ids(&work_ids).await?;
        let edition_ids: Vec<String> = models
            .iter()
            .filter_map(|m| m.edition_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let edition_codes = self.edition_asin_isbn(&edition_ids).await?;
        let tracks = self.wish_tracks(&edition_ids).await?;
        let ids: Vec<i64> = models.iter().map(|m| m.id).collect();
        let mut by_id: std::collections::HashMap<i64, Vec<TitleRequestSourceRecord>> =
            std::collections::HashMap::new();
        let sources = library_model::find_chunked_paged_by(
            self,
            &ids,
            &[
                title_request_sources::Column::Source,
                title_request_sources::Column::Id,
            ],
            |part| {
                title_request_sources::Entity::find().filter(
                    title_request_sources::Column::TitleRequestId.is_in(part.iter().copied()),
                )
            },
        )
        .await?;
        for source in sources {
            by_id
                .entry(source.title_request_id)
                .or_default()
                .push(map_source(source));
        }
        Ok(models
            .into_iter()
            .map(|model| {
                let id = model.id;
                let mut row = map_request(model);
                if let Some(work) = works.get(&row.work_id) {
                    row.title.clone_from(&work.title);
                    row.authors = (!work.credits.is_empty()).then(|| work.credits.join(", "));
                }
                row.sources = by_id.remove(&id).unwrap_or_default();
                row.recording = row
                    .edition_id
                    .as_ref()
                    .and_then(|edition| tracks.get(edition))
                    .cloned();
                apply_merged_sources(&mut row);
                // The edition the wish named carries the identifiers it was
                // resolved from, when no store source names them.
                if let Some((asin, isbn)) = row
                    .edition_id
                    .as_ref()
                    .and_then(|edition| edition_codes.get(edition))
                {
                    if row.asin.is_none() {
                        row.asin.clone_from(asin);
                    }
                    if row.isbn.is_none() {
                        row.isbn.clone_from(isbn);
                    }
                }
                row.work_key = fallback_work_key(
                    &row.title,
                    row.authors.as_deref(),
                    row.asin.as_deref(),
                    row.isbn.as_deref(),
                );
                row
            })
            .collect())
    }

    /// The first ASIN and ISBN each edition carries, read in chunked bulk
    /// queries.
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - Edition ids to read.
    ///
    /// # Returns
    ///
    /// `(asin, isbn)` per edition that carries either; values are taken in
    /// value order so the answer is stable.
    ///
    /// # Errors
    ///
    /// Returns the database read error.
    async fn edition_asin_isbn(
        &self,
        edition_ids: &[String],
    ) -> Result<std::collections::HashMap<String, (Option<String>, Option<String>)>> {
        use crate::entities::edition_identifiers::{Column, Entity};
        let mut out: std::collections::HashMap<String, (Option<String>, Option<String>)> =
            std::collections::HashMap::new();
        let codes = library_model::find_chunked_paged(
            self,
            edition_ids,
            &[
                Column::EditionId,
                Column::Scheme,
                Column::Value,
                Column::Marketplace,
            ],
            |part| {
                Entity::find()
                    .filter(Column::EditionId.is_in(part.iter().cloned()))
                    .filter(Column::Scheme.is_in([
                        bookclerk_resolve::IdentifierScheme::Asin.as_str(),
                        bookclerk_resolve::IdentifierScheme::Isbn.as_str(),
                    ]))
            },
        )
        .await?;
        for code in codes {
            let entry = out.entry(code.edition_id).or_default();
            let slot = if code.scheme == bookclerk_resolve::IdentifierScheme::Asin.as_str() {
                &mut entry.0
            } else {
                &mut entry.1
            };
            if slot.is_none() {
                *slot = Some(code.value);
            }
        }
        Ok(out)
    }

    /// Fill `cover_url` on an open wishlist row when the client later supplies one.
    async fn backfill_title_request_cover(
        &self,
        existing: &TitleRequestRecord,
        cover_url: Option<&str>,
    ) -> Result<TitleRequestRecord> {
        let cover = cover_url.map(str::trim).filter(|s| !s.is_empty());
        let Some(cover) = cover else {
            return Ok(existing.clone());
        };
        if existing
            .cover_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
        {
            return Ok(existing.clone());
        }
        let model = title_requests::Entity::find_by_id(existing.id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, &existing.uuid))?;
        let mut am: title_requests::ActiveModel = model.into();
        am.cover_url = Set(Some(cover.to_string()));
        am.updated_at = Set(now_str());
        let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
        self.hydrate_requests(vec![model])
            .await?
            .pop()
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, &existing.uuid))
    }

    /// Lets an open wish for any recording take the track of `edition_id`,
    /// when the edition names one: the person has now said which recording
    /// they want.
    ///
    /// The write applies only while the wish is still open and still names
    /// the edition `existing` was read with, so two requests naming
    /// different tracks cannot overwrite each other, and a wish cancelled
    /// meanwhile is not reopened.
    ///
    /// # Returns
    ///
    /// [`Refined::Kept`] when nothing needed changing, [`Refined::Changed`]
    /// with the wish as written, or [`Refined::Lost`] when the wish changed
    /// first (look it up again).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or the write fails.
    #[doc(hidden)]
    pub async fn refine_title_request(
        &self,
        existing: &TitleRequestRecord,
        edition_id: Option<&str>,
    ) -> Result<Refined> {
        let Some(new_edition) = edition_id else {
            return Ok(Refined::Kept(existing.clone()));
        };
        if existing.recording.is_some() || existing.edition_id.as_deref() == Some(new_edition) {
            return Ok(Refined::Kept(existing.clone()));
        }
        if !self
            .wish_tracks(&[new_edition.to_string()])
            .await?
            .contains_key(new_edition)
        {
            return Ok(Refined::Kept(existing.clone()));
        }
        let mut update = title_requests::Entity::update_many()
            .col_expr(
                title_requests::Column::EditionId,
                sea_orm::sea_query::Expr::value(Some(new_edition.to_string())),
            )
            .col_expr(
                title_requests::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_str()),
            )
            .filter(title_requests::Column::Id.eq(existing.id))
            .filter(title_requests::Column::WorkId.eq(existing.work_id.as_str()))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()));
        update = match existing.edition_id.as_deref() {
            Some(old) => update.filter(title_requests::Column::EditionId.eq(old)),
            None => update.filter(title_requests::Column::EditionId.is_null()),
        };
        let written = update
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected;
        if written == 0 {
            return Ok(Refined::Lost);
        }
        let model = title_requests::Entity::find_by_id(existing.id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, &existing.uuid))?;
        Ok(self
            .hydrate_requests(vec![model])
            .await?
            .pop()
            .map_or(Refined::Lost, Refined::Changed))
    }

    /// Whether `existing` is still open and names the work and edition it
    /// was read with.
    ///
    /// The check is a guarded write of the wish's `updated_at`, so it is
    /// atomic with any other guarded write to the wish.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    async fn title_request_is_as_read(&self, existing: &TitleRequestRecord) -> Result<bool> {
        let mut update = title_requests::Entity::update_many()
            .col_expr(
                title_requests::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_str()),
            )
            .filter(title_requests::Column::Id.eq(existing.id))
            .filter(title_requests::Column::WorkId.eq(existing.work_id.as_str()))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()));
        update = match existing.edition_id.as_deref() {
            Some(edition) => update.filter(title_requests::Column::EditionId.eq(edition)),
            None => update.filter(title_requests::Column::EditionId.is_null()),
        };
        let written = update
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected;
        Ok(written > 0)
    }

    /// Open wish of this identity for `work_id` in the kind of recording
    /// `edition_id` is, if any.
    ///
    /// Wishes for one work in one kind of recording are one wish; a wish
    /// for the dramatised recording is not the same wish as one for the
    /// narrated book. A wish for any recording (no edition, or one naming
    /// no track; see [`LibraryStore::wish_tracks`]) and the person's wish
    /// for one track are the same wish too, either way round: a new wish
    /// for any recording returns the person's newest wish for the work,
    /// whatever track it names, and a new wish for one track returns their
    /// wish for any recording when they have no wish for that track.
    ///
    /// A wish a plugin made by a name no store has placed yet is passed
    /// over: which recording it is for is not known.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - The wisher's portal identity; `None` for the operator.
    /// * `work_id` - The work wished for.
    /// * `edition_id` - The edition the new wish names, whose track the
    ///   existing wish must share.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn find_open_wishlist(
        &self,
        identity_id: Option<i64>,
        work_id: &str,
        edition_id: Option<&str>,
    ) -> Result<Option<TitleRequestRecord>> {
        self.find_open_wishlist_except(identity_id, work_id, edition_id, None)
            .await
    }

    /// The wisher's newest open wish for `work_id` whose edition names no
    /// kind of recording, for a new wish whose own track is not known yet.
    ///
    /// A wish with no edition at all is passed over: it may be another
    /// wish whose edition the pool cannot place yet, for another
    /// recording.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn find_open_trackless_wish(
        &self,
        identity_id: Option<i64>,
        work_id: &str,
    ) -> Result<Option<TitleRequestRecord>> {
        let mut query = title_requests::Entity::find()
            .filter(title_requests::Column::WorkId.eq(work_id))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .order_by_desc(title_requests::Column::CreatedAt)
            .order_by_desc(title_requests::Column::Id);
        query = match identity_id {
            Some(id) => query.filter(title_requests::Column::IdentityId.eq(id)),
            None => query.filter(title_requests::Column::IdentityId.is_null()),
        };
        let mut rows = query.all(&self.db).await.map_err(LibraryError::Orm)?;
        let editions: Vec<String> = rows.iter().filter_map(|r| r.edition_id.clone()).collect();
        let tracks = self.wish_tracks(&editions).await?;
        let Some(position) = rows.iter().position(|r| {
            r.edition_id
                .as_ref()
                .is_some_and(|e| !tracks.contains_key(e))
        }) else {
            return Ok(None);
        };
        let model = rows.swap_remove(position);
        Ok(self.hydrate_requests(vec![model]).await?.pop())
    }

    /// [`find_open_wishlist`](Self::find_open_wishlist), passing over the
    /// wish `except` (a wish looking for its own duplicate), so it cannot
    /// hide another wish that matches.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub(crate) async fn find_open_wishlist_except(
        &self,
        identity_id: Option<i64>,
        work_id: &str,
        edition_id: Option<&str>,
        except: Option<&str>,
    ) -> Result<Option<TitleRequestRecord>> {
        let mut query = title_requests::Entity::find()
            .filter(title_requests::Column::WorkId.eq(work_id))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .order_by_desc(title_requests::Column::CreatedAt)
            .order_by_desc(title_requests::Column::Id);
        query = match identity_id {
            Some(id) => query.filter(title_requests::Column::IdentityId.eq(id)),
            None => query.filter(title_requests::Column::IdentityId.is_null()),
        };
        if let Some(uuid) = except {
            query = query.filter(title_requests::Column::Uuid.ne(uuid));
        }
        let mut rows = query.all(&self.db).await.map_err(LibraryError::Orm)?;
        rows.retain(|row| row.edition_id.is_some() || row.named_as.is_none());
        if rows.is_empty() {
            return Ok(None);
        }
        let editions: Vec<String> = rows
            .iter()
            .filter_map(|r| r.edition_id.clone())
            .chain(edition_id.map(str::to_string))
            .collect();
        let tracks = self.wish_tracks(&editions).await?;
        let wanted = edition_id.and_then(|e| tracks.get(e));
        let track_of =
            |r: &title_requests::Model| r.edition_id.as_ref().and_then(|e| tracks.get(e));
        // The same track first; a wish for any recording (no track) folds
        // with a wish for one, either way round.
        let position = rows.iter().position(|r| track_of(r) == wanted).or_else(|| {
            rows.iter()
                .position(|r| wanted.is_none() || track_of(r).is_none())
        });
        let Some(model) = position.map(|i| rows.swap_remove(i)) else {
            return Ok(None);
        };
        Ok(self.hydrate_requests(vec![model]).await?.pop())
    }

    /// Personal open wishlist for a portal identity, or operator (`identity_id` null).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_wishlist(&self, identity_id: Option<i64>) -> Result<Vec<TitleRequestRecord>> {
        let mut query = title_requests::Entity::find()
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .order_by_desc(title_requests::Column::CreatedAt);
        query = match identity_id {
            Some(id) => query.filter(title_requests::Column::IdentityId.eq(id)),
            None => query.filter(title_requests::Column::IdentityId.is_null()),
        };
        let rows = query.all(&self.db).await.map_err(LibraryError::Orm)?;
        self.hydrate_requests(rows).await
    }

    /// Global request queue: open wishes grouped by their work and the
    /// kind of recording they name ([`GlobalQueueEntry::recording`]).
    ///
    /// Sorted by wish count as a simple default; Discover re-ranks with local
    /// taste plus a heavy per-wisher boost for the Wishlist sidebar.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn list_global_request_queue(&self) -> Result<Vec<GlobalQueueEntry>> {
        let open = self.list_title_requests(Some(RequestStatus::Open)).await?;
        self.group_open_requests(open).await
    }

    /// Open wishlist entries for the given works, with the same merged store
    /// metadata as the global queue. Unrelated wishes are never hydrated.
    ///
    /// # Errors
    ///
    /// Returns the database read error.
    pub async fn request_queue_for_works(
        &self,
        work_ids: &[String],
    ) -> Result<Vec<GlobalQueueEntry>> {
        let mut ids = work_ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let mut rows =
            library_model::find_chunked_paged(self, &ids, &[title_requests::Column::Id], |part| {
                title_requests::Entity::find()
                    .filter(title_requests::Column::WorkId.is_in(part.iter().cloned()))
                    .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            })
            .await?;
        // Preserve the global queue's newest-first grouping order.
        rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        self.group_open_requests(self.hydrate_requests(rows).await?)
            .await
    }

    /// Merges the open wishes selected by a global or work-scoped queue read.
    async fn group_open_requests(
        &self,
        open: Vec<TitleRequestRecord>,
    ) -> Result<Vec<GlobalQueueEntry>> {
        let identity_ids: Vec<i64> = open.iter().filter_map(|r| r.identity_id).collect();
        let identities = self.portal_identities_by_ids(&identity_ids).await?;
        let user_ids: Vec<i64> = identities.values().filter_map(|i| i.user_id).collect();
        let users = self.users_by_ids(&user_ids).await?;
        // A wish for any recording of a work joins the work's entry when
        // every other wish for it names one track; with several tracks
        // wished for, it stays an entry of its own.
        let mut tracks_of: std::collections::HashMap<&str, BTreeSet<&RecordingTrack>> =
            std::collections::HashMap::new();
        for row in &open {
            if let Some(track) = row.recording.as_ref() {
                tracks_of
                    .entry(row.work_id.as_str())
                    .or_default()
                    .insert(track);
            }
        }
        let sole_track: std::collections::HashMap<String, RecordingTrack> = tracks_of
            .into_iter()
            .filter(|(_, tracks)| tracks.len() == 1)
            .filter_map(|(work, tracks)| {
                tracks
                    .into_iter()
                    .next()
                    .map(|t| (work.to_string(), t.clone()))
            })
            .collect();
        let mut by_key: std::collections::HashMap<String, GlobalQueueEntry> =
            std::collections::HashMap::new();
        // A tracked entry names the edition of its newest wish that names
        // the track, whatever wish for any recording joined it later.
        let mut named_edition: std::collections::HashMap<String, (chrono::DateTime<Utc>, String)> =
            std::collections::HashMap::new();
        for row in open {
            let wisher = queue_wisher_for(row.identity_id, &identities, &users);
            let recording = row
                .recording
                .clone()
                .or_else(|| sole_track.get(&row.work_id).cloned());
            let key = crate::models::queue_entry_key(&row.work_id, recording.as_ref());
            if let (Some(_), Some(edition)) = (row.recording.as_ref(), row.edition_id.as_ref()) {
                let newer = named_edition
                    .get(&key)
                    .is_none_or(|(at, _)| row.created_at > *at);
                if newer {
                    named_edition.insert(key.clone(), (row.created_at, edition.clone()));
                }
            }
            match by_key.entry(key) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    let own_track_only =
                        recording.is_some() && !sole_track.contains_key(&row.work_id);
                    let mut entry = GlobalQueueEntry {
                        work_key: row.work_key,
                        work_id: row.work_id,
                        recording,
                        own_track_only,
                        edition_id: row.edition_id,
                        expression_id: None,
                        title: row.title,
                        authors: row.authors,
                        asin: row.asin,
                        isbn: row.isbn,
                        cover_url: row.cover_url,
                        description: row.description,
                        subtitle: row.subtitle,
                        narrators: row.narrators,
                        series: row.series,
                        series_index: row.series_index,
                        publisher: row.publisher,
                        length_minutes: row.length_minutes,
                        published_at: row.published_at,
                        genres: row.genres,
                        language: row.language,
                        store_editions: row.store_editions,
                        purchase_hints: row.purchase_hints,
                        wish_count: 1,
                        wishers: Vec::new(),
                        sample_uuids: vec![row.uuid],
                        first_requested_at: row.created_at,
                        last_requested_at: row.created_at,
                    };
                    entry.push_wisher(wisher);
                    e.insert(entry);
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let entry = e.get_mut();
                    entry.wish_count += 1;
                    entry.push_wisher(wisher);
                    if entry.sample_uuids.len() < 8 {
                        entry.sample_uuids.push(row.uuid);
                    }
                    if entry.cover_url.as_deref().unwrap_or("").trim().is_empty()
                        && !row.cover_url.as_deref().unwrap_or("").trim().is_empty()
                    {
                        entry.cover_url = row.cover_url.clone();
                    }
                    entry.description = crate::wishlist_merge::pick_better_description(
                        entry.description.as_deref(),
                        row.description.as_deref(),
                    );
                    for ed in row.store_editions {
                        if !entry
                            .store_editions
                            .iter()
                            .any(|e| e.source == ed.source && e.product_id == ed.product_id)
                        {
                            entry.store_editions.push(ed);
                        }
                    }
                    for hint in row.purchase_hints {
                        if let Some(existing) = entry
                            .purchase_hints
                            .iter_mut()
                            .find(|h| h.source == hint.source && h.product_id == hint.product_id)
                        {
                            if existing.price_cents.is_none() {
                                existing.price_cents = hint.price_cents;
                            }
                            if existing
                                .url
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .is_none()
                            {
                                existing.url = hint.url;
                            }
                            if existing.price_label.is_none() {
                                existing.price_label = hint.price_label;
                            }
                            if existing.list_price_cents.is_none() {
                                existing.list_price_cents = hint.list_price_cents;
                            }
                            if existing.member_price_cents.is_none() {
                                existing.member_price_cents = hint.member_price_cents;
                            }
                        } else {
                            entry.purchase_hints.push(hint);
                        }
                    }
                    if row.created_at < entry.first_requested_at {
                        entry.first_requested_at = row.created_at;
                    }
                    if row.created_at > entry.last_requested_at {
                        entry.last_requested_at = row.created_at;
                        // Prefer the newest metadata.
                        entry.work_key = row.work_key;
                        entry.title = row.title;
                        if row.edition_id.is_some() {
                            entry.edition_id = row.edition_id;
                        }
                        if row.authors.is_some() {
                            entry.authors = row.authors;
                        }
                        if row.asin.is_some() {
                            entry.asin = row.asin;
                        }
                        if row.isbn.is_some() {
                            entry.isbn = row.isbn;
                        }
                        if !row.cover_url.as_deref().unwrap_or("").trim().is_empty() {
                            entry.cover_url = row.cover_url;
                        }
                        if row.subtitle.is_some() {
                            entry.subtitle = row.subtitle;
                        }
                        if row.narrators.is_some() {
                            entry.narrators = row.narrators;
                        }
                        if row.series.is_some() {
                            entry.series = row.series;
                        }
                        if row.series_index.is_some() {
                            entry.series_index = row.series_index;
                        }
                        if row.publisher.is_some() {
                            entry.publisher = row.publisher;
                        }
                        if row.length_minutes.is_some() {
                            entry.length_minutes = row.length_minutes;
                        }
                        if row.published_at.is_some() {
                            entry.published_at = row.published_at;
                        }
                        if row.genres.is_some() {
                            entry.genres = row.genres;
                        }
                        if row.language.is_some() {
                            entry.language = row.language;
                        }
                    }
                }
            }
        }
        for (key, (_, edition)) in named_edition {
            if let Some(entry) = by_key.get_mut(&key) {
                entry.edition_id = Some(edition);
            }
        }
        let mut out: Vec<_> = by_key.into_values().collect();
        let editions: std::collections::BTreeSet<String> =
            out.iter().filter_map(|e| e.edition_id.clone()).collect();
        let placement_of = self.placements_of_editions(editions).await?;
        for entry in &mut out {
            entry.expression_id = entry
                .edition_id
                .as_ref()
                .and_then(|edition| placement_of.get(edition))
                .map(|placement| placement.expression_id.clone());
        }
        out.sort_by(|a, b| {
            b.wish_count
                .cmp(&a.wish_count)
                .then_with(|| b.last_requested_at.cmp(&a.last_requested_at))
                .then_with(|| a.entry_key().cmp(&b.entry_key()))
        });
        Ok(out)
    }

    /// Loads a wishlist title-request row by UUID, if present.
    ///
    /// # Arguments
    ///
    /// * `uuid` - Book UUID.
    ///
    /// # Returns
    ///
    /// `Result<Option<TitleRequestRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn get_title_request_by_uuid(
        &self,
        uuid: &str,
    ) -> Result<Option<TitleRequestRecord>> {
        let Some(model) = title_requests::Entity::find()
            .filter(title_requests::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(self.hydrate_requests(vec![model]).await?.pop())
    }

    /// Whether any title request has `status`, read as one `LIMIT 1` row
    /// rather than the whole list.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn has_title_requests(&self, status: RequestStatus) -> Result<bool> {
        use crate::column_read::SelectColumnExt as _;
        let found = title_requests::Entity::find()
            .filter(title_requests::Column::Status.eq(status.as_str()))
            .limit(1)
            .into_column::<i64, _>(title_requests::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(!found.is_empty())
    }

    /// Lists wishlist / title-request rows.
    ///
    /// # Arguments
    ///
    /// * `status` - Acquire or request status value.
    ///
    /// # Returns
    ///
    /// `Result<Vec<TitleRequestRecord>>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn list_title_requests(
        &self,
        status: Option<RequestStatus>,
    ) -> Result<Vec<TitleRequestRecord>> {
        let mut query =
            title_requests::Entity::find().order_by_desc(title_requests::Column::CreatedAt);
        if let Some(status) = status {
            query = query.filter(title_requests::Column::Status.eq(status.as_str()));
        }
        let rows = query.all(&self.db).await.map_err(LibraryError::Orm)?;
        self.hydrate_requests(rows).await
    }

    /// Updates the lifecycle status of a title request.
    ///
    /// # Arguments
    ///
    /// * `uuid` - Book UUID.
    /// * `status` - Acquire or request status value.
    /// * `resolved_edition_id` - Edition that fulfilled the request, when it is now held.
    /// * `origin` - Who changed it, for the event.
    ///
    /// # Returns
    ///
    /// `Result<()>` — `Ok` on success.
    ///
    /// # Errors
    ///
    /// Returns a crate error when the database operation fails or inputs are invalid.
    pub async fn update_title_request_status(
        &self,
        uuid: &str,
        status: RequestStatus,
        resolved_edition_id: Option<&str>,
        origin: personal_events::ChangeOrigin<'_>,
    ) -> Result<()> {
        let model = title_requests::Entity::find()
            .filter(title_requests::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .ok_or_else(|| LibraryError::not_found(EntityKind::TitleRequest, uuid))?;
        // An unreadable status is not one a patron still waits on.
        let before = RequestStatus::parse(&model.status).unwrap_or(RequestStatus::Cancelled);
        let mut am: title_requests::ActiveModel = model.into();
        am.status = Set(status.as_str().to_string());
        if let Some(v) = resolved_edition_id {
            am.resolved_edition_id = Set(Some(v.to_string()));
        }
        am.updated_at = Set(now_str());
        let model = am.update(&self.db).await.map_err(LibraryError::Orm)?;
        self.after_wish_change(
            &model.uuid,
            model.identity_id,
            WishChange::between(before, status),
            origin,
        )
        .await;
        Ok(())
    }

    /// Load per-user GUI / Discover preferences by subject key.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user_preferences(&self, subject_key: &str) -> Result<Option<UserPreferences>> {
        Ok(user_preferences::Entity::find()
            .filter(user_preferences::Column::SubjectKey.eq(subject_key))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(map_user_preferences))
    }

    /// Preferences for `subject_key`, or in-memory defaults when no row exists.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn get_user_preferences_or_default(
        &self,
        subject_key: &str,
        identity_id: Option<i64>,
    ) -> Result<UserPreferences> {
        Ok(self
            .get_user_preferences(subject_key)
            .await?
            .unwrap_or_else(|| UserPreferences::defaults_for(subject_key, identity_id)))
    }

    /// Changes some preferences of a subject (operator or portal identity),
    /// creating their row with the usual values first when there is none.
    ///
    /// Only the values `edit` names are written, in one atomic batch, so a
    /// save of one preference never undoes another made at the same time. A
    /// new Discover language moves the subject's taste input revision in
    /// that batch, so their stored shelves are ranked again.
    ///
    /// # Arguments
    ///
    /// * `subject_key` - Whose preferences.
    /// * `identity_id` - The portal identity the row belongs to, if any.
    /// * `edit` - The values to change.
    ///
    /// # Returns
    ///
    /// All of the subject's preferences after the change.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn edit_user_preferences(
        &self,
        subject_key: &str,
        identity_id: Option<i64>,
        edit: &UserPreferencesEdit,
    ) -> Result<UserPreferences> {
        let now = now_str();
        let list = |values: &Option<Vec<String>>| {
            values
                .as_ref()
                .map(|values| serde_json::to_string(values).unwrap_or_else(|_| "[]".into()))
        };
        let shelves_json = list(&edit.disabled_shelves);
        let excluded_json = list(&edit.discover_excluded_sources);
        let sort = edit.discover_sort.as_deref().map(normalize_discover_sort);
        let sort_dir = edit
            .discover_sort_dir
            .as_deref()
            .map(normalize_discover_sort_dir);
        let appearance = edit.theme.as_deref().map(crate::normalize_theme);
        // The language is written last: the statements before it create or
        // lock the row, so the bump compares with the language this batch
        // replaces, whatever another save stored meanwhile.
        let mut statements = vec![
            batch::exec(
                "INSERT OR IGNORE INTO user_preferences (subject_key, updated_at) VALUES (?, ?)",
                vec![batch::text(subject_key), batch::text(&now)],
            ),
            batch::exec(
                "UPDATE user_preferences SET default_view = COALESCE(?, default_view), \
                 disabled_shelves_json = COALESCE(?, disabled_shelves_json), \
                 discover_sort = COALESCE(?, discover_sort), \
                 discover_sort_dir = COALESCE(?, discover_sort_dir), \
                 discover_excluded_sources_json = COALESCE(?, discover_excluded_sources_json), \
                 theme = COALESCE(?, theme), taste_chart = COALESCE(?, taste_chart), \
                 library_layout = COALESCE(?, library_layout), \
                 store_search_layout = COALESCE(?, store_search_layout), \
                 discover_layout = COALESCE(?, discover_layout), \
                 show_taste_match = COALESCE(?, show_taste_match), updated_at = ? \
                 WHERE subject_key = ?",
                vec![
                    batch::text_opt(edit.default_view.as_deref()),
                    batch::text_opt(shelves_json.as_deref()),
                    batch::text_opt(sort.as_deref()),
                    batch::text_opt(sort_dir.as_deref()),
                    batch::text_opt(excluded_json.as_deref()),
                    batch::text_opt(appearance.as_deref()),
                    batch::text_opt(edit.taste_chart.map(TasteChart::as_str)),
                    batch::text_opt(edit.library_layout.map(LibraryLayout::as_str)),
                    batch::text_opt(edit.store_search_layout.map(StoreSearchLayout::as_str)),
                    batch::text_opt(edit.discover_layout.map(DiscoverLayout::as_str)),
                    batch::int_opt(edit.show_taste_match.map(i64::from)),
                    batch::text(&now),
                    batch::text(subject_key),
                ],
            ),
        ];
        if let Some(identity_id) = identity_id {
            statements.push(batch::exec(
                "UPDATE user_preferences SET identity_id = ? WHERE subject_key = ?",
                vec![batch::int(identity_id), batch::text(subject_key)],
            ));
        }
        if let Some(language) = &edit.discover_language {
            let language = language.as_deref().map(str::trim).filter(|s| !s.is_empty());
            statements.extend(taste_inputs::taste_input_bump_when(
                taste_inputs::TasteInputKey::Subject(subject_key),
                "EXISTS (SELECT 1 FROM user_preferences \
                 WHERE subject_key = ? AND COALESCE(discover_language, '') <> ?)",
                vec![
                    batch::text(subject_key),
                    batch::text(language.unwrap_or_default()),
                ],
            ));
            statements.push(batch::exec(
                "UPDATE user_preferences SET discover_language = ? WHERE subject_key = ?",
                vec![batch::text_opt(language), batch::text(subject_key)],
            ));
        }
        let operation_id = format!("user-preferences-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        self.get_user_preferences_or_default(subject_key, identity_id)
            .await
    }
}

/// Match precedence for [`LibraryStore::held_title`]: holding id, product id,
/// ASIN, else (an ISBN).
fn title_match_priority(title: &AcquireTitle, needle: &str) -> u8 {
    let is = |value: &str| value.eq_ignore_ascii_case(needle);
    if is(&title.holding_id) {
        0
    } else if is(&title.product_id) {
        1
    } else if title.asin.as_deref().is_some_and(is) {
        2
    } else {
        3
    }
}

/// One title as a library sync (or an import) reports it: the account
/// that holds it, the store listing it describes and the store's text.
#[derive(Debug, Clone)]
pub struct NewBook {
    /// Storefront product id (ASIN, ISBN, UUID, …).
    pub product_id: String,
    /// Provenance-qualified PluginKey that owns the account. Forced by the
    /// scope on write.
    pub plugin_key: String,
    /// Display alias of the owning plugin (`audible`, `libro`, …).
    pub source: String,
    /// Store or operator account id this row belongs to.
    pub account_id: String,
    /// Amazon ASIN when known; otherwise null.
    pub asin: Option<String>,
    /// ISBN-10/13 when known; otherwise null.
    pub isbn: Option<String>,
    /// Store marketplace / locale code (for example `us`, `uk`).
    pub marketplace: String,
    /// Display title of the work or edition.
    pub title: String,
    /// Comma-separated or JSON author list from the storefront.
    pub authors: Option<String>,
    /// Comma-separated or JSON narrator list when present.
    pub narrators: Option<String>,
    /// Series name when the title belongs to a series.
    pub series: Option<String>,
    /// Position within the series (storefront string form).
    pub series_index: Option<String>,
    /// Amazon series ASIN when the storefront exposes one.
    pub series_asin: Option<String>,
    /// RFC 3339 purchase time from the storefront, when known.
    pub purchased_at: Option<chrono::DateTime<Utc>>,
    /// Publisher name from metadata enrichment or the storefront.
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports it.
    pub length_minutes: Option<i64>,
    /// Whether the edition is abridged (0/1 or bool).
    pub is_abridged: bool,
    /// Title kind: `book`, `episode`, `podcast`, ….
    pub content_kind: String,
    /// Storefront category / genre path list (serialized).
    pub categories: Option<String>,
    /// Optional subtitle from bibliographic metadata.
    pub subtitle: Option<String>,
    /// Publication date string from the storefront or enrichment.
    pub published_at: Option<chrono::DateTime<Utc>>,
}

impl NewBook {
    /// True when any human-readable field may contain an HTML entity.
    #[must_use]
    pub fn needs_html_entity_decode(&self) -> bool {
        crate::str_maybe_html_entity(&self.title)
            || self
                .authors
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .narrators
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .series
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .publisher
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .categories
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .subtitle
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
    }

    /// Decode HTML entities in human-readable metadata fields (titles, etc.).
    pub fn decode_html_entities(&mut self) {
        crate::decode_html_entities_in_place(&mut self.title);
        crate::decode_html_entities_opt_in_place(&mut self.authors);
        crate::decode_html_entities_opt_in_place(&mut self.narrators);
        crate::decode_html_entities_opt_in_place(&mut self.series);
        crate::decode_html_entities_opt_in_place(&mut self.publisher);
        crate::decode_html_entities_opt_in_place(&mut self.categories);
        crate::decode_html_entities_opt_in_place(&mut self.subtitle);
    }

    /// Minimal Audible book row with scan metadata defaults.
    ///
    /// Sets `product_id` from the first argument, `asin = Some(product_id)`,
    /// `isbn = None`, `uuid = None` (auto), and `plugin_key = source =
    /// "audible"` (a [`crate::SourceScope`] replaces both on write).
    #[must_use]
    pub fn minimal(
        product_id: impl Into<String>,
        account_id: impl Into<String>,
        marketplace: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        let product_id = product_id.into();
        Self {
            asin: Some(product_id.clone()),
            isbn: None,
            product_id,
            plugin_key: String::from("audible"),
            source: String::from("audible"),
            account_id: account_id.into(),
            marketplace: marketplace.into(),
            title: title.into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: String::from("book"),
            categories: None,
            subtitle: None,
            published_at: None,
        }
    }
}

/// Saved quick filter: a name for a search text.
#[derive(Debug, Clone)]
pub struct SavedFilterRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Human-readable or logical name for this row.
    pub name: String,
    /// Saved library filter expression (UI search DSL).
    pub query: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: chrono::DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: chrono::DateTime<Utc>,
}

/// Partial update for user-defined book fields.
#[derive(Debug, Clone, Default)]
pub struct UserBookFields {
    /// Operator or storefront tags (serialized string).
    pub tags: Option<String>,
    /// Overall user rating from the storefront, if any.
    pub rating_overall: Option<f32>,
    /// Narration/performance rating from the storefront, if any.
    pub rating_performance: Option<f32>,
    /// Story rating from the storefront, if any.
    pub rating_story: Option<f32>,
    /// Whether the listener marked the title finished (0/1 or bool).
    pub is_finished: Option<bool>,
}

/// One title a storefront scan reported.
#[derive(Debug, Clone)]
pub struct ScannedTitle {
    /// The scan's record of the title: the account, the store text and,
    /// without [`Self::listing`], the listing it describes.
    pub book: NewBook,
    /// The listing the plugin's structured record describes; `None` when
    /// only `book` is known.
    pub listing: Option<bookclerk_resolve::Listing>,
    /// Whether the store marks the edition explicit (adult) content:
    /// `Some(true)` explicit, `Some(false)` clean, `None` unknown. Kept on
    /// the listing (`store_listings.is_explicit`).
    pub is_explicit: Option<bool>,
    /// The store's synopsis of the title, as the store gives it, when the
    /// scan carried one. Kept on the listing (`store_listings.description`)
    /// and offered to the work, which takes it only while it has no
    /// description of its own.
    pub description: Option<String>,
    /// The store's cover image URL, when the scan carried one. Kept on the
    /// listing (`store_listings.cover_url`) and on the edition it sells
    /// while that edition has no cover of its own.
    pub cover_url: Option<String>,
    /// On what terms the account holds the title: bought, or included with
    /// a membership while it lasts (`holdings.entitlement`).
    pub entitlement: bookclerk_resolve::Entitlement,
    /// Whether the account can download or play the title now
    /// (`holdings.access`); acquire leaves an ended holding alone.
    pub access: bookclerk_resolve::HoldingAccess,
}

impl From<NewBook> for ScannedTitle {
    fn from(book: NewBook) -> Self {
        Self {
            book,
            listing: None,
            is_explicit: None,
            description: None,
            cover_url: None,
            entitlement: bookclerk_resolve::Entitlement::Purchase,
            access: bookclerk_resolve::HoldingAccess::Available,
        }
    }
}

/// The holding a scanned title records: `book`'s account, with the terms
/// and the access the scan reported.
fn scanned_holding(book: &NewBook, title: &ScannedTitle) -> bookclerk_resolve::HoldingDraft {
    bookclerk_resolve::HoldingDraft {
        entitlement: title.entitlement,
        access: Some(title.access),
        ..holding_from_book(book)
    }
}

/// The store text a scanned title records on its listing: `book`'s, with
/// the explicit flag, the synopsis and the cover the scan carried.
fn scanned_listing_detail(book: &NewBook, title: &ScannedTitle) -> crate::ListingDetail {
    let mut detail = crate::ListingDetail::of_new_book(book);
    detail.is_explicit = title.is_explicit;
    detail.description = scanned_description(title);
    detail.cover_url = title
        .cover_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    detail
}

/// The fields a scanned title offers its work: `book`'s, with the synopsis
/// the scan carried (the work keeps a description it already has).
fn scanned_work_fields(book: &NewBook, title: &ScannedTitle) -> WorkEnrichment {
    let mut fields = WorkEnrichment::of_new_book(book);
    fields.description = scanned_description(title);
    fields
}

/// The scan's synopsis, trimmed; `None` when it is missing or blank. Kept
/// as the store gave it, as a catalog record's synopsis is
/// ([`crate::ListingDetail::of_catalog_hit`]).
fn scanned_description(title: &ScannedTitle) -> Option<String> {
    title
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Input for upserting listening progress.
#[derive(Debug, Clone)]
pub struct NewListeningProgress {
    /// Foreign key to `portal_identities.id`.
    pub identity_id: Option<i64>,
    /// External identity or integration provider id (for example ABS).
    pub provider: String,
    /// User id at the external provider.
    pub external_user_id: String,
    /// The work the item resolved to through its identifiers.
    pub work_id: String,
    /// The edition the item's identifiers name, when exactly one does.
    pub edition_id: Option<String>,
    /// Provider-native listening-progress item id.
    pub external_item_id: String,
    /// Fractional progress 0.0–1.0 when the provider reports it.
    pub progress: Option<f64>,
    /// Current playback position within the title, in seconds.
    pub current_time_seconds: Option<f64>,
    /// Total duration in seconds when known.
    pub duration_seconds: Option<f64>,
    /// Whether the listener marked the title finished (0/1 or bool).
    pub is_finished: bool,
    /// RFC 3339 time of the last playback update.
    pub last_listened_at: Option<chrono::DateTime<Utc>>,
}

/// Input for creating a title request / wishlist row.
#[derive(Debug, Clone)]
pub struct NewTitleRequest {
    /// Stable UUID for this row (API / foreign-key identity).
    pub uuid: Option<String>,
    /// Foreign key to `portal_identities.id`.
    pub identity_id: Option<i64>,
    /// Title the wisher asked for. It only finds (or makes) the wish's
    /// work and is not stored on the wish.
    pub title: String,
    /// Comma-separated authors the wisher gave, used like `title`.
    pub authors: Option<String>,
    /// Amazon ASIN the wisher gave, used like `title`.
    pub asin: Option<String>,
    /// ISBN-10/13 the wisher gave, used like `title`.
    pub isbn: Option<String>,
    /// Free-form operator or requester notes.
    pub notes: Option<String>,
    /// Lifecycle status for the row (user, request, …).
    pub status: RequestStatus,
    /// Edition (`editions.id`) the library holds once the wishlist item is fulfilled.
    pub resolved_edition_id: Option<String>,
    /// HTTPS URL for cover art when known.
    pub cover_url: Option<String>,
}

impl NewTitleRequest {
    /// Returns true when the string still contains HTML character entities.
    #[must_use]
    pub fn needs_html_entity_decode(&self) -> bool {
        crate::str_maybe_html_entity(&self.title)
            || self
                .authors
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .notes
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
    }

    /// Decode HTML entities in human-readable fields.
    pub fn decode_html_entities(&mut self) {
        crate::decode_html_entities_in_place(&mut self.title);
        crate::decode_html_entities_opt_in_place(&mut self.authors);
        crate::decode_html_entities_opt_in_place(&mut self.notes);
    }
}

/// The work a wish is for, read from a store listing in the shared pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WishWork {
    /// `works.id` of the listing's resolution.
    pub work_id: String,
    /// `editions.id` the listing is an edition of.
    pub edition_id: Option<String>,
}

/// How a new wish names its book.
enum WishBook<'a> {
    /// A work the library has, as the caller looked it up.
    Known(&'a WishWork),
    /// By the wish's title, authors and identifiers alone.
    Described,
    /// By a name a plugin gave that no store has placed yet. The name is
    /// kept with the wish, so the same name finds it again.
    Unplaced(crate::models::WishName),
}

/// Input for upserting a per-storefront wishlist snapshot.
#[derive(Debug, Clone, Default)]
pub struct NewTitleRequestSource {
    /// Content-source plugin id (`audible`, `libro`, …).
    pub source: String,
    /// Storefront product id (ASIN, ISBN, UUID, …).
    pub product_id: String,
    /// Display title of the work or edition.
    pub title: Option<String>,
    /// Optional subtitle from bibliographic metadata.
    pub subtitle: Option<String>,
    /// Comma-separated or JSON author list from the storefront.
    pub authors: Option<String>,
    /// Comma-separated or JSON narrator list when present.
    pub narrators: Option<String>,
    /// Series name when the title belongs to a series.
    pub series: Option<String>,
    /// Position within the series (storefront string form).
    pub series_index: Option<String>,
    /// Amazon ASIN when known; otherwise null.
    pub asin: Option<String>,
    /// ISBN-10/13 when known; otherwise null.
    pub isbn: Option<String>,
    /// Blurb / synopsis text (may contain HTML).
    pub description: Option<String>,
    /// Publisher name from metadata enrichment or the storefront.
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports it.
    pub length_minutes: Option<i64>,
    /// Publication date string from the storefront or enrichment.
    pub published_at: Option<String>,
    /// Storefront category / genre path list (serialized).
    pub categories: Option<String>,
    /// BCP-47 or storefront language code when known.
    pub language: Option<String>,
    /// HTTPS URL for cover art when known.
    pub cover_url: Option<String>,
    /// Storefront product or purchase URL when known.
    pub url: Option<String>,
    /// Observed price in minor currency units, when known.
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for price fields.
    pub currency: Option<String>,
    /// Storefront-formatted price string for display.
    pub price_label: Option<String>,
    /// List/MSRP price in minor units, when known.
    pub list_price_cents: Option<i64>,
    /// Storefront-formatted list price for display.
    pub list_price_label: Option<String>,
    /// Member/subscriber price in minor units, when known.
    pub member_price_cents: Option<i64>,
    /// Storefront-formatted member price for display.
    pub member_price_label: Option<String>,
    /// The shared pool's listing for this store edition, when the server
    /// looked it up at the store ([`crate::CatalogListing`]); `None` keeps
    /// what the row already names.
    pub listing_id: Option<String>,
}

impl NewTitleRequestSource {
    /// Returns true when the string still contains HTML character entities.
    #[must_use]
    pub fn needs_html_entity_decode(&self) -> bool {
        self.title
            .as_deref()
            .is_some_and(crate::str_maybe_html_entity)
            || self
                .subtitle
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .authors
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .narrators
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .series
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .description
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .publisher
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .categories
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .price_label
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .list_price_label
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
            || self
                .member_price_label
                .as_deref()
                .is_some_and(crate::str_maybe_html_entity)
    }

    /// Decode HTML entities in human-readable metadata fields.
    pub fn decode_html_entities(&mut self) {
        crate::decode_html_entities_opt_in_place(&mut self.title);
        crate::decode_html_entities_opt_in_place(&mut self.subtitle);
        crate::decode_html_entities_opt_in_place(&mut self.authors);
        crate::decode_html_entities_opt_in_place(&mut self.narrators);
        crate::decode_html_entities_opt_in_place(&mut self.series);
        crate::decode_html_entities_opt_in_place(&mut self.description);
        crate::decode_html_entities_opt_in_place(&mut self.publisher);
        crate::decode_html_entities_opt_in_place(&mut self.categories);
        crate::decode_html_entities_opt_in_place(&mut self.price_label);
        crate::decode_html_entities_opt_in_place(&mut self.list_price_label);
        crate::decode_html_entities_opt_in_place(&mut self.member_price_label);
    }
}

/// Local fallback when callers do not supply a discover `work_map_key`.
///
/// Converts ISBN-10 → ISBN-13 when possible so 10/13 variants share a key.
/// Soft keys here are a simple lowercase fallback — Discover re-merges with
/// richer identity matching when ranking the global queue.
#[must_use]
pub fn fallback_work_key(
    title: &str,
    authors: Option<&str>,
    asin: Option<&str>,
    isbn: Option<&str>,
) -> String {
    let mut isbn_digits: String = isbn
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .collect::<String>()
        .to_ascii_uppercase();
    if isbn_digits.len() == 10 {
        let core = &isbn_digits[..9];
        if core.chars().all(|c| c.is_ascii_digit()) {
            let mut body = String::from("978");
            body.push_str(core);
            let mut sum = 0u32;
            for (i, c) in body.chars().enumerate() {
                let d = c.to_digit(10).unwrap_or(0);
                sum += if i % 2 == 0 { d } else { d * 3 };
            }
            let check = (10 - (sum % 10)) % 10;
            body.push(char::from_digit(check, 10).unwrap_or('0'));
            isbn_digits = body;
        }
    }
    if !isbn_digits.is_empty() {
        return format!("isbn:{isbn_digits}");
    }
    if let Some(asin) = asin.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("asin:{}", asin.to_ascii_uppercase());
    }
    let t = title.trim().to_ascii_lowercase();
    let a = authors
        .unwrap_or("")
        .split([',', ';', '&', '/'])
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_ascii_lowercase();
    if t.is_empty() && a.is_empty() {
        return String::from("title:");
    }
    format!("soft:{t}|{a}")
}

// ── Entity → record mapping ─────────────────────────────────────────────────

/// Current UTC timestamp as RFC 3339 text for SeaORM `TEXT` columns.
#[doc(hidden)]
pub fn now_str() -> String {
    Utc::now().to_rfc3339()
}

#[doc(hidden)]
pub use bookclerk_library_schema::store_shared::current_trace_parent;

/// True when `new` holds a callback path that no URI of `stored` has.
///
/// The operator picks the origin (the plugin's server URL) and the plugin the
/// path, so a new path is the plugin's change, not the operator's.
fn gains_callback_path(stored: &[String], new: &[String]) -> bool {
    new.iter().any(|uri| {
        !stored
            .iter()
            .any(|known| callback_path(known) == callback_path(uri))
    })
}

/// Everything after `scheme://authority` in a redirect URI.
fn callback_path(uri: &str) -> &str {
    let rest = uri.split_once("://").map_or(uri, |(_, rest)| rest);
    rest.find(['/', '?', '#']).map_or("", |at| &rest[at..])
}

/// Default OpenID scopes granted to a new Bookclerk-as-IdP client.
fn default_oidc_scopes() -> Vec<String> {
    vec!["openid".into(), "profile".into(), "email".into()]
}

/// Keep known OpenID scopes in a stable order, dropping empties.
fn normalize_oidc_scopes(scopes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for wanted in ["openid", "profile", "email"] {
        if scopes.iter().any(|s| s.trim().eq_ignore_ascii_case(wanted)) {
            out.push(wanted.to_string());
        }
    }
    for scope in scopes {
        let trimmed = scope.trim();
        if trimmed.is_empty() {
            continue;
        }
        if out.iter().any(|s| s.eq_ignore_ascii_case(trimmed)) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    if out.is_empty() {
        default_oidc_scopes()
    } else {
        out
    }
}

/// Map an `oidc_clients` row onto [`OidcClientRecord`].
fn oidc_client_from_model(model: oidc_clients::Model) -> OidcClientRecord {
    let uris: Vec<String> = serde_json::from_str(&model.redirect_uris_json).unwrap_or_default();
    let scopes: Vec<String> = serde_json::from_str(&model.allowed_scopes_json).unwrap_or_default();
    OidcClientRecord {
        id: model.id,
        client_id: model.client_id,
        client_secret_hash: model.client_secret_hash,
        redirect_uris: uris,
        name: model.name,
        issue_refresh_token: model.issue_refresh_token != 0,
        allowed_scopes: if scopes.is_empty() {
            default_oidc_scopes()
        } else {
            scopes
        },
        enabled: model.enabled != 0,
        plugin_id: model.plugin_id.and_then(|id| {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }),
        created_at: model.created_at,
    }
}

/// Trim + lowercase login; empty/whitespace becomes `None` (no login).
fn normalize_login_name(login_name: Option<&str>) -> Option<String> {
    login_name.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_ascii_lowercase())
        }
    })
}

/// Minimum age of `portal_sessions.last_used_at` before an authenticated
/// lookup rewrites it. Keeps presence idle/active meaningful without a write
/// on every request.
const PORTAL_SESSION_LAST_USED_MIN_INTERVAL: chrono::Duration = chrono::Duration::seconds(60);

/// Most WebAuthn ceremonies waiting for an answer at once, counted apart for
/// named users and for sign-ins that name none.
pub const MAX_PENDING_CHALLENGES: u64 = 256;

/// Parses an RFC 3339 timestamp as UTC; unparseable values fall back to now.
#[doc(hidden)]
pub fn parse_dt(value: &str) -> chrono::DateTime<Utc> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

/// Parses an optional RFC 3339 timestamp; `None` stays `None`.
#[doc(hidden)]
pub fn parse_dt_opt(value: Option<&str>) -> Option<chrono::DateTime<Utc>> {
    value.map(parse_dt)
}

/// Conflict error naming every plugin that owns a matching account.
fn ambiguous_account(needle: &str, rows: &[AccountRecord]) -> LibraryError {
    let owners: Vec<String> = rows
        .iter()
        .map(|a| format!("{} ({})", a.source, a.plugin_key))
        .collect();
    LibraryError::Conflict(format!(
        "account `{needle}` matches more than one plugin ({}); pass --source",
        owners.join(", ")
    ))
}

/// Maps an `accounts` row to [`AccountRecord`] (`scan_enabled` is stored as 0/1).
fn map_account(m: accounts::Model) -> AccountRecord {
    AccountRecord {
        id: m.id,
        plugin_key: m.plugin_key,
        account_id: m.account_id,
        source: m.source,
        marketplace: m.marketplace,
        label: m.label,
        scan_enabled: m.scan_enabled != 0,
        connection_status: m.connection_status,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Maps a `portal_identities` row to the public portal-identity record.
fn map_portal_identity(m: portal_identities::Model) -> crate::models::PortalIdentity {
    crate::models::PortalIdentity {
        id: m.id,
        provider: m.provider,
        external_user_id: m.external_user_id,
        label: m.label,
        user_id: m.user_id,
        created_at: parse_dt(&m.created_at),
        picture_url: m.picture_url,
    }
}

/// Builds a queue-avatar row for one open wishlist request.
///
/// # Arguments
///
/// * `identity_id` - Portal identity on the title-request row, if any.
/// * `identities` - Identities loaded for this queue pass.
/// * `users` - First-party users linked from those identities.
///
/// # Returns
///
/// Operator placeholder when `identity_id` is none; otherwise the linked user
/// or unlinked identity label.
fn queue_wisher_for(
    identity_id: Option<i64>,
    identities: &std::collections::HashMap<i64, PortalIdentity>,
    users: &std::collections::HashMap<i64, UserRecord>,
) -> QueueWisher {
    let Some(identity_id) = identity_id else {
        return QueueWisher {
            display_name: Some(String::from("Operator")),
            operator: true,
            ..QueueWisher::default()
        };
    };
    let ident = identities.get(&identity_id);
    let user = ident
        .and_then(|i| i.user_id)
        .and_then(|uid| users.get(&uid));
    let picture_url = ident
        .and_then(|i| i.picture_url.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    QueueWisher {
        user_id: user.map(|u| u.id),
        identity_id: Some(identity_id),
        display_name: user
            .and_then(|u| u.display_name.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ident.and_then(|i| i.label.clone())),
        login_name: user.and_then(|u| u.login_name.clone()),
        operator: false,
        has_avatar: false,
        avatar_source: user.and_then(|u| u.avatar_source.clone()),
        gravatar_hash: user
            .and_then(|u| u.email.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::gravatar_hash),
        picture_url,
        picture_path: None,
    }
}

/// Maps a `users` row to [`UserRecord`]; unknown role/status fall back to member/active.
fn map_user(m: users::Model) -> UserRecord {
    UserRecord {
        id: m.id,
        role: UserRole::parse(&m.role).unwrap_or(UserRole::Member),
        status: UserStatus::parse(&m.status).unwrap_or(UserStatus::Active),
        display_name: m.display_name,
        login_name: m.login_name,
        email: m.email,
        has_password: m.password_hash.is_some(),
        security_version: m.security_version,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
        last_seen_at: parse_dt_opt(m.last_seen_at.as_deref()),
        avatar_source: m.avatar_source,
        totp_enabled: m.totp_enabled != 0,
        email_verified: m.email_verified_at.is_some(),
    }
}

/// Maps a `user_invites` row to the public invite record (token is stored as a hash).
fn map_user_invite(m: user_invites::Model) -> crate::models::UserInviteRecord {
    crate::models::UserInviteRecord {
        id: m.id,
        token_hash: m.token_hash,
        role: UserRole::parse(&m.role).unwrap_or(UserRole::Member),
        login_name: m.login_name,
        display_name: m.display_name,
        expires_at: parse_dt(&m.expires_at),
        redeemed_at: parse_dt_opt(m.redeemed_at.as_deref()),
        created_by: m.created_by,
        created_at: parse_dt(&m.created_at),
    }
}

/// Maps a `claim_tickets` row to the public ticket record (token is stored as a hash).
fn map_claim_ticket(m: claim_tickets::Model) -> crate::models::ClaimTicketRecord {
    crate::models::ClaimTicketRecord {
        id: m.id,
        token_hash: m.token_hash,
        identity_id: m.identity_id,
        expires_at: parse_dt(&m.expires_at),
        redeemed_at: parse_dt_opt(m.redeemed_at.as_deref()),
        created_by: m.created_by,
        created_at: parse_dt(&m.created_at),
        emailed_to: m.emailed_to,
    }
}

/// Maps an `account_links` row (portal identity ↔ store account) to the public record.
fn map_account_link(m: account_links::Model) -> crate::models::AccountLinkRecord {
    crate::models::AccountLinkRecord {
        id: m.id,
        identity_id: m.identity_id,
        plugin_key: m.plugin_key,
        account_id: m.account_id,
        source: m.source,
        created_at: parse_dt(&m.created_at),
    }
}

/// Maps a `user_preferences` row, parsing JSON shelf/source lists and normalizing Discover sort.
fn map_user_preferences(m: user_preferences::Model) -> UserPreferences {
    let disabled_shelves: Vec<String> =
        serde_json::from_str(&m.disabled_shelves_json).unwrap_or_default();
    let discover_excluded_sources: Vec<String> =
        serde_json::from_str(&m.discover_excluded_sources_json).unwrap_or_default();
    UserPreferences {
        id: m.id,
        subject_key: m.subject_key,
        identity_id: m.identity_id,
        default_view: m.default_view,
        disabled_shelves,
        discover_sort: normalize_discover_sort(&m.discover_sort),
        discover_sort_dir: normalize_discover_sort_dir(&m.discover_sort_dir),
        discover_language: m.discover_language.filter(|s| !s.trim().is_empty()),
        discover_excluded_sources,
        theme: crate::normalize_theme(&m.theme),
        taste_chart: TasteChart::from_stored(&m.taste_chart),
        library_layout: LibraryLayout::from_stored(&m.library_layout),
        store_search_layout: StoreSearchLayout::from_stored(&m.store_search_layout),
        discover_layout: DiscoverLayout::from_stored(&m.discover_layout),
        show_taste_match: m.show_taste_match != 0,
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Canonical Discover sort key; unknown values become `relevance`.
fn normalize_discover_sort(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "popularity" => String::from("popularity"),
        "rating" => String::from("rating"),
        "title" => String::from("title"),
        "author" => String::from("author"),
        "price" => String::from("price"),
        "length" | "runtime" => String::from("length"),
        _ => String::from("relevance"),
    }
}

/// Canonical Discover sort direction; anything other than `asc`/`ascending` is `desc`.
fn normalize_discover_sort_dir(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "asc" | "ascending" => String::from("asc"),
        _ => String::from("desc"),
    }
}

/// Maps a `saved_filters` row to the public saved-filter record.
fn map_saved_filter(m: saved_filters::Model) -> SavedFilterRecord {
    SavedFilterRecord {
        id: m.id,
        name: m.name,
        query: m.query,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Maps a `listening_progress` row; `is_finished` is stored as 0/1.
fn map_listening(m: listening_progress::Model) -> ListeningProgressRecord {
    ListeningProgressRecord {
        id: m.id,
        identity_id: m.identity_id,
        provider: m.provider,
        external_user_id: m.external_user_id,
        work_id: m.work_id,
        edition_id: m.edition_id,
        external_item_id: m.external_item_id,
        progress: m.progress,
        current_time_seconds: m.current_time_seconds,
        duration_seconds: m.duration_seconds,
        is_finished: m.is_finished != 0,
        last_listened_at: parse_dt_opt(m.last_listened_at.as_deref()),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Maps a `title_requests` row; [`LibraryStore::hydrate_requests`] fills the
/// work's title and authors, the sources and the card key.
fn map_request(m: title_requests::Model) -> TitleRequestRecord {
    TitleRequestRecord {
        cover_path: None,
        taste_match: None,
        id: m.id,
        uuid: m.uuid,
        identity_id: m.identity_id,
        title: String::new(),
        authors: None,
        asin: None,
        isbn: None,
        notes: m.notes,
        status: RequestStatus::parse(&m.status).unwrap_or_default(),
        work_key: String::new(),
        work_id: m.work_id,
        recording: None,
        edition_id: m.edition_id,
        resolved_edition_id: m.resolved_edition_id,
        cover_url: m.cover_url,
        sources: Vec::new(),
        description: None,
        subtitle: None,
        narrators: None,
        series: None,
        series_index: None,
        publisher: None,
        length_minutes: None,
        published_at: None,
        genres: None,
        language: None,
        store_editions: Vec::new(),
        purchase_hints: Vec::new(),
        // An unreadable list only makes the wish harder to name again.
        named_as: m
            .named_as
            .as_deref()
            .and_then(|names| serde_json::from_str(names).ok())
            .unwrap_or_default(),
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Maps a `title_request_sources` row including observed list/member prices in cents.
fn map_source(m: title_request_sources::Model) -> TitleRequestSourceRecord {
    TitleRequestSourceRecord {
        id: m.id,
        title_request_id: m.title_request_id,
        source: m.source,
        product_id: m.product_id,
        title: m.title,
        subtitle: m.subtitle,
        authors: m.authors,
        narrators: m.narrators,
        series: m.series,
        series_index: m.series_index,
        asin: m.asin,
        isbn: m.isbn,
        description: m.description,
        publisher: m.publisher,
        length_minutes: m.length_minutes,
        published_at: m.published_at,
        categories: m.categories,
        language: m.language,
        cover_url: m.cover_url,
        url: m.url,
        price_cents: m.price_cents,
        currency: m.currency,
        price_label: m.price_label,
        list_price_cents: m.list_price_cents,
        list_price_label: m.list_price_label,
        member_price_cents: m.member_price_cents,
        member_price_label: m.member_price_label,
        observed_at: parse_dt_opt(m.observed_at.as_deref()),
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Trims an optional string; empty or whitespace becomes `None`.
fn trim_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Prefers a non-empty incoming string over the current optional value.
fn prefer_opt(current: Option<String>, incoming: Option<&str>) -> Option<String> {
    let next = trim_opt(incoming);
    match (current, next) {
        (None, n) => n,
        (c, None) => c,
        (Some(c), Some(n)) => Some(n).filter(|s| !s.is_empty()).or(Some(c)),
    }
}

/// Builds an ActiveModel that merges incoming storefront fields onto an existing source row.
fn merged_source_active(
    model: title_request_sources::Model,
    src: &NewTitleRequestSource,
    now: &str,
) -> title_request_sources::ActiveModel {
    let id = model.id;
    let title_request_id = model.title_request_id;
    let source = model.source.clone();
    let product_id = model.product_id.clone();
    let created_at = model.created_at.clone();
    title_request_sources::ActiveModel {
        id: Set(id),
        title_request_id: Set(title_request_id),
        source: Set(source),
        product_id: Set(product_id),
        title: Set(prefer_opt(model.title, src.title.as_deref())),
        subtitle: Set(prefer_opt(model.subtitle, src.subtitle.as_deref())),
        authors: Set(prefer_opt(model.authors, src.authors.as_deref())),
        narrators: Set(prefer_opt(model.narrators, src.narrators.as_deref())),
        series: Set(prefer_opt(model.series, src.series.as_deref())),
        series_index: Set(prefer_opt(model.series_index, src.series_index.as_deref())),
        asin: Set(prefer_opt(model.asin, src.asin.as_deref())),
        isbn: Set(prefer_opt(model.isbn, src.isbn.as_deref())),
        description: Set(crate::wishlist_merge::pick_better_description(
            model.description.as_deref(),
            src.description.as_deref(),
        )),
        publisher: Set(prefer_opt(model.publisher, src.publisher.as_deref())),
        length_minutes: Set(src.length_minutes.or(model.length_minutes)),
        published_at: Set(prefer_opt(model.published_at, src.published_at.as_deref())),
        categories: Set(prefer_opt(model.categories, src.categories.as_deref())),
        language: Set(prefer_opt(model.language, src.language.as_deref())),
        cover_url: Set(prefer_opt(model.cover_url, src.cover_url.as_deref())),
        url: Set(prefer_opt(model.url, src.url.as_deref())),
        price_cents: Set(src.price_cents.or(model.price_cents)),
        currency: Set(prefer_opt(model.currency, src.currency.as_deref())),
        price_label: Set(prefer_opt(model.price_label, src.price_label.as_deref())),
        list_price_cents: Set(src.list_price_cents.or(model.list_price_cents)),
        list_price_label: Set(prefer_opt(
            model.list_price_label,
            src.list_price_label.as_deref(),
        )),
        member_price_cents: Set(src.member_price_cents.or(model.member_price_cents)),
        member_price_label: Set(prefer_opt(
            model.member_price_label,
            src.member_price_label.as_deref(),
        )),
        observed_at: Set(Some(now.to_string())),
        listing_id: Set(src.listing_id.clone().or(model.listing_id)),
        created_at: Set(created_at),
        updated_at: Set(now.to_string()),
    }
}

/// `book` with HTML entities decoded, cloned only when it carries any so
/// hot scan paths stay allocation-light.
fn decoded_book(book: &NewBook) -> Cow<'_, NewBook> {
    if book.needs_html_entity_decode() {
        let mut decoded = book.clone();
        decoded.decode_html_entities();
        Cow::Owned(decoded)
    } else {
        Cow::Borrowed(book)
    }
}

/// Refuses a book with no owning plugin.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when `book.plugin_key` is empty.
fn require_plugin_key(book: &NewBook) -> Result<()> {
    if book.plugin_key.is_empty() {
        return Err(LibraryError::Invalid(format!(
            "book `{}` needs an owning plugin key",
            book.product_id
        )));
    }
    Ok(())
}

/// The error for a title whose record fails listing validation.
fn invalid_listing(book: &NewBook, err: &bookclerk_resolve::ListingError) -> LibraryError {
    LibraryError::Invalid(format!(
        "title `{}` of plugin `{}` is not a valid store listing: {err}",
        book.product_id, book.plugin_key
    ))
}

/// Maps a SeaORM engine failure onto a structured guest [`bookclerk_plugin_abi::PluginError`].
#[doc(hidden)]
pub fn plugin_err_from_db(err: sea_orm::DbErr) -> bookclerk_plugin_abi::PluginError {
    let msg = err.to_string();
    if let Some(limit) = bookclerk_plugin_abi::LimitExceeded::from_message(&msg) {
        let mut typed = bookclerk_plugin_abi::PluginError::new(
            bookclerk_plugin_abi::PluginErrorCode::LimitExceeded,
            msg,
        );
        typed.details = Some(limit.details());
        typed
    } else if msg.contains("cancelled:") {
        bookclerk_plugin_abi::PluginError::cancelled(msg)
    } else if msg.contains("deadline_exceeded") {
        bookclerk_plugin_abi::PluginError::deadline_exceeded(msg)
    } else if msg.contains("different requestHash")
        || msg.contains("different request")
        || msg.contains("requestHash does not match")
    {
        bookclerk_plugin_abi::PluginError::conflict(msg)
    } else {
        bookclerk_plugin_abi::PluginError::internal(msg)
    }
}

impl LibraryStore {
    /// Runs a host-authored canonical SQL batch as one transaction.
    ///
    /// When a guest [`crate::TypedAtomicExec`] is attached, the stamped envelope
    /// is sent there. Otherwise the batch runs on this connection.
    ///
    /// # Errors
    ///
    /// Returns an error when typecheck, transport, or the engine rejects the batch.
    #[doc(hidden)]
    pub async fn execute_host_batch(
        &self,
        req: bookclerk_plugin_abi::ExecuteRequest,
    ) -> Result<bookclerk_plugin_abi::ExecuteReply> {
        self.execute_host_batch_limited(req, 8).await
    }

    /// [`Self::execute_host_batch`] with an in-process row cap.
    ///
    /// Attached guests keep their negotiated result cap. `max_result_rows`
    /// bounds the in-process fallback (`0` is unlimited).
    ///
    /// # Errors
    ///
    /// Returns an error when typecheck, transport, or the engine rejects the batch.
    #[doc(hidden)]
    pub async fn execute_host_batch_limited(
        &self,
        req: bookclerk_plugin_abi::ExecuteRequest,
        max_result_rows: u32,
    ) -> Result<bookclerk_plugin_abi::ExecuteReply> {
        self.execute_host_batch_with(
            req,
            crate::sql_plan::TxnConcurrency::default(),
            max_result_rows,
        )
        .await
    }

    /// [`Self::execute_host_batch_limited`] with named transaction locks
    /// and skip-locked claim statements
    /// ([`crate::sql_plan::TxnConcurrency`]).
    ///
    /// # Errors
    ///
    /// Returns an error when typecheck, transport, or the engine rejects
    /// the batch, or when `concurrency` is malformed.
    #[doc(hidden)]
    pub async fn execute_host_batch_with(
        &self,
        req: bookclerk_plugin_abi::ExecuteRequest,
        concurrency: crate::sql_plan::TxnConcurrency,
        max_result_rows: u32,
    ) -> Result<bookclerk_plugin_abi::ExecuteReply> {
        let Some(exec) = &self.typed_exec else {
            return crate::sql_plan::execute_typed_on_session_with(
                &self.db,
                &req,
                concurrency,
                max_result_rows,
                crate::sql_plan::AtomicSession::default(),
            )
            .await;
        };
        let envelope = bookclerk_db_exec::stamp_adapter_execute_with(
            req,
            crate::migrations::host_stamp_catalog(),
        )
        .map_err(LibraryError::from_db_err)?
        .with_locks(concurrency.locks)
        .with_skip_locked_statements(concurrency.skip_locked_statements);
        envelope
            .validate_concurrency()
            .map_err(|err| LibraryError::from_db_err(sea_orm::DbErr::Custom(err.to_string())))?;
        exec.execute_typed(envelope).await.map_err(|err| {
            let message = err.to_string();
            if message.contains("unavailable") || message.contains("ambiguous") {
                LibraryError::Unavailable(message)
            } else {
                LibraryError::Other(anyhow::anyhow!(message))
            }
        })
    }
}

test_visible_mod! {
    mod account_mail;
    mod acquire_title;
    mod activity;
    mod acquired_keys;
    mod catalog_intake;
    mod chapters;
    mod chapters_request;
    mod cover_fingerprints;
    mod evidence_checks;
    mod destination_objects;
    mod discover;
    mod edition_copies;
    mod edition_enrichment;
    mod edition_files;
    mod file_fingerprints;
    mod entity_pages;
    mod entity_reconcile;
    mod stream_expressions;
    mod follow_request;
    mod follows;
    mod cdm_consent;
    mod library_stats;
    mod listening;
    mod listening_history;
    mod listening_stats;
    mod listing_ids;
    mod listing_reads;
    mod notifications;
    mod overrides;
    mod pacing;
    mod patron_activity;
    mod patron_activity_lists;
    mod plugin_library;
    mod patron_links;
    mod patron_places;
    mod patron_reviews;
    mod person_records;
    mod personal_events;
    mod personal_merge;
    mod personal_request;
    mod playback;
    mod playback_queue;
    mod playback_request;
    mod player_cards;
    mod player_catalog;
    mod plugin_databases;
    mod plugin_kv;
    mod preferences_request;
    mod work_row_extras;
    mod works_filters_request;
    mod recording_tracks;
    mod recovery_codes;
    mod recovery_requests;
    mod request_queue;
    mod retention;
    mod scan_state;
    mod series_books;
    mod series_siblings;
    mod storage_scan;
    mod store_entities;
    mod stats_request;
    mod store_feeds;
    mod store_personal;
    mod taste_choices;
    mod taste_request;
    mod taste_rows;
    mod taste_titles;
    mod user_title_state;
    mod vectors;
    mod wanted_titles;
    mod wish_events;
    mod work_batch;
    mod work_detail;
    mod work_join;
    mod work_search;
    mod work_split;
    mod work_tags;
    mod work_texts;
    mod job_queue;
    mod feed_works;
    mod work_passages;
    mod person_profiles;
}
#[doc(hidden)]
pub use bookclerk_library_schema::acquire_state_sql;
#[doc(hidden)]
pub mod catalog_listings;
#[doc(hidden)]
pub mod event_outbox;
#[doc(hidden)]
pub mod genre_listings;
#[doc(hidden)]
pub mod holdings;
#[doc(hidden)]
pub mod keyset;
#[doc(hidden)]
pub mod library_index;
#[doc(hidden)]
pub mod library_model;
#[doc(hidden)]
pub mod taste_inputs;
pub(crate) mod usage;
#[doc(hidden)]
pub mod write_batches;
pub use acquire_title::{AcquireTitle, AcquireTitlePage};
pub use activity::{ActivityJob, JobBook};
pub use destination_objects::{
    ChangedObject, DestinationFeed, FeedState, LostCopies, SeenObject, OBJECT_TOMBSTONE_DAYS,
};
pub use discover::{
    CandidateRef, CandidateStore, DiscoverSubject, FeedGuard, SeedScope, StoreCallHit,
    StoreCallKind, StoredCandidate, StoredDiscoverTaste, StoredFeed, TasteBase, TasteGeneration,
    TasteInputDigest, TasteInputFence, TastePublication, TastePublished, TasteRevision,
};
pub use edition_copies::{
    copy_retry_delay, CopyLabel, CopyState, EditionCopy, COPY_RETRY_BASE_DELAY,
    COPY_RETRY_MAX_DELAY, MAX_COPY_ATTEMPTS,
};
pub use edition_enrichment::{
    EditionAsin, EditionEnrichment, EnrichAttemptOutcome, EnrichCandidate, EnrichCandidatePage,
};
pub use edition_files::{
    other_language_files, sort_audio_files, AcquireWriter, AudioStream, CopyHolder,
    EditionAcquisition, EditionFile, FileOwner, FileProbe, FileRole, ProbedAudioFile, RecordedFile,
    TitleHolding, UnlabelledAudio, UnprobedFile, ACQUIRE_WRITER,
};
pub use entity_reconcile::EntitiesJoined;
pub use event_outbox::{inject_dispatch_page_failures, set_dispatch_chunk_for_test};
pub use feed_works::{
    edition_lookup_backoff, EditionLookup, EditionLookupOutcome, FeedWork, PlacedFeedWork,
    EDITION_LOOKUP_REFRESH, MAX_LOOKUP_AUDIO_ISBNS,
};
pub use follow_request::{
    parse_follow_request, parse_series_wish_request, FollowEntityId, FollowRequest,
    SeriesWishRequest, MAX_FOLLOW_ID_BYTES, MAX_TRACK_KEY_BYTES,
};
pub use follows::{
    Follow, FollowChoice, FollowKind, FollowRow, FollowSet, FollowedWorks, WishBacklog, MAX_FOLLOWS,
};
pub use holdings::{HoldingSelection, NodeHoldingSelection};
pub use notifications::{FollowSeen, NotifyCursor, NotifyPage, NotifyQueueLimits, MAX_NOTIFY_PAGE};
pub use person_profiles::{
    parse_biography_request, BiographyBody, BiographyText, PersonProfile, PersonStoreId,
    PersonToLookUp, WrittenBiography, MAX_WRITTEN_BIOGRAPHY_BYTES, PERSON_REFRESH,
};
pub use person_records::{
    linked_source, linked_store_key, parse_linked_store_key, LinkedRow, PersonLink,
    PersonOutboxPage, PersonReceipt, LINKED_CARD_TTL, LINKED_FEED_EVERY, LINKED_SOURCE_PREFIX,
    LINKED_STORE_PREFIX,
};
pub use preferences_request::{parse_preferences_patch, PatchPreferencesBody};
pub use recording_tracks::{
    default_track, furthest_acquire, group_by_track, wish_satisfied, HeldEdition, HeldTracks,
    RecordingKind, RecordingTrack, Revision, TrackGroup, TrackWork, WorkRecording,
};
pub use recovery_codes::RecoveryCodeIssue;
pub use recovery_requests::{
    CompletedRecovery, OwedRecoveryNotice, RecoveryCompletion, RecoveryRefusal,
    RECOVERY_NOTICE_INTERVAL,
};
pub use request_queue::{QueueRank, StoredQueueRank, MAX_QUEUE_REASONS};
pub use series_books::{series_tracks, sort_entries, SeriesBooks, SeriesCount};
pub use stats_request::{
    parse_shared_goal_request, parse_stats_query, parse_stats_settings_request, GoalBody,
    SharedGoalBody, StatsAsk, StatsPeriod, StatsSettingsBody, MAX_SHARED_GOAL_HOURS,
};
pub use store_feeds::StoreFeed;
pub use stream_expressions::{EditionLanguage, LinkedStreams, StreamCursor};
pub use taste_choices::{
    LibraryPrior, TasteAxisChange, TasteAxisChoice, TasteAxisId, TasteChoices, TasteImportance,
    TasteWorkId, MAX_TASTE_AXIS_CHOICES, MAX_TASTE_AXIS_NAME_CHARS, MAX_TASTE_EXCLUSIONS,
};
pub use taste_request::{
    parse_taste_axis_request, parse_taste_matches_request, parse_taste_radar_request,
    parse_taste_settings_request, AxisChoiceBody, MatchesRequest, RadarBook, RadarRequest,
    TasteSettingsBody, MAX_MATCH_BOOKS, MAX_RADAR_TITLE_BYTES,
};
pub use taste_titles::{apply_user_states, HeldIdentifiers};
pub use vectors::{
    NewVector, SpaceCoverage, StampedVector, VectorSpace, VECTOR_KIND_NARRATIVE, VECTOR_KIND_TEXT,
    VECTOR_KIND_WORK,
};
pub use work_passages::{
    passage_backoff, PassageWork, StoredPassage, WorkPassageOutcome, PASSAGE_BASE_BACKOFF,
    PASSAGE_MAX_BACKOFF, PASSAGE_REFRESH,
};
pub use work_row_extras::{WorkListening, WorkRowNames};
pub use works_filters_request::{
    parse_works_filters, ByTaste, ListeningStage, MatchFloor, WorksFilters,
    MAX_WORKS_FILTER_VALUES, MAX_WORKS_FILTER_VALUE_BYTES,
};

mod lock_retry;
mod result_cap;
pub use acquired_keys::{AcquiredTitleKey, AcquiredTitleKeyPage, ACQUIRED_KEYS_MAX_PAGE};

/// The `portal_sessions.kind` a clerk sign-in of `scope` is stored as.
fn card_session_kind(scope: bookclerk_node_proto::ClerkScope) -> crate::models::PortalSessionKind {
    match scope {
        bookclerk_node_proto::ClerkScope::Member => crate::models::PortalSessionKind::Clerk,
        bookclerk_node_proto::ClerkScope::PersonSync => {
            crate::models::PortalSessionKind::PersonSync
        }
    }
}
