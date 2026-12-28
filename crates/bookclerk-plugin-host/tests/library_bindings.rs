//! `env.LIBRARY` and `env.DISCOVER` through a real workerd guest: a small
//! chat bot that looks books up and asks for a download.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_library::models::UserRole;
use bookclerk_library::{
    FileOwner, FileRole, LibraryStore, NewBook, NewCopyTranscript, NewFilePrint, NewFileTranscript,
    NewVector, UnprintedFile, VectorSpace, WorkScope, VECTOR_KIND_TRANSCRIPT,
};
use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    BookPage, DownloadAskOutcome, PluginError, ShelfInfo, ShelfList, StoreBook, StoreBookPage,
    WebhookRequest,
};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, refuse_scopes, set_library_services, LibraryServices,
    PluginDownload, PluginGrantStore, PluginSession, SessionServices,
};
use bookclerk_transcript::plan::Mode;
use serde_json::{json, Value};

/// A bot that is asked things over an answered webhook.
const MANIFEST: &str = r#"
api_version = 3
id = "bookbot"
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

[bindings.library.books]
access = ["read"]
reason = "Answers /book."

[bindings.library.downloads]
access = ["read", "write"]
reason = "Answers /get."

[bindings.library.holdings]
access = ["read"]
reason = "Answers /who."

[bindings.library.holdings.identity]
reason = "Names who has a book."

[bindings.library.fingerprints]
access = ["read"]
reason = "Answers /sound."

[bindings.library.listings]
access = ["read"]
reason = "Answers /said."

[bindings.library.vectors]
access = ["read"]
reason = "Answers /means."

[bindings.discover.search]
access = ["read"]
reason = "Answers /find."

[bindings.discover.shelves]
access = ["read"]
reason = "Answers /next."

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

/// Runs one command and answers what came of it.
const MODULE: &str = r#"
import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const COMMANDS = {
  async parts(env) {
    return [Object.keys(env.LIBRARY ?? {}).sort(), Object.keys(env.DISCOVER ?? {}).sort()];
  },
  async walk(env) {
    const titles = [];
    let cursor;
    do {
      const page = await env.LIBRARY.books.search({ limit: 1, cursor });
      titles.push(...page.books.map((book) => book.title));
      cursor = page.cursor;
    } while (cursor);
    return titles;
  },
  async book(env, { asin, forPatron }) {
    const book = await env.LIBRARY.books.get({ book: { asin }, forPatron });
    return { title: book.title, held: book.held, asin: book.editions[0].asin };
  },
  async authors(env) {
    // Two people can share a name.
    const { names } = await env.LIBRARY.books.names({ kind: "author" });
    return [...new Set(names.map(({ name }) => name))];
  },
  async download(env, { asin }) {
    return env.LIBRARY.downloads.request({ book: { asin } });
  },
  async downloads(env) {
    return (await env.LIBRARY.downloads.list()).downloads.length;
  },
  async who(env) {
    const page = await env.LIBRARY.holdings.list();
    return page.holdings.map(({ patronId }) => patronId ?? null);
  },
  async sound(env) {
    const { copies } = await env.LIBRARY.fingerprints.list();
    const [{ digest }] = copies[0].files;
    const { bytes, size } = await env.LIBRARY.fingerprints.get({ digest });
    const rest = await env.LIBRARY.fingerprints.get({ digest, offset: 5 });
    return { digest, size, bytes: [...bytes], rest: [...rest.bytes] };
  },
  async said(env) {
    const titles = [];
    let cursor;
    do {
      const page = await env.LIBRARY.listings.list({ limit: 1, cursor });
      titles.push(...page.listings.map(({ title, authors }) => [title, ...authors]));
      cursor = page.cursor;
    } while (cursor);
    return titles.sort();
  },
  async means(env) {
    const { vectors } = await env.LIBRARY.vectors.list();
    return vectors.map(({ files, model, sampled, vector }) => [
      files.length,
      model,
      sampled,
      [...new Float32Array(vector.slice().buffer)],
    ]);
  },
  async find(env, { query }) {
    return (await env.DISCOVER.search({ query })).books.map((book) => book.title);
  },
  async next(env, { patronId }) {
    const [shelf] = await env.DISCOVER.shelves.list(patronId);
    const page = await env.DISCOVER.shelves.get({ patronId, shelfId: shelf.shelfId });
    return { shelf: shelf.title, books: page.books.map((book) => book.title) };
  },
};

