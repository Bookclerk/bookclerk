//! Notifier calls the daemon's routes and send job make, driven through
//! running workerd notifiers on the host's [`ExternalIntegration`] (the
//! object the routes and the `notify_send` job hold).
//!
//! - **Personal address** (`POST /api/me/notifications/destinations`): the
//!   webhook notifier, as shipped, normalises the address and suggests its
//!   label in `validateDestination`, and its answer passes the host's check
//!   against the manifest's declared address fields, which is what the
//!   route stores. An address it refuses comes back `invalid_params`, which
//!   the route answers 400.
//! - **Stalls**: a fixture notifier (`fixtures/notifier-stall`) never
//!   answers `send` or `validateDestination`. The host cuts each off at its
//!   limit (6 s to validate, 30 s to send) with `unavailable`, the send job
//!   classifies that answer as a retry rather than a failure, and the
//!   session answers its next call, so one stalled call holds nothing.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_integrations::Integration;
use bookclerk_plugin_abi::notifications::{
    check_address_against_fields, classify_send_reply, parse_address_document, AddressFieldRule,
    SendOutcome,
};
use bookclerk_plugin_abi::PluginErrorCode;
use bookclerk_plugin_host::{
    consent_request, discover_plugins, prepared_open_from_resolved, DiscoveredPlugin,
    ExternalIntegration, PluginGrantStore, SessionServices,
};
use bookclerk_plugin_sdk::{
    ExtensibleConfig, NotificationMessage, NotifyDestination, NotifyDestinationKind,
    NotifySendParams, NotifyValidateParams,
};
use serde_json::json;

/// The host's limit on `validateDestination`
/// (`NOTIFY_VALIDATE_TIMEOUT` in `bookclerk-plugin-host`).
const VALIDATE_LIMIT: Duration = Duration::from_secs(6);

/// The host's limit on `send` (`NOTIFY_SEND_TIMEOUT`).
const SEND_LIMIT: Duration = Duration::from_secs(30);

/// How far past a limit the host may answer: scheduling slack on a busy
/// runner, still far short of the fixture's ten-minute stall.
const SLACK: Duration = Duration::from_secs(20);

/// A Standard Webhooks signing secret (24 zero bytes in base64).
const SECRET: &str = "whsec_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// One install holding one plugin, with its manifest's request approved.
struct Install {
    /// Keeps the files directory alive.
    _files: tempfile::TempDir,
    /// The host configuration.
    config: Config,
    /// The plugin's id in `plugin.toml`.
    id: &'static str,
}

impl Install {
    /// Installs the plugin in `source` (its `plugin.toml` and `modules/`)
    /// under `id` and approves what its manifest asks for.
    fn new(source: &Path, id: &'static str) -> Self {
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        let root = paths.files_dir.join("plugins").join(id);
        std::fs::create_dir_all(root.join("modules")).expect("install dir");
        std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
        for entry in std::fs::read_dir(source.join("modules")).expect("modules") {
            let path = entry.expect("module").path();
            std::fs::copy(&path, root.join("modules").join(path.file_name().unwrap()))
                .expect("module copy");
        }
        let mut config = Config {
            paths: Some(paths),
            ..Default::default()
        };
        config.plugins.isolation = Isolation::Required;
        let install = Self {
            _files: files,
            config,
            id,
        };
        let plugin = install.plugin();
        let mut grants = PluginGrantStore::default();
        grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
        grants
            .save(&install.config.paths().files_dir)
            .expect("write plugin-grants.json");
        install
    }

    /// The installed plugin.
    fn plugin(&self) -> DiscoveredPlugin {
        discover_plugins(&self.config)
            .expect("discover")
            .into_iter()
            .find(|found| found.manifest.id == self.id)
            .expect("plugin discovered")
    }

    /// Spawns the plugin as a deployed integration with empty settings.
    async fn spawn(&self) -> ExternalIntegration {
        let empty = || ExtensibleConfig::json(&json!({}));
        tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            ExternalIntegration::spawn_prepared(
                &self.plugin(),
                &self.config,
                SessionServices::default(),
                prepared_open_from_resolved(empty(), empty(), 0),
                false,
            ),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .unwrap_or_else(|err| panic!("spawn through the workerd front door failed: {err}"))
    }

    /// The address fields the manifest declares, as the route checks them.
    fn address_rules(&self) -> Vec<AddressFieldRule> {
        self.plugin()
            .manifest
            .notifier
            .as_ref()
            .expect("a notifier manifest")
            .address_fields
            .iter()
            .map(|f| AddressFieldRule {
                key: f.key.clone(),
                required: f.required,
            })
            .collect()
    }
}

/// The shipped webhook notifier's source directory.
fn webhook_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bookclerk-plugins/optional/notifier-webhook")
}

/// The shipped Discord webhook notifier's source directory.
fn discord_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/notifier-discord-webhook")
}

