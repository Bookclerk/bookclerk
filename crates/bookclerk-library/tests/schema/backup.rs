//! Tests of `bookclerk_library::backup`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::backup::*;

use self::capture::{capture_library_unit, capture_plugin_unit, library_skip_tables};
use self::encode::CHUNK_TARGET_UNCOMPRESSED_BYTES;
use self::repository::BackupRepository;
use self::restore::restore_backup_unit;
use self::verify::verify_recovery_point;
use crate::error::{LibraryError, Result};
use crate::host_schema::{ensure_restore_target_is_replaceable, require_schema_migrations};
use crate::schema_state::SchemaState;
use crate::store::LibraryStore;
use bookclerk_plugin_abi::{
    CreateIndexSchema, CreateTableSchema, DbCapabilities, SharedAdapterBackupOps,
    FIRST_PARTY_MAX_RESULT_BYTES, FIRST_PARTY_MAX_RESULT_ROWS,
};
use chrono::Utc;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The parent module's tests, moved out of the library crate.
pub mod tests;
