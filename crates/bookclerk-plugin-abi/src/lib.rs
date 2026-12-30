//! Authoritative Bookclerk plugin ABI (`api_version` 3).
//!
//! Version 3 is the capability-driven object-capability ABI (Cap'n Proto RPC,
//! transferred byte streams). The guest root is [`PluginWorker`]:
//! `describe()` advertises typed [`PluginCapabilities`], then
//! `open(invocation, bindings)` returns the exported [`Entrypoints`]
//! (`storefront`, `storage`, `databaseAdapter`, `remoteLibrary`, `cli`,
//! `oidc`, `metadata`, `covers`, `metadataFiles`, `notifier`, `ai`, `provisioning`, `observabilityDestination`, plus the `eventConsumer` / `jobRunner` triggers). Host-granted
//! [`Bindings`] carry `CONFIG` / `SECRETS`, the `EVENTS` publisher, and named
//! `[[databases]]` sessions — the Workers `env` idiom.
//!
//! # Audience
//!
//! - **Guest authors** — implement [`PluginWorker`] and the entrypoint traits
//!   against these DTOs (via `bookclerk-plugin-sdk`, `@bookclerk/plugin-sdk`,
//!   or a language binding generated from the same schema).
//! - **Host / SDK maintainers** — drive entrypoint capabilities, seal
//!   credentials, and upsert library rows without depending on store-specific
//!   crates.
//!
//! Product narrative (jail, consent, install layout) lives in
//! [`docs/plugins/README.md`](https://github.com/bookclerk/bookclerk/blob/main/docs/plugins/README.md).
//! This crate is the typed wire contract only.
//!
//! # Schema
//!
//! The Cap'n Proto schema at
//! [`schema/plugin.capnp`](https://github.com/bookclerk/bookclerk/blob/main/crates/bookclerk-plugin-abi/schema/plugin.capnp)
//! is the single source of truth: RPC interfaces, product constants, database
//! enums, and the "Typed method payloads" section. Types here are the Rust
//! projection; the TypeScript and
//! Python SDK projections are generated from the same schema by
//! `scripts/gen-plugin-abi.py`, which also drift-checks this crate. Wire DTO
//! fields serialize as **camelCase**.
//!
//! Install manifests validate against [`PLUGIN_TOML_SCHEMA_JSON`]
//! (`schema/plugin-toml.json`).
//!
//! # Versioning
//!
//! [`PRODUCT_API_VERSION`] is `3` (capability-driven Cap'n Proto / Workers
//! RPC). Product spawn requires `plugin.toml` `api_version = 3`. There is no
//! `protocol` key.
//!
//! # Modules
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`ai`] | Checks on model listings, model runs and their replies |
//! | [`metadata_files`] | Checks on `metadataFiles` requests and the records dialects return |
//! | [`methods`] | Capability / consent method name constants (`login`, `event`, …) |
//! | [`notifications`] | Checks on notification messages, addresses, raises and notifier replies |
//! | [`provision`] | Checks on what a guided setup (`provisioning`) returns |
//! | [`observability`] | Checks on what an observability destination answers |
//! | Crate-root DTOs | [`PluginDescribe`], health, CLI, destination objects |
//! | [`kind`] | Kind-specific DTOs (source / integration / output) |
//! | [`settings_schema`] | `[[settings]]` operator settings schema shared by manifest and host |
//! | [`package_version`] | `plugin.toml` `version` parsing and ordering for schema pinning |
//! | [`db`] | Host-private database connect params (feature `host`) |
//! | [`error`] | [`PluginError`] / [`PluginErrorCode`] |
//! | [`guest_sql`] | SQL-v1 grammar / guest admission |
//! | [`sql_desugar`] | Host-only semantic desugars (`NULLS`, `NULLIF`) |
//! | [`plugin_capnp`] | Generated Cap'n Proto RPC interfaces |

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::unwrap_used
)]