export default class BookBot extends BookclerkEntrypoint {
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

/// The running host: every book it answers is called what it was asked.
struct EchoHost;

impl EchoHost {
    /// A page with one book.
    fn page(title: &str) -> StoreBookPage {
        StoreBookPage {
            books: vec![StoreBook {
                title: title.to_owned(),
                ..StoreBook::default()
            }],
            cursor: None,
        }
    }
}

#[async_trait]
impl LibraryServices for EchoHost {
    async fn find_books(
        &self,
        _library: &LibraryStore,
        _query: &str,
        _scope: Option<WorkScope>,
        _page: CheckedPage<'_>,
    ) -> Result<BookPage, PluginError> {
        Ok(BookPage::default())
    }

    async fn request_download(
        &self,
        _library: &LibraryStore,
        ask: PluginDownload,
    ) -> Result<DownloadAskOutcome, PluginError> {
        assert!(ask.plugin_key.contains("bookbot"), "{}", ask.plugin_key);
        Ok(DownloadAskOutcome::Queued)
    }

    async fn search_stores(
        &self,
        _library: &LibraryStore,
        query: &str,
        _scope: Option<WorkScope>,
        _page: CheckedPage<'_>,
    ) -> Result<StoreBookPage, PluginError> {
        Ok(Self::page(query))
    }

    async fn shelves(
        &self,
        _library: &LibraryStore,
        _patron: i64,
        _scope: Option<WorkScope>,
    ) -> Result<ShelfList, PluginError> {
        Ok(ShelfList {
            shelves: vec![ShelfInfo {
                shelf_id: "author:ann".into(),
                title: "More from Ann".into(),
                books: 1,
            }],
        })
    }

    async fn shelf(
        &self,
        _library: &LibraryStore,
        _patron: i64,
        _scope: Option<WorkScope>,
        shelf_id: &str,
        _page: CheckedPage<'_>,
    ) -> Result<StoreBookPage, PluginError> {
        Ok(Self::page(shelf_id))
    }
}

/// An in-memory library with two books on one account, and a patron's id.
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
    let identity = store
        .link_portal_identity_to_user("test", "riley", riley.id, None)
        .await
        .expect("identity");
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    store
        .link_account(identity.id, "audible", "acct", "audible")
        .await
        .expect("link");
    let mut works = Vec::new();
    for (asin, title) in [("B0ALPHA001", "Alpha"), ("B0BETA0001", "Beta")] {
        let mut book = NewBook::minimal(asin, "acct", "us", title);
        book.authors = Some("Ann Author".into());
        let held = store.upsert_book(&book).await.expect("book");
        works.extend(
            store
                .work_of_holding(&held.holding_id)
                .await
                .expect("the work"),
        );
    }
    store.refresh_library_works(&works).await.expect("index");
    (store, riley.id)
}

/// Stores a fingerprint of two hashes for the first book, and returns its
/// digest.
async fn print_a_book(library: &LibraryStore) -> String {
    let books = library
        .plugin_books(
            CheckedPage {
                cursor: None,
                limit: 1,
            },
            None,
        )
        .await
        .expect("books");
    let work = &books.books[0].work_id;
    let name = bookclerk_plugin_abi::activity::BookName::Work(work);
    let book = library
        .plugin_book_detail(name, "local:bookbot", None)
        .await
        .expect("book");
    let owner = FileOwner::Edition(book.editions[0].edition_id.clone());
    library
        .record_edition_file("local", "Alpha.m4b", &owner, FileRole::Audio)
        .await
        .expect("record");
    let file = library
        .unprobed_audio_files(&["local".into()], "9999-01-01T00:00:00Z", None, 1)
        .await
        .expect("files")
        .remove(0);
    let print = bookclerk_fingerprint::Print::from_hashes(vec![1, 0x0203_0405]);
    let digest = hex::encode(print.digest());
    let stored = library
        .store_file_fingerprint(
            &UnprintedFile {
                destination: file.destination,
                storage_key: file.storage_key,
                owner,
                written_at: file.written_at,
            },
            &NewFilePrint {
                algorithm: bookclerk_fingerprint::ALGORITHM,
                hashes: 2,
                duration_ms: 250,
                digest: &digest,
                segments: &print.segments(),
            },
        )
        .await
        .expect("store");
    assert!(stored);
    digest
}

