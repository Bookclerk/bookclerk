//! D1 read views and staged restore units (`AdapterDatabaseSession`
//! unit-handle methods).
//!
//! D1 has no interactive transactions, so neither handle holds one:
//!
//! - A **staged unit** is a new, empty D1 database created beside the live
//!   one, in the same jurisdiction. Every batch on it commits on its own
//!   through the D1 batch API. Committing changes nothing on Cloudflare: the
//!   handle names the new database (`replacesInPlace = false`) and the host
//!   repoints the library or binding at it. Discarding deletes it.
//! - A **read view** is a consistent export of the live database loaded into
//!   a local SQLite file; see [`crate::export`].
//!
//! The host never sees the API token or the database UUIDs it does not need:
//! a commit returns the new database's UUID for the library unit (it goes in
//! `[database.d1].database_id`) and its name for a binding (bindings are
//! resolved by name).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbIdentityHighWater, DbUnitHandle, ExecuteReply, IsolationReq,
    PluginError, StagedUnitCommit,
};
use sea_orm::{Database, DatabaseConnection, DbBackend};
use tokio::sync::Mutex;

use crate::D1Proxy;

/// Result of a unit-handle call, with a typed plugin error.
type Result<T> = std::result::Result<T, PluginError>;

/// Longest database name D1 accepts for a staged unit's base, so the
/// `-r<8 hex>` suffix still fits.
const MAX_STAGED_BASE: usize = 52;

/// One staged D1 database.
#[derive(Clone)]
struct StagedD1 {
    /// Proxy on the staged database (its own UUID, the live account).
    proxy: D1Proxy,
    /// SeaORM connection over [`StagedD1::proxy`] for identity and
    /// constraint statements.
    conn: DatabaseConnection,
    /// Name the database was created under.
    name: String,
    /// True for the host library unit, false for a plugin binding.
    library: bool,
}

/// Open staged units of this guest process by handle id.
static STAGED: LazyLock<Mutex<HashMap<String, StagedD1>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Turns a D1 engine error into a typed plugin error.
fn internal(err: impl std::fmt::Display) -> PluginError {
    PluginError::internal(err.to_string())
}

/// Name of a new staged database: the live binding's name, or `bookclerk`
/// for the library, then `-r` and eight random hex digits.
fn staged_name(binding_name: Option<&str>) -> String {
    let base = binding_name.unwrap_or("bookclerk");
    let base: String = base.chars().take(MAX_STAGED_BASE).collect();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{base}-r{}", &suffix[..8])
}

/// Creates a staged D1 database beside `live` and registers it.
///
/// # Errors
///
/// Returns when the live database's jurisdiction cannot be read or the new
/// database cannot be created or reached.
pub async fn open_staged_unit(live: &D1Proxy, binding_name: Option<&str>) -> Result<DbUnitHandle> {
    let jurisdiction = crate::d1::database_jurisdiction(
        live.api_base(),
        live.account_id(),
        live.api_token(),
        live.database_id(),
    )
    .await
    .map_err(internal)?;
    let name = staged_name(binding_name);
    let uuid = crate::d1::create_database(
        live.api_base(),
        live.account_id(),
        live.api_token(),
        &name,
        jurisdiction.as_deref(),
    )
    .await
    .map_err(internal)?;
    let proxy = D1Proxy::new(
        live.api_base().to_string(),
        live.account_id().to_string(),
        uuid,
        live.api_token().to_string(),
    );
    proxy.defer_foreign_keys_across_batches();
    let conn =
        match Database::connect_proxy(DbBackend::Sqlite, Arc::new(Box::new(proxy.clone()))).await {
            Ok(conn) => conn,
            Err(err) => {
                let _ = drop_database(&proxy, &name).await;
                return Err(internal(err));
            }
        };
    let id = uuid::Uuid::new_v4().to_string();
    STAGED.lock().await.insert(
        id.clone(),
        StagedD1 {
            proxy,
            conn,
            name,
            library: binding_name.is_none(),
        },
    );
    Ok(DbUnitHandle {
        id,
        replaces_in_place: false,
    })
}