pub mod activity;
pub mod ai;
pub mod backup_ops;
pub mod bucket;
pub mod db;
pub mod library;
pub use bookclerk_plugin_abi_sql::db_execute;
pub use bookclerk_plugin_abi_sql::db_execute_many;
pub use bookclerk_plugin_abi_sql::db_handles;
pub use bookclerk_plugin_abi_sql::db_locks;
pub use bookclerk_plugin_abi_sql::db_notify;
mod db_rpc;
pub mod db_stream;
pub mod db_stream_pipe;
pub use bookclerk_plugin_abi_sql::db_value;
pub mod customer_reviews;
pub mod entity_listing;
pub use bookclerk_plugin_abi_wire::account_permission;
pub use bookclerk_plugin_abi_wire::error;
pub mod event_read;
mod features;
pub mod feed;
pub mod fetch_format;
pub mod fetch_resume;
pub mod fetch_stream;
pub use bookclerk_plugin_abi_sql::guest_sql;
pub use bookclerk_plugin_abi_wire::generated;
pub use bookclerk_plugin_abi_wire::genre_labels;
pub(crate) mod host_envelope;
#[cfg(feature = "host")]
mod host_roles;
#[cfg(feature = "host")]
mod host_rpc;
pub mod host_values;
mod jobs;
pub use bookclerk_plugin_abi_wire::json_bytes;
pub mod kind;
mod limits;
pub mod listening_history;
pub mod media;
pub mod metadata_editions;
pub mod metadata_files;
pub mod metadata_passages;
pub mod metadata_person;
pub mod methods;
pub mod metrics_datasets;
pub mod network_grant;
pub mod notifications;
pub mod observability;
pub mod origin;
pub mod package_version;
pub mod personal_state;
mod plugin_migration;
pub mod provision;
pub mod quality_offers;
mod reply_size;
mod roles;
mod rpc;
mod rpc_types;
pub mod scan_page;
mod sdk_wire;
pub mod settings_schema;
pub mod sign_in;
pub mod sockets;
pub mod source_ids;
pub mod tail;
pub mod wanted_titles;
pub use bookclerk_plugin_abi_sql::sql_desugar;
#[cfg(feature = "host")]
use bookclerk_plugin_abi_sql::sql_overflow;
use bookclerk_plugin_abi_sql::sql_proof;
use bookclerk_plugin_abi_sql::sql_text;
pub use bookclerk_plugin_abi_sql::sql_types;
mod storage_ops;
pub mod webhooks;

/// Generated Cap'n Proto RPC interfaces (`schema/plugin.capnp`).
pub use bookclerk_plugin_abi_wire::plugin_capnp;

/// Host-private Cap'n Proto RPC interfaces (`schema/plugin_host.capnp`).
#[cfg(feature = "host")]
pub use bookclerk_plugin_abi_wire::plugin_host_capnp;

