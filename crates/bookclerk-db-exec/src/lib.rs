//! Neutral SQL executor / adapter SDK for Bookclerk database guests.
//!
//! Hosts compile domain work into a typed [`bookclerk_plugin_abi::ExecuteRequest`]
//! of **canonical** Bookclerk SQL (`?` placeholders, host-desugared NULLS /
//! `NULLIF`). This crate owns physical lowering and native execution. It must
//! not import Bookclerk entities or host domain planners. Postgres adapters
//! lower host-schema packs and binding DDL types at execute
//! ([`schema_sql_for_backend`], [`lower_binding_ddl_execute_request`]);
//! [`lower_canonical_sql`] stays DML/query helpers. Host crates must not call
//! those lowerers.

use std::cell::RefCell;

use bookclerk_plugin_abi::DbColumn;

mod b64;
mod backup;
#[cfg(feature = "test-support")]
pub mod begin_gate;
mod canonical;
mod classify;
mod exec;
mod execute_many;
pub mod guest_receipt;
pub mod locks;
mod lower;
pub mod notify;
pub mod pg_transport;
pub mod proxy_txn;
mod schema_postgres;
pub mod sql_v1;
mod store_txn;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod test_proxy;
mod typed;

thread_local! {
    static POSITIONAL_COLUMNS: RefCell<Option<Vec<DbColumn>>> = const { RefCell::new(None) };
}

/// Records engine column metadata for the in-flight query (SQLite rusqlite path).
///
/// Prefers the request-scoped [`ExecBudget`] so metadata survives `spawn_blocking`.
pub fn set_positional_result_columns(columns: Vec<DbColumn>) {
    if let Some(budget) = crate::proxy_txn::current_exec_budget() {
        budget.set_positional_columns(columns);
        return;
    }
    POSITIONAL_COLUMNS.with(|slot| *slot.borrow_mut() = Some(columns));
}

/// Takes engine column metadata recorded by the SQLite adapter, if any.
#[must_use]
pub fn take_positional_result_columns() -> Option<Vec<DbColumn>> {
    if let Some(budget) = crate::proxy_txn::current_exec_budget() {
        if let Some(cols) = budget.take_positional_columns() {
            return Some(cols);
        }
    }
    POSITIONAL_COLUMNS.with(|slot| slot.borrow_mut().take())
}

pub use b64::{b64_string_to_bytes, bytes_to_b64_string};
pub use backup::{
    apply_begin_isolation, apply_serializable, assert_restore_constraints,
    begin_consistent_snapshot, drop_user_relations, export_identity, import_identity,
    list_user_relations, pending_begin_isolation, prepare_unit_restore,
};
pub use bookclerk_plugin_abi::DbPlanStatementKind;
pub use bookclerk_plugin_abi::{AdapterExecuteRequest, GuestReceiptPersist};
pub use canonical::{build_canonical, canonical_statement, execute_canonical, query_canonical};
pub use classify::{
    classify_db_err, classify_db_err_message, is_commit_rollback_code,
    is_confirmed_commit_rollback, is_retryable_abort, is_retryable_abort_code,
    is_schema_apply_retryable, DbErrorClass,
};
pub use exec::{
    cap_query_sql, encoded_proxy_row_len, execute_physical_sql, json_cell_utf8_len,
    note_encoded_result_bytes, proxy_row_payload_len, query_physical_sql, query_physical_sql_typed,
    sea_cell_utf8_len, sea_value_json_len, sea_value_to_json, AtomicSession, ExecCaps,
    PhysicalEngine, SqlExecTarget,
};
pub use guest_receipt::{
    guest_batch_is_read_only, guest_receipt_applied_stmt, guest_receipt_finalize_stmts,
    guest_receipt_read_only_finalize_stmt, is_guest_receipt_result_lost,
    is_guest_receipt_stub_insert, pad_skipped_guest_results, prior_receipt_exists,
    prior_receipt_is_claimed, prior_receipt_is_read_only_replay, prior_receipt_should_resume_guest,
    receipt_hash_from, should_skip_remaining_guest_work, strip_guest_receipt_write_gate,
    GUEST_READ_ONLY_REPLAY_PAYLOAD, GUEST_RECEIPT_CLAIM_LOST, GUEST_RECEIPT_PRIOR_INDEX,
    GUEST_RECEIPT_RESULT_LOST, GUEST_RECEIPT_STATUS_APPLIED, GUEST_RECEIPT_STATUS_CLAIMED,
    GUEST_RECEIPT_STATUS_OK, GUEST_RECEIPT_STUB_SUFFIX, GUEST_RECEIPT_WRAP_PREFIX,
    GUEST_RECEIPT_WRITE_GATE, GUEST_TYPED_REPLAY_PAYLOAD_MAX_BYTES,
};
pub use locks::{acquire_txn_locks, begin_for_locks};
pub use lower::{
    lower_canonical_ddl_to_postgres, lower_canonical_ddl_to_postgres_with, lower_canonical_sql,
    lower_canonical_sql_typed, lower_canonical_to_postgres,
};
pub use proxy_txn::{
    arm_exec_budget, clear_exec_budget, commit_rolled_back_code, consume_atomic_interrupt,
    consume_begin_injection, consume_commit_injection, current_batch_scope, current_exec_budget,
    current_read_snapshot, exec_deadline_expired, exec_deadline_remaining_ms,
    inject_atomic_interrupt, inject_atomic_interrupt_after, inject_begin_failures,
    inject_commit_failures, inject_savepoint_release_failures, inject_savepoint_rollback_failures,
    is_txn_broken, note_begin_failed, note_commit_failed, note_commit_rolled_back, note_query_row,
    note_rollback_failed, query_row_cap, query_rows_seen, record_query_rows_seen,
    take_rollback_failure, take_txn_fault, txn_broken_err, with_batch_scope, with_exec_budget,
    with_read_snapshot, AtomicInterruptKind, AtomicInterruptPhase, ExecBudget, RowPageSender,
};
pub use schema_postgres::{
    binding_companions, collapse_companion_groups, collapse_host_schema_results,
    expand_binding_execute_request, expand_host_schema_batch, expand_host_schema_execute_request,
    expand_host_schema_execute_request_grouped, is_host_schema_version_marker,
    lower_binding_ddl_execute_request, lower_binding_sql_for_backend, postgres_identity_companions,
    realize_binding_ddl, realize_host_ddl, schema_sql_for_backend,
};
pub use store_txn::StoreTransaction;
pub use typed::{
    db_value_from_sea, db_value_to_sea, execute_canonical_stamped, execute_typed_envelope,
    execute_typed_envelope_on_connection, execute_typed_envelope_streamed,
    execute_typed_on_open_connection, execute_typed_on_open_envelope, execute_typed_on_session,
    execute_typed_on_session_then, execute_typed_on_txn, execute_typed_on_txn_envelope,
    load_in_read_view, load_physical_sql_type_env, load_sql_type_env, load_sql_type_env_capped,
    postgres_install_schema_revision, postgres_snapshot_key, proofs_for_host_plan,
    query_canonical_stamped, sqlite_snapshot_key, stamp_adapter_execute,
    stamp_adapter_execute_with, stamp_host_proofs, stamp_host_proofs_with, streams_incrementally,
    StampCatalog,
};