/// Deletes the staged database behind `proxy` by its id, so a failed
/// lookup can never read as already deleted; `name` labels errors.
async fn drop_database(proxy: &D1Proxy, name: &str) -> Result<()> {
    crate::d1::delete_database_by_id(
        proxy.api_base(),
        proxy.account_id(),
        proxy.api_token(),
        proxy.database_id(),
        name,
    )
    .await
    .map_err(internal)
}

/// The staged unit behind `id`, if it is one of ours.
async fn staged(id: &str) -> Option<StagedD1> {
    STAGED.lock().await.get(id).cloned()
}

/// Runs one atomic batch on a staged unit, or `None` when `id` is not one.
///
/// # Errors
///
/// `unsupported` for anything but an atomic batch, or the batch's error.
pub async fn execute_on_staged(
    id: &str,
    request: AdapterExecuteRequest,
) -> Option<Result<ExecuteReply>> {
    let unit = staged(id).await?;
    Some(
        async {
            request.require_proofs()?;
            if !matches!(request.isolation, IsolationReq::AtomicBatch) {
                return Err(PluginError::unsupported(
                    "D1 supports AtomicBatch isolation only",
                ));
            }
            unit.proxy
                .run_typed_atomic(&request.request, request.guest_receipt, &request.proofs)
                .await
                .map_err(crate::atomic::plugin_error_from_d1)
        }
        .await,
    )
}

/// Identity high-water marks of a staged unit, or `None` when `id` is not
/// one.
pub async fn export_staged_identity(id: &str) -> Option<Result<Vec<DbIdentityHighWater>>> {
    let unit = staged(id).await?;
    Some(
        bookclerk_db_exec::export_identity(&unit.conn)
            .await
            .map_err(internal),
    )
}

/// Applies identity high-water marks to a staged unit, or `None` when `id`
/// is not one.
pub async fn import_staged_identity(id: &str, rows: &[DbIdentityHighWater]) -> Option<Result<()>> {
    let unit = staged(id).await?;
    Some(
        bookclerk_db_exec::import_identity(&unit.conn, rows)
            .await
            .map_err(internal),
    )
}

/// Fails unless every foreign key of a staged unit holds, or `None` when
/// `id` is not one.
pub async fn assert_staged_constraints(id: &str) -> Option<Result<()>> {
    let unit = staged(id).await?;
    Some(
        bookclerk_db_exec::assert_restore_constraints(&unit.conn)
            .await
            .map_err(|err| PluginError::conflict(err.to_string())),
    )
}

/// Releases a staged unit for the host to rebind to, or `None` when `id` is
/// not one. The new database stays; the commit names it: its UUID for the
/// library unit, its name for a binding.
pub async fn commit_staged(id: &str) -> Option<Result<StagedUnitCommit>> {
    let unit = STAGED.lock().await.remove(id)?;
    let unit_ref = if unit.library {
        unit.proxy.database_id().to_string()
    } else {
        unit.name
    };
    Some(Ok(StagedUnitCommit { unit_ref }))
}

/// Deletes an uncommitted staged unit, or `None` when `id` is not one.
///
/// The unit stays registered until D1 confirms the delete, so a failed
/// discard can be retried by closing the handle again; the error names the
/// database for an operator to delete by hand otherwise.
pub async fn close_staged(id: &str) -> Option<Result<()>> {
    let unit = staged(id).await?;
    Some(match drop_database(&unit.proxy, &unit.name).await {
        Ok(()) => {
            STAGED.lock().await.remove(id);
            Ok(())
        }
        Err(err) => Err(PluginError::internal(format!(
            "the staged D1 database `{}` could not be deleted ({err}); close the \
             handle again or delete it in the Cloudflare dashboard",
            unit.name
        ))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_names_keep_the_binding_and_fit() {
        let library = staged_name(None);
        assert!(library.starts_with("bookclerk-r"), "{library}");
        assert_eq!(library.len(), "bookclerk-r".len() + 8);
        let long = "x".repeat(80);
        let binding = staged_name(Some(&long));
        assert_eq!(binding.len(), MAX_STAGED_BASE + 2 + 8);
        assert_ne!(staged_name(Some("notes")), staged_name(Some("notes")));
    }
}