pub use account_permission::{AccountPermission, PermissionKey, ServiceName};
pub use backup_ops::{AdapterBackupOps, SharedAdapterBackupOps};
pub use db::{
    binding_values_from_adapter_config, database_adapter_config_from_bindings,
    GUEST_RECEIPT_CLAIM_LOST, GUEST_RECEIPT_RESULT_LOST,
};
#[cfg(feature = "host")]
pub use db::{
    binding_values_from_params, connect_params_from_bindings, DbConnectParams,
    PostgresConnectionBudget, MIN_POOL_CONNECTIONS, SQLITE_PREVIEW_PATH_ENV,
};
pub use db_execute::{
    sql_payload_bytes, sql_payload_exceeds, DbBootstrap, DbCapabilities, DbColumn,
    DbIdentityHighWater, DbPlanStatementKind, DbResultSelection, DbRow, DbTiming, DbUnitHandle,
    ExecuteReply, ExecuteRequest, IsolationReq, StagedUnitCommit, StatementResult,
    TypedDbStatement, FIRST_PARTY_MAX_CELL_BYTES, FIRST_PARTY_MAX_PAYLOAD_BYTES,
    FIRST_PARTY_MAX_RESULT_BYTES, FIRST_PARTY_MAX_RESULT_ROWS, FIRST_PARTY_MAX_STATEMENTS,
    FIRST_PARTY_MAX_STREAMED_RESULT_BYTES, FIRST_PARTY_MAX_STREAMED_RESULT_ROWS,
    HOST_MAX_STREAMED_RESULT_BYTES, HOST_MAX_STREAMED_RESULT_ROWS, HOST_MIN_BINDS,
    HOST_MIN_CELL_BYTES, HOST_MIN_FUNCTION_ARGS, HOST_MIN_PATTERN_BYTES, HOST_MIN_PAYLOAD_BYTES,
    HOST_MIN_REQUEST_BYTES, HOST_MIN_RESULT_BYTES, HOST_MIN_RESULT_ROWS, HOST_MIN_SCHEMA_COLUMNS,
    HOST_MIN_STATEMENTS, HOST_MIN_STREAMED_RESULT_BYTES, HOST_MIN_STREAMED_RESULT_ROWS,
    POSTGRES_MAX_BINDS, POSTGRES_MAX_FUNCTION_ARGS, POSTGRES_MAX_SCHEMA_COLUMNS, SQLITE_MAX_BINDS,
    SQLITE_MAX_FUNCTION_ARGS, SQLITE_MAX_PATTERN_BYTES, SQLITE_MAX_SCHEMA_COLUMNS,
    SQL_CONTRACT_VERSION,
};
pub use db_execute_many::{
    bind_type_template, merge_bind_template, validate_execute_many_shape,
    FIRST_PARTY_MAX_PARAMETER_SETS, HOST_MIN_PARAMETER_SETS,
};
pub use db_handles::{
    granted_lifetime, validate_handle_id, SnapshotOptions, TransactionOptions,
    DEFAULT_SNAPSHOT_MILLIS, DEFAULT_TRANSACTION_MILLIS, FIRST_PARTY_MAX_ADAPTER_HANDLES,
    FIRST_PARTY_MAX_SESSION_HANDLES, HOST_MAX_SNAPSHOT_MILLIS, HOST_MAX_TRANSACTION_MILLIS,
    HOST_MIN_SNAPSHOT_MILLIS, HOST_MIN_TRANSACTION_MILLIS, MAX_HANDLE_ID_BYTES,
};
pub use db_locks::TxnLockName;
pub use db_notify::{DbCommitNotice, DbNotifications, DbSubscriptionId, SubscriptionChannel};
pub use db_value::{db_type_from_declared, normalize_db_value_for_column, DbType, DbValue};
pub use error::{
    LimitExceeded, PluginError, PluginErrorCode, Result, ACCOUNT_PERMISSION_NEEDED,
    REFRESH_KEPT_ELSEWHERE,
};
pub use event_read::{
    is_cursor_event_id, parse_event_read_json, validate_event_read_request, EventCursor,
    EventReadPage, EventReadQuery, EventReadRequest, EventReadStart, MAX_CURSOR_CREATED_AT_BYTES,
    MAX_CURSOR_EVENT_ID_BYTES,
};
pub use fetch_format::{
    extension_for, looks_like_pdf, sniff_extension, FETCHED_EXTENSIONS, PDF_HEAD_BYTES,
    SNIFF_HEAD_BYTES,
};
pub use fetch_resume::{
    check_resume_start, BodyLength, BodyStart, HeldFile, LengthBroken, StartRefused,
};
pub use fetch_stream::{FetchBody, FetchOpenFuture, FetchReader, FetchedStream, PlainFetch};
pub use generated::*;
pub use guest_sql::{
    authorize_guest_sql_policy, guest_statement_kind, is_reserved_binding_name,
    parse_guest_sql_refs, returning_single_row_proven, statement_is_ddl,
    validate_guest_execute_request, validate_guest_execute_request_for_policy,
    validate_sql_v1_grammar, GuestSqlPolicy, GuestSqlRefs, BOOKCLERK_RESERVED_PREFIX,
};
#[cfg(feature = "host")]
pub use host_envelope::GuestReceiptPersist;
pub use host_envelope::{AdapterExecuteRequest, CanonicalExecuteRequest, UnresolvedExecuteRequest};
pub use kind::*;
pub use methods::METHOD_NAMES;
pub use plugin_migration::{
    capnp_u32_len, plugin_migration_registration_bytes, require_plugin_migration_apply_fits,
    require_plugin_migration_json_lists, require_plugin_migration_registration, PluginMigration,
    PluginMigrationOp, MAX_PLUGIN_MIGRATION_ID_BYTES, PLUGIN_MIGRATIONS_TABLE,
    PLUGIN_MIGRATION_APPLY_OVERHEAD,
};
pub use sql_desugar::{desugar_canonical_sql, desugar_execute_request};
#[cfg(feature = "host")]
pub use sql_overflow::{apply_integer_overflow, OverflowDialect};
#[cfg(feature = "host")]
pub use sql_proof::{
    assert_proof_matches_sql, IntegerArithKind, IntegerArithSite, PhysicalAccess,
    ResolvedAssignment, ResolvedStatement, SchemaAction, SqlSpan, TextCollateSite,
    PHYSICAL_STAR_COLUMN,
};
pub use sql_text::{
    admitted_bookclerk_sql_samples, canonical_statements_checksum,
    glob_expanded_like_pattern_bytes, like_pattern_sources, require_function_args_within,
    require_like_patterns_within, require_like_patterns_within_sets, require_portable_text,
    require_portable_text_binds, sql_v1_function_calls, sql_v1_helper_is_chunkable,
    sql_v1_pack_statements, sqlite_family_like_divmod_insert_upper_bound,
    sqlite_family_mechanical_len_upper_bound, text_contains_nul, LikePatternSrc, SqlFnCall,
    LIKE_GLOB_PATTERN_WRAP_BYTES, LIKE_GLOB_REWRITE_OVERHEAD, LIKE_GLOB_WRAP_PREFIX,
    LIKE_GLOB_WRAP_SUFFIX, LIKE_TO_GLOB_KEYWORD_EXTRA, SQLITE_FAMILY_DIV_MOD_NULLIF_EXTRA,
    SQLITE_FAMILY_INSERT_OR_IGNORE_MAX_EXTRA,
};
pub use sql_types::{
    apply_schema_action_to_env, apply_schema_sql_to_env, catalog_companions,
    catalog_page_statement, parse_create_index_sql, parse_create_table_schema,
    parse_drop_index_name, parse_drop_table_name, postgres_identity_function_name,
    postgres_identity_object_digest, postgres_identity_trigger_name, require_sql_v1_helper_arity,
    reserved_catalog_relation_missing, sql_catalog_create_table_sql, sql_catalog_page_rows,
    sql_ddl_create_table_sql, sql_host_bookkeeping_type_env, sql_type_env_from_canonical_ddl,
    sql_type_env_from_canonical_statements, sql_v1_helper_arity, sql_v1_helper_arity_ok,
    sql_v1_ident_in_bounds, statement_sql_hash, typecheck_create_index_sql,
    typecheck_execute_request, ColumnReference, CreateIndexSchema, CreateTableSchema, SqlType,
    SqlTypeEnv, INSERT_SELECT_WRAP_ALIAS, POSTGRES_IDENT_FN_PREFIX, POSTGRES_IDENT_TRIGGER_PREFIX,
    SQL_CATALOG_TABLE, SQL_DDL_TABLE, SQL_IDENTITY_TABLE, SQL_SCHEMA_TABLE,
    SQL_V1_JSON_OBJECT_MAX_ARGS, SQL_V1_MAX_IDENT_BYTES,
};
#[cfg(feature = "host")]
pub use sql_types::{
    catalog_companions_for_action, sql_schema_create_table_sql, typecheck_execute_request_proofs,
};

