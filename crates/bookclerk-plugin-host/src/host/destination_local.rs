//! [`StorageBackend`] adapter over the local filesystem output plugin process.
//!
//! Local output speaks Cap'n Proto `api_version = 3` only, spawned through the
//! same [`PluginSession`] front door as every other guest (`bookclerk-workerd`
//! fronting the native backend). There is no direct-native or in-process
//! fallback: a guest that cannot start is a load error.

use std::path::PathBuf;
use std::sync::Arc;

use bookclerk_config::Config;
use bookclerk_plugin_sdk::PRODUCT_API_VERSION;
use serde_json::Value;

use crate::discover::DiscoveredPlugin;
use crate::rpc_session::{PluginSession, PluginStorage};
use crate::Result as PluginResult;

/// Spawns the local destination with bindings the deployment already resolved.
///
/// # Errors
///
/// Returns an error when the guest cannot start or `open` fails.
pub(crate) async fn spawn_local_prepared(
    plugin: &DiscoveredPlugin,
    config: &Config,
    prepared: crate::instance_bindings::PreparedOpen,
    sockets: Option<crate::SocketBroker>,
) -> PluginResult<(PluginStorage, Arc<PluginSession>)> {
    if plugin.manifest.api_version != PRODUCT_API_VERSION {
        return Err(crate::PluginError::message(format!(
            "local output plugin `{}` is not api_version 3",
            plugin.manifest.id
        )));
    }
    let config_json = prepared.spawn_config_table.clone();
    let mut services = crate::SessionServices {
        sockets,
        ..crate::SessionServices::default()
    };
    // The guest reads `root` / `prefix` from its `CONFIG`; the host only needs
    // the root for the jail write grant and the transport env.
    let root = instance_local_root(config, &prepared.granted_config)?;
    services.local_output_root = Some(root.clone());
    let extra_env: Vec<(&str, std::ffi::OsString)> = if crate::is_first_party_local_output(plugin) {
        vec![(
            "BOOKCLERK_OUTPUT_LOCAL_ROOT",
            std::ffi::OsString::from(root.as_os_str()),
        )]
    } else {
        Vec::new()
    };
    let session = Arc::new(
        PluginSession::spawn_with(
            plugin,
            config,
            config_json,
            super::destination::storage_account(plugin),
            &extra_env,
            services,
        )
        .await?,
    );
    session.open(prepared.bindings).await?;
    Ok((PluginStorage::new(Arc::clone(&session)), session))
}

/// Root from the instance document (`root` setting; relative paths resolve
/// under the files directory), checked against [`crate::ProtectedPaths`]
/// with symlinks followed.
///
/// # Errors
///
/// Returns an error when `root` is missing, or when it is, is inside or
/// holds a protected folder (a system folder, another program's keys,
/// Bookclerk's own state, or a folder such as `/` or the home folder that
/// contains one).
pub(crate) fn instance_local_root(config: &Config, granted: &Value) -> PluginResult<PathBuf> {
    let text = granted
        .get("root")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| {
            crate::PluginError::message(
                "local destination instance config is missing root; set it on the plugin instance",
            )
        })?;
    let paths = config.paths();
    let root = PathBuf::from(text);
    let root = if root.is_absolute() {
        root
    } else {
        paths.files_dir.join(root)
    };
    // A relative files directory (`--bookclerk-files ./data`) leaves a
    // relative root; judge and hand over the folder it names from here.
    let root = std::path::absolute(&root).map_err(|err| {
        crate::PluginError::message(format!("local destination root {}: {err}", root.display()))
    })?;
    let home = std::env::home_dir();
    crate::ProtectedPaths::for_config(paths, home.as_deref())
        .check_tree(&root)
        .map_err(|refusal| {
            crate::PluginError::message(format!("local destination root refused: {refusal}"))
        })
}

#[cfg(test)]
mod tests {
    use crate::protocol::OutputLocalContextDto;

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_or_holds_a_protected_folder_is_refused() {
        let files = tempfile::tempdir().expect("files");
        let config = bookclerk_config::Config::load(
            Some(files.path().to_path_buf()),
            Some(files.path().join("config.toml")),
        )
        .expect("config");
        let root =
            |text: &str| super::instance_local_root(&config, &serde_json::json!({ "root": text }));
        assert_eq!(
            root("Audiobooks").expect("default root"),
            dunce::canonicalize(files.path())
                .expect("real")
                .join("Audiobooks")
        );
        assert!(root("/mnt/library").is_ok());
        for refused in ["/", "/etc", ".", "plugin-state/x"] {
            assert!(root(refused).is_err(), "{refused}");
        }
        let files_text = files.path().display().to_string();
        assert!(root(&files_text).is_err(), "the files directory itself");
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_files_directory_still_gives_an_absolute_root() {
        let dir = tempfile::tempdir_in(".").expect("files");
        let relative = std::path::Path::new(".").join(dir.path().file_name().expect("name"));
        let config = bookclerk_config::Config::load(
            Some(relative.clone()),
            Some(relative.join("config.toml")),
        )
        .expect("config");
        let root = super::instance_local_root(&config, &serde_json::json!({ "root": "Books" }))
            .expect("relative root");
        assert!(root.is_absolute(), "{}", root.display());
        assert!(root.ends_with("Books"));
        let refused =
            super::instance_local_root(&config, &serde_json::json!({ "root": "plugin-state" }));
        assert!(refused.is_err(), "state under a relative files directory");
    }

    #[test]
    fn local_destination_json_omits_filesystem_paths() {
        let ctx = OutputLocalContextDto {
            plugin_data_dir: String::new(),
            root: String::new(),
            prefix: "audiobooks".into(),
        };
        let json = serde_json::to_string(&ctx).unwrap();
        assert!(
            !json.contains("pluginDataDir") && !json.contains("plugin_data_dir"),
            "{json}"
        );
        assert!(!json.contains("root"), "{json}");
        assert!(!json.contains('/'), "{json}");
        assert!(!json.contains('\\'), "{json}");
    }
}
