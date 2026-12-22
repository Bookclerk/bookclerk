//! Tests of `bookclerk_library::migrations::engine`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::migrations::engine::*;

use super::plan::{
    frozen_marker_delete_sql, frozen_marker_sql, schema_slot_key, sql_string_literal,
    MigrationPlan, MigrationStep, PlanOp,
};
use crate::error::{LibraryError, Result};
use crate::host_schema::{current_schema_state_in, ensure_schema_migrations};
use crate::schema_state::SchemaState;
use crate::sql_plan::execute_typed_on_binding;
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, ExecuteRequest, SqlTypeEnv, TypedDbStatement,
};
use sea_orm::DatabaseConnection;
use std::time::Duration;

/// The parent module's tests, moved out of the library crate.
#[allow(clippy::missing_docs_in_private_items)]
#[path = "engine_tests.rs"]
pub mod tests;