#[cfg(feature = "host")]
pub use host_roles::HostAdapterDatabaseSession;
#[cfg(feature = "host")]
pub use host_rpc::HostAdapterDatabaseSessionClient;

pub use customer_reviews::{
    decode_customer_reviews_bytes, encode_customer_reviews_bytes, validate_customer_reviews,
    CustomerReviewsError, MAX_CUSTOMER_REVIEWS, MAX_CUSTOMER_REVIEW_FIELD_BYTES,
    MAX_CUSTOMER_REVIEW_TEXT_BYTES,
};
pub use db_rpc::{
    canonical_execute_request_hash, decode_db_capabilities_reply_bytes, decode_db_value_bytes,
    decode_execute_request_bytes, decode_execute_result_reply_bytes,
    decode_execute_stream_frame_bytes, decode_notifications_reply_bytes,
    decode_staged_commit_reply_bytes, decode_subscription_reply_bytes,
    decode_unit_handle_reply_bytes, encoded_db_capabilities_reply_bytes, encoded_db_value_bytes,
    encoded_db_value_len, encoded_execute_reply_bytes, encoded_execute_request_bytes,
    encoded_execute_result_reply_bytes, encoded_execute_stream_frame_bytes,
    encoded_notifications_reply_bytes, encoded_staged_commit_reply_bytes,
    encoded_statement_result_bytes, encoded_subscription_reply_bytes,
    encoded_unit_handle_reply_bytes,
};
pub use db_stream::{
    decode_execute_stream, encode_execute_stream, encode_execute_stream_error, encode_rows_frames,
    ExecuteFrameMeter, ExecuteStream, ExecuteStreamBody, ExecuteStreamDecoder, ExecuteStreamFrame,
    ExecuteStreamLimits, FINAL_ERR_ALLOWANCE_BYTES, STREAM_FRAME_TARGET_BYTES,
};
pub use db_stream_pipe::{
    execute_stream_channel, stream_deadline_unix_ms, EncodedRows, ExecuteFrames,
    ExecuteStreamRelay, ExecuteStreamWriter, DB_STREAM_BUFFERED_FRAMES, DB_STREAM_MAX_LIFE,
    DB_STREAM_WINDOW_BYTES,
};
pub use entity_listing::{
    decode_entity_listing_bytes, encode_entity_listing_bytes, validate_entity_listing,
    EntityListingError, ProfileField, MAX_ENTITY_DESCRIPTION_BYTES, MAX_ENTITY_NAME_BYTES,
    MAX_ENTITY_PAGE, MAX_ENTITY_URL_BYTES,
};
pub use reply_size::ReplySizeMeter;

