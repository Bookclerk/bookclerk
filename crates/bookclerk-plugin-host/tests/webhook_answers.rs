//! Webhook requests a guest answers itself, through a real workerd guest.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_abi::{ScheduledController, WebhookDelivered, WebhookRequest};
use bookclerk_plugin_host::{consent_request, discover_plugins, PluginGrantStore, PluginSession};

/// A plugin with one answered webhook.
const MANIFEST: &str = r#"
api_version = 3
id = "answerer"
version = "0.1.0"
runtime = "workerd"

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[triggers]
crons = ["0 0 1 1 *"]

[capabilities.network]
mode = "deny"

[vars]

[[settings]]
key = "sender_public_key"
type = "string"

[[webhooks]]
name = "commands"
respond = true

[webhooks.signature]
scheme = "ed25519"
header = "x-signature"
public_key_setting = "sender_public_key"
"#;

/// Its wake handler is slow, and its answer to `hang` never comes.
const MODULE: &str = r#"
import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export default class Answerer extends BookclerkEntrypoint {
  async webhookDelivered({ waiting }) {
    await wait(waiting);
  }

  async scheduled(fire) {
    if (fire.scheduledTime === 0) await wait(600_000);
  }

  async webhookRequest(request) {
    const text = new TextDecoder().decode(request.body);
    if (text === "hang") await wait(600_000);
    return Response.json({ echo: text });
  }
}
"#;

/// Starts the plugin with every binding it asks for except `withheld`,
/// unjailed: the jail is not what these tests check.
async fn spawn(
    files: &tempfile::TempDir,
    withheld: &[&str],
) -> bookclerk_plugin_host::Result<PluginSession> {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("answerer");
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
        .find(|found| found.manifest.id == "answerer")
        .expect("the plugin");
    let mut grants = PluginGrantStore::default();
    let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
    let asked = grant.bindings.len();
    grant.bindings.retain(|b| !withheld.contains(&b.as_str()));
    assert_eq!(grant.bindings.len() + withheld.len(), asked);
    grants.upsert(grant);
    grants.save(&config.paths().files_dir).expect("grants");
    PluginSession::spawn_for_account(&plugin, &config, serde_json::json!({}), "team").await
}

/// A request whose body is `body`.
fn request(body: &str) -> WebhookRequest {
    WebhookRequest {
        name: "commands".into(),
        body: body.as_bytes().to_vec(),
        ..WebhookRequest::default()
    }
}

/// A busy guest still answers in time, and an answer nobody waits for any
/// more holds nothing back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_run_beside_the_queue_and_end_with_the_sender() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &[]).await.expect("spawn");
    let wake = |waiting| WebhookDelivered {
        name: "commands".into(),
        waiting,
    };

    // The first request opens the guest.
    let answer = session.respond_webhook(request("first")).await.unwrap();
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body, br#"{"echo":"first"}"#);

    // While a queued call runs for 5 s, a request is answered at once.
    let started = Instant::now();
    let (busy, ()) = tokio::join!(session.deliver_webhook_wake(wake(5_000)), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let answer = session.respond_webhook(request("beside")).await.unwrap();
        assert_eq!(answer.body, br#"{"echo":"beside"}"#);
        assert!(started.elapsed() < Duration::from_secs(4));
    });
    busy.unwrap();
    assert!(started.elapsed() >= Duration::from_secs(4));

    // The sender gives up on a handler that never returns; the queue and
    // later requests go on.
    let gone = tokio::time::timeout(
        Duration::from_millis(500),
        session.respond_webhook(request("hang")),
    )
    .await;
    assert!(gone.is_err(), "the handler never answers");
    tokio::time::timeout(Duration::from_secs(10), async {
        session.deliver_webhook_wake(wake(0)).await.unwrap();
        session.respond_webhook(request("after")).await.unwrap();
    })
    .await
    .expect("nothing waits behind the abandoned answer");
}

/// A cron fire that works for minutes holds no other call back, and ends
/// when its fence is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_fire_runs_beside_the_queue() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &[]).await.expect("spawn");
    let fire = |scheduled_time| ScheduledController {
        cron: "0 0 1 1 *".into(),
        scheduled_time,
        fire_id: format!("fire-{scheduled_time}"),
        ..ScheduledController::default()
    };
    let lost = Arc::new(AtomicBool::new(false));
    let (long, ()) = tokio::time::timeout(Duration::from_secs(60), async {
        tokio::join!(session.run_scheduled(fire(0), Arc::clone(&lost)), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let wake = WebhookDelivered {
                name: "commands".into(),
                waiting: 0,
            };
            session.deliver_webhook_wake(wake).await.unwrap();
            session
                .run_scheduled(fire(60_000), Arc::default())
                .await
                .unwrap();
            lost.store(true, Ordering::SeqCst);
        })
    })
    .await
    .expect("nothing waits behind the long fire");
    let err = long.expect_err("its fence was lost");
    assert!(err.to_string().contains("fence lost"), "{err}");
}

/// A webhook's URL outlives the grant that made it, but a guest whose grant
/// lost all its webhooks does not start, so nothing reaches it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_with_no_webhook_approved_does_not_start() {
    let files = tempfile::tempdir().expect("tempdir");
    let err = spawn(&files, &["webhook:commands"])
        .await
        .err()
        .expect("refused");
    assert!(
        err.to_string().contains("approves none of its webhooks"),
        "{err}"
    );
}

/// Answering speaks for the library to an outside service, so it is
/// approved for each webhook by name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_webhook_nobody_approved_answering_is_not_handed_over() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &["webhook_respond:commands"])
        .await
        .expect("spawn");
    let err = session
        .respond_webhook(request("first"))
        .await
        .expect_err("refused");
    assert!(
        err.to_string().contains("answer webhook `commands`"),
        "{err}"
    );
}
