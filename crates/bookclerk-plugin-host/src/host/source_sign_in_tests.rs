//! Sign-in renewal around scans, through a real workerd storefront whose
//! refresh tokens are single-use.

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_library::LibraryStore;
use serde_json::json;

use super::*;

/// A storefront with sealed sign-ins, which it says a single install keeps.
const MANIFEST: &str = r#"
api_version = 3
id = "rotator"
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

[secrets]
"#;

/// A sign-in is `{token, mode}`. `mode` picks what `refreshCredentials`
/// does with it; every refresh issues `<token>+`. A scan lists one title per
/// page, named after the token that page was sent, and in mode `mid` renews
/// it while it answers the first page. In mode `slow` a page takes four
/// seconds.
const MODULE: &str = r#"
import { BookclerkEntrypoint, PluginError, StorefrontEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const read = (bytes) => JSON.parse(new TextDecoder().decode(bytes));
const write = (value) => new TextEncoder().encode(JSON.stringify(value));
const renewed = (signIn) => write({ ...signIn, token: `${signIn.token}+` });
const inTwoHours = () => BigInt(Date.now() + 2 * 60 * 60 * 1000);

export class Storefront extends StorefrontEntrypoint {
  async refreshCredentials(params) {
    const signIn = read(params.credentials);
    switch (signIn.mode) {
      case "renew":
        return { refreshedCredentials: renewed(signIn), validUntilUnixMs: inTwoHours() };
      case "fresh":
        return { validUntilUnixMs: inTwoHours() };
      case "limited":
        throw new PluginError("rate_limited", "slow down");
      case "mid":
        throw new PluginError("unsupported", "not on request");
      default:
        throw new PluginError(signIn.mode, "refused");
    }
  }

  async scan(params) {
    const signIn = read(params.credential.credentials);
    if (signIn.mode === "slow") await new Promise((done) => setTimeout(done, 4000));
    const first = params.cursor === "";
    const page = {
      books: [{
        accountId: params.accountId,
        productId: `${params.accountId}-${first ? 1 : 2}`,
        title: `sent ${signIn.token}`,
        marketplace: "us",
        workKind: "book",
        expressionKind: "narration",
        mediaKind: "audio",
        identifiers: [],
        credits: [],
        seriesEntries: [],
        abridgement: "unknown",
      }],
      removed: [],
      nextCursor: first ? "2" : "",
      syncToken: "",
      complete: !first,
      storePages: 1,
    };
    if (first && signIn.mode === "mid") page.refreshedCredentials = renewed(signIn);
    return page;
  }
}

export default class Rotator extends BookclerkEntrypoint {
  async describe() {
    return { displayName: "Rotator", portalAuthMode: "password" };
  }
}
"#;

/// The storefront, a library for it, and what both need while they live.
struct Rotator {
    /// The running guest.
    source: ExternalSource,
    /// The library.
    store: LibraryStore,
    /// The guest's part of the library.
    scope: SourceScope,
    /// The install and data folder.
    _files: tempfile::TempDir,
    /// Holds the process key for this test.
    _dek: tokio::sync::MutexGuard<'static, ()>,
}

/// Starts the storefront, unjailed: the jail is not what these tests check.
async fn rotator() -> Rotator {
    let dek = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let files = tempfile::tempdir().unwrap();
    bookclerk_library::configure_master_key(files.path()).unwrap();
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("rotator");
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
        .find(|found| found.manifest.id == "rotator")
        .unwrap();
    let mut grants = crate::PluginGrantStore::default();
    grants.upsert(crate::consent_request(
        &plugin.manifest,
        plugin.plugin_key(),
    ));
    grants.save(&config.paths().files_dir).unwrap();
    let source = ExternalSource::spawn_prepared(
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
    .unwrap();
    let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let scope = store.scope(source.plugin_key(), source.id());
    Rotator {
        source,
        store,
        scope,
        _files: files,
        _dek: dek,
    }
}

impl Rotator {
    /// Signs `account` in as token `t` in `mode`.
    async fn sign_in(&self, account: &str, mode: &str) {
        self.scope
            .upsert_account(account, "us", None, true)
            .await
            .unwrap();
        self.scope
            .save_credentials_json(account, &json!({"token": "t", "mode": mode}))
            .await
            .unwrap();
    }

    /// The token the library holds for `account`.
    async fn stored(&self, account: &str) -> String {
        let held = self
            .scope
            .load_credentials_json(account)
            .await
            .unwrap()
            .unwrap();
        held["token"].as_str().unwrap().to_owned()
    }

    /// The token the next call for `account` would send.
    async fn sent_next(&self, account: &str) -> String {
        let ready = self
            .source
            .call_sign_in(&self.scope, account)
            .await
            .unwrap()
            .unwrap();
        token(&ready)
    }

    /// A pass over `account` that starts with `sign_in`.
    fn pass<'a>(
        &'a self,
        opts: &'a ScanOptions,
        account: &str,
        sign_in: ReadySignIn,
    ) -> LibraryPass<'a> {
        LibraryPass {
            source: &self.source,
            opts,
            sign_in,
            unsaved_over: None,
            refresh_kept_elsewhere: false,
            ledger: PassLedger {
                scope: &self.scope,
                plugin: "rotator",
                account_id: account.to_owned(),
                pass_id: "p1".into(),
            },
        }
    }
}