/// The stalling fixture's source directory.
fn stall_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/notifier-stall")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_personal_address_is_stored_as_the_running_notifier_normalised_it() {
    let install = Install::new(&webhook_source(), "webhook");
    let notifier = install.spawn().await;
    assert!(notifier.supports_notifier());
    let validate = |address_json: String| async {
        tokio::time::timeout(
            ng_harness::RPC_TIMEOUT,
            notifier.notify_validate_destination(NotifyValidateParams { address_json }),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("validateDestination timed out"))
        .expect("the notifier answers")
    };

    // The patron's address, with stray spaces the notifier trims.
    let sent = json!({
        "url": "  https://hooks.example.com/bookclerk  ",
        "secret": format!(" {SECRET} "),
    })
    .to_string();
    let validated = validate(sent).await.expect("a good address is accepted");
    // What the route stores: the notifier's normalised address, checked
    // against the declared fields, and its suggested label.
    let stored = parse_address_document(&validated.address_json).expect("an address document");
    check_address_against_fields(&stored, &install.address_rules())
        .expect("the answer fits the declared fields");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored.to_json()).unwrap(),
        json!({ "url": "https://hooks.example.com/bookclerk", "secret": SECRET }),
    );
    assert_eq!(validated.label.as_deref(), Some("hooks.example.com"));

    // An address the notifier refuses is `invalid_params` (the route's 400).
    let refused = validate(json!({ "url": "https://hooks.example.com/" }).to_string())
        .await
        .expect_err("an address without a secret is refused");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
}

/// An instance with no channel link serves patrons' own webhooks: it is
/// ready, takes their address, and refuses a channel send for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_discord_notifier_takes_a_patrons_webhook_without_a_channel_of_its_own() {
    let install = Install::new(&discord_source(), "discord_webhook");
    let notifier = install.spawn().await;
    assert!(notifier.supports_notifier());
    let health = tokio::time::timeout(ng_harness::RPC_TIMEOUT, notifier.health())
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("health timed out"))
        .expect("health");
    assert!(health.ok, "{:?}", health.detail);

    let validated = tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        notifier.notify_validate_destination(NotifyValidateParams {
            address_json: json!({
                "webhook_url":
                    " https://discord.com/api/webhooks/100000000000000001/not-a-real-webhook-token ",
            })
            .to_string(),
        }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("validateDestination timed out"))
    .expect("the notifier answers")
    .expect("a webhook link is accepted");
    let stored = parse_address_document(&validated.address_json).expect("an address document");
    check_address_against_fields(&stored, &install.address_rules())
        .expect("the answer fits the declared fields");
    let label = validated.label.expect("a label");
    assert!(
        label.contains("0001") && !label.contains("token"),
        "{label}"
    );

    let reply = tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        notifier.notify_send(NotifySendParams {
            recipients: Vec::new(),
            message: NotificationMessage {
                notification_id: "n-1".into(),
                notification_type: "test".into(),
                title: "Test message".into(),
                text: "Hello from the library.".into(),
                ..Default::default()
            },
            destination: NotifyDestination {
                kind: NotifyDestinationKind::Channel,
                destination_id: "c1".into(),
                address_json: String::new(),
            },
            theme: Default::default(),
        }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("send timed out"))
    .expect("the session answers");
    assert!(
        matches!(classify_send_reply(&reply), SendOutcome::Failed { .. }),
        "a channel without a link is not retried: {reply:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_notifier_is_cut_off_and_its_send_retried() {
    let install = Install::new(&stall_source(), "stall");
    let notifier = install.spawn().await;

    // validateDestination: cut off at its limit with `unavailable` (the
    // route's 502), not left holding the patron's request.
    let started = Instant::now();
    let answer = tokio::time::timeout(
        VALIDATE_LIMIT + SLACK,
        notifier.notify_validate_destination(NotifyValidateParams {
            address_json: json!({ "url": "https://example.com/" }).to_string(),
        }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("the host never cut validateDestination off"))
    .expect("the session answers");
    let refused = answer.expect_err("a stalled check is not an answer");
    assert_eq!(refused.code, PluginErrorCode::Unavailable);
    assert!(
        started.elapsed() >= VALIDATE_LIMIT,
        "cut off at the limit, not before: {:?}",
        started.elapsed()
    );

    // send: cut off at its limit with `unavailable`, which the send job
    // retries rather than failing the delivery or holding the job.
    let started = Instant::now();
    let reply = tokio::time::timeout(
        SEND_LIMIT + SLACK,
        notifier.notify_send(NotifySendParams {
            recipients: Vec::new(),
            message: NotificationMessage {
                notification_id: "n-1".into(),
                notification_type: "test".into(),
                title: "Test message".into(),
                text: "Hello from the library.".into(),
                ..Default::default()
            },
            destination: NotifyDestination {
                kind: NotifyDestinationKind::Channel,
                destination_id: "c1".into(),
                address_json: String::new(),
            },
            theme: Default::default(),
        }),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("the host never cut send off"))
    .expect("the session answers");
    assert!(
        started.elapsed() >= SEND_LIMIT,
        "cut off at the limit, not before: {:?}",
        started.elapsed()
    );
    assert_eq!(
        reply
            .as_ref()
            .expect_err("a stalled send is not delivered")
            .code,
        PluginErrorCode::Unavailable
    );
    assert!(
        matches!(classify_send_reply(&reply), SendOutcome::Retry { .. }),
        "the send job retries a stalled send"
    );

    // The session is free again: the next call answers at once.
    let health = tokio::time::timeout(ng_harness::RPC_TIMEOUT, notifier.health())
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("health waited behind a stalled call"))
        .expect("health");
    assert!(health.ok, "{:?}", health.detail);
}
