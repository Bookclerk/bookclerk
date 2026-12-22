//! Tests of `bookclerk_library::host_schema`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::host_schema::*;

use crate::backup::{backup_library, BackupReason, BackupRequest, SchemaBackupOpts};
use crate::error::{LibraryError, Result};
use crate::migrations::MigrationOp;
use crate::migrations::{
    frozen_marker_delete_sql, frozen_marker_sql, host_migration_plan, sql_string_literal,
    unreleased_checksum, unreleased_ops, unreleased_state_marker_sql, HostMigrationStep,
    BOOKCLERK_SCHEMA_NAMESPACE, LIBRARY_LEASES_DDL, SCHEMA_MIGRATIONS_DDL, SCHEMA_VERSION,
};
use crate::schema_state::{SchemaState, SCHEMA_STATE_FROZEN, SCHEMA_STATE_UNRELEASED};
use crate::sql_plan::execute_typed_on;
use crate::store_support::leases::{
    acquire_lease_on, load_lease_on, release_lease_on, renew_lease_on, LibraryLease,
    MIGRATION_LEASE,
};
use crate::SchemaWalk;
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, ExecuteRequest, TypedDbStatement,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, QueryResult};
use sea_orm::{DbBackend, Statement};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The parent module's tests, moved out of the library crate.
#[path = "host_schema_tests.rs"]
pub mod tests;
