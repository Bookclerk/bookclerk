//! Canonical Bookclerk library database.
//!
//! [`LibraryStore`] is SeaORM-backed: every backend is a
//! [`sea_orm::DatabaseConnection`]. Engine connect/migrate/proxy quirks live in
//! the database plugin (`bookclerk-plugin-database-sqlite` (and the optional postgres guest)); hosts open the store via
//! the external guest RPC. This crate owns the greenfield schema
//! ([`migrations`]), typed [`entities`], and the store API. See
//! `docs/server/database.md`.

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

use bookclerk_library_schema::atomic_ops;
mod atomic_txn;
mod backend_migrate;
#[cfg(not(feature = "test-support"))]
use bookclerk_library_schema::backup;
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use bookclerk_library_schema::backup;
use bookclerk_library_schema::binding_schema;
pub use bookclerk_library_schema::column_read;
pub use bookclerk_library_schema::commit_signal;
#[doc(hidden)]
pub mod config_documents;
pub use bookclerk_secrets::database_credential;
mod db_atomic;
pub mod email;
pub use bookclerk_library_schema::entities;
#[doc(hidden)]
pub use bookclerk_library_schema::error;
#[doc(hidden)]
pub use bookclerk_library_schema::host_schema;
mod in_process_atomic;
pub use bookclerk_library_schema::library_link;
pub use bookclerk_library_schema::migrations;
/// Public library DTOs and status enums (`AcquireStatus`, prefs) re-exported from this crate.
#[doc(hidden)]
pub use bookclerk_library_schema::models;
pub use bookclerk_library_schema::{
    QueueEntryRef, QueueEntryRefError, MAX_QUEUE_ENTRY_WORK_ID_BYTES,
};
pub use bookclerk_secrets::local_access;
pub use bookclerk_secrets::local_identity;
pub use bookclerk_secrets::master_key;
pub use bookclerk_secrets::master_key_recovery;
pub use oidc_refresh_token::OidcRefreshToken;
pub use passkey_claim::{
    claimed_passkey, passkey_user_handle, ClaimedPasskey, MAX_CREDENTIAL_ID_BYTES,
};
mod named_atomic;
pub mod notifications;
mod oidc_refresh_token;
pub mod operator_token;
pub mod pacing;
mod passkey_claim;
mod password_work;
pub use bookclerk_library_schema::proxy_txn;
pub use bookclerk_secrets::password;
mod playing_order;
mod provider_sign_in;
pub use playing_order::{
    compare_numbered, numbered_before, order_is_recorded, sort_in_playing_order, PlayingPosition,
};
pub use provider_sign_in::signed_in_since;
pub mod quality;
#[doc(hidden)]
pub use bookclerk_library_schema::schema_state;
use bookclerk_library_schema::schema_walk;
pub use bookclerk_secrets::recovery_code;
pub mod scope;
pub use bookclerk_secrets::sealed_for;
#[path = "secrets_table.rs"]
pub mod secrets;
mod session_client;
/// Host-owned generic SQL atomic plans for database adapters.
pub use bookclerk_library_schema::sql_plan;
#[doc(hidden)]
pub mod store;
#[doc(hidden)]
pub mod store_support;
pub mod store_txn;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[doc(hidden)]
pub use bookclerk_secrets::token_hash;
pub mod unsubscribe;
mod wishlist_merge;