/// The token of a sign-in to send.
fn token(ready: &ReadySignIn) -> String {
    let sent: serde_json::Value = serde_json::from_slice(&ready.credentials).unwrap();
    sent["token"].as_str().unwrap_or_default().to_owned()
}

/// A sign-in as the guest receives it.
fn blob(token: &str, mode: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"token": token, "mode": mode})).unwrap()
}

/// Scan options for every account.
fn options() -> ScanOptions {
    ScanOptions {
        accounts: Vec::new(),
        account_match: bookclerk_source::AccountMatch::IdOrLabel,
        page_size: 50,
        import_episodes: false,
        import_plus_titles: false,
        cancel: None,
    }
}

/// The titles a page listed.
fn titles(page: &bookclerk_plugin_sdk::ScanPage) -> Vec<&str> {
    page.books.iter().map(|book| book.title.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_is_renewed_before_the_call_only_when_the_store_says_so() {
    let rotator = rotator().await;

    // Renewed once, stored, and then used until it is due again.
    rotator.sign_in("renew", "renew").await;
    assert_eq!(rotator.sent_next("renew").await, "t+");
    assert_eq!(rotator.stored("renew").await, "t+");
    assert_eq!(rotator.sent_next("renew").await, "t+");

    // Still good, or refused: sent as it is stored, and the call goes on.
    for mode in ["fresh", "unauthorized", "limited", "unavailable"] {
        rotator.sign_in(mode, mode).await;
        assert_eq!(rotator.sent_next(mode).await, "t", "{mode}");
        assert_eq!(rotator.stored(mode).await, "t", "{mode}");
    }

    // The refresh itself says why it was refused, for the keeper's backoff.
    let guest = rotator.source.guest_refresh(&rotator.scope);
    let refused = |mode: &'static str| guest.refresh(mode, blob("t", mode), REFRESH_AHEAD);
    assert!(matches!(
        refused("unauthorized").await,
        Err(bookclerk_source::SourceError::Auth(_))
    ));
    assert!(matches!(
        refused("limited").await,
        Err(bookclerk_source::SourceError::RateLimited(_))
    ));
    assert!(matches!(
        refused("unavailable").await,
        Err(bookclerk_source::SourceError::Api(_))
    ));
    // A newer sign-in replaced the one renewed: the renewal is not kept, and
    // the keeper looks at the stored one on its next pass.
    let lost = guest
        .refresh("renew", blob("old", "renew"), REFRESH_AHEAD)
        .await
        .unwrap()
        .unwrap();
    assert!(!lost.refreshed);
    assert_eq!(lost.valid_until_unix_ms, Some(0));
    assert_eq!(rotator.stored("renew").await, "t+");
    assert!(rotator
        .source
        .call_sign_in(&rotator.scope, "nobody")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_sends_a_sign_in_renewed_before_or_during_it() {
    let rotator = rotator().await;
    let opts = options();
    rotator.sign_in("ahead", "renew").await;
    // Renewed by the guest while it answered a page: the next one gets it.
    rotator.sign_in("during", "mid").await;
    rotator
        .source
        .scan(&rotator.scope, opts.clone())
        .await
        .unwrap();
    assert_eq!(rotator.stored("ahead").await, "t+");
    assert_eq!(rotator.stored("during").await, "t+");

    // A pass whose own sign-in is due goes on with the stored one.
    rotator.sign_in("long", "fresh").await;
    let mut pass = rotator.pass(
        &opts,
        "long",
        ReadySignIn::overdue(blob("used-up", "fresh")),
    );
    let page = pass.page("2", "").await.unwrap();
    assert_eq!(titles(&page), ["sent t"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_keeps_a_renewed_sign_in_it_could_not_store_and_tries_again() {
    let rotator = rotator().await;
    let opts = options();
    rotator.sign_in("a", "fresh").await;
    let stored = ReadySignIn::just_renewed(blob("t", "fresh"));
    let mut pass = rotator.pass(&opts, "a", stored);

    // Not a JSON object, so it cannot be stored.
    pass.refreshed(b"[1]".to_vec()).await.unwrap();
    assert_eq!(pass.sign_in.credentials, b"[1]");
    assert_eq!(rotator.stored("a").await, "t");
    // The next renewal still replaces the sign-in the library holds.
    pass.refreshed(blob("t2", "fresh")).await.unwrap();
    assert_eq!(rotator.stored("a").await, "t2");
    assert!(pass.unsaved_over.is_none());

    // One left unstored is used, and stored before the next page.
    pass.sign_in = ReadySignIn::as_stored(blob("t3", "fresh"));
    pass.unsaved_over = Some(blob("t2", "fresh"));
    let page = pass.page("2", "").await.unwrap();
    assert_eq!(titles(&page), ["sent t3"]);
    assert_eq!(rotator.stored("a").await, "t3");
    assert!(pass.unsaved_over.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_a_branch_keeps_is_not_renewed_here() {
    use bookclerk_library::entities::account_credential_revisions;
    use sea_orm::{ActiveModelTrait as _, Set};

    let rotator = rotator().await;
    rotator.sign_in("kept", "renew").await;
    let guest = rotator.source.guest_refresh(&rotator.scope);
    assert!(!guest.kept_elsewhere("kept").await.unwrap());
    let peer = bookclerk_control_plane::node_peer("branch");
    bookclerk_control_plane::record_accounts_sent_to(
        &rotator.store,
        &peer,
        &[bookclerk_node_proto::CarriedAccount {
            plugin_key: rotator.source.plugin_key().into(),
            account_id: "kept".into(),
            source: "rotator".into(),
            marketplace: "us".into(),
            label: None,
            secrets: Vec::new(),
        }],
    )
    .await
    .unwrap();
    account_credential_revisions::ActiveModel {
        plugin_key: Set(rotator.source.plugin_key().into()),
        account_id: Set("kept".into()),
        peer: Set(peer),
        revision: Set(1),
        observed: Set(0),
        refresh_wanted_at: Set(None),
        updated_at: Set("2026-12-23T00:00:00Z".into()),
    }
    .insert(rotator.store.db())
    .await
    .unwrap();

    // Also what a refresh that waited for the lease finds.
    assert!(guest.kept_elsewhere("kept").await.unwrap());
    assert_eq!(rotator.sent_next("kept").await, "t");
    assert_eq!(rotator.stored("kept").await, "t");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refresh_does_not_wait_for_another_accounts_call() {
    let rotator = rotator().await;
    // Opens the guest.
    rotator.sign_in("open", "fresh").await;
    rotator.sent_next("open").await;
    rotator.sign_in("slow", "slow").await;
    rotator.sign_in("renew", "renew").await;
    let opts = options();
    let mut pass = rotator.pass(&opts, "slow", ReadySignIn::just_renewed(blob("t", "slow")));
    let page = pass.page("2", "");
    tokio::pin!(page);
    let refresh = async {
        // Lets the page reach the guest first.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        rotator.sent_next("renew").await
    };
    tokio::select! {
        biased;
        page = &mut page => panic!("the refresh waited for the page: {page:?}"),
        sent = refresh => assert_eq!(sent, "t+"),
    }
    assert_eq!(titles(&page.await.unwrap()), ["sent t"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renewed_sign_in_the_library_cannot_store_yet_is_stored_once_it_can() {
    use sea_orm::ConnectionTrait as _;

    let rotator = rotator().await;
    rotator.sign_in("a", "renew").await;
    let db = rotator.store.db();
    db.execute_unprepared(
        "CREATE TRIGGER full_disk BEFORE UPDATE ON encrypted_secrets \
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .await
    .unwrap();
    // Given up at once here, so the refresh fails.
    let impatient = GuestRefresh {
        save_for: std::time::Duration::ZERO,
        ..rotator.source.guest_refresh(&rotator.scope)
    };
    assert!(impatient
        .refresh("a", blob("t", "renew"), REFRESH_AHEAD)
        .await
        .is_err());
    assert_eq!(rotator.stored("a").await, "t");

    // The store used `t` up, so the call waits for the renewed one.
    let (sent, ()) = tokio::join!(rotator.sent_next("a"), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        db.execute_unprepared("DROP TRIGGER full_disk")
            .await
            .unwrap();
    });
    assert_eq!(sent, "t+");
    assert_eq!(rotator.stored("a").await, "t+");
}
