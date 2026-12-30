//! Rows of the `plugin_databases` registry of provisioned plugin
//! database bindings.
//!
//! The record type and the registry listing on a bare connection, which a
//! backup reads before any store exists; the library's
//! `store::plugin_databases` holds the rest of the registry's reads and
//! writes and documents the registry.

use sea_orm::DatabaseConnection;

use crate::error::{LibraryError, Result};

/// One provisioned plugin database binding registry row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDatabaseRecord {
    /// Owning plugin PluginKey (canonical text).
    pub plugin_id: String,
    /// Binding name from `plugin.toml` `capabilities.bindings.databases`.
    pub binding: String,
    /// Adapter PluginKey that provisioned the physical unit.
    pub adapter_plugin_key: String,
    /// Diagnostic adapter family (`sqlite`, `postgres`, or custom).
    pub backend_kind: String,
    /// Backend-native unit: a database name, or for SQLite the file's path
    /// relative to the files dir (an absolute path in rows of older builds).
    pub unit_ref: String,
    /// RFC 3339 provisioning time.
    pub created_at: String,
}

/// All registry rows on `db`, optionally filtered to one owner PluginKey.
///
/// # Errors
///
/// Returns an error when the query fails.
#[doc(hidden)]
pub async fn list_plugin_databases_on(
    db: &DatabaseConnection,
    plugin_id: Option<&str>,
) -> Result<Vec<PluginDatabaseRecord>> {
    let rows = match plugin_id {
        Some(id) => bookclerk_db_exec::query_canonical(
            db,
            "SELECT plugin_id, binding, adapter_plugin_key, backend_kind, unit_ref, created_at \
                 FROM plugin_databases WHERE plugin_id = ? ORDER BY plugin_id, binding",
            [id.into()],
        )
        .await,
        None => bookclerk_db_exec::query_canonical(
            db,
            "SELECT plugin_id, binding, adapter_plugin_key, backend_kind, unit_ref, created_at \
                 FROM plugin_databases ORDER BY plugin_id, binding",
            [],
        )
        .await,
    }
    .map_err(LibraryError::Orm)?;
    rows.iter().map(row_to_record).collect()
}

/// Decodes one registry row.
#[doc(hidden)]
pub fn row_to_record(row: &sea_orm::QueryResult) -> Result<PluginDatabaseRecord> {
    Ok(PluginDatabaseRecord {
        plugin_id: row.try_get("", "plugin_id").map_err(LibraryError::Orm)?,
        binding: row.try_get("", "binding").map_err(LibraryError::Orm)?,
        adapter_plugin_key: row
            .try_get("", "adapter_plugin_key")
            .map_err(LibraryError::Orm)?,
        backend_kind: row.try_get("", "backend_kind").map_err(LibraryError::Orm)?,
        unit_ref: row.try_get("", "unit_ref").map_err(LibraryError::Orm)?,
        created_at: row.try_get("", "created_at").map_err(LibraryError::Orm)?,
    })
}
