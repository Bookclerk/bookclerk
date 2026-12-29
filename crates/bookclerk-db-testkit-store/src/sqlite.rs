//! A plain library store on the in-process sqlite engine, for tests.
//!
//! Production hosts open the library through the spawned sqlite adapter
//! guest; these open the same engine in process with the host schema
//! applied.

use std::path::Path;

use bookclerk_library::LibraryStore;
use bookclerk_plugin_database_sqlite::sqlite::{open_memory, open_migrated};

/// Opens SQLite at `path`, applies host schema, and wraps it as a [`LibraryStore`].
///
/// Prefer this entry point from CLI / tests that need the high-level library
/// API rather than a raw [`sea_orm::DatabaseConnection`]. Plain statements are
/// held to the SQL contract ([`open_migrated`]).
///
/// # Arguments
///
/// * `path` - Absolute path to the SQLite database file.
///
/// # Errors
///
/// Propagates errors from [`open_migrated`].
pub async fn open_store(path: &Path) -> bookclerk_library::Result<LibraryStore> {
    Ok(LibraryStore::from_connection(open_migrated(path).await?))
}

/// Opens an in-memory [`LibraryStore`] for tests.
///
/// # Errors
///
/// Propagates errors from [`open_memory`].
pub async fn open_store_memory() -> bookclerk_library::Result<LibraryStore> {
    Ok(LibraryStore::from_connection(open_memory().await?))
}
