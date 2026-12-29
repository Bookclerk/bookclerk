//! The library database's schema layer, below the store.
//!
//! What belongs here: the greenfield host schema ([`migrations`],
//! [`host_schema`], [`schema_walk`], [`schema_state`]), the typed
//! [`entities`], the canonical SQL plans and named atomic operations the
//! host sends to a database plugin ([`sql_plan`], [`atomic_ops`]), the
//! library backup format ([`backup`]), and the record types and statement
//! builders those need. Everything here works on a bare
//! [`sea_orm::DatabaseConnection`] or builds SQL-v1 statements; nothing
//! needs a `LibraryStore`.
//!
//! What may depend on what: this crate depends on the ABI, the database
//! executor and the leaf data crates only. `bookclerk-library` (the store)
//! depends on it and re-exports every module and item at its old path, so
//! dependents keep naming `bookclerk_library::…`. Code that needs the store
//! stays in `bookclerk-library`. See `docs/internals/architecture.md`.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

/// Declares crate-private modules that the `test-support` feature makes public.
///
/// The store's unit tests run as integration-test targets under `tests/` (so
/// the crate's own test compile stays small). With `test-support` the modules
/// they reach are `pub` and `#[doc(hidden)]`; without it they stay
/// `pub(crate)`, so no product build can name them.
macro_rules! test_visible_mod {
    ($($(#[$attr:meta])* mod $name:ident;)*) => {$(
        $(#[$attr])*
        #[cfg(not(feature = "test-support"))]
        pub(crate) mod $name;
        $(#[$attr])*
        #[cfg(feature = "test-support")]
        #[doc(hidden)]
        pub mod $name;
    )*};
}

#[doc(hidden)]
pub mod acquire_state_sql;
#[doc(hidden)]
pub mod atomic_ops;
#[doc(hidden)]
pub mod backup;
#[doc(hidden)]
pub mod batch;
#[doc(hidden)]
pub mod binding_schema;
pub mod column_read;
pub mod commit_signal;
pub mod entities;
#[doc(hidden)]
pub mod error;
pub mod host_events;
#[doc(hidden)]
pub mod host_schema;
#[doc(hidden)]
pub mod leases;
pub mod library_link;
#[doc(hidden)]
pub mod live;
pub mod migrations;
/// Public library DTOs and status enums (`AcquireStatus`, prefs) re-exported from this crate.
#[doc(hidden)]
pub mod models;
#[doc(hidden)]
pub mod plugin_databases;
pub mod proxy_txn;
#[doc(hidden)]
pub mod queue_entry_ref;
#[doc(hidden)]
pub mod recording_track;
#[doc(hidden)]
pub mod schema_state;
#[doc(hidden)]
pub mod schema_walk;
/// Host-owned generic SQL atomic plans for database adapters.
pub mod sql_plan;
#[doc(hidden)]
pub mod store_shared;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[doc(hidden)]
pub mod typed_atomic_exec;

/// The old store paths the SQL plans name, kept so the moved files read
/// as they did in the library.
pub(crate) mod store {
    pub(crate) use crate::acquire_state_sql;
    pub(crate) use crate::store_shared::current_trace_parent;

    /// The recovery-code guard, at its old path.
    pub(crate) mod recovery_codes {
        pub(crate) use crate::store_shared::HAS_SECOND_FACTOR;
    }
}

/// The old `store_support` paths the schema code names.
pub(crate) mod store_support {
    pub(crate) use crate::leases;
    pub(crate) use crate::live::{bump, bump_if_any, bump_if_stamped, LiveTopic};
}

pub use atomic_ops::db_atomic_request_hash;
pub use atomic_ops::{
    atomic_status, AcquireWriteGuard, DbAtomicParams, DbAtomicResult, LosingCopy,
};
pub use backup::encode::{CanonicalObject, CHUNK_TARGET_UNCOMPRESSED_BYTES};
pub use backup::repository::BackupRepository;
pub use backup::restore::restore_backup_unit;
pub use backup::schema::{library_ddl_for_schema_state, sort_tables_by_foreign_keys};
pub use backup::verify::verify_recovery_point;
pub use backup::{
    admit_canonical_schema, admit_canonical_statements, apply_admitted_sql, archive_backup,
    backup_library, extract_backup_archive, filter_library_pack_ddl, library_canonical_schema,
    library_canonical_schema_for_state, list_backups, plugin_canonical_schema_from_ddl_catalog,
    prune_automatic_backups, resolve_backup_spec, restore_backup, restore_backup_in_repo,
    AdapterUnitHandles, BackupListEntry, BackupManifest, BackupOutcome, BackupReason,
    BackupRequest, BackupResolve, BackupUnit, CanonicalDatabaseSchema, CanonicalExportOpts,
    CanonicalRestoreKind, CanonicalRestoreOpts, CanonicalTableSchema, DatabaseUnitKind,
    IdentityHighWater, PreparedPluginUnit, RestorePlan, SchemaBackupOpts, SharedAdapterUnitHandles,
    SharedUnitRebind, UnitHandle, UnitHandleControl, UnitRebind, ValidatedBackup, BACKUPS_DIR,
    BACKUP_FORMAT_VERSION, BACKUP_RETENTION, LIBRARY_SKIP_TABLES,
};
pub use binding_schema::{apply_binding_bootstrap, binding_bootstrap_plan};
/// The `b64:` blob bind decoder the named plans use; the same function the
/// library's `secrets` module defines, from the shared executor crate.
pub(crate) use bookclerk_db_exec::b64_string_to_bytes;
pub use error::{EntityKind, LibraryError, Missing, Result};
pub use host_events::{
    acquire_event_type, BOOK_ACQUIRED, BOOK_ACQUIRE_FAILED, BOOK_ACQUIRE_RESET,
    BOOK_DOWNLOAD_STARTED, BOOK_QUEUED, FOLLOW_ADDED, FOLLOW_REMOVED, FOLLOW_UPDATED,
    HOLDING_ACCESS_ENDED, HOLDING_ACCESS_RESTORED, HOLDING_ADDED, HOLDING_REMOVED,
    INGEST_BATCH_FINISHED, PROGRESS_FINISHED, PROGRESS_STARTED, PROGRESS_SYNCED, PROGRESS_UPDATED,
    RATING_REMOVED, RATING_SAVED, READING_STATUS_CHANGED, REVIEW_REMOVED, REVIEW_SAVED,
    WISHLIST_ADDED, WISHLIST_REMOVED, WISHLIST_UPDATED,
};
pub use host_schema::{
    apply_host_schema, apply_host_schema_with_batch, apply_host_schema_with_batch_opts,
    apply_host_schema_with_options, current_schema_state, current_schema_state_in,
    current_schema_version, ensure_restore_target_is_replaceable, migrate_host_schema_to,
    migrate_host_schema_to_with_batch, require_schema_migrations, schema_state_compatible,
    SchemaApplyOptions, SchemaBatch, MIGRATION_LEASE_TTL, MIGRATION_LEASE_WAIT,
};
pub use migrations::{
    apply_plugin_migrations, binding_bootstrap_type_env, history_from_execute_reply,
    host_migration_plan, load_plugin_migration_history, min_supported_schema_version,
    next_pending_plugin_migration, plugin_apply_statements, plugin_binding_type_env,
    plugin_history_session_matches, plugin_journal_has_entry, plugin_journal_select_request,
    prove_plugin_migration_sequence, require_history_prefix, sql_string_literal,
    PluginMigrationHistory, PluginMigrationSequence, ProvenPluginMigration,
    BOOKCLERK_SCHEMA_NAMESPACE, LIBRARY_LEASES_DDL, MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS,
    SCHEMA_MIGRATIONS_DDL, SCHEMA_VERSION,
};
pub use models::{
    branch_request_dedup_key, catalog_subscribers_for_event, collapse_live_subscriber_nodes,
    content_kind_from_classic, content_kind_to_classic, event_filter_matches,
    event_matches_wake_grants, event_may_wake, intersect_event_filters, is_downloadable,
    is_episode, is_podcast_parent, is_valid_queue_name, job_backoff_run_after, normalize_theme,
    plugin_scheduled_dedup_key, portal_prefs_key, push_queue_wisher, queue_entry_key,
    queue_name_or_bus, subscription_matches_event, user_prefs_key, wake_grants_from_subscriptions,
    AccountLinkRecord, AccountRecord, AcquireStatus, AcquireStatusCounts, BranchRequestTarget,
    ClaimTicketRecord, DiscoverLayout, DomainEventRecord, EmbeddingRecord, EnqueueJobSpec,
    EnqueueOutcome, EventCatalogSubscription, EventDeliveryFence, EventDeliveryMetrics,
    EventDeliveryRecord, EventFacts, EventStreamPage, EventStreamRead, EventStreamStart,
    EventSubscriber, EventSubscriberCatalogRecord, EventSubscriberNodeRecord, EventWakeGrant,
    GlobalQueueEntry, JobClaimCursor, JobClaimPage, JobFence, JobKind, JobPayload, JobRecord,
    JobResourceClass, JobState, JobTempPath, JobTrigger, LibraryLayout, LinkCodeCatalog,
    LinkCodeText, ListeningProgressRecord, MatchPercent, OidcClientRecord, OperatorSessionRecord,
    PendingWakeProgress, PortalIdentity, PortalSessionKind, PortalSessionRecord,
    PublishDomainEventOutcome, PublishDomainEventSpec, QueueWisher, ReadingShelf, RequestStatus,
    SecurityAuditEvent, StoreSearchLayout, StoredPasskey, StorefrontAllowance, TasteChart,
    TasteHolder, TasteTitle, TitleRequestRecord, TitleRequestSourceRecord, UserIntegrationHint,
    UserInviteRecord, UserListeningHint, UserPreferences, UserPresenceExtras, UserRecord, UserRole,
    UserSsoPicture, UserStatus, UserTitleState, WishlistPurchaseHint, WishlistStoreEdition,
    WorkRecord, CORE_EVENTS_QUEUE, EVENT_DELIVERY_DEFAULT_RETENTION_SECS,
    EVENT_DELIVERY_MAX_ATTEMPTS, EVENT_RESOURCE_CLASS_NETWORK, EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS,
    HOST_CONSUMER_PREFIX, JOB_PAYLOAD_VERSION, LINK_CODE_SOURCE, MAX_QUEUE_NAME_LEN,
    MAX_QUEUE_WISHERS, NODE_QUEUE_PREFIX, OPERATOR_PREFS_KEY, QUEUE_CONTENT_TYPE_BYTES,
    QUEUE_CONTENT_TYPE_JSON, QUEUE_CONTENT_TYPE_TEXT,
};
pub use plugin_databases::PluginDatabaseRecord;
pub use proxy_txn::{
    consume_begin_injection, consume_commit_injection, current_exec_budget,
    inject_atomic_interrupt, inject_atomic_interrupt_after, inject_begin_failures,
    inject_commit_failures, inject_savepoint_release_failures, inject_savepoint_rollback_failures,
    is_txn_broken, note_begin_failed, note_commit_failed, query_rows_seen, take_txn_fault,
    txn_broken_err, AtomicInterruptKind, AtomicInterruptPhase, ExecBudget,
};
pub use queue_entry_ref::{QueueEntryRef, QueueEntryRefError, MAX_QUEUE_ENTRY_WORK_ID_BYTES};
pub use recording_track::{RecordingKind, RecordingTrack};
pub use typed_atomic_exec::TypedAtomicExec;

pub use bookclerk_plugin_abi::GuestSqlPolicy;
pub use schema_state::{SchemaState, SCHEMA_STATE_FROZEN, SCHEMA_STATE_UNRELEASED};
pub use schema_walk::{plan_schema_walk, plan_schema_walk_from_state, SchemaWalk};
pub use sql_plan::{
    authorize_typed_request, check_guest_read_reply, compile_claim_event_delivery,
    compile_named_request, execute_guest_atomic_with, execute_guest_streamed_with,
    expired_receipt_prune, interpret_typed_exec, proxy_insert_returning_identity, proxy_read_kind,
    proxy_write_kind, unquote_sea_identifiers, validate_execute_reply, validate_plan,
    validate_streamed_execute_reply, wake_page_for_max_binds, AtomicSession, CompiledAtomic,
    GuestReadRelay, RelayedFrame, RECEIPT_PRUNE_BATCH, RECEIPT_REPLAY_HOURS,
};
