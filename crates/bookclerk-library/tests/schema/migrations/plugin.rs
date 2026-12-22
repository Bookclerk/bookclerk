//! Tests of `bookclerk_library::migrations::plugin`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::migrations::plugin::*;

use super::plan::sql_string_literal;
use crate::error::{LibraryError, Result};
use crate::sql_plan::execute_typed_on_binding;
use bookclerk_plugin_abi::{
    apply_schema_sql_to_env, authorize_guest_sql_policy, canonical_statements_checksum,
    require_plugin_migration_registration, validate_guest_execute_request_for_policy,
    DbPlanStatementKind, DbResultSelection, DbValue, ExecuteReply, ExecuteRequest, GuestSqlPolicy,
    PluginMigration, PluginMigrationOp, SqlTypeEnv, TypedDbStatement, MAX_LIST_PAGE,
    MAX_PLUGIN_MIGRATION_ID_BYTES, PLUGIN_MIGRATIONS_TABLE,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, StreamTrait};
use std::collections::HashSet;
use std::time::Duration;

/// The parent module's tests, moved out of the library crate.
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
#[path = "plugin_tests.rs"]
pub mod tests;
