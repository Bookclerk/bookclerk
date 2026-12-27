//! What to call a plugin wherever a person reads about it.
//!
//! Rows, spans and log lines name a plugin by its key, which for a plugin
//! loaded from a folder is that folder's address (`path:file:///…`), or by
//! its instance's id. Both are identities, not names. [`PluginNames`] turns
//! either into the plugin's own name, and [`store_ids`] turns a storefront's
//! key into the id stores are shown by. What names no installed plugin (one
//! that was removed, or runs on another branch) goes by
//! [`plugin_key_short_name`], so a folder's path is never the answer.

use std::collections::{BTreeMap, HashMap, HashSet};

use bookclerk_library::LibraryStore;
use bookclerk_plugin_catalog::plugin_key_short_name;
use bookclerk_plugin_host::{PluginManifest, PluginNaming};

use crate::api::AppState;

/// The deployed storefronts' ids by their plugin key, so the wire names a
/// listing's store by the id store names and icons are looked up by.
pub type StoreIds = HashMap<String, String>;

/// [`StoreIds`] of the storefronts deployed on this node.
///
/// # Arguments
///
/// * `sources` - The deployed storefronts.
#[must_use]
pub fn store_ids(sources: &bookclerk_source::SourceRegistry) -> StoreIds {
    sources
        .all()
        .into_iter()
        .map(|source| (source.plugin_key().to_string(), source.id().to_string()))
        .collect()
}

/// The id a store is shown by: its plugin's id while it is deployed here,
/// otherwise the short name its key carries.
///
/// # Arguments
///
/// * `stores` - The deployed storefronts, from [`store_ids`].
/// * `plugin_key` - The storefront's key.
#[must_use]
pub fn store_id_of(stores: &StoreIds, plugin_key: &str) -> String {
    stores
        .get(plugin_key)
        .cloned()
        .unwrap_or_else(|| plugin_key_short_name(plugin_key).into_owned())
}

/// The names of the plugins installed here, by every way a row may refer to
/// one: its key, its id and the ids of its instances.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginNames(BTreeMap<String, String>);

impl PluginNames {
    /// The names of the installed `plugins`; the last one given wins where
    /// two share a key or an id.
    ///
    /// # Arguments
    ///
    /// * `plugins` - The installed plugins.
    /// * `instances` - Each instance's id, its plugin's key and the name the
    ///   operator gave it, empty for none.
    #[must_use]
    pub fn new(
        plugins: Vec<PluginNaming>,
        instances: impl IntoIterator<Item = (String, String, String)>,
    ) -> Self {
        let mut names = BTreeMap::new();
        for PluginNaming {
            plugin_key,
            id,
            name,
        } in plugins
        {
            names.insert(id, name.clone());
            names.insert(plugin_key, name);
        }
        for (instance, plugin_key, given) in instances {
            let name = if given.trim().is_empty() {
                names
                    .get(&plugin_key)
                    .cloned()
                    .unwrap_or_else(|| plugin_key_short_name(&plugin_key).into_owned())
            } else {
                given
            };
            names.insert(instance, name);
        }
        Self(names)
    }