pub use features::{
    negotiate_rpc_features, RpcFeature, FEATURE_SCALAR_LIMITS, FEATURE_STORAGE_CHANGES,
    FEATURE_STORAGE_CHECKED_WRITE, FEATURE_STORAGE_CONDITIONAL_WRITE,
    FEATURE_STORAGE_CONDITIONED_MOVE, FEATURE_STORAGE_COPY, FEATURE_STORAGE_DELETE_IF_MATCH,
    FEATURE_STORAGE_DELETE_MANY, FEATURE_STORAGE_HEAD_MANY, FEATURE_STORAGE_MOVE,
    FEATURE_STORAGE_MOVE_MANY, FEATURE_STORAGE_TRANSLATE_KEYS, FEATURE_STREAMS,
    STORAGE_OPERATION_FEATURES,
};
pub use feed::{
    decode_feed_list_bytes, decode_feed_page_bytes, encode_feed_list_bytes, encode_feed_page_bytes,
    is_valid_feed_id, validate_feed_list, validate_feed_page, FeedField, FeedReplyError, MAX_FEEDS,
    MAX_FEED_CODES, MAX_FEED_CODE_BYTES, MAX_FEED_CURSOR_BYTES, MAX_FEED_ID_BYTES, MAX_FEED_PAGE,
    MAX_FEED_TEXT_BYTES, MAX_FEED_TITLE_BYTES, MAX_FEED_URL_BYTES,
};
pub use host_values::{
    bound_host_env, bound_host_files, HostValues, MAX_HOST_ENV_ENTRIES, MAX_HOST_ENV_VALUE_BYTES,
    MAX_HOST_FILES_TOTAL_BYTES, MAX_HOST_FILE_BYTES, MAX_HOST_FILE_ENTRIES,
};
pub use jobs::{read_all, stream_copy_keys, StreamCopyHandler, StreamCopySpec};
pub use limits::{
    download_sink_slot, max_download_bytes, ScalarLimits, ACTIVITY_CALLS_PER_MINUTE,
    AI_SPEECH_SAMPLE_RATE_HZ, DELIVERABILITY_CHECK_DEADLINE_MS, DISCOVER_CALLS_PER_MINUTE,
    LIBRARY_CALLS_PER_MINUTE, LINK_CODE_CHARS, LINK_CODE_LIFETIME_MS, MAX_ACTIVITY_CURSOR_BYTES,
    MAX_ACTIVITY_ID_BYTES, MAX_ACTIVITY_PAGE, MAX_AI_EMBED_DIMENSIONS, MAX_AI_EMBED_TEXTS,
    MAX_AI_EMBED_TEXT_BYTES, MAX_AI_LANGUAGES, MAX_AI_MODELS, MAX_AI_MODEL_NAME_BYTES,
    MAX_AI_SPEECH_AUDIO_BYTES, MAX_AI_SPEECH_HINTS, MAX_AI_SPEECH_HINT_BYTES,
    MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS, MAX_AI_SPEECH_WORD_BYTES, MAX_AUDIO_BYTES,
    MAX_CRON_BYTES, MAX_DELIVERABILITY_ADVICE, MAX_DELIVERABILITY_CHECKS,
    MAX_DOWNLOAD_HEADER_BYTES, MAX_DOWNLOAD_URLS, MAX_EVENT_CURSOR_BYTES, MAX_EVENT_PAYLOAD_BYTES,
    MAX_FETCHED_FILES, MAX_FETCH_KEY_BYTES, MAX_FETCH_VALIDATOR_BYTES, MAX_FINGERPRINT_FILES,
    MAX_FINGERPRINT_READ_BYTES, MAX_GENRE_LABELS, MAX_GENRE_LABEL_PIECES,
    MAX_GENRE_LABEL_PIECE_BYTES, MAX_IMAGE_BYTES, MAX_INGRESS_ORIGIN_BYTES, MAX_KV_KEY_BYTES,
    MAX_KV_METADATA_BYTES, MAX_KV_VALUE_BYTES, MAX_LIST_PAGE, MAX_MESSAGE_THEME_LOGO_BYTES,
    MAX_METADATA_AUDIO_FILES, MAX_METADATA_FILE_BYTES, MAX_METADATA_FILE_CHAPTERS,
    MAX_METADATA_FILE_DESCRIPTION_BYTES, MAX_METADATA_FILE_LIST_ENTRIES,
    MAX_METADATA_FILE_TEXT_BYTES, MAX_NOTIFICATION_FIELDS, MAX_NOTIFICATION_FIELD_BYTES,
    MAX_NOTIFICATION_HTML_BYTES, MAX_NOTIFICATION_TEXT_BYTES, MAX_NOTIFICATION_TITLE_BYTES,
    MAX_NOTIFIER_ADDRESS_BYTES, MAX_NOTIFY_CODE_BYTES, MAX_NOTIFY_RECIPIENTS,
    MAX_NOTIFY_RECIPIENT_KEY_BYTES, MAX_NOTIFY_REPORTS, MAX_OBSERVABILITY_BATCH_BYTES,
    MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_HOT_SKIP_KEYS,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_QUERY_COLUMNS,
    MAX_OBSERVABILITY_QUERY_EXTRA_TABLES, MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS,
    MAX_OBSERVABILITY_QUERY_REPLY_BYTES, MAX_OBSERVABILITY_QUERY_ROWS,
    MAX_OBSERVABILITY_QUERY_SKIP_KEYS, MAX_OBSERVABILITY_QUERY_SQL_BYTES,
    MAX_OBSERVABILITY_RETRY_AFTER_MS, MAX_ORIGIN_HEADERS, MAX_ORIGIN_HEADER_BYTES,
    MAX_ORIGIN_REFUSAL_BODY_BYTES, MAX_ORIGIN_SOCKETS_PER_INSTANCE, MAX_ORIGIN_TARGET_BYTES,
    MAX_PATRON_EXTERNAL_ID_BYTES, MAX_PATRON_LINK_LABEL_BYTES, MAX_PLUGIN_MIGRATION_OPS,
    MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES, MAX_PLUGIN_MIGRATION_TOTAL_OPS, MAX_PROVISION_SECRETS,
    MAX_PROVISION_SECRET_BYTES, MAX_PROVISION_SETTINGS_BYTES, MAX_PROVISION_SUMMARY_LINES,
    MAX_PROVISION_SUMMARY_LINE_BYTES, MAX_PROVISION_TOKEN_BYTES, MAX_REFRESHED_CREDENTIAL_BYTES,
    MAX_SCALAR_BYTES, MAX_SCAN_CURSOR_BYTES, MAX_SCAN_PAGE_BOOKS, MAX_SEARCH_TEXT_BYTES,
    MAX_SIGN_IN_FIELD_OPTIONS, MAX_SIGN_IN_FORM_FIELDS, MAX_SIGN_IN_FORM_TEXT_BYTES,
    MAX_SIGN_IN_HEADERS, MAX_SIGN_IN_HEADER_BYTES, MAX_SIGN_IN_PATH_BYTES,
    MAX_SIGN_IN_REQUEST_BODY_BYTES, MAX_SIGN_IN_RESPONSE_BODY_BYTES, MAX_SIGN_IN_TARGET_BYTES,
    MAX_SOCKETS_PER_INSTANCE, MAX_SOCKET_ATTACHMENT_BYTES, MAX_SOCKET_AUTO_RESPONSES,
    MAX_SOCKET_AUTO_RESPONSE_BYTES, MAX_SOCKET_FRAME_BYTES, MAX_SOCKET_HEADERS,
    MAX_SOCKET_HEARTBEAT_MATCHES, MAX_SOCKET_HEARTBEAT_MS, MAX_SOCKET_SERVER_NAME_BYTES,
    MAX_SOCKET_TRUST_ANCHORS, MAX_SOCKET_TRUST_ANCHOR_BYTES, MAX_SOCKET_URL_BYTES,
    MAX_STORE_BOOK_PAGE, MAX_STREAM_WINDOW_BYTES, MAX_WEBHOOK_BODY_BYTES, MAX_WEBHOOK_HEADERS,
    MAX_WEBHOOK_HEADER_VALUE_BYTES, MAX_WEBHOOK_LEASE_ID_BYTES, MAX_WEBHOOK_NAME_BYTES,
    MAX_WEBHOOK_PULL_BATCH, MAX_WEBHOOK_RESPONSE_BYTES, MAX_WEBHOOK_RESPONSE_MS,
    MAX_WEBHOOK_VISIBILITY_MS, MAX_WISH_TEXT_BYTES, MIN_SOCKET_HEARTBEAT_MS,
    OBSERVABILITY_CALL_DEADLINE_MS, PATRON_CALLS_PER_MINUTE, PRODUCT_API_VERSION,
};
pub use listening_history::{
    decode_listening_sessions_bytes, encode_listening_sessions_bytes, read_listening_history,
    HeardPage, HeardSession, MAX_LISTENING_IDENTIFIER_BYTES, MAX_LISTENING_ID_BYTES,
    MAX_LISTENING_TIME_MS,
};
pub use media::{
    check_record_kinds, decode_plain_fetch_bytes, encode_plain_fetch_bytes, media_support_is_empty,
    same_media_support, valid_fetch_key, validate_media_support, validate_plain_fetch,
    validate_store_records, FetchError, MediaError,
};
pub use metadata_editions::{
    decode_metadata_editions_bytes, encode_metadata_editions_bytes, validate_metadata_editions,
    EditionsField, EditionsReplyError, MAX_METADATA_EDITION_IDS, MAX_METADATA_GROUP_EDITIONS,
    MAX_METADATA_GROUP_IDENTIFIERS,
};
pub use metadata_files::{
    check_parse_params, check_record_against_dialect, check_render_against_dialect,
    check_render_params, check_rendered, decode_metadata_file_record_bytes,
    encode_metadata_file_record_bytes, validate_metadata_file_record, MetadataFileDialect,
    MetadataFileError,
};
pub use metadata_passages::{
    decode_metadata_passages_bytes, encode_metadata_passages_bytes, primary_language,
    validate_metadata_passages, PassagesField, PassagesReplyError, MAX_PASSAGES, MAX_PASSAGE_BYTES,
    MAX_PASSAGE_FIELD_BYTES, MAX_PASSAGE_IDS, MAX_PASSAGE_LANGUAGES,
};
pub use metadata_person::{
    decode_metadata_person_bytes, encode_metadata_person_bytes, validate_metadata_person,
    validate_metadata_person_params, PersonField, PersonList, PersonReplyError,
    MAX_BIOGRAPHY_BYTES, MAX_PERSON_ENTRIES, MAX_PERSON_FIELD_BYTES, MAX_PERSON_IDS,
    MAX_PERSON_LABEL_BYTES, MAX_PERSON_LANGUAGES, MAX_PERSON_WORK_IDS,
};
pub use network_grant::{
    NetworkGrant, SettingGrantState, SettingNetworkGrant, MAX_NETWORK_GRANT_ENTRIES,
};
pub use personal_state::{
    any_personal_field, decode_read_personal_state_bytes, decode_write_personal_state_bytes,
    encode_read_personal_state_bytes, encode_write_personal_state_bytes,
    is_valid_personal_product_id, is_valid_reading_day, validate_read_personal_state,
    validate_write_personal_state, PersonalStateField, PersonalStateReplyError,
    MAX_PERSONAL_OUTCOME_TEXT_BYTES, MAX_PERSONAL_PRODUCT_ID_BYTES, MAX_PERSONAL_STATE_BATCH,
    MAX_PERSONAL_STORE_REF_BYTES, MAX_PERSONAL_TIMELINE_MS, MAX_PERSONAL_TITLE_IDENTIFIERS,
    MAX_RATING_STEPS, MAX_REVIEW_TEXT_BYTES, MAX_REVIEW_TITLE_BYTES, MAX_STAR_RATING,
};
pub use quality_offers::{
    decode_quality_offers_bytes, encode_quality_offers_bytes, validate_quality_offers, OfferField,
    QualityOffersError, MAX_OFFER_BITRATE_KBPS, MAX_OFFER_CHANNELS, MAX_OFFER_SAMPLE_RATE_HZ,
};
pub use roles::{
    hint_result, scope_granted, untried_result, Activity, AdapterDatabaseSession, AiModels,
    AiRunner, BindingValues, Bindings, ByteRange, Cancellation, ContentSource, Database,
    Destination, Discover, Entrypoints, EventConsumer, EventPublisher, GuestDatabase, Ingress,
    JobController, JobRunner, KvNamespace, Library, MediaDownloader, MetadataFiles,
    MetadataProvider, MetricsDataset, NamedBucketBinding, NamedKvBinding,
    NamedMetricsDatasetBinding, NamedQueueBinding, NeverCancel, NotificationRaiser, Notifier,
    ObservabilityDestination, Oidc, Origin, OriginReply, Patrons, PluginCli, PluginWorker,
    ProgressSink, Provisioning, QueueConsumer, QueueProducer, ReadResult, RemoteLibrary,
    ScheduledHandler, SocketHandler, Sockets, Source, WebhookHandler, Webhooks,
    PURCHASE_HINTS_BUDGET, PURCHASE_HINTS_CONCURRENCY,
};
#[cfg(feature = "host")]
pub use rpc::AdapterSessionHandle;
pub use rpc::{
    byte_source_from_async_read, connect_plugin, connect_socket_broker, decode_commit_reply_bytes,
    decode_empty_reply_bytes, decode_plugin_error_bytes, pull_byte_source_to_writer,
    read_delete_if_match, roundtrip_activity_message, roundtrip_event_read_message,
    roundtrip_socket_message, roundtrip_webhook_message, serve_plugin, serve_plugin_stdio,
    serve_socket_broker, ActivityClient, ActivityCodec, ActivityWireMessage, AiModelsClient,
    AiRunnerClient, ContentSourceClient, DatabaseClient, DestinationClient, DestinationServer,
    DiscoverClient, EventConsumerClient, EventPublisherClient, EventReadCodec, EventReadMessage,
    HostBindings, IngressClient, JobRunnerClient, KvNamespaceClient, LibraryClient,
    MediaDownloaderClient, MetadataFilesClient, MetadataProviderClient, MetricsDatasetClient,
    NoOrigin, NotificationRaiserClient, NotifierClient, ObservabilityDestinationClient, OidcClient,
    OpenedEntrypoints, OriginClient, PatronsClient, PluginCliClient, PluginClient, PluginServer,
    ProvisioningClient, QueueConsumerClient, QueueProducerClient, RemoteLibraryClient,
    ScheduledHandlerClient, SocketCodec, SocketHandlerClient, SocketWireMessage, SocketsClient,
    SourceClient, SourceServer, WebhookCodec, WebhookHandlerClient, WebhookWireMessage,
    WebhooksClient,
};
pub use rpc_types::{
    CopyResult, DomainEvent, EventResult, ExtensibleConfig, HealthOk, JobCheckpoint, JobInvocation,
    JobInvocationLease, JobOutcome, ListOptions, ListPage, ObjectInfo, ObjectMetadata,
    OidcClientTemplate, PluginDescribe, PutResult, QueryPage, ScalarLimitsDto, WriteOptions,
    JSON_MEDIA_TYPE, MAX_CHECKPOINT_BYTES,
};
pub use scan_page::{
    decode_scan_page_bytes, encode_scan_page_bytes, validate_refreshed_credentials,
    validate_scan_page, ScanPageError, RESERVED_JSON_KEY_PREFIX,
};
pub use settings_schema::{
    is_valid_setting_key, EffectiveConfig, SettingKind, SettingNetwork, SettingSpec,
    SettingValueSpec, SettingsSchema, GENERATED_SECRET_BYTES, MAX_SETTINGS,
    MAX_SETTING_STRING_BYTES, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS, SETTINGS_SCHEMA_VERSION,
};
pub use storage_ops::{
    decode_storage_reply_bytes, encode_storage_reply_bytes, require_batch_len,
    validate_changes_page, validate_head_many, validate_key_outcomes, validate_move_many_page,
    validate_translated_keys, ChangesPage, ChangesRequest, KeyOutcome, KeyPair, MoveManyPage,
    MoveManyRequest, MoveManyTarget, MoveOptions, MoveResult, ObjectChange, ObjectChangeKind,
    StorageReply, StorageReplyKind, MAX_BATCH_KEYS, MAX_CHANGES_CURSOR_BYTES, MAX_CHANGES_PAGE,
    MAX_TRANSLATED_KEY_BYTES,
};
pub use wanted_titles::{
    decode_wanted_titles_bytes, encode_wanted_titles_bytes, validate_wanted_titles, WantedField,
    WantedTitlesError, MAX_WANTED_TITLES, MAX_WANTED_TITLE_AUTHORS, MAX_WANTED_TITLE_AUTHOR_BYTES,
    MAX_WANTED_TITLE_BYTES,
};

