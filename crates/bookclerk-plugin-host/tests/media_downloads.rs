//! Downloads of one media downloader run side by side, through a real
//! workerd guest.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::time::Duration;

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_host::{consent_request, discover_plugins, PluginGrantStore, PluginSession};
use bookclerk_plugin_sdk::MediaDownloadParams;

/// A plugin with a media downloader and no network.
const MANIFEST: &str = r#"
api_version = 3
id = "downloader"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["mediaDownload"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[capabilities.network]
mode = "deny"

[vars]
"#;

/// A URL that ends in `/hang` never finishes; any other fails at once.
const MODULE: &str = r#"
import { BookclerkEntrypoint, MediaDownloadEntrypoint } from "@bookclerk/plugin-sdk/workerd";

export class MediaDownload extends MediaDownloadEntrypoint {
  async downloadMedia({ urls }) {
    if (urls[0].endsWith("/hang")) await new Promise((done) => setTimeout(done, 600_000));
    return urls.map((url) => ({ url, stored: false, error: "HTTP 404", status: 404 }));
  }
}

export default class Downloader extends BookclerkEntrypoint {}
"#;

/// Starts the plugin unjailed: the jail is not what these tests check.
async fn spawn(files: &tempfile::TempDir) -> PluginSession {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("downloader");
    std::fs::create_dir_all(install.join("modules")).expect("install dir");
    std::fs::write(install.join("plugin.toml"), MANIFEST).expect("plugin.toml");
    std::fs::write(install.join("modules/index.js"), MODULE).expect("index.js");
    let mut config = Config {
        paths: Some(paths),
        ..Config::default()
    };
    config.plugins.isolation = Isolation::Off;
    let plugin = discover_plugins(&config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == "downloader")
        .expect("the plugin");
    let mut grants = PluginGrantStore::default();
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants.save(&config.paths().files_dir).expect("grants");
    PluginSession::spawn_for_account(&plugin, &config, serde_json::json!({}), "team")
        .await
        .expect("spawn")
}

/// Asks the guest for `url` into a sink nothing is put into; answers the
/// status the guest gave.
async fn download(session: &PluginSession, url: &str) -> Option<u16> {
    let params = MediaDownloadParams {
        urls: vec![url.to_owned()],
        max_bytes: 64,
        ..MediaDownloadParams::default()
    };
    session
        .media_download(move |fetcher| async move {
            fetcher.download_media(params, Box::new(NoSink)).await
        })
        .await
        .expect("download")[0]
        .status
}

/// A sink that refuses everything.
struct NoSink;

#[async_trait::async_trait(?Send)]
impl bookclerk_plugin_sdk::Destination for NoSink {
    async fn head(
        &self,
        _key: &str,
    ) -> Result<Option<bookclerk_plugin_sdk::ObjectMetadata>, bookclerk_plugin_sdk::PluginError>
    {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("head"))
    }

    async fn list(
        &self,
        _options: bookclerk_plugin_sdk::ListOptions,
    ) -> Result<bookclerk_plugin_sdk::ListPage, bookclerk_plugin_sdk::PluginError> {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("list"))
    }

    async fn get(
        &self,
        _key: &str,
        _range: Option<bookclerk_plugin_sdk::ByteRange>,
    ) -> Result<bookclerk_plugin_sdk::ReadResult, bookclerk_plugin_sdk::PluginError> {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("get"))
    }

    async fn put(
        &self,
        _key: &str,
        _body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        _options: bookclerk_plugin_sdk::WriteOptions,
    ) -> Result<bookclerk_plugin_sdk::PutResult, bookclerk_plugin_sdk::PluginError> {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("put"))
    }

    async fn copy(
        &self,
        _from: &str,
        _to: &str,
    ) -> Result<bookclerk_plugin_sdk::CopyResult, bookclerk_plugin_sdk::PluginError> {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("copy"))
    }

    async fn delete(&self, _key: &str) -> Result<(), bookclerk_plugin_sdk::PluginError> {
        Err(bookclerk_plugin_sdk::PluginError::unsupported("delete"))
    }
}

/// A download that is still arriving, the one that opened the guest
/// included, never holds back another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_never_waits_for_another() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = std::sync::Arc::new(spawn(&files).await);

    // The first call opens the guest, then hangs.
    let hanging: Vec<_> = (0..2)
        .map(|_| {
            let session = std::sync::Arc::clone(&session);
            bookclerk_config::task::spawn(async move {
                download(&session, "https://a.example/hang").await
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let status = tokio::time::timeout(
        Duration::from_secs(30),
        download(&session, "https://a.example/end"),
    )
    .await
    .expect("the second download does not wait for the first");
    assert_eq!(status, Some(404));
    for call in &hanging {
        assert!(!call.is_finished(), "the first downloads are still running");
        call.abort();
    }
}
