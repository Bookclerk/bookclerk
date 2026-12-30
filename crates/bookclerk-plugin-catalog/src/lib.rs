//! Registry-neutral plugin catalog, manifests, and secure installer.
//!
//! See `docs/plugins/registry.md`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::expect_used,
    clippy::unwrap_used
)]

mod adapters;
mod bundled;
mod catalog;
mod coordinate;
mod error;
mod evaluate;
mod extract;
mod identity;
mod install;
mod kind;
mod ledger;
mod manifest;
mod model_fetch;
#[cfg(any(test, feature = "test-support"))]
pub mod model_fetch_testing;
mod mutation_lock;
mod owner_fetch;
mod payload;
mod receipt;
mod target;
mod trust;
mod version;

pub use adapters::{
    load_static_index, parse_static_index, CargoAdapter, NpmAdapter, PypiAdapter, RegistryAdapter,
    StaticAdapter, StaticIndex, StaticPackage,
};
pub use bundled::{
    bundled_plugins_dir_beside, sync_bundled_platform, BundledSync, BundledSyncAction,
    BUNDLED_PLUGINS_DIR,
};
pub use catalog::{CatalogHit, SearchQuery, CATALOG_DTO_SCHEMA_VERSION};
pub use coordinate::{PackageCoordinate, RegistrySource};
pub use error::{CatalogError, Result};
pub use evaluate::{
    evaluate_install, evaluate_install_in, stamp_platform_receipt, unverified_plugin_key,
};
pub use extract::{
    extract_archive, require_mutable_child, require_under, safe_join, sha256_bytes, sha256_file,
    MAX_ARCHIVE_BYTES,
};
pub use identity::{
    first_party_model_plugin, is_first_party_database_adapter, is_first_party_destination,
    is_platform_plugin_key, platform_artifact, platform_artifact_for_key, plugin_key_short_name,
    ArtifactIdentity, PlatformArtifact, PlatformNetwork, PluginInstallIdentity, PluginKey,
    PluginProvenance, ProvenanceScheme, CRATES_IO_INDEX, FIRST_PARTY_DATABASE_ADAPTERS,
    FIRST_PARTY_DESTINATIONS, FIRST_PARTY_MODEL_PLUGINS, FIRST_PARTY_MODEL_REGISTRY,
    PLATFORM_ARTIFACTS, PLATFORM_PRODUCT, PLUGIN_KEY_FS_ID_HEX_CHARS,
};
pub use install::{
    check_remote_url, fetch_artifact, ArtifactSource, InstallOptions, InstallOutcome, Installer,
    DOWNLOAD_TIMEOUT, MAX_DOWNLOAD_BYTES, PLUGIN_HOLD_DIR,
};
pub use kind::{PluginKind, RuntimeIdentity};
pub use ledger::{
    record_install, restore_ledger_entry, InstallLedger, InstallLedgerEntry, INSTALL_LEDGER_FILE,
    INSTALL_LEDGER_SCHEMA_VERSION,
};
pub use manifest::{
    normalize_protocol, parse_sha256_hex, validate_sha256_hex, ArtifactTarget,
    BookclerkPackageManifest, PackageLinks, PublisherIdentity, SandboxRequest,
    MANIFEST_SCHEMA_VERSION, PROTOCOL_WORKERS_RPC,
};
pub use model_fetch::{
    fetch_model, model_installed, parse_token_reply, remove_other_models, BearerToken,
    DescriptionPin, ModelOffer, ModelOffers, ModelRegistry, MAX_MODEL_BYTES, MAX_MODEL_OFFERS,
    MAX_MODEL_OFFERS_BYTES, MAX_TOKEN_BYTES, MAX_TOKEN_REPLY_BYTES, MODEL_OFFERS_FILE,
};
pub use mutation_lock::{acquire_plugins_lock, PluginMutationLock, PLUGIN_MUTATION_LOCK_FILE};
pub use owner_fetch::{check_owner_artifact_url, fetch_owner_artifact};
pub use payload::{manifest_sha256, payload_root_sha256, PAYLOAD_SKIP_NAMES};
pub use receipt::{InstallReceipt, RECEIPT_FILE};
pub use target::{
    host_bookclerk_target, normalize_target, rust_triple, select_target, ArchiveFormat, ANY_TARGET,
    TARGETS,
};
pub use trust::TrustPolicy;
pub use version::{max_version, newest_newer_than, Version};