/// Embedded JSON Schema for install `plugin.toml` files (shared with language
/// SDK author tools and `bookclerk plugins` validation).
pub const PLUGIN_TOML_SCHEMA_JSON: &str = include_str!("../schema/plugin-toml.json");

#[cfg(test)]
mod db_execute_codec_tests;

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn describe_roundtrip_camel_case() {
        let describe = PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: "echo".into(),
            capabilities: PluginCapabilities {
                entrypoints: vec![Entrypoint::Cli],
                consumes: vec![EventConsumerSpec {
                    event_type: "book_acquired".into(),
                    schema_versions: vec![1],
                    supports_suspend: true,
                }],
                ..PluginCapabilities::default()
            },
            ..PluginDescribe::default()
        };
        let v = serde_json::to_value(&describe).unwrap();
        assert!(v.get("apiVersion").is_some());
        assert!(v.get("api_version").is_none());
        assert!(v.get("metadataJson").is_none());
        assert_eq!(v["capabilities"]["entrypoints"][0], "cli");
        let back: PluginDescribe = serde_json::from_value(v).unwrap();
        assert_eq!(back.id, "echo");
        assert!(back.has_entrypoint(Entrypoint::Cli));
        assert!(back.consumes_event("book_acquired"));
        assert!(!back.runs_job("book_acquired"));
    }

    #[test]
    fn capnp_schema_has_no_legacy_json_row_fields() {
        let schema = include_str!("../schema/plugin.capnp");
        assert!(
            !schema.contains("valuesJson"),
            "plugin.capnp must not contain valuesJson"
        );
        assert!(
            !schema.contains("rowsJson"),
            "plugin.capnp must not contain rowsJson"
        );
    }
}
