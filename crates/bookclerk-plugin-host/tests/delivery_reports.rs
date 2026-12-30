//! What a mail service reports by webhook, from the signed request to the
//! delivery log: a made-up service, a real workerd guest and the host's own
//! signature check, `NOTIFY` binding and library.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_library::notifications::{AccountMailKind, DeliveryState};
use bookclerk_library::{LibraryStore, NotifyQueueLimits, UserRole};
use bookclerk_plugin_abi::notifications::{SentMessage, WholeState};
use bookclerk_plugin_abi::{NotifyReportKind, WebhookRequest};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, PluginGrantStore, PluginSession, SessionServices,
};
use bookclerk_workerd::webhook_request::{verify_webhook_request, WebhookRefusal};
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::json;

/// A notifier whose service signs its reports.
const MANIFEST: &str = r#"
api_version = 3
id = "mailapi"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["notifier"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[notifier]
destinations = ["channel"]
delivery_reports = ["delivered", "delayed", "bounced", "complaint"]

[capabilities.network]
mode = "deny"

[vars]

[[settings]]
key = "report_public_key"
type = "string"

[[webhooks]]
name = "reports"
respond = true

[webhooks.signature]
scheme = "ed25519"
header = "x-mail-signature"
timestamp_header = "x-mail-timestamp"
public_key_setting = "report_public_key"
"#;

/// Reads the service's own report shape, and asks for a report again when it
/// names a message whose `send` has not been recorded yet.
const MODULE: &str = r#"
import { BookclerkEntrypoint, NotifierEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const KINDS = {
  delivered: "delivered",
  deferred: "delayed",
  hard_bounce: "bounced",
  spam: "complaint",
};

export class Notifier extends NotifierEntrypoint {
  async send() {
    return { providerId: "unused" };
  }
}

export default class MailApi extends BookclerkEntrypoint {
  async webhookRequest(request) {
    let events;
    try {
      events = JSON.parse(new TextDecoder().decode(request.body)).events;
      if (!Array.isArray(events) || events.length === 0) throw new Error("no events");
    } catch {
      return new Response(null, { status: 400 });
    }
    const reports = events
      .filter((event) => Object.hasOwn(KINDS, event.type))
      .map((event) => ({
        eventId: String(event.id),
        kind: KINDS[event.type],
        message: String(event.message),
        code: event.code,
        occurredAtMs: event.at,
      }));
    if (reports.length === 0) return new Response(null, { status: 204 });
    try {
      const { unmatched } = await this.env.NOTIFY.report(reports);
      return new Response(null, { status: unmatched.length > 0 ? 503 : 204 });
    } catch (error) {
      return new Response(null, { status: error.code === "invalid_params" ? 400 : 503 });
    }
  }
}
"#;

/// The time of these tests, in Unix seconds.
const NOW: i64 = 1_798_000_000;

/// The service, its key and the guest that reads what it posts.
struct Service {
    /// Signs the reports.
    key: SigningKey,
    /// The guest.
    session: PluginSession,
    /// The guest's manifest row, as the public route reads it.
    row: bookclerk_plugin_manifest::WebhookManifest,
    /// Keeps the install folder.
    _files: tempfile::TempDir,
}

impl Service {
    /// Starts the guest as the deployed instance `instance`, unjailed: the
    /// jail is not what these tests check.
    async fn start(store: &LibraryStore, instance: &str) -> Self {
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        let install = paths.files_dir.join("plugins").join("mailapi");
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
            .find(|found| found.manifest.id == "mailapi")
            .expect("the plugin");
        let mut grants = PluginGrantStore::default();
        grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
        grants.save(&config.paths().files_dir).expect("grants");
        let services = SessionServices {
            webhooks: Some(
                bookclerk_control_plane::PluginInstanceId::parse(instance).expect("instance id"),
            ),
            ..SessionServices::with_event_outbox(store.clone())
        };
        let session = PluginSession::spawn_with(&plugin, &config, json!({}), "team", &[], services)
            .await
            .expect("spawn");
        Self {
            key: SigningKey::from_bytes(&[7; 32]),
            session,
            row: plugin.manifest.webhooks[0].clone(),
            _files: files,
        }
    }

    /// Posts `body` signed at `sent_at`, through the check the public route
    /// makes, and answers the guest's status.
    async fn post(&self, body: &str, sent_at: i64) -> Result<u16, WebhookRefusal> {
        self.post_signed_by(&self.key, body, sent_at).await
    }

    /// [`Self::post`], signed by `key`.
    async fn post_signed_by(
        &self,
        key: &SigningKey,
        body: &str,
        sent_at: i64,
    ) -> Result<u16, WebhookRefusal> {
        let signature = key.sign(format!("{sent_at}{body}").as_bytes());
        let headers = [
            (
                "x-mail-signature".to_string(),
                hex::encode(signature.to_bytes()).into_bytes(),
            ),
            (
                "x-mail-timestamp".to_string(),
                sent_at.to_string().into_bytes(),
            ),
        ];
        let public = hex::encode(self.key.verifying_key().to_bytes());
        let kept = verify_webhook_request(
            &self.row,
            Some(public.as_bytes()),
            &headers,
            body.as_bytes(),
            NOW * 1_000,
        )?;
        let answer = self
            .session
            .respond_webhook(WebhookRequest {
                name: "reports".into(),
                headers: kept,
                body: body.as_bytes().to_vec(),
                ..WebhookRequest::default()
            })
            .await
            .expect("the guest answers");
        Ok(answer.status)
    }
}

/// One event about `message`.
fn event(id: &str, kind: &str, message: &str) -> String {
    json!({ "events": [{ "id": id, "type": kind, "message": message, "code": "5.1.1" }] })
        .to_string()
}

/// A library with one user, and its user's id.
async fn library() -> (LibraryStore, i64) {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("memory store");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("host schema");
    let store = LibraryStore::from_connection(db);
    let user = store
        .create_user(UserRole::Member, Some("Kim"), None)
        .await
        .expect("user")
        .id;
    (store, user)
}

/// Records that `instance` sent an account mail the service calls `provider_id`.
async fn sent(store: &LibraryStore, user: i64, instance: &str, provider_id: &str) -> String {
    let limits = NotifyQueueLimits {
        max_pending: 100,
        max_attempts: 3,
    };
    let mail = store
        .queue_account_mail(
            AccountMailKind::Test,
            user,
            "kim@example.com",
            instance,
            limits,
        )
        .await
        .expect("queued");
    let answer = SentMessage {
        provider_id: Some(provider_id.into()),
        ..SentMessage::whole(WholeState::Accepted)
    };
    store
        .record_account_mail_sent(&mail, &answer, None)
        .await
        .expect("recorded");
    mail
}

/// The last report the log holds for `mail`.
async fn reported(store: &LibraryStore, mail: &str) -> Option<NotifyReportKind> {
    let mail = store.account_mail(mail).await.unwrap().expect("the mail");
    assert_eq!(mail.state, DeliveryState::Accepted);
    mail.report.map(|report| report.kind)
}

/// Every way a service's webhook can go wrong leaves the log as it was, and
/// each true report lands once on its own message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_services_signed_reports_reach_only_its_own_messages_once() {
    let (store, user) = library().await;
    let ours = bookclerk_control_plane::PluginInstanceId::mint();
    let theirs = bookclerk_control_plane::PluginInstanceId::mint();
    let service = Service::start(&store, ours.as_str()).await;
    let mail = sent(&store, user, ours.as_str(), "msg-1").await;
    let other = sent(&store, user, theirs.as_str(), "msg-2").await;

    // Forged, stale and unsigned requests stop at the host's check.
    let bounce = event("ev-1", "hard_bounce", "msg-1");
    let forger = SigningKey::from_bytes(&[9; 32]);
    let refused = service.post_signed_by(&forger, &bounce, NOW).await;
    assert_eq!(refused, Err(WebhookRefusal::BadSignature));
    let stale = service.post(&bounce, NOW - 86_400).await;
    assert_eq!(stale, Err(WebhookRefusal::BadSignature));
    assert_eq!(reported(&store, &mail).await, None);

    // Signed bodies the guest or the host cannot read change nothing.
    let long_id = "x".repeat(2_000);
    for body in [
        "not json",
        r#"{"events":[]}"#,
        &event(&long_id, "delivered", "msg-1"),
    ] {
        assert_eq!(service.post(body, NOW).await, Ok(400), "{body}");
    }
    let unknown = event("ev-0", "opened", "msg-1");
    assert_eq!(service.post(&unknown, NOW).await, Ok(204));
    assert_eq!(reported(&store, &mail).await, None);

    // Another instance's message is not found, so the service tries again.
    let stolen = event("ev-2", "spam", "msg-2");
    assert_eq!(service.post(&stolen, NOW).await, Ok(503));
    assert_eq!(reported(&store, &other).await, None);

    // The bounce lands; its replay and the older news that arrives after it
    // change nothing; worse news does.
    for (id, kind, expected) in [
        ("ev-1", "hard_bounce", NotifyReportKind::Bounced),
        ("ev-1", "hard_bounce", NotifyReportKind::Bounced),
        ("ev-3", "deferred", NotifyReportKind::Bounced),
        ("ev-4", "delivered", NotifyReportKind::Bounced),
        ("ev-5", "spam", NotifyReportKind::Complaint),
    ] {
        let body = event(id, kind, "msg-1");
        assert_eq!(service.post(&body, NOW).await, Ok(204), "{id}");
        assert_eq!(reported(&store, &mail).await, Some(expected), "{id}");
    }

    // A report that outran the answer of its `send` lands on the next try.
    let early = event("ev-6", "delivered", "msg-3");
    assert_eq!(service.post(&early, NOW).await, Ok(503));
    let late = sent(&store, user, ours.as_str(), "msg-3").await;
    assert_eq!(service.post(&early, NOW).await, Ok(204));
    assert_eq!(
        reported(&store, &late).await,
        Some(NotifyReportKind::Delivered)
    );
}