    /// Reads the versions installed into the library, the packages in this
    /// host's plugin folders, and the names given to their instances.
    ///
    /// A version stays in the library after its plugin is uninstalled, so
    /// what that plugin left behind keeps its name. A package or a table that cannot be read is logged, and what it would
    /// have named goes by its short name.
    ///
    /// # Arguments
    ///
    /// * `state` - The daemon, for its plugin folders.
    /// * `library` - The library the instances are in.
    pub async fn load(state: &AppState, library: &LibraryStore) -> Self {
        let config = state.config.read().await.clone();
        let (mut plugins, active) = library_names(library).await.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "installed plugin versions could not be read");
            (Vec::new(), Vec::new())
        });
        let packages = if config.paths.is_none() {
            Vec::new()
        } else {
            let found = bookclerk_config::task::spawn_blocking(move || {
                bookclerk_plugin_host::installed_plugin_names(&config)
            })
            .await;
            match found {
                Ok(Ok(plugins)) => plugins,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "plugin names could not be read");
                    Vec::new()
                }
                Err(err) => {
                    tracing::warn!(error = %err, "reading plugin names stopped");
                    Vec::new()
                }
            }
        };
        // A package left in a folder may be older than the active version.
        plugins.extend(packages);
        plugins.extend(active);
        let instances = bookclerk_control_plane::list_all_plugin_instances(library)
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "plugin instances could not be read");
                Vec::new()
            });
        Self::new(
            plugins,
            instances.into_iter().map(|instance| {
                (
                    instance.id.as_str().to_owned(),
                    instance.plugin_key,
                    instance.display_name,
                )
            }),
        )
    }

    /// What to call the plugin `reference` names.
    ///
    /// # Arguments
    ///
    /// * `reference` - A plugin key, a plugin id or an instance id.
    #[must_use]
    pub fn name_of(&self, reference: &str) -> String {
        self.0
            .get(reference)
            .cloned()
            .unwrap_or_else(|| plugin_key_short_name(reference).into_owned())
    }

    /// Every name by its reference.
    #[must_use]
    pub fn into_map(self) -> BTreeMap<String, String> {
        self.0
    }
}

/// What the versions installed into the library call themselves: the ones no
/// longer active, oldest first, and the active ones.
///
/// # Errors
///
/// Returns an error when the tables cannot be read. A manifest that no
/// longer parses is left out.
async fn library_names(
    library: &LibraryStore,
) -> bookclerk_library::Result<(Vec<PluginNaming>, Vec<PluginNaming>)> {
    let active: HashSet<(String, String)> = bookclerk_control_plane::list_installs(library)
        .await?
        .into_iter()
        .map(|install| (install.plugin_key, install.version))
        .collect();
    let mut versions = bookclerk_control_plane::list_versions(library, None).await?;
    versions.reverse();
    let (current, former): (Vec<_>, Vec<_>) = versions
        .into_iter()
        .partition(|row| active.contains(&(row.plugin_key.clone(), row.version.clone())));
    let named = |rows: Vec<bookclerk_control_plane::PluginVersion>| {
        rows.into_iter()
            .filter_map(|row| {
                let manifest = PluginManifest::parse(&row.manifest_toml).ok()?;
                Some(PluginNaming::new(row.plugin_key, manifest))
            })
            .collect()
    };
    Ok((named(former), named(current)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key of a plugin loaded from a folder.
    const FOLDER: &str = "path:file:///opt/bookclerk/plugins/audible";

    #[test]
    fn a_plugin_goes_by_its_name_however_it_is_referred_to() {
        let names = PluginNames::new(
            vec![PluginNaming {
                plugin_key: FOLDER.into(),
                id: "audible".into(),
                name: "Audible".into(),
            }],
            [
                ("i-1".into(), FOLDER.into(), " ".into()),
                ("i-2".into(), FOLDER.into(), "Second shop".into()),
                ("i-3".into(), "path:file:///gone/echo".into(), String::new()),
            ],
        );
        for (reference, name) in [
            (FOLDER, "Audible"),
            ("audible", "Audible"),
            ("i-1", "Audible"),
            ("i-2", "Second shop"),
            ("i-3", "echo"),
            ("path:file:///opt/removed/chirp", "chirp"),
            ("host:discover", "host:discover"),
        ] {
            assert_eq!(names.name_of(reference), name, "{reference}");
        }
    }

    #[test]
    fn a_store_goes_by_its_id_or_its_keys_short_name() {
        let stores = StoreIds::from([(FOLDER.to_string(), "audible".to_string())]);
        assert_eq!(store_id_of(&stores, FOLDER), "audible");
        assert_eq!(store_id_of(&stores, "path:file:///x/libro"), "libro");
        assert_eq!(store_id_of(&stores, "chirp"), "chirp");
    }
}
