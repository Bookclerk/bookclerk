//! BookclerkSQL types, grammar and guest admission of the Bookclerk plugin
//! ABI.
//!
//! This crate holds the database half of the ABI's hand-written code: the
//! typed execute DTOs ([`db_execute`], [`db_execute_many`], [`db_handles`],
//! [`db_locks`], [`db_notify`], [`db_value`]), the SQL-v1 type checker
//! ([`sql_types`]), guest admission ([`guest_sql`]), and the text rules and
//! desugars the host applies ([`sql_desugar`] and the hidden `sql_text`,
//! `sql_proof` and `sql_overflow` modules). See
//! `docs/plugins/sql-contract/v1.md` for the contract they enforce.
//!
//! Depend on `bookclerk-plugin-abi` instead of this crate: it re-exports
//! every module and item here at the same path. This crate depends only on
//! `bookclerk-plugin-abi-wire` (for [`PluginError`] and the schema
//! constants); the Cap'n Proto codecs for these types stay in
//! `bookclerk-plugin-abi`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::unwrap_used
)]

pub mod db_execute;
pub mod db_execute_many;
pub mod db_handles;
pub mod db_locks;
pub mod db_notify;
pub mod db_value;
pub mod guest_sql;
pub mod sql_desugar;
#[cfg(feature = "host")]
#[doc(hidden)]
pub mod sql_overflow;
#[doc(hidden)]
pub mod sql_proof;
#[doc(hidden)]
pub mod sql_text;
pub mod sql_types;

/// Schema constants the moved modules name as `crate::plugin_capnp::*`.
pub(crate) use bookclerk_plugin_abi_wire::plugin_capnp;
/// Largest scalar field, in bytes; named at the crate root as in
/// `bookclerk-plugin-abi`.
pub(crate) use bookclerk_plugin_abi_wire::plugin_capnp::MAX_SCALAR_BYTES;
pub use bookclerk_plugin_abi_wire::{
    LimitExceeded, PluginError, PluginErrorCode, Result, ACCOUNT_PERMISSION_NEEDED,
    REFRESH_KEPT_ELSEWHERE,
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
pub use guest_sql::{
    authorize_guest_sql_policy, guest_statement_kind, is_reserved_binding_name,
    parse_guest_sql_refs, returning_single_row_proven, statement_is_ddl,
    validate_guest_execute_request, validate_guest_execute_request_for_policy,
    validate_sql_v1_grammar, GuestSqlPolicy, GuestSqlRefs, BOOKCLERK_RESERVED_PREFIX,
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
