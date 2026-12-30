//! Canonical backup capture/restore for registered plugin database bindings.
//!
//! Bindings are enumerated from `plugin_databases`, opened through the active
//! adapter session, and exported with the shared canonical engine. Restore
//! provisions the **target** adapter's unit (not the capture `unit_ref`) and
//! does not run plugin-owned migrations.

use bookclerk_config::Config;
use bookclerk_library::{
    restore_backup_unit, BackupRepository, BackupUnit, CanonicalRestoreKind, CanonicalRestoreOpts,
    LibraryStore, PluginDatabaseRecord, PreparedPluginUnit,
};
use sea_orm::DatabaseConnection;

use super::database::{
    backup_adapter_id, plugin_binding_unit_ref, portable_unit_ref, ExternalDatabase,
};
use crate::{PluginError, Result};

/// Exports every registered plugin-owned database binding as SeaORM sessions.
///
/// A missing `plugin_databases` table (uninitialized library) is treated as an
/// empty registry. Fails closed if any registered binding cannot be opened.
///
/// # Errors
///
/// Returns when a binding is inaccessible.
pub async fn export_registered_plugin_units(
    ext: &ExternalDatabase,
    config: &Config,
    library: &DatabaseConnection,
) -> Result<Vec<PreparedPluginUnit>> {
    let registered = match LibraryStore::from_connection(library.clone())
        .list_plugin_databases(None)
        .await
    {
        Ok(rows) => rows,
        Err(err) if registry_missing(&err.to_string()) => return Ok(Vec::new()),
        Err(err) => return Err(PluginError::message(err.to_string())),
    };
    let backend_at_capture = backup_adapter_id(&config.database.plugin);
    let mut out = Vec::with_capacity(registered.len());
    for rec in registered {
        out.push(export_one_plugin_unit(ext, config, &rec, &backend_at_capture).await?);
    }
    Ok(out)
}

/// Open one registered binding through the active adapter (lookup-only).
async fn export_one_plugin_unit(
    ext: &ExternalDatabase,
    config: &Config,
    rec: &PluginDatabaseRecord,
    backend_at_capture: &str,
) -> Result<PreparedPluginUnit> {
    let (db, caps) = ext
        .open_binding_seaorm(config, &rec.plugin_id, &rec.binding, &rec.unit_ref, false)
        .await?;
    if !caps.supports_consistent_backup_read() {
        return Err(PluginError::message(format!(
            "plugin database `{}/{}` adapter does not advertise consistentBackupRead",
            rec.plugin_id, rec.binding
        )));
    }
    Ok(PreparedPluginUnit {
        plugin_id: rec.plugin_id.clone(),
        binding: rec.binding.clone(),
        backend_at_capture: backend_at_capture.to_string(),
        db,
        max_result_rows: caps.max_result_rows,
        max_result_bytes: caps.max_result_bytes,
        max_atomic_result_bytes: caps.max_atomic_result_bytes,
        adapter: Some(ext.binding_backup_ops(format!("{}/{}", rec.plugin_id, rec.binding))),
        handles: Some(
            ext.binding_unit_handles(format!("{}/{}", rec.plugin_id, rec.binding), caps.clone()),
        ),
    })
}

/// True when `msg` indicates the plugin-database registry table is missing.
fn registry_missing(msg: &str) -> bool {
    let msg = msg.to_ascii_lowercase();
    msg.contains("plugin_databases")
        && (msg.contains("no such table")
            || msg.contains("does not exist")
            || msg.contains("no such relation"))
}

/// Where each plugin database binding lives on the active adapter, read
/// from the live `plugin_databases` registry before a library restore
/// replaces it.
///
/// A library restore that carries plugin units restores the captured
/// registry, whose unit references are the ones at capture time. A binding
/// an earlier restore rebound into a new unit (a D1 `*-r…` database) lives
/// elsewhere now, so plugin restore replaces and deletes the unit named
/// here instead.
#[derive(Debug, Clone, Default)]
pub struct LiveBindingUnits(
    /// Unit reference by `(plugin_id, binding)`, for the active adapter only.
    std::collections::HashMap<(String, String), String>,
);