/// Stores a transcript of the first book's fingerprinted file and its vector.
async fn hear_a_book(library: &LibraryStore) {
    let file = library
        .unprobed_audio_files(&["local".into()], "9999-01-01T00:00:00Z", None, 1)
        .await
        .expect("files")
        .remove(0);
    let FileOwner::Edition(edition) = &file.owner else {
        panic!("an edition's file: {file:?}");
    };
    let transcript = NewCopyTranscript {
        edition_id: edition,
        mode: Mode::Sample,
        readable: true,
        model: "@transcriber/tiny",
        revision: "r1",
        files: &[NewFileTranscript {
            destination: file.destination,
            storage_key: file.storage_key,
            written_at: file.written_at,
            transcript_key: "Alpha.json".into(),
            offset_ms: 0,
            duration_ms: 250,
            covered_ms: 200,
            words: 2,
        }],
    };
    let stored = library.store_copy_transcript(&transcript).await;
    assert!(stored.expect("transcript"));
    let heard = library.edition_transcript(edition).await.expect("rows");
    let space = VectorSpace {
        model: "@embedder/tiny".into(),
        revision: "r1".into(),
        packs: String::new(),
    };
    let vector: Vec<u8> = [0.5_f32, -0.5]
        .iter()
        .flat_map(|n| n.to_le_bytes())
        .collect();
    let row = NewVector {
        target_id: edition,
        vector: &vector,
        text_hash: &heard[0].write_id,
    };
    library
        .put_vectors(VECTOR_KIND_TRANSCRIPT, &space, 2, &[row])
        .await
        .expect("vector");
}

/// Starts the bot over `library` without the scopes in `refused`, unjailed:
/// the jail is not what these tests check.
async fn spawn(
    files: &tempfile::TempDir,
    library: &LibraryStore,
    refused: &[&str],
) -> PluginSession {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("bookbot");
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
        .find(|found| found.manifest.id == "bookbot")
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_looks_books_up_and_asks_for_a_download() {
    set_library_services(Arc::new(EchoHost));
    let (library, riley) = library().await;
    let riley = riley.to_string();
    let digest = print_a_book(&library).await;
    hear_a_book(&library).await;
    let files = tempfile::tempdir().expect("tempdir");
    let bot = spawn(&files, &library, &[]).await;
    for (command, answer) in [
        (
            json!({"command": "parts"}),
            json!([
                [
                    "books",
                    "downloads",
                    "fingerprints",
                    "holdings",
                    "listings",
                    "vectors"
                ],
                ["search", "shelves"]
            ]),
        ),
        (json!({"command": "walk"}), json!(["Alpha", "Beta"])),
        (
            json!({"command": "book", "asin": "B0BETA0001", "forPatron": riley}),
            json!({"title": "Beta", "held": true, "asin": "B0BETA0001"}),
        ),
        (json!({"command": "authors"}), json!(["Ann Author"])),
        (
            json!({"command": "sound"}),
            json!({
                "digest": digest,
                "size": 9,
                "bytes": [1, 0, 0, 0, 1, 2, 3, 4, 5],
                "rest": [2, 3, 4, 5],
            }),
        ),
        (
            json!({"command": "said"}),
            json!([["Alpha", "Ann Author"], ["Beta", "Ann Author"]]),
        ),
        (
            json!({"command": "means"}),
            json!([[1, "@embedder/tiny", true, [0.5, -0.5]]]),
        ),
        (
            json!({"command": "download", "asin": "B0BETA0001"}),
            json!("queued"),
        ),
        (json!({"command": "downloads"}), json!(0)),
        (json!({"command": "who"}), json!([riley, riley])),
        (json!({"command": "find", "query": "wolf"}), json!(["wolf"])),
        (
            json!({"command": "next", "patronId": riley}),
            json!({"shelf": "More from Ann", "books": ["author:ann"]}),
        ),
    ] {
        assert_eq!(ask(&bot, command.clone()).await["ok"], answer, "{command}");
    }
    for (command, code) in [
        (
            json!({"command": "book", "asin": "B0MISSING1"}),
            "not_found",
        ),
        (
            json!({"command": "book", "asin": "B0BETA0001", "forPatron": "9999"}),
            "not_found",
        ),
        (json!({"command": "find", "query": "w"}), "invalid_params"),
    ] {
        assert_eq!(ask(&bot, command.clone()).await["code"], code, "{command}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_gets_only_what_was_approved() {
    set_library_services(Arc::new(EchoHost));
    let (library, _) = library().await;
    let files = tempfile::tempdir().expect("tempdir");
    let bot = spawn(
        &files,
        &library,
        &[
            "library.downloads:write",
            "library.holdings.identity:read",
            "discover.search:read",
            "discover.shelves:read",
        ],
    )
    .await;
    let parts = ask(&bot, json!({"command": "parts"})).await;
    assert_eq!(
        parts["ok"],
        json!([
            [
                "books",
                "downloads",
                "fingerprints",
                "holdings",
                "listings",
                "vectors"
            ],
            []
        ])
    );
    let who = ask(&bot, json!({"command": "who"})).await;
    assert_eq!(who["ok"], json!([null, null]));
    let refused = ask(&bot, json!({"command": "download", "asin": "B0BETA0001"})).await;
    assert_eq!(refused["code"], "forbidden", "{refused}");
}
