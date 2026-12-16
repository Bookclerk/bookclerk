//! Tests of `bookclerk_library::sql_plan::named`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::named::*;

use super::{AtomicSelection, CompiledAtomic};
use crate::store_support::{bump, bump_if_any, bump_if_stamped, LiveTopic};
use crate::DbAtomicResult;
use crate::{atomic_status, AcquireWriteGuard, DbAtomicParams};
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, DbType, DbValue, ExecuteRequest, TxnLockName,
    TypedDbStatement,
};
use sea_orm::DbErr;
use serde_json::json;
use serde_json::Value as JsonValue;

/// The parent module's tests, moved out of the library crate.
#[path = "named_tests.rs"]
pub mod tests;
