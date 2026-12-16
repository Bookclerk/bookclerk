//! A plain library store on the in-process sqlite engine, for tests.
//!
//! Production hosts open the library through the spawned sqlite adapter
//! guest; these open the same engine in process with the host schema
//! applied.

use std::path::Path;

use bookclerk_library::{apply_host_schema, LibraryStore};
use bookclerk_plugin_database_sqlite::sqlite::{open, open_memory};

/// Opens SQLite at `path`, applies host schema, and wraps it as a [`LibraryStore`].
///
/// Prefer this entry point from CLI / tests that need the high-level library
/// API rather than a raw [`sea_orm::DatabaseConnection`]. Production guests use [`open`].
///
/// # Arguments
///
/// * `path` - Absolute path to the SQLite database file.
///
/// # Errors
///
/// Propagates errors from [`open`] or host schema application.
pub async fn open_store(path: &Path) -> bookclerk_library::Result<LibraryStore> {
    let db = open(path)
        .await
        .map_err(bookclerk_library::LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    Ok(LibraryStore::from_connection(db))
}

/// Opens an in-memory [`LibraryStore`] for tests.
///
/// # Errors
///
/// Propagates errors from [`open_memory`].
pub async fn open_store_memory() -> bookclerk_library::Result<LibraryStore> {
    Ok(LibraryStore::from_connection(open_memory().await?))
}
