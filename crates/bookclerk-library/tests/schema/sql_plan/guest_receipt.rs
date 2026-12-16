//! Tests of `bookclerk_library::sql_plan::guest_receipt`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::guest_receipt::*;

use super::named::apply_write_predicate;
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

/// The parent module's tests, moved out of the library crate.
#[path = "guest_receipt_tests.rs"]
pub mod tests;
