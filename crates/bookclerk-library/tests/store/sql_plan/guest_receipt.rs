//! Tests of `bookclerk_library::sql_plan::guest_receipt`.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::guest_receipt::*;

#[path = "guest_receipt_postgres_tests.rs"]
mod postgres_tests;

use bookclerk_db_exec::{
    AdapterExecuteRequest, GuestReceiptPersist, GUEST_RECEIPT_PRIOR_INDEX,
    GUEST_RECEIPT_WRAP_PREFIX, GUEST_RECEIPT_WRITE_GATE,
};
use bookclerk_plugin_abi::{
    typecheck_execute_request_proofs, CanonicalExecuteRequest, DbCapabilities, DbPlanStatementKind,
    DbResultSelection, DbValue, ExecuteReply, ExecuteRequest, PluginError, SqlTypeEnv,
    TypedDbStatement,
};
use chrono::{DateTime, Duration, Utc};
