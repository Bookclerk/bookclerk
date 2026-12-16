//! The output destinations deployed on this node, which playback,
//! samples, uploads and the node routes read and write the library's
//! files through.
//!
//! Tests that cannot spawn the destination guests stand local folders in
//! for them, by owner files dir (the `test-support` feature).

use bookclerk_source::DownloadOptions;
use bookclerk_storage::StorageBackend;

use crate::api::AppState;

/// One output destination deployed on this shared node.
pub struct OwnerDestination {
    /// Its id in plans and manifests: its storage plugin's alias.
    pub id: String,
    /// Its storage backend (a guest's session, or a test stand-in).
    pub backend: Box<dyn StorageBackend>,
    /// Its naming and packaging options.
    pub options: DownloadOptions,
}

#[cfg(any(test, feature = "test-support"))]
// Test fixtures only (never in a product build): a poisoned lock or a bad
// id is a broken test, which may panic.
#[allow(clippy::unwrap_used, clippy::missing_panics_doc)]
mod test_destinations {
    //! Local-filesystem stand-ins for the destination guests, by owner
    //! files dir, for tests that cannot spawn guests.

    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    use bookclerk_config::{DestinationId, DestinationNaming};

    /// One stand-in destination: its id, root and naming overrides.
    #[derive(Clone)]
    pub struct TestDestination {
        /// The destination id it stands in for.
        pub id: DestinationId,
        /// Where its files go.
        pub root: PathBuf,
        /// Its naming overrides.
        pub naming: DestinationNaming,
    }

    /// Destinations by files dir, the primary first.
    static ROOTS: LazyLock<Mutex<HashMap<PathBuf, Vec<TestDestination>>>> =
        LazyLock::new(Default::default);

    /// Makes `root` the one local destination of the owner at `files_dir`.
    pub fn set(files_dir: &Path, root: &Path) {
        set_many(
            files_dir,
            vec![TestDestination {
                id: DestinationId::new("local").unwrap(),
                root: root.to_path_buf(),
                naming: DestinationNaming::default(),
            }],
        );
    }

    /// Makes `destinations` (the primary first) the owner's at `files_dir`.
    pub fn set_many(files_dir: &Path, destinations: Vec<TestDestination>) {
        ROOTS
            .lock()
            .unwrap()
            .insert(files_dir.to_path_buf(), destinations);
    }

    /// The stand-ins of the owner at `files_dir`.
    pub(super) fn get(files_dir: &Path) -> Option<Vec<TestDestination>> {
        ROOTS.lock().unwrap().get(files_dir).cloned()
    }

    /// Drop folder stand-ins of one owner: instance id and root.
    type Intakes = Vec<(String, PathBuf)>;

    /// Drop folder stand-ins by files dir. Kept apart from the
    /// destinations, as the registry keeps them.
    static INTAKES: LazyLock<Mutex<HashMap<PathBuf, Intakes>>> = LazyLock::new(Default::default);

    /// Makes `root` the drop folder `instance` of the owner at `files_dir`.
    pub fn set_intake(files_dir: &Path, instance: &str, root: &Path) {
        INTAKES
            .lock()
            .unwrap()
            .entry(files_dir.to_path_buf())
            .or_default()
            .push((instance.to_string(), root.to_path_buf()));
    }

    /// The root of the drop folder stand-in `instance` at `files_dir`.
    pub fn intake(files_dir: &Path, instance: &str) -> Option<PathBuf> {
        INTAKES
            .lock()
            .unwrap()
            .get(files_dir)?
            .iter()
            .find(|(id, _)| id == instance)
            .map(|(_, root)| root.clone())
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use test_destinations::{
    intake as test_intake, set as set_test_destination, set_intake as set_test_intake,
    set_many as set_test_destinations, TestDestination,
};

/// Every output destination deployed on this node, the primary first.
///
/// # Errors
///
/// Returns an error when none is deployed or two instances serve one id.
pub async fn owner_destinations(state: &AppState) -> anyhow::Result<Vec<OwnerDestination>> {
    let cfg = state.config.read().await.clone();
    #[cfg(any(test, feature = "test-support"))]
    if let Some(stand_ins) = test_destinations::get(&cfg.paths().files_dir) {
        let mut out = Vec::with_capacity(stand_ins.len());
        for stand_in in stand_ins {
            out.push(OwnerDestination {
                id: stand_in.id.to_string(),
                backend: Box::new(bookclerk_storage::LocalFsBackend::new(stand_in.root)?),
                options: DownloadOptions::for_destination(&cfg, &stand_in.naming, ""),
            });
        }
        return Ok(out);
    }
    let registry = state.storage_registry().await;
    let destinations = bookclerk_plugin_host::build_acquire_destinations(
        &cfg,
        &registry,
        // Plans and uploads name every destination; no title is placed here.
        &std::collections::BTreeMap::new(),
    )
    .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    Ok(destinations
        .items
        .into_iter()
        .map(|item| OwnerDestination {
            id: item.id.to_string(),
            backend: item.backend,
            options: item.options,
        })
        .collect())
}

/// The ids of `destinations`, in order (the primary first).
pub fn destination_ids(destinations: &[OwnerDestination]) -> Vec<String> {
    destinations.iter().map(|d| d.id.clone()).collect()
}
