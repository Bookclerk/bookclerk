//! The themes a library can choose from: every installed theme package, and
//! the ones that lie in this host's plugin folders.
//!
//! Reading a theme runs nothing. A package that can't be read is still
//! listed, with the reason, so an administrator sees why it can't be used.

use std::collections::BTreeMap;
use std::path::Path;

use bookclerk_config::Config;
use bookclerk_control_plane::{
    list_installs, load_version, select_theme, ConfigActor, PluginInstall,
};
use bookclerk_library::LibraryStore;
use bookclerk_theme::Theme;

use crate::install::lib;
use crate::{
    discover_themes, host_artifact, materialize_version, packaged_theme, version_runs_guest,
    DiscoveredTheme, PluginError, PluginManifest, Result,
};

/// One theme package the library can choose.
#[derive(Debug, Clone)]
pub struct AvailableTheme {
    /// Canonical plugin key; what a choice names.
    pub plugin_key: String,
    /// Manifest id, which the command line takes.
    pub id: String,
    /// Manifest name, or the id when it gives none.
    pub name: String,
    /// What the package says about itself, when it does.
    pub description: Option<String>,
    /// Package version; `0.0.0` for a folder that names none.
    pub version: String,
    /// The checked theme, or why the package can't be used.
    pub theme: std::result::Result<Theme, String>,
}

impl AvailableTheme {
    /// Describes the package at `root`.
    fn read(plugin_key: String, version: String, root: &Path, manifest: &PluginManifest) -> Self {
        Self {
            plugin_key,
            id: manifest.id.clone(),
            name: manifest.name.clone().unwrap_or_else(|| manifest.id.clone()),
            description: manifest.description.clone(),
            version,
            theme: packaged_theme(root, manifest).map_err(|err| err.to_string()),
        }
    }
}

/// Lists the themes the library can choose from, by name.
///
/// A package both installed and in a plugin folder is listed once, as
/// installed.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `config` - Names the plugin folders and the files folder installed
///   packages are unpacked under.
///
/// # Errors
///
/// Returns an error when the installed plugins can't be read. A single
/// package that can't is listed with its reason.
pub async fn available_themes(
    store: &LibraryStore,
    config: &Config,
) -> Result<Vec<AvailableTheme>> {
    let mut found = BTreeMap::new();
    for install in list_installs(store).await.map_err(lib)? {
        if let Some(theme) = installed_theme(store, config, &install).await? {
            found.insert(theme.plugin_key.clone(), theme);
        }
    }
    let folders = config.clone();
    let folders = bookclerk_config::task::spawn_blocking(move || {
        discover_themes(&folders)
            .into_iter()
            .map(|theme| in_folder(&theme))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|err| PluginError::message(format!("reading the theme folders: {err}")))?;
    for theme in folders {
        found.entry(theme.plugin_key.clone()).or_insert(theme);
    }
    let mut themes: Vec<_> = found.into_values().collect();
    themes.sort_by(|a, b| (&a.name, &a.plugin_key).cmp(&(&b.name, &b.plugin_key)));
    Ok(themes)
}

/// Digests of the installed theme packages. A theme has no deployment row,
/// so its unpacked copy is kept for as long as it is installed: the library
/// can then be shown it, and choose it, without a download.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn installed_theme_digests(
    store: &LibraryStore,
) -> bookclerk_library::Result<Vec<String>> {
    let mut digests = Vec::new();
    for install in list_installs(store).await? {
        let version = load_version(store, &install.plugin_key, &install.version).await?;
        let Some(version) = version else { continue };
        if version_runs_guest(&version).is_ok_and(|runs| !runs) {
            if let Ok(artifact) = host_artifact(&version) {
                digests.push(artifact.payload_root_sha256.clone());
            }
        }
    }
    Ok(digests)
}