/// Federated search across configured adapters (static first, then cargo/npm).
///
/// # Arguments
///
/// * `adapters` - Registry adapters to query in order.
/// * `query` - Free-text query and hit limit.
///
/// # Returns
///
/// Combined catalog hits truncated to `query.limit` (clamped 1..=100).
///
/// # Errors
///
/// Returns [`CatalogError`] when every adapter fails and no hits were collected.
pub fn federated_search(
    adapters: &[&dyn RegistryAdapter],
    query: &SearchQuery,
) -> Result<Vec<CatalogHit>> {
    let mut all = Vec::new();
    let mut errors = Vec::new();
    for adapter in adapters {
        match adapter.search(query) {
            Ok(mut hits) => all.append(&mut hits),
            Err(err) => errors.push(format!("{}: {err}", adapter.source_kind())),
        }
    }
    if all.is_empty() && !errors.is_empty() {
        return Err(CatalogError::message(format!(
            "all registry adapters failed: {}",
            errors.join("; ")
        )));
    }
    // Cap total.
    let limit = query.limit.clamp(1, 100) as usize;
    all.truncate(limit);
    Ok(all)
}

/// Picks a registry adapter for `coord`; local-archive coordinates require `--archive`.
fn adapter_for_coordinate(
    coord: &PackageCoordinate,
    static_indexes: &[(String, StaticIndex)],
) -> Result<Box<dyn RegistryAdapter>> {
    Ok(match &coord.source {
        RegistrySource::Static { index_url } => {
            if let Some((_, index)) = static_indexes.iter().find(|(u, _)| u == index_url) {
                Box::new(StaticAdapter::from_index(index_url.clone(), index.clone()))
            } else {
                Box::new(StaticAdapter::open(index_url.clone())?)
            }
        }
        RegistrySource::Cargo { registry_url } => Box::new(CargoAdapter {
            registry_url: registry_url.clone(),
        }),
        RegistrySource::Npm { registry_url } => Box::new(NpmAdapter {
            registry_url: registry_url.clone(),
        }),
        RegistrySource::Pypi { simple_url } => Box::new(PypiAdapter {
            base_url: simple_url.clone(),
        }),
        RegistrySource::LocalArchive => {
            return Err(CatalogError::message(
                "local: coordinates require install --archive with an explicit manifest",
            ));
        }
    })
}

/// Resolve a coordinate to a manifest using the matching adapter.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn fetch_manifest_for_coordinate(
    coord: &PackageCoordinate,
    static_indexes: &[(String, StaticIndex)],
) -> Result<BookclerkPackageManifest> {
    adapter_for_coordinate(coord, static_indexes)?.fetch_manifest(coord)
}

/// List published versions for a coordinate's package name.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn list_versions_for_coordinate(
    coord: &PackageCoordinate,
    static_indexes: &[(String, StaticIndex)],
) -> Result<Vec<String>> {
    adapter_for_coordinate(coord, static_indexes)?.list_versions(&coord.name)
}

/// Resolve the newest version newer than `coord.version`, if any.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn resolve_newer_version(
    coord: &PackageCoordinate,
    static_indexes: &[(String, StaticIndex)],
) -> Result<Option<String>> {
    let versions = list_versions_for_coordinate(coord, static_indexes)?;
    Ok(newest_newer_than(&coord.version, versions.iter().map(String::as_str)).map(str::to_string))
}