impl LiveBindingUnits {
    /// The live unit of `plugin_id`/`binding`, if the registry named one.
    pub(crate) fn get(&self, plugin_id: &str, binding: &str) -> Option<&str> {
        self.0
            .get(&(plugin_id.to_string(), binding.to_string()))
            .map(String::as_str)
    }
}

/// Reads where each binding lives on `ext`'s adapter, before a library
/// restore replaces the registry.
///
/// A missing registry (uninitialized library) yields no bindings.
///
/// # Errors
///
/// Returns when the registry cannot be read.
pub async fn capture_live_binding_units(
    ext: &ExternalDatabase,
    library: &DatabaseConnection,
) -> Result<LiveBindingUnits> {
    let rows = match LibraryStore::from_connection(library.clone())
        .list_plugin_databases(None)
        .await
    {
        Ok(rows) => rows,
        Err(err) if registry_missing(&err.to_string()) => return Ok(LiveBindingUnits::default()),
        Err(err) => return Err(PluginError::message(err.to_string())),
    };
    Ok(LiveBindingUnits(
        rows.into_iter()
            .filter(|rec| rec.adapter_plugin_key == ext.adapter_plugin_key())
            .map(|rec| ((rec.plugin_id, rec.binding), rec.unit_ref))
            .collect(),
    ))
}