/// The active version of an installed plugin, or `None` when it is not a
/// theme.
async fn installed_theme(
    store: &LibraryStore,
    config: &Config,
    install: &PluginInstall,
) -> Result<Option<AvailableTheme>> {
    let Some(version) = load_version(store, &install.plugin_key, &install.version)
        .await
        .map_err(lib)?
    else {
        return Ok(None);
    };
    if !version_runs_guest(&version).is_ok_and(|runs| !runs) {
        return Ok(None);
    }
    let manifest = PluginManifest::parse(&version.manifest_toml)?;
    let key = version.plugin_key.clone();
    let root = materialize_version(store, &config.paths().files_dir, &version).await;
    Ok(Some(match root {
        Ok(root) => AvailableTheme::read(key, version.version, &root, &manifest),
        Err(err) => {
            let name = manifest.name.unwrap_or_else(|| manifest.id.clone());
            AvailableTheme {
                plugin_key: key,
                id: manifest.id,
                name,
                description: manifest.description,
                version: version.version,
                theme: Err(err.to_string()),
            }
        }
    }))
}

/// A theme that lies in a plugin folder.
fn in_folder(theme: &DiscoveredTheme) -> AvailableTheme {
    let version = theme.manifest.version.clone();
    AvailableTheme::read(
        theme.identity.plugin_key.canonical().to_string(),
        version.unwrap_or_else(|| "0.0.0".into()),
        &theme.root,
        &theme.manifest,
    )
}

/// Makes a listed theme the library's look.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is choosing.
/// * `theme` - An entry of [`available_themes`].
///
/// # Returns
///
/// Whether the look changed.
///
/// # Errors
///
/// Returns an error when the package can't be used, the actor may not
/// choose, or the choice can't be written.
pub async fn use_theme(
    store: &LibraryStore,
    actor: &ConfigActor,
    theme: &AvailableTheme,
) -> Result<bool> {
    let checked = theme
        .theme
        .as_ref()
        .map_err(|problem| PluginError::message(problem.clone()))?;
    select_theme(store, actor, checked, &theme.plugin_key, &theme.version)
        .await
        .map_err(lib)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_control_plane::{
        activate_version, add_plugin_version, PluginArtifact, PluginVersion,
    };

    /// Only installed themes are kept without a deployment; a plugin that
    /// runs is kept by its deployment instead.
    #[tokio::test]
    async fn an_installed_theme_keeps_its_unpacked_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = bookclerk_plugin_database_sqlite::open(&dir.path().join("library.db"))
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        let store = LibraryStore::from_connection(db);
        let operator = ConfigActor::Operator {
            id: "operator".into(),
        };
        let theme = include_str!("../../../examples/plugins-theme-harbor/plugin.toml");
        for (key, digest, manifest) in [
            ("path:/t#installed", "a", theme),
            ("path:/t#only-added", "b", theme),
        ] {
            let version = PluginVersion {
                plugin_key: key.into(),
                version: "1.0.0".into(),
                manifest_id: key.into(),
                manifest_toml: manifest.into(),
                settings: Default::default(),
                artifacts: vec![PluginArtifact {
                    target: "any".into(),
                    url: "https://example.com/theme.tar.gz".into(),
                    format: "tar.gz".into(),
                    archive_root: String::new(),
                    archive_sha256: digest.repeat(64),
                    payload_root_sha256: digest.repeat(64),
                    executable: String::new(),
                }],
                publisher_verified: false,
                grant_json: String::new(),
                coordinate: String::new(),
                installed_at: String::new(),
                installed_by: String::new(),
            };
            add_plugin_version(&store, &operator, version)
                .await
                .unwrap();
        }
        assert!(installed_theme_digests(&store).await.unwrap().is_empty());
        activate_version(&store, &operator, "path:/t#installed", "1.0.0", "node")
            .await
            .unwrap();
        assert_eq!(
            installed_theme_digests(&store).await.unwrap(),
            ["a".repeat(64)]
        );
    }
}
