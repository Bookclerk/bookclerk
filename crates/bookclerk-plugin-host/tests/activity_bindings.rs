//! `env.ACTIVITY` and `env.PATRONS` through a real workerd guest: a small
//! chat bot that links its users to patrons and wishes for books as them.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_library::models::UserRole;
use bookclerk_library::LibraryStore;
use bookclerk_plugin_abi::{ActivityChange, ActivityEdit, BookRef, WebhookRequest, WishAdd};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, refuse_scopes, PluginGrantStore, PluginSession,
    SessionServices,
};
use serde_json::{json, Value};

/// A bot that is asked things over an answered webhook.
const MANIFEST: &str = r#"
api_version = 3
id = "chatbot"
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

[bindings.activity.wishlist]
access = ["read", "write"]
reason = "Answers /wishlist and /wish."

[bindings.activity.wishlist.identity]
reason = "Shows a user their own wishes."

[bindings.activity.ratings]
access = ["write"]
reason = "Answers /rate."

[bindings.patrons]
access = ["read", "write"]
reason = "Links chat users to patrons."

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

/// Runs one command for a chat user, and answers what came of it.
const MODULE: &str = r#"
import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const COMMANDS = {
  async parts(env) {
    return {
      activity: Object.keys(env.ACTIVITY ?? {}).sort(),
      wishlist: Object.keys(env.ACTIVITY?.wishlist ?? {}).sort(),
      patrons: Boolean(env.PATRONS),
    };
  },
  async patrons(env) {
    return (await env.PATRONS.list()).patrons.map((patron) => patron.name);
  },
  async wish(env, { user, asin, title }) {
    const patronId = await env.PATRONS.linked(user);
    if (!patronId) {
      const link = await env.PATRONS.linkUrl({ externalId: user, label: `@${user}` });
      return { link: link.url };
    }
    return { outcome: await env.ACTIVITY.wishlist.add({ patronId, book: { asin }, title }) };
  },
  async wishes(env, { user }) {
    const patronId = user && (await env.PATRONS.linked(user));
    const page = await env.ACTIVITY.wishlist.list(patronId ? { patronId } : {});
    return page.entries.map(({ title, patronId }) => ({ title, patronId }));
  },
  async rate(env, { user, asin, stars }) {
    const patronId = await env.PATRONS.linked(user);
    return env.ACTIVITY.ratings.save({ patronId, book: { asin }, overall: stars });
  },
  async unlink(env, { user }) {
    await env.PATRONS.unlink(user);
    return (await env.PATRONS.linked(user)) ?? null;
  },
};

export default class ChatBot extends BookclerkEntrypoint {
  async webhookRequest(request) {
    const { command, ...options } = JSON.parse(new TextDecoder().decode(request.body));
    try {
      return Response.json({ ok: await COMMANDS[command](this.env, options) });
    } catch (err) {
      return Response.json({ code: err.code, message: err.message });
    }
  }
}
"#;

/// An in-memory library with one patron, Riley, and their id.
async fn library() -> (LibraryStore, i64) {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    let riley = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .expect("patron");
    (store, riley.id)
}

/// Starts the bot over `library` without the scopes in `refused`, unjailed:
/// the jail is not what these tests check.
async fn spawn(
    files: &tempfile::TempDir,
    library: &LibraryStore,
    refused: &[&str],
) -> PluginSession {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("chatbot");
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
        .find(|found| found.manifest.id == "chatbot")
        .expect("the plugin");
    let request = consent_request(&plugin.manifest, plugin.plugin_key());
    let refused = refused.iter().map(|s| s.parse().expect("scope")).collect();
    let mut grants = PluginGrantStore::default();
    grants.upsert(refuse_scopes(request.clone(), &request, &refused).expect("optional"));
    grants.save(&config.paths().files_dir).expect("grants");
    let services = SessionServices {
        event_outbox: Some(library.clone()),
        ..SessionServices::default()
    };
    PluginSession::spawn_with(&plugin, &config, json!({}), "team", &[], services)
        .await
        .expect("spawn")
}

/// Runs `command` in the guest.
async fn ask(session: &PluginSession, command: Value) -> Value {
    let answer = session
        .respond_webhook(WebhookRequest {
            name: "commands".into(),
            body: command.to_string().into_bytes(),
            ..WebhookRequest::default()
        })
        .await
        .expect("answer");
    serde_json::from_slice(&answer.body).expect("json")
}

/// The whole way of a `/wish` typed by someone the library does not know:
/// a link address, their confirmation, then the wish, for them alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_user_links_themselves_and_wishes_for_a_book() {
    let (library, riley) = library().await;
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &library, &[]).await;
    bookclerk_plugin_host::set_web_app_origin(Some("https://books.example.net"));

    assert_eq!(
        ask(&session, json!({ "command": "patrons" })).await,
        json!({ "ok": ["Riley"] })
    );
    let wish = json!({
        "command": "wish",
        "user": "42",
        "asin": "B0WISHED01",
        "title": "The Tide Clock",
    });
    let answer = ask(&session, wish.clone()).await;
    let url = answer["ok"]["link"].as_str().expect("a link");
    let token = url
        .strip_prefix("https://books.example.net/connected-services/approve#")
        .expect("the web app's page");
    let token = bookclerk_library::PatronLinkToken::parse(token).expect("a token");
    assert!(library.confirm_patron_link(&token, riley).await.unwrap());

    assert_eq!(
        ask(&session, wish.clone()).await,
        json!({ "ok": { "outcome": "saved" } })
    );
    assert_eq!(
        ask(&session, wish).await,
        json!({ "ok": { "outcome": "unchanged" } })
    );
    assert_eq!(
        ask(&session, json!({ "command": "wishes", "user": "42" })).await,
        json!({ "ok": [{ "title": "The Tide Clock", "patronId": riley.to_string() }] })
    );
    let changes = library.plugin_changes_for(riley, 10).await.unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].title, "The Tide Clock");

    // A book nobody has is no book to rate.
    let refused = ask(
        &session,
        json!({ "command": "rate", "user": "42", "asin": "B0UNKNOWN1", "stars": 4 }),
    )
    .await;
    assert_eq!(refused["code"], "not_found");

    assert_eq!(
        ask(&session, json!({ "command": "unlink", "user": "42" })).await,
        json!({ "ok": null })
    );
    assert!(library.patron_links_of(riley, 10).await.unwrap().is_empty());
}

/// The guest holds only what was approved, and the host refuses the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_scope_takes_its_methods_and_its_names_away() {
    let (library, riley) = library().await;
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(
        &files,
        &library,
        &["activity.wishlist.identity:read", "activity.ratings:write"],
    )
    .await;
    let parts = ask(&session, json!({ "command": "parts" })).await;
    assert_eq!(parts["ok"]["activity"], json!(["wishlist"]));
    assert_eq!(parts["ok"]["patrons"], json!(true));

    // A wish someone made is seen, but not whose it is.
    library
        .change_patron_activity(
            "local:other",
            &ActivityEdit {
                patron_id: riley.to_string(),
                change: ActivityChange::AddWish(WishAdd {
                    book: BookRef {
                        asin: Some("B0WISHED01".into()),
                        ..BookRef::default()
                    },
                    title: Some("The Tide Clock".into()),
                    authors: None,
                }),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        ask(&session, json!({ "command": "wishes" })).await,
        json!({ "ok": [{ "title": "The Tide Clock" }] })
    );
}
