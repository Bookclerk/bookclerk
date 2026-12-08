//! First-party database guest internals (SeaORM session workers).
//!
//! Third-party database plugin authors should depend on
//! [`bookclerk_plugin_sdk::database_adapter`] only. Platform SQLite / Postgres /
//! D1 guests use this crate for host-mediated session and transaction workers.

mod host_session;
mod session;
mod sql;
mod unit_handles;

pub use host_session::{
    host_session, host_session_in_lanes, host_session_on, BoundGuestHostAdapterSession,
    GuestHostAdapterSession,
};
pub use session::inject_commit_outcome_unknown;
pub use session::{
    bootstrap_for, capabilities_for, guest_assert_restore_constraints,
    guest_assert_restore_constraints_on, guest_assert_restore_constraints_on_txn, guest_begin,
    guest_begin_isolated, guest_begin_on, guest_begin_on_isolated, guest_bootstrap,
    guest_capabilities, guest_commit, guest_connection, guest_drop_user_relations,
    guest_drop_user_relations_on, guest_drop_user_relations_on_txn, guest_execute,
    guest_execute_atomic, guest_execute_atomic_on, guest_execute_atomic_on_library,
    guest_execute_atomic_on_txn, guest_execute_request, guest_execute_request_on,
    guest_execute_streamed_request, guest_execute_streamed_request_holding,
    guest_execute_streamed_request_on, guest_export_identity, guest_export_identity_on,
    guest_export_identity_on_txn, guest_import_identity, guest_import_identity_on,
    guest_import_identity_on_txn, guest_list_user_relations, guest_list_user_relations_on,
    guest_list_user_relations_on_txn, guest_ping, guest_prepare_unit_restore,
    guest_prepare_unit_restore_on, guest_prepare_unit_restore_on_txn, guest_query,
    guest_query_page, guest_rollback, row_to_dto, set_connection, ConnectionLanes, LanePermit,
    VIEW_LANE_WAIT,
};
pub use sql::{guest_sql, GuestStatement};
pub use unit_handles::{
    guest_assert_handle_constraints, guest_begin_transaction, guest_close_handle,
    guest_commit_staged_unit, guest_commit_transaction, guest_execute_on_handle,
    guest_export_handle_identity, guest_import_handle_identity, guest_open_read_view,
    guest_open_read_view_in_lanes, guest_open_snapshot, guest_register_staged_unit,
    guest_rollback_transaction, HandleConnection, SessionScope, StagedUnit,
};
