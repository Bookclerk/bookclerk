//! Tests of `bookclerk_library::migrations`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::migrations::*;

use crate::error::{LibraryError, Result};
use bookclerk_plugin_abi::{
    apply_schema_sql_to_env, canonical_statements_checksum, sql_v1_pack_statements,
    statement_is_ddl, typecheck_execute_request, DbPlanStatementKind, DbResultSelection,
    ExecuteRequest, SqlTypeEnv, TypedDbStatement,
};
use std::cell::Cell;
use std::sync::OnceLock;

/// The library's `engine` module, re-exported with its tests beside it.
pub mod engine;
/// The library's `plugin` module, re-exported with its tests beside it.
pub mod plugin;
/// The library's `unreleased_ops` module, re-exported with its tests beside it.
pub mod unreleased_ops;
