//! Catalog lookups running beside each other and beside a long call, through
//! a real workerd storefront.

use std::time::{Duration, Instant};

use bookclerk_config::{Config, Isolation, Paths};
use serde_json::json;

use super::*;

/// A storefront with a public catalog and nothing else.
const MANIFEST: &str = r#"
api_version = 3
id = "shelf"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["storefront"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[media]
works = ["book"]
lists = ["audio"]
fetches = ["audio"]

[capabilities.network]
mode = "deny"

[vars]
"#;

/// `listDeals` holds the session's queue for four seconds. `catalogDetail`
/// answers after half a second with the most lookups seen running at once
/// as the title, and never answers for the product `hang`. No price is
/// ever answered.
const MODULE: &str = r#"
import { BookclerkEntrypoint, StorefrontEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
let running = 0;
let most = 0;

export class Storefront extends StorefrontEntrypoint {
  async purchaseHints() {
    await wait(600_000);
  }

  async listDeals() {
    await wait(4_000);
    return [];
  }

  async catalogDetail({ productId }) {
    if (productId === "hang") await wait(600_000);
    running += 1;
    most = Math.max(most, running);
    await wait(500);
    running -= 1;
    return {
      productId,
      title: String(most),
      workKind: "book",
      expressionKind: "narration",
      mediaKind: "audio",
    };
  }
}

export default class Shelf extends BookclerkEntrypoint {
  async describe() {
    return { displayName: "Shelf", portalAuthMode: "password" };
  }
}
"#;

/// Starts the storefront, unjailed: the jail is not what these tests check.
///
/// # Arguments
///
/// * `files` - The install and data folder, which must outlive the guest.
async fn shelf(files: &tempfile::TempDir) -> ExternalSource {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("shelf");
    std::fs::create_dir_all(install.join("modules")).unwrap();
    std::fs::write(install.join("plugin.toml"), MANIFEST).unwrap();
    std::fs::write(install.join("modules/index.js"), MODULE).unwrap();
    let mut config = Config {
        paths: Some(paths),
        ..Config::default()
    };
    config.plugins.isolation = Isolation::Off;
    let plugin = crate::discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|found| found.manifest.id == "shelf")
        .unwrap();
    let mut grants = crate::PluginGrantStore::default();
    grants.upsert(crate::consent_request(
        &plugin.manifest,
        plugin.plugin_key(),
    ));
    grants.save(&config.paths().files_dir).unwrap();
    ExternalSource::spawn_prepared(
        &plugin,
        &config,
        SessionServices::default(),
        crate::instance_bindings::prepared_open_from_resolved(
            ExtensibleConfig::json(&json!({})),
            ExtensibleConfig::default(),
            1,
        ),
    )
    .await
    .unwrap()
}

/// The most lookups the guest has seen at once, as `product` was answered.
async fn most_at_once(source: &ExternalSource, product: &str) -> usize {
    let hit = source.catalog_detail(product).await.unwrap().unwrap();
    hit.title.parse().unwrap()
}

/// A page's lookups wait neither for a long call nor, up to the lanes, for
/// each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lookups_run_side_by_side_while_a_long_call_runs() {
    let files = tempfile::tempdir().unwrap();
    let source = shelf(&files).await;
    // Opens the guest, so the timing below is the calls' own.
    assert_eq!(most_at_once(&source, "first").await, 1);

    let started = Instant::now();
    let (deals, ()) = tokio::join!(source.list_deals(1), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let seen = futures::future::join_all(
            ["a", "b", "c", "d", "e", "f"].map(|id| most_at_once(&source, id)),
        )
        .await;
        assert_eq!(seen.into_iter().max(), Some(4), "four lanes, all used");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the lookups did not wait for the long call"
        );
    });
    assert!(deals.unwrap().is_empty());
}

/// Lookups nobody waits for any more give their lanes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_lookup_frees_its_lane() {
    let files = tempfile::tempdir().unwrap();
    let source = shelf(&files).await;
    most_at_once(&source, "first").await;
    let hung = futures::future::join_all(["hang"; 4].map(|id| source.catalog_detail(id)));
    assert!(
        tokio::time::timeout(Duration::from_millis(500), hung)
            .await
            .is_err(),
        "the guest never answers"
    );
    tokio::time::timeout(Duration::from_secs(10), most_at_once(&source, "after"))
        .await
        .expect("every lane was given back");
}

/// Price batches on every lane of theirs leave the lanes of details free.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_detail_never_waits_behind_prices() {
    let files = tempfile::tempdir().unwrap();
    let source = shelf(&files).await;
    most_at_once(&source, "first").await;
    let query = [PurchaseHintOpts::default()];
    let prices = futures::future::join_all([(); 5].map(|()| source.purchase_hints(&query)));
    tokio::select! {
        _ = prices => panic!("no price is ever answered"),
        answered = tokio::time::timeout(
            Duration::from_secs(5),
            most_at_once(&source, "beside"),
        ) => assert_eq!(answered.expect("answered beside the prices"), 1),
    }
}
