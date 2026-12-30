//! Where the library can keep books, told from its deployments.
//!
//! A library with no storage destination can list, wish for and read about
//! books, but it can neither download one nor play one. The web app asks
//! before it offers either ([`storage_reach`]).

use std::collections::{BTreeMap, BTreeSet};

use super::deployments::list_all_deployments;
use super::instances::list_all_plugin_instances;
use super::intake::intake_settings;
use super::schemas::list_plugin_schemas;
use super::PluginFamily;
use crate::error::Result;
use crate::store::LibraryStore;

/// Whether books have somewhere to go in this library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageReach {
    /// Some node of the library is set to run a storage destination, so a
    /// book can be acquired.
    pub anywhere: bool,
    /// The node asked about is set to run one, so it can hold files to play.
    pub here: bool,
}

/// Reads which nodes are set to run a storage destination.
///
/// What counts is what the operator asked for, not what is up: a
/// destination whose guest is asleep, restarting or failing is still one. A
/// drop folder is not a destination, since books are only taken from it. A
/// plugin no node has enrolled yet may be one, so it counts.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `node_id` - The node [`StorageReach::here`] is about.
///
/// # Errors
///
/// Returns an error when a read fails or a stored row cannot be decoded.
pub async fn storage_reach(store: &LibraryStore, node_id: &str) -> Result<StorageReach> {
    let mut nodes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for deployment in list_all_deployments(store).await? {
        if deployment.desired.runs() {
            nodes
                .entry(deployment.plugin_instance_id.to_string())
                .or_default()
                .insert(deployment.node_id);
        }
    }
    // Plugins known to provide something else.
    let others: BTreeSet<String> = list_plugin_schemas(store)
        .await?
        .into_iter()
        .filter(|pinned| !pinned.families.contains(&PluginFamily::Output))
        .map(|pinned| pinned.plugin_key)
        .collect();
    let mut reach = StorageReach {
        anywhere: false,
        here: false,
    };
    for instance in list_all_plugin_instances(store).await? {
        let id = instance.id.as_str();
        let Some(on) = nodes.get(id) else { continue };
        if others.contains(&instance.plugin_key) || intake_settings(store, id).await?.is_some() {
            continue;
        }
        reach.anywhere = true;
        reach.here |= on.contains(node_id);
    }
    Ok(reach)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        create_plugin_instance, ensure_plugin_deployment, set_intake, ConfigActor, DesiredState,
        PluginInstanceId, SchemaPin,
    };
    use bookclerk_config::IntakeSettings;

    /// The operator, who may write everything here.
    fn operator() -> ConfigActor {
        ConfigActor::Operator { id: "test".into() }
    }

    /// Adds an instance of `key`, set to `desired` on `node`.
    async fn deploy(store: &LibraryStore, key: &str, node: &str, desired: DesiredState) {
        let id = instance(store, key).await;
        ensure_plugin_deployment(store, &operator(), &id, node, desired)
            .await
            .unwrap();
    }

    /// Adds an instance of `key`, deployed nowhere.
    async fn instance(store: &LibraryStore, key: &str) -> PluginInstanceId {
        create_plugin_instance(store, &operator(), key, "")
            .await
            .unwrap()
            .id
    }

    /// The reach, as `(anywhere, on node-a)`.
    async fn reach(store: &LibraryStore) -> (bool, bool) {
        let reach = storage_reach(store, "node-a").await.unwrap();
        (reach.anywhere, reach.here)
    }

    #[tokio::test]
    async fn only_a_deployed_destination_counts() {
        let store = crate::tests::memory_store().await;
        assert_eq!(reach(&store).await, (false, false));

        // A storefront, and a storage plugin that is switched off.
        let shop = "platform:bookclerk/shop";
        crate::pin_plugin_schema(
            &store,
            &SchemaPin {
                plugin_key: shop,
                manifest_id: "shop",
                package_version: "0.1.0",
                schema: &bookclerk_plugin_abi::SettingsSchema::default(),
                families: &[PluginFamily::Source],
                account_permissions: &[],
                node_id: "node-a",
            },
        )
        .await
        .unwrap();
        deploy(&store, shop, "node-a", DesiredState::Present).await;
        crate::tests::pin_storage_plugin(&store, "local").await;
        deploy(&store, "local", "node-a", DesiredState::Absent).await;
        assert_eq!(reach(&store).await, (false, false));

        deploy(&store, "local", "node-b", DesiredState::Present).await;
        assert_eq!(reach(&store).await, (true, false));
        deploy(&store, "local", "node-a", DesiredState::Present).await;
        assert_eq!(reach(&store).await, (true, true));
    }

    #[tokio::test]
    async fn a_drop_folder_is_no_destination() {
        let store = crate::tests::memory_store().await;
        crate::tests::pin_storage_plugin(&store, "local").await;
        let reader = store
            .create_user(crate::models::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap()
            .id;
        let id = instance(&store, "local").await;
        set_intake(
            &store,
            &operator(),
            &id,
            Some(IntakeSettings::for_patron(reader)),
        )
        .await
        .unwrap();
        ensure_plugin_deployment(&store, &operator(), &id, "node-a", DesiredState::Present)
            .await
            .unwrap();
        assert_eq!(reach(&store).await, (false, false));
    }

    #[tokio::test]
    async fn a_plugin_nobody_enrolled_yet_may_be_storage() {
        let store = crate::tests::memory_store().await;
        deploy(
            &store,
            "platform:bookclerk/new",
            "node-a",
            DesiredState::Present,
        )
        .await;
        assert_eq!(reach(&store).await, (true, true));
    }
}