pub use atomic_ops::{
    atomic_status, AcquireWriteGuard, DbAtomicParams, DbAtomicResult, LosingCopy,
};
pub use atomic_txn::{AtomicTxnBackend, TypedAtomicExec};
pub use backend_migrate::{
    migrate_library_backend, preview_backend_migration, BackendMigrateOptions,
    BackendMigrateSummary, LEFT_BEHIND_TABLES, MIGRATION_REQUIRES_EXCLUSIVITY,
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
/// The unit credential name an administrator seals the key under
/// (`LoadCredentialEncrypted=bookclerk-master-key`).
pub use bookclerk_keystore::CREDENTIAL_NAME as SYSTEMD_CREDENTIAL_NAME;
pub use bookclerk_library_schema::host_events;
pub use bookclerk_plugin_abi::{AdapterBackupOps, GuestSqlPolicy, SharedAdapterBackupOps};
/// The data model's closed vocabularies, as the library's read types carry them.
pub use bookclerk_resolve::{
    Abridgement, Entitlement, ExpressionKind, HoldingAccess, IdentifierScheme, MediaKind, Reporter,
    WorkFormat, WorkKind,
};
pub use bookclerk_secrets::KeyError;
pub use bookclerk_storefront::text::{
    decode_html_entities, decode_html_entities_cow, decode_html_entities_in_place,
    decode_html_entities_opt, decode_html_entities_opt_in_place, str_maybe_html_entity,
};
pub use bookclerk_storefront::{CreditSale, OfferTerms};
pub use bookclerk_transcript::words::SpokenWords;
pub use db_atomic::{
    db_atomic_operation_id, db_atomic_request_hash, db_consume_operation_id, execute_db_atomic,
    execute_named_atomic, ConsumeCallId, OidcRpState,
};
pub use email::gravatar_hash;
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
pub use in_process_atomic::{InProcessSqlite, InProcessSqliteAtomic};
pub use master_key::{
    cache_master_key, configure_master_key, configure_master_key_with, discard_minted_master_key,
    encode_master_key_file, export_master_key, import_master_key, inspect_master_key,
    install_master_key, key_store_preference, master_key_envelope, master_key_fingerprint,
    master_key_is_wrapped, master_key_path, move_master_key, prepare_master_key_dir,
    require_master_key, resolve_master_key_detailed, set_key_store_preference, set_keychain_vault,
    set_systemd_creds_vault, store_master_key, uncache_master_key, warn_unwrapped_master_key,
    wrap_master_key, KeyStorePreference, MasterKey, MasterKeyFormat, MasterKeyResolution,
    StoredMasterKey, SystemdCredsFactory, AUTH_PASSWORD_ENV as MASTER_KEY_AUTH_PASSWORD_ENV,
};
pub use master_key_recovery::{
    record_recovery_copy, recovery_copy_state, recovery_record_path, RecoveryCopyChoice,
    RecoveryCopyState,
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
    GlobalQueueEntry, HeldAs, JobClaimCursor, JobClaimPage, JobFence, JobKind, JobPayload,
    JobRecord, JobResourceClass, JobState, JobTempPath, JobTrigger, LibraryLayout, LinkCodeCatalog,
    LinkCodeText, ListeningProgressRecord, MatchPercent, OidcClientRecord, OperatorSessionRecord,
    PendingWakeProgress, PortalIdentity, PortalSessionKind, PortalSessionRecord,
    PublishDomainEventOutcome, PublishDomainEventSpec, QueueWisher, ReadingShelf, RequestStatus,
    SecurityAuditEvent, StoreSearchLayout, StoredPasskey, StorefrontAllowance, TargetPrice,
    TasteChart, TasteHolder, TasteTitle, TitleRequestRecord, TitleRequestSourceRecord,
    UserIntegrationHint, UserInviteRecord, UserListeningHint, UserPreferences, UserPreferencesEdit,
    UserPresenceExtras, UserRecord, UserRole, UserSsoPicture, UserStatus, UserTitleState,
    WishlistPurchaseHint, WishlistStoreEdition, WorkRecord, CORE_EVENTS_QUEUE,
    EVENT_DELIVERY_DEFAULT_RETENTION_SECS, EVENT_DELIVERY_MAX_ATTEMPTS,
    EVENT_RESOURCE_CLASS_NETWORK, EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS, HOST_CONSUMER_PREFIX,
    JOB_PAYLOAD_VERSION, LINK_CODE_SOURCE, MAX_QUEUE_NAME_LEN, MAX_QUEUE_WISHERS,
    NODE_QUEUE_PREFIX, OPERATOR_PREFS_KEY, QUEUE_CONTENT_TYPE_BYTES, QUEUE_CONTENT_TYPE_JSON,
    QUEUE_CONTENT_TYPE_TEXT,
};
pub use named_atomic::{NamedAtomicBackend, NamedAtomicRunner};
pub use operator_token::{
    read_or_create_operator_token, resolve_operator_token, rotate_operator_token,
    ResolveOperatorToken,
};
pub use password::{
    check_new_password, hash_password, verify_password, NewPasswordProblem, MAX_PASSWORD_BYTES,
    MIN_PASSWORD_CHARS,
};
pub use password_work::{check_password, check_recovery_code, hash_new_password};
pub use proxy_txn::{
    consume_begin_injection, consume_commit_injection, current_exec_budget,
    inject_atomic_interrupt, inject_atomic_interrupt_after, inject_begin_failures,
    inject_commit_failures, inject_savepoint_release_failures, inject_savepoint_rollback_failures,
    is_txn_broken, note_begin_failed, note_commit_failed, query_rows_seen, take_txn_fault,
    txn_broken_err, AtomicInterruptKind, AtomicInterruptPhase, ExecBudget,
};
pub use schema_state::{SchemaState, SCHEMA_STATE_FROZEN, SCHEMA_STATE_UNRELEASED};
pub use schema_walk::{plan_schema_walk, plan_schema_walk_from_state, SchemaWalk};
pub use scope::{RefreshKeeping, SourceScope};
pub use secrets::{
    b64_string_to_bytes, build_sealed_record, bytes_to_b64_string, delete_secret,
    delete_secrets_for_account, delete_secrets_for_instance, get_secret, insert_secret_if_absent,
    list_secrets, secret_account_type, secret_kind, unseal_secret, upsert_secret,
    EncryptedSecretRecord, SecretStore, FORMAT_SEALED_V2,
};
pub use session_client::{classify_session_client, SessionClientInfo};
pub use sql_plan::{
    authorize_typed_request, check_guest_read_reply, compile_claim_event_delivery,
    compile_named_request, execute_guest_atomic_with, execute_guest_streamed_with,
    expired_receipt_prune, interpret_typed_exec, proxy_insert_returning_identity, proxy_read_kind,
    proxy_write_kind, unquote_sea_identifiers, validate_execute_reply, validate_plan,
    validate_streamed_execute_reply, wake_page_for_max_binds, AtomicSession, CompiledAtomic,
    GuestReadRelay, RelayedFrame, RECEIPT_PRUNE_BATCH, RECEIPT_REPLAY_HOURS,
};
pub use store::event_outbox::{
    cleared_node_message, UndispatchedEvent, EVENT_STREAM_SCAN_FACTOR, EVENT_STREAM_SETTLE_SECS,
};
pub use store::library_index::{
    facet_filter_keys, facet_key, genre_facet_values, genre_label_keys, genre_labels,
    reconcile_browse_revision, sort_title, BrowseOwnerAccounts, BrowseRevisionDecision, FacetValue,
    FacetValuesOf, FacetValuesPage, HeldFormat, LibraryWorkRow, UnheldItem, WorkCursor, WorkFacet,
    WorkFilter, WorkPage, WorkPageQuery, WorkScope, WorkSort, LIBRARY_INDEX_LAYOUT,
};
pub use store::price_history::{
    PriceStretch, PricedListingRow, PRICE_HISTORY_DAYS, SAME_QUOTE_LAG,
};
pub use store::price_watch::{
    parse_target_price_request, EndedPrice, PriceAlert, PriceWatch, ToldPrice, WatchedAnswer,
    MAX_TOLD_PRICES, PRICE_ALERT_DAYS, PRICE_WATCH_DAYS,
};
pub use store::taste_rows::TASTE_ROWS_LAYOUT;
pub use store::work_detail::{
    genre_concepts_of, readership_of, EditionDetail, EditionIdentifier, EditionListing,
    HoldingHolder, ListingHolding, Readership, StoreGenres, WorkDetail, WorkGenre,
};
pub use store::work_search::{plain_description, WorkSearchDoc};
pub use store::work_tags::{
    normalize_work_tags, parse_work_tags_request, WorkTag, WorkTagSource, WorkTagsBody,
    WorkTagsRequest, MAX_WORK_TAGS, MAX_WORK_TAG_BYTES,
};
pub use store::RecoveryCodeIssue;
pub use store::{
    account_permissions::{PermissionAnswer, PermissionQuestion, PermissionQuestionId},
    apply_user_states,
    catalog_intake::{IntakeItem, IntakeKind, Repointed},
    catalog_listings::{
        CatalogListing, CatalogListingRecord, ListedProduct, ListingDetail, ListingOffer,
        OfferAudience, RecordedListings, CATALOG_LISTING_REFRESH,
    },
    chapters::{
        copy_source_id, resolve_chapters, Chapter, ChapterCheck, ChapterClaim, ChapterClaimWrite,
        ChapterDigest, ChapterInput, ChapterLanguage, ChapterList, ChapterListPrune, ChapterSource,
        ChapterSourceKind, ChapterSpan, ChaptersOutcome, ClaimQuality, EditionChapters, MarkerKind,
        ProviderQuality, CHAPTER_LIST_PRUNE_BATCH, COPY_RUNTIME_TOLERANCE_MS,
        DELIVERY_SOURCE_PREFIX, MAX_CHAPTERS, MAX_CHAPTER_DEPTH, MAX_CHAPTER_START_MS,
        MAX_CHAPTER_TITLE_BYTES,
    },
    chapters_request::{
        parse_chapter_edit_request, parse_chapter_pin_request, ChapterEditBody, ChapterEditEntry,
        ChapterPinBody, ChapterPinRequest, MAX_CHAPTER_EDIT_BYTES, MAX_CHAPTER_PIN_BYTES,
        MAX_CHAPTER_SOURCE_ID_BYTES,
    },
    copy_retry_delay,
    cover_fingerprints::{CoverPrint, NearCover, NearCovers, MAX_COVER_CANDIDATES, MAX_COVER_SCAN},
    default_track, edition_lookup_backoff,
    entity_pages::{
        main_role, BrowseKind, EntityBrowseCursor, EntityBrowsePage, EntityBrowseRow, EntityRef,
        EntityStoreText, EntityWorks, PersonPageRows, PersonRole, SeriesEntryRow, SeriesPageRows,
        SeriesPlace, TastePageCursor, TastePageCursorError, MAX_BROWSE_CURSOR_BYTES,
        MAX_BROWSE_CURSOR_FIELD_BYTES,
    },
    event_outbox::{deliver_after_for, prepare_publish_domain_event, EventPruneStep},
    evidence_checks::{
        EditionExpectation, EvidenceCheck, EvidenceSource, EvidenceVerdict, MismatchReason,
        MAX_EVIDENCE_SOURCE_ID_BYTES, MAX_REVIEW_PAGE,
    },
    fallback_work_key,
    file_fingerprints::{
        FilePrint, FilePrintState, NewFilePrint, UnprintedFile, MAX_PRINT_SEGMENTS,
        MAX_PRINT_SEGMENT_BYTES,
    },
    furthest_acquire,
    genre_listings::GenreListing,
    group_by_track, inject_dispatch_page_failures,
    library_model::{
        call_number, edition_id_for_listing, holding_from_book, listing_from_book, TitleQuery,
        WorkEnrichment,
    },
    library_stats::{
        FurthestPlace, PatronRating, PlayingNow, ReviewedWork, ShelfWork, WorkFacetValue,
    },
    link_codes::{
        parse_link_code_request, LinkCodePlugin, LinkCodeRequest, NewLinkCode, RedeemedLinkCode,
        LINK_CODE_SPACING_MS,
    },
    listening::{ListeningIdentifiers, ListeningMatch, ListeningProgressWrite},
    listening_history::{HistoryPeople, HistoryRead},
    listening_stats::{
        current_run, longest_run, longest_sitting, slot_of, slot_start, DayListening,
        EditionListening, FinishedWork, GoalKind, ListeningGoal, ListeningSettings,
        ListeningSettingsEdit, OutsideSession, Run, Sitting, SlotListening, StatsZone,
        LISTENED_DAY_MS, MAX_GOAL_TARGET, MAX_OUTSIDE_SESSION_ID_BYTES, SLOT_SECS,
    },
    oidc_grants::{NewOidcRefreshGrant, OidcAuthCode, OidcCodeClient, OidcRefreshGrant},
    other_language_files,
    overrides::{ConflictCursor, PinOutcome, ResolutionConflict, MAX_CONFLICT_PAGE},
    pacing::{AccountPaceState, DownloadId, DownloadStarter},
    patron_activity::{FoundBook, PluginChange, PluginChangeKind, WishProduct, PLUGIN_CHANGE_DAYS},
    patron_links::{
        parse_patron_link_body, parse_patron_link_removal, NewPatronLink, PatronLink,
        PatronLinkBody, PatronLinkRemoval, PatronLinkToken, PendingPatronLink, PATRON_LINK_TTL_MS,
    },
    patron_places::{EditionPlace, PatronFace, PatronPlace, PatronShare, Telling, WorkPlaces},
    patron_reviews::PatronReview,
    personal_events::ChangeOrigin,
    personal_merge::{
        plan_title, plan_title_on, plan_work_titles, Agreed, CopyTimelineCut, LocalPersonal,
        Observed, PersonalBaseline, PersonalPull, PulledTimes, Ratings, ReadingDates,
        RefusedValues, Review, Scale, StoreTerms, TitlePlan, TitleSides,
    },
    personal_request::{
        parse_account_permission_request, parse_account_scan_request, parse_personal_sync_request,
        parse_review_request, parse_work_state_ratings, parse_work_state_reading,
        parse_work_state_review, CheckedRatings, CheckedReading, CheckedReview, CheckedReviewEdit,
        RatingsRequest, ReadingRequest, ReviewEdit, ReviewRequest, SettledReading,
    },
    playback::{
        reaches_end, Bookmark, BookmarkPlace, EditionProgress, EditionProgressEdit, FurthestHeard,
        NewPlaybackSession, OfflineListening, PlaybackChange, PlaybackEdition, PlaybackMs,
        PlaybackSession, PlaybackSync, PlayedCopy, PlayerKind, PositionCopy, ProgressCursor,
        ProgressEvent, MAX_BOOKMARKS_PER_EDITION, MAX_BOOKMARK_TITLE_BYTES, MAX_PLAYBACK_MS,
        MAX_PLAYER_NAME_BYTES,
    },
    playback_queue::MAX_QUEUED_WORKS,
    playback_request::{
        parse_bookmark_edit_request, parse_new_bookmark_request, parse_open_session_request,
        parse_playback_queue_request, parse_playback_sync_request, parse_progress_cursor,
        parse_progress_edit_request, parse_track_path, progress_cursor_token, BookmarkEditBody,
        BookmarkEditRequest, NewBookmarkBody, NewBookmarkRequest, OpenSessionBody,
        OpenSessionRequest, PlaybackQueueBody, PlaybackSyncBody, PlayerKindParam, ProgressEditBody,
        TrackPath, MAX_EDITION_ID_BYTES, MAX_LANGUAGE_TAG_BYTES, MAX_PLAYBACK_BODY_BYTES,
        MAX_PLAYBACK_SYNC_BYTES, MAX_PLAYBACK_TRACKS, MAX_PREFERRED_LANGUAGES,
        MAX_PROGRESS_CURSOR_BYTES,
    },
    player_cards::{
        NewPlayerCard, PlayerCard, PlayerCardTokens, PlayerPassword, MAX_PLAYER_PASSWORDS,
        MAX_PLAYER_PASSWORD_LABEL_BYTES, PLAYER_ACCESS_TTL_SECS, PLAYER_REFRESH_GRACE_SECS,
        PLAYER_REFRESH_TTL_DAYS,
    },
    player_catalog::{PlayerCatalogTotals, PlayerFacet, PlayerItem},
    plugin_databases::PluginDatabaseRecord,
    plugin_fingerprints::PrintSegments,
    plugin_kv::{KvEntry, KvListPage, KvPutOutcome, KvWriteSpec, KV_LIST_DEFAULT_LIMIT},
    plugin_library::{book_summary, is_public_url},
    retention::{
        RecordPruneStep, AUDIT_RETENTION_DAYS, CONFIGURATION_CHANGE_RETENTION_DAYS,
        STORAGE_SCAN_STALE_DAYS, TOKEN_HISTORY_DAYS, UPLOAD_HISTORY_DAYS,
    },
    scan_state::{
        plan_pass, PassStart, QualityCheckState, ScanState, FULL_PASS_INTERVAL, RESUME_CURSOR_TTL,
    },
    set_dispatch_chunk_for_test,
    sign_in_throttle::{
        SignInAccountKey, SignInClientKey, SignInCount, SignInCountKey, SignInWithdrawal,
        MAX_SIGN_IN_CLIENTS, SIGN_IN_CLIENT_TTL, SIGN_IN_QUIET_PERIOD,
    },
    sort_audio_files,
    store_entities::{
        FillTarget, RelationKind, StoreEntityKey, StoreEntityKindKey, StoreEntityProfile,
    },
    store_personal::{
        LocalStamps, PersonalSyncRun, PersonalSyncStatus, PersonalSyncTarget, PersonalTitle,
        PulledFields, UserReview, MAX_USER_REVIEW_BYTES, MAX_USER_REVIEW_TITLE_BYTES,
    },
    themes::{StoredTheme, THEME_RETENTION_DAYS},
    transcript_words::MAX_WORD_SEGMENTS,
    transcripts::{FileTranscript, NewCopyTranscript, NewFileTranscript, MAX_TRANSCRIPT_FILES},
    usage::{next_usage_day, usage_day},
    user_title_state::{FieldEdit, UserStateEdit},
    wanted_titles::{LinkedWish, WantedLink, WantedTitleOutcome, WishToList},
    wish_satisfied,
    work_split::{
        parse_work_split_request, SplitOutcome, WorkSplitBody, WorkSplitRequest,
        MAX_SPLIT_EXPRESSIONS, MAX_SPLIT_EXPRESSION_ID_BYTES,
    },
    AcquireTitle, AcquireTitlePage, AcquireWriter, AcquiredTitleKey, AcquiredTitleKeyPage,
    ActivityJob, AudioStream, CandidateRef, CandidateStore, ChangedObject, CopyHolder, CopyLabel,
    CopyState, DestinationFeed, DiscoverSubject, EditionAcquisition, EditionAsin, EditionCopy,
    EditionEnrichment, EditionFile, EditionLanguage, EditionLookup, EditionLookupOutcome,
    EnrichAttemptOutcome, EnrichCandidate, EnrichCandidatePage, EntitiesJoined, FeedGuard,
    FeedState, FeedWork, FileOwner, FileProbe, FileRole, Follow, FollowChoice, FollowKind,
    FollowRow, FollowSet, FollowedWorks, HeldEdition, HeldIdentifiers, HeldTracks,
    HoldingSelection, JobBook, LibraryStore, LinkedStreams, LostCopies, NewBook,
    NewListeningProgress, NewTitleRequest, NewTitleRequestSource, NodeHoldingSelection, PersonLink,
    PersonOutboxPage, PersonReceipt, PlacedFeedWork, ProbedAudioFile, QueueRank, RecordedFile,
    RecordingKind, RecordingTrack, SavedFilterRecord, ScannedTitle, SeedScope, SeenObject,
    SeriesBooks, SeriesCount, StoreCallHit, StoreCallKind, StoreFeed, StoredCandidate,
    StoredDiscoverTaste, StoredFeed, StoredQueueRank, StreamCursor, TasteBase, TasteGeneration,
    TasteInputDigest, TasteInputFence, TastePublication, TastePublished, TasteRevision,
    TitleHolding, TrackGroup, TrackWork, UnlabelledAudio, UnprobedFile, UserBookFields, WishWork,
    WorkRecording, ACQUIRED_KEYS_MAX_PAGE, ACQUIRE_WRITER, COPY_RETRY_BASE_DELAY,
    COPY_RETRY_MAX_DELAY, EDITION_LOOKUP_REFRESH, MAX_COPY_ATTEMPTS, MAX_FOLLOWS,
    MAX_LOOKUP_AUDIO_ISBNS, MAX_QUEUE_REASONS, OBJECT_TOMBSTONE_DAYS,
};
pub use store::{
    linked_source, linked_store_key, parse_linked_store_key, LinkedRow, LINKED_CARD_TTL,
    LINKED_FEED_EVERY, LINKED_SOURCE_PREFIX, LINKED_STORE_PREFIX,
};
pub use store::{
    parse_biography_request, BiographyBody, BiographyText, PersonProfile, PersonStoreId,
    PersonToLookUp, WrittenBiography, MAX_WRITTEN_BIOGRAPHY_BYTES, PERSON_REFRESH,
};
pub use store::{
    parse_follow_request, parse_series_wish_request, FollowEntityId, FollowRequest,
    SeriesWishRequest, MAX_FOLLOW_ID_BYTES, MAX_TRACK_KEY_BYTES,
};
pub use store::{parse_preferences_patch, PatchPreferencesBody};
pub use store::{
    parse_shared_goal_request, parse_stats_query, parse_stats_settings_request, GoalBody,
    SharedGoalBody, StatsAsk, StatsPeriod, StatsSettingsBody, MAX_SHARED_GOAL_HOURS,
};
pub use store::{
    parse_taste_axis_request, parse_taste_matches_request, parse_taste_radar_request,
    parse_taste_settings_request, AxisChoiceBody, MatchesRequest, RadarBook, RadarRequest,
    TasteSettingsBody, MAX_MATCH_BOOKS, MAX_RADAR_TITLE_BYTES,
};
pub use store::{
    parse_works_filters, ByTaste, ListeningStage, MatchFloor, WorkListening, WorkRowNames,
    WorksFilters, MAX_WORKS_FILTER_VALUES, MAX_WORKS_FILTER_VALUE_BYTES,
};
pub use store::{
    passage_backoff, section_target, NewVector, PassageWork, SpaceCoverage, StampedVector,
    StoredPassage, VectorSpace, WorkPassageOutcome, PASSAGE_BASE_BACKOFF, PASSAGE_MAX_BACKOFF,
    PASSAGE_REFRESH, VECTOR_KIND_NARRATIVE, VECTOR_KIND_SECTION, VECTOR_KIND_TEXT,
    VECTOR_KIND_TRANSCRIPT, VECTOR_KIND_WORK,
};
pub use store::{series_tracks, sort_entries};
pub use store::{
    CompletedRecovery, OwedRecoveryNotice, RecoveryCompletion, RecoveryRefusal,
    RECOVERY_NOTICE_INTERVAL,
};
pub use store::{
    FollowSeen, NotifyCursor, NotifyPage, NotifyQueueLimits, RoutedPrices, WishBacklog,
    MAX_NOTIFY_PAGE,
};
pub use store::{
    LibraryPrior, TasteAxisChange, TasteAxisChoice, TasteAxisId, TasteChoices, TasteImportance,
    TasteWorkId, MAX_TASTE_AXIS_CHOICES, MAX_TASTE_AXIS_NAME_CHARS, MAX_TASTE_EXCLUSIONS,
};
pub use token_hash::{
    derive_claim_password_fingerprint, derive_claim_session_token, hash_token,
    parse_claim_redeem_nonce, CLAIM_REDEEM_NONCE_HEX_LEN,
};
pub use wishlist_merge::{apply_merged_sources, pick_better_description};

// The branch and person a stored copy came from.
pub use store::{CopySupplier, FileOrigin, StoredCopy};
