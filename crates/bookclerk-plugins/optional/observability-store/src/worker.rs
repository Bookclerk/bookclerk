//! The plugin's root: describes it and opens the store's entrypoint.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use bookclerk_plugin_sdk::{
    manifest_capabilities, Bindings, Entrypoints, Invocation, PluginDescribe, PluginError,
    PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS, PRODUCT_API_VERSION,
};

use crate::settings::StoreSettings;
use crate::store::{new_writer_id, now_ms, spawn_ticker, Store, StoreEntrypoint};

/// The plugin id in `plugin.toml`.
pub const PLUGIN_ID: &str = "store";
/// The `[[buckets]]` binding the store writes its files to.
pub const FILES_BINDING: &str = "FILES";

/// The store slot a worker and its [`StoreHandle`]s share.
type Slot = Rc<RefCell<Option<Rc<Store>>>>;

/// The plugin's root; holds the store across opens.
#[derive(Default)]
pub struct StoreWorker {
    /// The store, made on the first open.
    store: Slot,
    /// Where the store keeps copies of recent files; `None` for no cache.
    cache_dir: Option<std::path::PathBuf>,
}

/// A way to reach the worker's store from outside the RPC session, so the
/// process can write what the store holds when it is told to stop.
#[derive(Clone)]
pub struct StoreHandle(Slot);

impl StoreHandle {
    /// Pages out every table of the store, if one was opened.
    pub async fn flush(&self) {
        let store = self.0.borrow().clone();
        if let Some(store) = store {
            store.flush(now_ms()).await;
        }
    }
}

impl StoreWorker {
    /// A worker whose store caches recent files in `cache_dir`.
    #[must_use]
    pub fn with_cache_dir(cache_dir: Option<std::path::PathBuf>) -> Self {
        Self {
            cache_dir,
            ..Self::default()
        }
    }

    /// A handle on the store this worker opens.
    #[must_use]
    pub fn handle(&self) -> StoreHandle {
        StoreHandle(Rc::clone(&self.store))
    }

    /// The store, made (with its background tick) on first use and handed
    /// the new bucket and settings after.
    fn store(&self, bindings: &mut Bindings) -> Rc<Store> {
        let settings = StoreSettings::from_config(&bindings.config.payload);
        let bucket = bindings
            .take_named_bucket(FILES_BINDING)
            .map(|binding| binding.bucket);
        let mut slot = self.store.borrow_mut();
        if let Some(store) = slot.as_ref() {
            store.rebind(bucket, settings);
            return Rc::clone(store);
        }
        let store = Rc::new(Store::new(
            bucket,
            settings,
            new_writer_id(),
            self.cache_dir.clone(),
        ));
        spawn_ticker(Rc::downgrade(&store));
        *slot = Some(Rc::clone(&store));
        store
    }
}

#[async_trait(?Send)]
impl PluginWorker for StoreWorker {
    async fn describe(&self) -> Result<PluginDescribe, PluginError> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: PLUGIN_ID.into(),
            display_name: Some("Observability store".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            ..PluginDescribe::default()
        })
    }

    async fn open(
        &self,
        _invocation: Invocation,
        mut bindings: Bindings,
    ) -> Result<Entrypoints, PluginError> {
        let store = self.store(&mut bindings);
        Ok(Entrypoints {
            observability_destination: Some(Box::new(StoreEntrypoint(store))),
            ..Entrypoints::default()
        })
    }

    async fn shutdown(&self) -> Result<(), PluginError> {
        self.handle().flush().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_sdk::{BindingValues, ExtensibleConfig, ObservabilityQuery};

    /// Bindings carrying `config`.
    fn bindings(config: &serde_json::Value) -> Bindings {
        Bindings::from_values(BindingValues::config(ExtensibleConfig::json(config)))
    }

    #[tokio::test]
    async fn describe_reads_the_manifest() {
        let describe = StoreWorker::default().describe().await.expect("describe");
        assert_eq!(describe.id, PLUGIN_ID);
    }

    #[tokio::test]
    async fn every_open_shares_one_store() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let worker = StoreWorker::default();
                let handle = worker.handle();
                handle.flush().await;
                let first = worker
                    .open(Invocation::default(), bindings(&serde_json::json!({})))
                    .await
                    .expect("open");
                let destination = first.observability_destination.expect("destination");
                let health = destination.health().await.expect("health");
                assert!(!health.ok, "no bucket is granted");
                let second = worker
                    .open(
                        Invocation::default(),
                        bindings(&serde_json::json!({"memory_mib": 2})),
                    )
                    .await
                    .expect("open");
                assert!(second.observability_destination.is_some());
                let store = worker.store.borrow().clone().expect("store");
                assert_eq!(Rc::strong_count(&store), 4);
                let answer = destination
                    .query(ObservabilityQuery {
                        sql: "SELECT count(*) FROM logs".into(),
                        max_rows: 1,
                        ..ObservabilityQuery::default()
                    })
                    .await
                    .expect("query");
                assert_eq!(answer.rows, b"[[0]]");
                worker.shutdown().await.expect("shutdown");
                handle.flush().await;
                assert!(Rc::ptr_eq(
                    &handle.0.borrow().clone().expect("handle store"),
                    &store
                ));
            })
            .await;
    }
}