/// Restores plugin binding units onto the **current** adapter.
///
/// Each unit is replaced independently. A later failure leaves earlier units
/// already replaced (no cross-database atomicity). Plugin migrations are not
/// run; version rows restore as captured data. Registry rows are rebound to
/// the target adapter's physical placement.
///
/// Each binding is replaced in the unit `live` names (captured with
/// [`capture_live_binding_units`] before the library restore), else the one
/// the restored registry names, else the adapter's default unit.
///
/// Each `open_binding_seaorm` session must itself advertise `atomicUnitRestore`.
/// Restore binds, payload, and request limits come from that session.
///
/// # Errors
///
/// Returns when provisioning or canonical restore fails. Partial completion is
/// reported in the error message.
pub async fn restore_plugin_backup_units(
    ext: &ExternalDatabase,
    config: &Config,
    library: &DatabaseConnection,
    repo: &BackupRepository,
    units: &[BackupUnit],
    live: &LiveBindingUnits,
) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }
    let kind = ext.first_party_kind();
    let backend_kind = backup_adapter_id(&config.database.plugin);
    let store = LibraryStore::from_connection(library.clone());
    for (restored, prepared) in units.iter().enumerate() {
        let plugin_id = prepared.plugin_id.as_deref().ok_or_else(|| {
            PluginError::message("plugin backup unit is missing plugin_id".to_string())
        })?;
        let binding = prepared.binding.as_deref().ok_or_else(|| {
            PluginError::message("plugin backup unit is missing binding".to_string())
        })?;
        // A binding an earlier restore rebound lives in the unit the live
        // registry named before the library restore; otherwise in the unit
        // the restored registry names, or the adapter's default unit.
        // Only a unit this install's registry named before the restore is
        // known to be its own; a name from the restored registry or the
        // default may be a unit another install on the same account uses.
        let (unit_ref, owned) = match live.get(plugin_id, binding) {
            Some(unit_ref) => (unit_ref.to_string(), true),
            None => match store.get_plugin_database(plugin_id, binding).await {
                Ok(Some(record)) if record.adapter_plugin_key == ext.adapter_plugin_key() => {
                    (record.unit_ref, false)
                }
                _ => (plugin_binding_unit_ref(kind, plugin_id, binding), false),
            },
        };
        // The restored registry may name the files dir of the library the
        // backup was taken from; the unit replaced is this install's own.
        let unit_ref = portable_unit_ref(kind, &unit_ref);
        let (db, caps) = ext
            .open_binding_seaorm(config, plugin_id, binding, &unit_ref, true)
            .await
            .map_err(|err| {
                PluginError::message(format!(
                    "plugin restore failed after {restored} unit(s); opening `{plugin_id}/{binding}`: {err}"
                ))
            })?;
        if !caps.supports_atomic_unit_restore() {
            return Err(PluginError::message(format!(
                "plugin restore failed after {restored} unit(s); `{plugin_id}/{binding}` \
                 adapter does not advertise atomicUnitRestore"
            )));
        }
        let rebound = std::sync::Arc::new(NewUnit::default());
        // A first-party adapter's opens name the unit the registry records,
        // so a restore into a new unit can be repointed. A third-party
        // adapter's opens carry no unit reference: without a rebind, its
        // restore into a new unit is refused before anything is written.
        let handles = if kind.is_some() {
            ext.binding_unit_handles_with_rebind(
                format!("{plugin_id}/{binding}"),
                caps.clone(),
                rebound.clone(),
            )
        } else {
            ext.binding_unit_handles(format!("{plugin_id}/{binding}"), caps.clone())
        };
        let opts = CanonicalRestoreOpts {
            adapter: Some(ext.binding_backup_ops(format!("{plugin_id}/{binding}"))),
            handles: Some(handles),
            ..CanonicalRestoreOpts::from_caps(&caps).map_err(|err| {
                PluginError::message(format!(
                    "plugin restore failed after {restored} unit(s); `{plugin_id}/{binding}` \
                     advertised schema flags are not a known versioning contract: {err}"
                ))
            })?
        };
        restore_backup_unit(
            &db,
            repo,
            prepared,
            CanonicalRestoreKind::PluginBinding,
            &opts,
            false,
        )
        .await
        .map_err(|err| {
            PluginError::message(format!(
                "plugin restore failed after {restored} unit(s); replacing `{plugin_id}/{binding}`: {err}"
            ))
        })?;
        let new_unit = rebound.take();
        store
            .rebind_plugin_database(
                plugin_id,
                binding,
                ext.adapter_plugin_key(),
                &backend_kind,
                new_unit.as_deref().unwrap_or(&unit_ref),
            )
            .await
            .map_err(|err| match &new_unit {
                // The data is safe in the committed unit; say where, so the
                // registry can be pointed at it by hand.
                Some(new_unit) => PluginError::message(format!(
                    "plugin restore failed after {restored} unit(s); `{plugin_id}/{binding}` \
                     was restored into unit `{new_unit}` (replacing `{unit_ref}`, which was \
                     kept), but the registry could not be repointed: {err}"
                )),
                None => PluginError::message(err.to_string()),
            })?;
        if new_unit.is_some() && !owned {
            tracing::warn!(
                plugin_id,
                binding,
                unit_ref = %unit_ref,
                "restored binding was rebound; the replaced unit was not this install's \
                 before the restore, so it was kept"
            );
        } else if new_unit.is_some() {
            // The registry names the restored unit now; the one it replaced is
            // the adapter's to delete. A failed delete leaves an unused unit
            // behind, never a binding without data.
            if let Err(err) =
                ExternalDatabase::drop_provisioned_unit(config, ext.adapter_plugin_key(), &unit_ref)
                    .await
            {
                tracing::warn!(
                    plugin_id,
                    binding,
                    unit_ref = %unit_ref,
                    error = %err,
                    "restored binding was rebound; the replaced unit could not be dropped"
                );
            }
        }
    }
    Ok(())
}

/// Records the new unit a staged restore committed into, so the registry is
/// repointed once the restore returns.
#[derive(Default)]
struct NewUnit {
    /// Adapter-native identity of the new unit, once committed.
    unit_ref: std::sync::Mutex<Option<String>>,
}

impl NewUnit {
    /// Takes the recorded unit, if a commit named one.
    fn take(&self) -> Option<String> {
        self.unit_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

#[async_trait::async_trait]
impl bookclerk_library::UnitRebind for NewUnit {
    async fn rebind(&self, unit_ref: &str) -> bookclerk_library::Result<()> {
        *self
            .unit_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(unit_ref.to_string());
        Ok(())
    }
}
