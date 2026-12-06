//! Branches of branches, end to end in one process: a tree of three
//! libraries, A ← B ← C (B is a branch of A, C a branch of B).
//!
//! C shares its book with B over the node socket; B then shares its own
//! book and the one C gave it with A. Every title on A is attributed to
//! B's owner user there with provenance `node:<B>` (A never learns C), its
//! files are offered through the upload endpoint and taken by A's own
//! acquire, no store account or downstream user crosses a link, a second
//! pass resends nothing, a title A holds for that user is not echoed back,
//! "Include books from my own branches" off withdraws C's title from A,
//! sharing off marks B's titles on A, C leaving marks its titles on B, and
//! A refuses to join below B (a cycle).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::control_plane::{
    accept_catalog_batch, begin_catalog, join_cycle, library_ancestry, list_branch_titles,
    load_library_link_keys, load_library_row, load_node, record_node_left,
    remove_detached_branch_titles, set_library_link_sharing, CatalogAccept, CatalogBegin,
    LibraryLink,
};
use bookclerk_library::{AcquireStatus, LibraryStore, NewBook, UserRole, UserStatus};
use bookclerk_node_client::{
    refuse_cycle, HostClient, HostClientConfig, HostClientHandle, JoinError,
};
use bookclerk_storage::StorageBackend;
use tokio::sync::watch;

use super::super::remote_bindings::RemoteCatalog;
use super::super::tests::{
    connected, host_store, join, owner_account, public_origin, serve, timing, Captured,
    FixedSampler,
};
use super::super::TransportRunner;
use super::*;
use crate::job_handler::{JobCommand, JobExecCtx, JobTransport};

/// A link client that claims no jobs.
struct NoJobs;

impl JobTransport for NoJobs {
    async fn execute(&self, _cmd: JobCommand, _ctx: JobExecCtx) -> anyhow::Result<String> {
        anyhow::bail!("this test claims no jobs")
    }
}

/// A [`BranchShelf`] over a local directory.
struct DirShelf(PathBuf);

impl BranchShelf for DirShelf {
    async fn primary(&self) -> Option<PrimaryShelf> {
        Some(PrimaryShelf {
            id: "local".into(),
            backend: Box::new(bookclerk_storage::LocalFsBackend::new(self.0.clone()).ok()?),
        })
    }
}

/// Starts `link`'s client and waits until it is welcomed.
async fn start(host: &LibraryStore, link: &LibraryLink) -> (HostClientHandle, watch::Sender<bool>) {
    let keys = load_library_link_keys(host, link).await.unwrap();
    let (client, handle) = HostClient::new(
        HostClientConfig {
            link: link.clone(),
            keys,
            software_version: "1.0.0".into(),
            incarnation: uuid::Uuid::new_v4().to_string(),
            max_jobs: 1,
            claim_kinds: Vec::new(),
            claims_after_refresh: false,
            timing: timing(Duration::from_millis(200)),
            share: None,
        },
        TransportRunner::new(NoJobs, Arc::new(RemoteCatalog::default())),
        Box::new(FixedSampler),
    )
    .unwrap();
    let (stop, shutdown) = watch::channel(false);
    bookclerk_config::task::spawn(client.run(shutdown));
    connected(&handle, 1).await;
    (handle, stop)
}

/// A store account of this install and one acquired book of it, its
/// files (primary, cover, plus an unrelated file) written under `shelf`.
async fn own_book(
    store: &LibraryStore,
    shelf: &Path,
    source: &str,
    account_id: &str,
    product_id: &str,
) -> String {
    let primary = acquired_book(store, shelf, source, account_id, product_id).await;
    let plugin = format!("path:file:///tmp/{source}");
    let owner = install_owner(store).await;
    let identity = store
        .ensure_local_portal_identity(owner, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, &plugin, account_id, "test")
        .await
        .unwrap();
    primary
}

/// The install's only active Owner, created when it has none: the person
/// a branch's own books belong to.
async fn install_owner(store: &LibraryStore) -> i64 {
    let owners: Vec<i64> = store
        .list_users()
        .await
        .unwrap()
        .into_iter()
        .filter(|user| user.role == UserRole::Owner && user.status == UserStatus::Active)
        .map(|user| user.id)
        .collect();
    match owners.as_slice() {
        [only] => *only,
        [] => {
            store
                .create_user(UserRole::Owner, Some("Branch owner"), None)
                .await
                .unwrap()
                .id
        }
        _ => panic!("several Owners"),
    }
}

/// An acquired book of `account_id` on `store`, its files on `shelf`,
/// held by no one in particular (the account is linked to no user);
/// answers the primary key.
async fn acquired_book(
    store: &LibraryStore,
    shelf: &Path,
    source: &str,
    account_id: &str,
    product_id: &str,
) -> String {
    let plugin = format!("path:file:///tmp/{source}");
    store
        .upsert_account(&plugin, account_id, "us", None, true, "test")
        .await
        .unwrap();
    let book = store
        .scope(&plugin, source)
        .upsert_book(&new_book(&plugin, source, account_id, product_id))
        .await
        .unwrap();
    let primary = format!("Author/{product_id}/{product_id}.m4b");
    let dir = shelf.join(format!("Author/{product_id}"));
    std::fs::create_dir_all(&dir).unwrap();
    // A real tagged M4B: the library that receives the title takes it
    // through its own acquire, which reads its tags.
    std::fs::write(
        dir.join(format!("{product_id}.m4b")),
        bookclerk_tags::fixtures::tagged_m4b(),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{product_id}.jpg")),
        payload(product_id, 900),
    )
    .unwrap();
    std::fs::write(dir.join("notes.txt"), b"not part of the title").unwrap();
    store
        .set_acquire_status(
            &book.holding_id,
            account_id,
            AcquireStatus::Acquired,
            Some(&primary),
            None,
        )
        .await
        .unwrap();
    // The install recorded what it stored, as its acquire does.
    let owner = store
        .file_owner_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    for (key, role) in [
        (primary.clone(), bookclerk_library::FileRole::Audio),
        (
            format!("Author/{product_id}/{product_id}.jpg"),
            bookclerk_library::FileRole::Cover,
        ),
    ] {
        assert!(store
            .record_edition_file("local", &key, &owner, role)
            .await
            .unwrap());
    }
    primary
}

/// A library row.
fn new_book(plugin: &str, source: &str, account_id: &str, product_id: &str) -> NewBook {
    NewBook {
        product_id: product_id.into(),
        plugin_key: plugin.into(),
        source: source.into(),
        account_id: account_id.into(),
        asin: None,
        isbn: None,
        marketplace: "us".into(),
        title: format!("Title {product_id}"),
        authors: Some("Author".into()),
        narrators: None,
        series: None,
        series_index: None,
        series_asin: None,
        purchased_at: None,
        publisher: None,
        length_minutes: Some(61),
        is_abridged: false,
        content_kind: "book".into(),
        categories: None,
        subtitle: None,
        published_at: None,
    }
}

/// Distinct bytes per title.
fn payload(product_id: &str, len: usize) -> Vec<u8> {
    let seed = product_id
        .bytes()
        .fold(7u8, |acc, b| acc.wrapping_mul(31) ^ b);
    (0..len)
        .map(|i| (i as u8).wrapping_add(seed).wrapping_mul(13))
        .collect()
}

/// True while a branch shares the title `product_id` with `store` (a
/// node holding of it).
async fn shares(store: &LibraryStore, product_id: &str) -> bool {
    list_branch_titles(store, None, 100)
        .await
        .unwrap()
        .iter()
        .any(|row| row.product_id == product_id)
}

/// Every file under `dir`, relative, sorted (the local backend's own
/// metadata sidecars left out).
/// The extensions of the files under `dir` in the folder of the title
/// `title` (as a library's own acquire names it), sorted.
fn title_files(dir: &Path, title: &str) -> Vec<String> {
    let prefix = format!("{title}/");
    tree(dir)
        .into_iter()
        .filter_map(|key| {
            let name = key.strip_prefix(&prefix)?;
            Some(name.rsplit_once('.')?.1.to_string())
        })
        .collect()
}

fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if !path.to_string_lossy().ends_with(".bookclerk-meta.json") {
                out.push(
                    path.strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_sibling_shares_the_primarys_stem_up_to_a_dot() {
    for sibling in ["b1.m4b", "b1.jpg", "b1.chapters.json", "b1.cue"] {
        assert!(is_sibling(sibling, "b1"), "{sibling}");
    }
    for other in ["b10.m4b", "b1-cover.jpg", "b1", "sub/b1.jpg", "notes.txt"] {
        assert!(!is_sibling(other, "b1"), "{other}");
    }
}

#[tokio::test]
async fn a_tree_of_libraries_shares_books_one_hop_at_a_time() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    // A: the library at the root, with Riley, who owns B.
    let a_files = tempfile::tempdir().unwrap();
    let (a_state, a) = crate::node_api::tests::test_state(&a_files).await;
    let a_addr = serve(crate::api::router(Arc::clone(&a_state), None)).await;
    let a_origin = public_origin(&a_state, &format!("http://127.0.0.1:{}", a_addr.port())).await;
    let (riley, _token) = owner_account(&a, b"riley-token-v1").await;
    let a_out = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(a_files.path(), a_out.path());

    // B: a library that is A's branch, with Sam, who owns C. Its own
    // destination is where its own books and C's arrive.
    let b_files = tempfile::tempdir().unwrap();
    let (b_state, b) = crate::node_api::tests::test_state(&b_files).await;
    let b_addr = serve(crate::api::router(Arc::clone(&b_state), None)).await;
    let b_origin = public_origin(&b_state, &format!("http://127.0.0.1:{}", b_addr.port())).await;
    let sam = b
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let b_out = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(b_files.path(), b_out.path());
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b1").await;
    // A title B holds that A also holds for Riley: it came from A.
    own_book(&b, b_out.path(), "test", "riley-acct", "echo1").await;
    a.scope(super::super::tests::PLUGIN, "test")
        .upsert_book(&new_book(
            super::super::tests::PLUGIN,
            "test",
            "riley-acct",
            "echo1",
        ))
        .await
        .unwrap();

    // C: a bare install, B's branch.
    let c_files = tempfile::tempdir().unwrap();
    let c = host_store(c_files.path()).await;
    let c_shelf = tempfile::tempdir().unwrap();
    own_book(&c, c_shelf.path(), "audible", "c-store-acct", "c1").await;

    let b_link = join(&a, &b, riley, &a_origin, None).await.unwrap();
    let c_link = join(&b, &c, sam.id, &b_origin, None).await.unwrap();
    assert!(
        b_link.share_books && b_link.include_branches,
        "both on by default"
    );

    // C → B.
    let (c_handle, _c_stop) = start(&c, &c_link).await;
    let c_sync = CatalogSync::new(
        c.clone(),
        c_link.parent_library_id.clone(),
        c_handle,
        DirShelf(c_shelf.path().to_path_buf()),
    );
    let report = c_sync.sync_once().await.unwrap();
    assert_eq!((report.sent, report.upserted, report.delivered), (1, 1, 1));
    assert_eq!(
        title_files(b_out.path(), "Title c1"),
        vec!["jpg", "m4b"],
        "C's title arrived on B, named by B's own acquire, without unrelated files"
    );
    let on_b = list_branch_titles(&b, None, 10).await.unwrap();
    assert_eq!(on_b.len(), 1);
    assert_eq!(
        on_b[0].provenance,
        format!("node:{}", c_link.remote_node_id)
    );
    assert_eq!(on_b[0].owner_user_id, Some(sam.id), "Sam's on B");
    assert!(on_b[0].delivered);

    // B → A: B's own book and the one C shared; the echo is skipped.
    let (b_handle, _b_stop) = start(&b, &b_link).await;
    let b_sync = CatalogSync::new(
        b.clone(),
        b_link.parent_library_id.clone(),
        b_handle,
        DirShelf(b_out.path().to_path_buf()),
    );
    // What crosses the link: store, product id, marketplace, metadata, files only.
    for entry in b_sync.entries(true, false).await.unwrap() {
        let shelf = b_sync.shelf.primary().await.unwrap();
        let loaded = b_sync.load(&entry).await.unwrap().unwrap();
        let title = b_sync
            .title(shelf.backend.as_ref(), &entry, &loaded)
            .await
            .unwrap();
        let json = serde_json::to_value(&title).unwrap();
        for key in json.as_object().unwrap().keys() {
            assert!(
                [
                    "files",
                    "marketplace",
                    "metadata",
                    "pdf_key",
                    "primary_key",
                    "product_id",
                    "store"
                ]
                .contains(&key.as_str()),
                "{key} would cross"
            );
        }
        for file in json["files"].as_array().unwrap() {
            for key in file.as_object().unwrap().keys() {
                assert!(
                    ["key", "size", "content_type"].contains(&key.as_str()),
                    "{key}"
                );
            }
        }
        let text = json.to_string();
        for private in [
            "b-store-acct",
            "c-store-acct",
            "riley-acct",
            "Sam",
            "Riley",
            c_link.remote_node_id.as_str(),
            b_link.remote_node_id.as_str(),
        ] {
            assert!(!text.contains(private), "{private} would cross: {text}");
        }
    }
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!(report.sent, 3, "b1, c1 and echo1 are named");
    assert_eq!((report.upserted, report.skipped), (2, 1));
    assert_eq!(report.delivered, 2);
    for title in ["Title b1", "Title c1"] {
        assert_eq!(
            title_files(a_out.path(), title),
            vec!["jpg", "m4b"],
            "{title} reached A's destination through A's own acquire"
        );
    }
    assert!(
        title_files(a_out.path(), "Title echo1").is_empty(),
        "the echo did not"
    );
    // Every file was offered through the upload endpoint under the catalog
    // item (C's two to B, B's four to A), kept aside, and gone once taken.
    let captured = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    let received = captured
        .lines()
        .filter(|line| line.contains("a host's offered file is kept aside"))
        .collect::<Vec<_>>();
    assert_eq!(received.len(), 6, "{received:#?}");
    assert!(received
        .iter()
        .all(|line| line.contains(&format!("job_id={}", bookclerk_node_proto::CATALOG_ITEM))));
    assert!(
        !captured.contains("Bookclerk-Upload "),
        "an upload token reached the logs"
    );
    for files in [a_files.path(), b_files.path()] {
        assert!(
            tree(&files.join("offers")).is_empty(),
            "nothing stays aside once taken"
        );
    }

    // One hop: every row on A is B's, as Riley's; A never learns C.
    let on_a = list_branch_titles(&a, None, 10).await.unwrap();
    assert_eq!(on_a.len(), 2);
    for row in &on_a {
        assert_eq!(row.provenance, format!("node:{}", b_link.remote_node_id));
        assert_eq!(row.owner_user_id, Some(riley));
        assert!(row.delivered);
    }
    assert!(load_node(&a, &c_link.remote_node_id).await.is_err());
    assert!(on_a.iter().all(|row| row.product_id != "echo1"));

    // Dedup and resume: nothing new, nothing resent.
    let again = b_sync.sync_once().await.unwrap();
    assert_eq!((again.sent, again.upserted, again.delivered), (0, 0, 0));
    assert_eq!(list_branch_titles(&a, None, 10).await.unwrap().len(), 2);

    // A cannot become B's branch (or C's): B's ancestry names A.
    let a_id = load_library_row(&a).await.unwrap().unwrap().library_id;
    let b_ancestry = library_ancestry(&b).await.unwrap();
    assert!(b_ancestry.contains(&a_id), "{b_ancestry:?}");
    assert_eq!(join_cycle(&a, &b_ancestry).await.unwrap(), Some(a_id));
    assert!(matches!(
        refuse_cycle(&a, &b_ancestry).await,
        Err(JoinError::Cycle)
    ));
    assert!(refuse_cycle(
        &c,
        &[load_library_row(&b).await.unwrap().unwrap().library_id]
    )
    .await
    .is_ok());
    // At the depth limit a branch join is refused, but the loop check a
    // shared branch join (or an inspect) makes still passes; a loop is
    // refused by both.
    let deep: Vec<String> = (0..bookclerk_node_proto::MAX_ANCESTRY)
        .map(|n| format!("lib-{n}"))
        .collect();
    assert!(matches!(
        refuse_cycle(&c, &deep).await,
        Err(JoinError::AncestryTooDeep)
    ));
    assert!(bookclerk_node_client::refuse_loop(&c, &deep).await.is_ok());
    assert!(matches!(
        bookclerk_node_client::refuse_loop(&a, &b_ancestry).await,
        Err(JoinError::Cycle)
    ));

    // "Include books from my own branches" off: C's title is withdrawn
    // from A; B's own stays; the files stay. The pass from the start this
    // opens is cut off after its first title (the link dropped): the next
    // session resumes after it, and its last batch still ends the pass.
    set_library_link_sharing(&b, &b_link.parent_library_id, true, false)
        .await
        .unwrap();
    let b_node = b_link.remote_node_id.as_str();
    let CatalogBegin::Opened(cut) = begin_catalog(&a, b_node, true, false).await.unwrap() else {
        panic!("expected a session");
    };
    assert_eq!(cut.cursor, "", "the new settings restart the pass");
    let first = b_sync.entries(false, false).await.unwrap().remove(0);
    let shelf = b_sync.shelf.primary().await.unwrap();
    let first_loaded = b_sync.load(&first).await.unwrap().unwrap();
    let first_title = b_sync
        .title(shelf.backend.as_ref(), &first, &first_loaded)
        .await
        .unwrap();
    assert!(matches!(
        accept_catalog_batch(&a, b_node, cut.fence, &first.order, false, &[first_title])
            .await
            .unwrap(),
        CatalogAccept::Accepted { .. }
    ));
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!(
        report.sent, 1,
        "the pass resumed after the first of b1 and echo1"
    );
    assert!(!shares(&a, "c1").await, "C's title was withdrawn");
    assert!(shares(&a, "b1").await);
    assert_eq!(title_files(a_out.path(), "Title c1"), vec!["jpg", "m4b"]);

    // Sharing off: B's titles on A go, nothing new arrives, and the owner
    // forgets the files B left behind in bulk; the files stay.
    set_library_link_sharing(&b, &b_link.parent_library_id, false, false)
        .await
        .unwrap();
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b2").await;
    let report = b_sync.sync_once().await.unwrap();
    assert!(!report.shared);
    assert_eq!(report.sent, 0);
    assert!(list_branch_titles(&a, None, 10).await.unwrap().is_empty());
    assert_eq!(remove_detached_branch_titles(&a, None).await.unwrap(), 2);
    assert!(list_branch_titles(&a, None, 10).await.unwrap().is_empty());
    assert_eq!(title_files(a_out.path(), "Title b1"), vec!["jpg", "m4b"]);

    let listed = b_sync.entries(true, false).await.unwrap();
    // C leaves B: B no longer holds its title.
    assert!(record_node_left(&b, &c_link.remote_node_id).await.unwrap());
    assert!(!shares(&b, "c1").await);
    assert!(
        bookclerk_library::control_plane::forwardable_branch_title_keys_page(&b, None, 256)
            .await
            .unwrap()
            .iter()
            .all(|key| !key.delivered),
        "B no longer passes C's title on"
    );

    // A title listed before it stopped being shareable loads as gone, so
    // a pass skips it instead of sending stale rows.
    b.set_acquire_status("b1", "b-store-acct", AcquireStatus::NotAcquired, None, None)
        .await
        .unwrap();
    for product in ["c1", "b1"] {
        let entry = listed
            .iter()
            .find(|entry| entry.reference.product_id == product)
            .unwrap_or_else(|| panic!("{product} was listed"));
        assert!(
            b_sync.load(entry).await.unwrap().is_none(),
            "{product} is no longer shareable"
        );
    }
}

/// A local destination whose listing of the folders under one prefix fails
/// while `fail` names it.
#[derive(Clone)]
struct FlakyList {
    /// The destination itself.
    inner: bookclerk_storage::LocalFsBackend,
    /// A prefix: the listing of any folder under it fails.
    fail: Arc<std::sync::Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl StorageBackend for FlakyList {
    fn name(&self) -> &'static str {
        "flaky-list"
    }

    fn clone_box(&self) -> Box<dyn StorageBackend> {
        Box::new(self.clone())
    }

    async fn put(
        &self,
        key: &str,
        data: bytes::Bytes,
        meta: bookclerk_storage::ObjectMeta,
    ) -> bookclerk_storage::Result<()> {
        self.inner.put(key, data, meta).await
    }

    async fn get(&self, key: &str) -> bookclerk_storage::Result<bytes::Bytes> {
        self.inner.get(key).await
    }

    async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
        self.inner.exists(key).await
    }

    async fn list(
        &self,
        prefix: &str,
    ) -> bookclerk_storage::Result<Vec<bookclerk_storage::ObjectInfo>> {
        if self
            .fail
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|fail| prefix.starts_with(fail))
        {
            return Err(bookclerk_storage::StorageError::Io(std::io::Error::other(
                "the destination is briefly unreachable",
            )));
        }
        self.inner.list(prefix).await
    }

    async fn probe(&self, key: &str) -> bookclerk_storage::Result<bookclerk_storage::ObjectProbe> {
        self.inner.probe(key).await
    }

    async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
        self.inner.copy(from, to).await
    }

    async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
        self.inner.delete(key).await
    }

    async fn list_page(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> bookclerk_storage::Result<bookclerk_storage::ListPage> {
        self.inner.list_page(prefix, cursor, limit).await
    }

    async fn get_stream(
        &self,
        key: &str,
        range: Option<bookclerk_storage::ByteRange>,
    ) -> bookclerk_storage::Result<(
        bookclerk_storage::ObjectProbe,
        std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    )> {
        self.inner.get_stream(key, range).await
    }

    async fn put_stream(
        &self,
        key: &str,
        body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        meta: bookclerk_storage::ObjectMeta,
    ) -> bookclerk_storage::Result<bookclerk_storage::PutStreamResult> {
        self.inner.put_stream(key, body, meta).await
    }
}

impl BranchShelf for FlakyList {
    async fn primary(&self) -> Option<PrimaryShelf> {
        Some(PrimaryShelf {
            id: "local".into(),
            backend: self.clone_box(),
        })
    }
}

/// A branch that changes the files of a title the library already took
/// is not asked for them again on every pass: the library keeps its own
/// copy and records the new files as delivered. A title the library's
/// acquire cannot take is refused for a while rather than offered again
/// on every pass.
#[tokio::test]
async fn a_changed_or_untakeable_title_is_not_offered_on_every_pass() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    let offered = || {
        String::from_utf8_lossy(&logs.0.lock().unwrap())
            .lines()
            .filter(|line| line.contains("a host's offered file is kept aside"))
            .count()
    };
    let a_files = tempfile::tempdir().unwrap();
    let (a_state, a) = crate::node_api::tests::test_state(&a_files).await;
    let a_addr = serve(crate::api::router(Arc::clone(&a_state), None)).await;
    let a_origin = public_origin(&a_state, &format!("http://127.0.0.1:{}", a_addr.port())).await;
    let (riley, _token) = owner_account(&a, b"riley-token-v1").await;
    let a_out = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(a_files.path(), a_out.path());

    let b_files = tempfile::tempdir().unwrap();
    let b = host_store(b_files.path()).await;
    let b_out = tempfile::tempdir().unwrap();
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b1").await;
    // b2's audio is no audio file the library's acquire can read.
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b2").await;
    std::fs::write(b_out.path().join("Author/b2/b2.m4b"), payload("b2", 4096)).unwrap();
    let b_link = join(&a, &b, riley, &a_origin, None).await.unwrap();
    let (b_handle, _b_stop) = start(&b, &b_link).await;
    let b_sync = CatalogSync::new(
        b.clone(),
        b_link.parent_library_id.clone(),
        b_handle,
        DirShelf(b_out.path().to_path_buf()),
    );
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!((report.sent, report.delivered), (2, 1));
    assert_eq!(title_files(a_out.path(), "Title b1"), vec!["jpg", "m4b"]);
    assert!(title_files(a_out.path(), "Title b2").is_empty());
    let taken = std::fs::read(
        a_out.path().join(
            tree(a_out.path())
                .into_iter()
                .find(|key| key.starts_with("Title b1/") && key.ends_with(".jpg"))
                .unwrap(),
        ),
    )
    .unwrap();

    // b2 was refused: the next pass does not offer it again.
    let before = offered();
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!(report.delivered, 0);
    assert_eq!(offered(), before, "the refused title was offered again");

    // B changes b1's cover: the change is offered once and recorded as
    // delivered; A keeps the copy it took.
    std::fs::write(
        b_out.path().join("Author/b1/b1.jpg"),
        payload("b1-new", 1200),
    )
    .unwrap();
    // B records the change, as its acquire would (the title's change time
    // moves past the sync cursor).
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let plugin = "path:file:///tmp/libro";
    let b1 = b
        .scope(plugin, "libro")
        .upsert_book(&new_book(plugin, "libro", "b-store-acct", "b1"))
        .await
        .unwrap();
    b.set_acquire_status(
        &b1.holding_id,
        "b-store-acct",
        AcquireStatus::Acquired,
        Some("Author/b1/b1.m4b"),
        None,
    )
    .await
    .unwrap();
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!((report.sent, report.delivered), (1, 1));
    let after_change = offered();
    assert!(after_change > before);
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!((report.sent, report.delivered), (0, 0));
    assert_eq!(
        offered(),
        after_change,
        "the changed title was offered again"
    );
    let kept = tree(a_out.path())
        .into_iter()
        .find(|key| key.starts_with("Title b1/") && key.ends_with(".jpg"))
        .unwrap();
    assert_eq!(std::fs::read(a_out.path().join(kept)).unwrap(), taken);
}

/// A title whose files cannot be listed for a moment is not taken as gone:
/// the titles after it are still sent, but the pass from the start does
/// not end, so the library withdraws nothing, and the next pass tries
/// that title again.
#[tokio::test]
async fn a_title_that_cannot_be_listed_now_is_not_withdrawn() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let a_files = tempfile::tempdir().unwrap();
    let (a_state, a) = crate::node_api::tests::test_state(&a_files).await;
    let a_addr = serve(crate::api::router(Arc::clone(&a_state), None)).await;
    let a_origin = public_origin(&a_state, &format!("http://127.0.0.1:{}", a_addr.port())).await;
    let (riley, _token) = owner_account(&a, b"riley-token-v1").await;
    let a_out = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(a_files.path(), a_out.path());

    let b_files = tempfile::tempdir().unwrap();
    let b = host_store(b_files.path()).await;
    let b_out = tempfile::tempdir().unwrap();
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b1").await;
    own_book(&b, b_out.path(), "libro", "b-store-acct", "b2").await;
    // The same store title on a second account is shared once.
    own_book(&b, b_out.path(), "libro", "b-other-acct", "b1").await;
    // Another member's book on the branch is not the owner's: it stays.
    acquired_book(&b, b_out.path(), "libro", "b-member-acct", "b3").await;
    let b_link = join(&a, &b, riley, &a_origin, None).await.unwrap();
    let (b_handle, _b_stop) = start(&b, &b_link).await;
    let fail = Arc::new(std::sync::Mutex::new(None));
    let mut b_sync = CatalogSync::new(
        b.clone(),
        b_link.parent_library_id.clone(),
        b_handle,
        FlakyList {
            inner: bookclerk_storage::LocalFsBackend::new(b_out.path().to_path_buf()).unwrap(),
            fail: Arc::clone(&fail),
        },
    );
    let listed: Vec<String> = b_sync
        .entries(false, false)
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.reference.product_id)
        .collect();
    assert_eq!(listed.len(), 2, "one entry per store title: {listed:?}");
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!((report.sent, report.upserted), (2, 2));

    // A new pass from the start ("Include books from my own branches"
    // turned off) cannot list the first title's folder: the other still
    // goes, and the first stays shared.
    let first = listed[0].clone();
    set_library_link_sharing(&b, &b_link.parent_library_id, true, false)
        .await
        .unwrap();
    *fail.lock().unwrap() = Some(format!("Author/{first}/"));
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!(report.sent, 1);
    for product in ["b1", "b2"] {
        assert!(shares(&a, product).await, "{product}");
    }
    // The pass did not end and its cursor stayed before the first title:
    // the next pass tries it again and ends, after which nothing is
    // resent.
    *fail.lock().unwrap() = None;
    let report = b_sync.sync_once().await.unwrap();
    assert_eq!(report.sent, 2, "the pass resumed before {first}");
    assert!(shares(&a, &first).await);
    assert_eq!(b_sync.sync_once().await.unwrap().sent, 0);

    // A title whose files changed after a pass listed them (its delivery
    // found a file's size moved) is sent again on the next pass, though
    // the cursor is past it, and once only: the cursor does not move back.
    let first_ref = b_sync
        .entries(false, false)
        .await
        .unwrap()
        .into_iter()
        .find(|entry| entry.reference.product_id == first)
        .unwrap()
        .reference;
    b_sync.relist.lock().unwrap().insert(first_ref);
    assert_eq!(
        b_sync.sync_once().await.unwrap().sent,
        1,
        "{first} listed again"
    );
    assert!(b_sync.relist.lock().unwrap().is_empty());
    assert_eq!(b_sync.sync_once().await.unwrap().sent, 0);

    // While the destination lists nothing (it is down), no title runs out
    // of time, however long the outage: the whole catalog stays shared.
    set_library_link_sharing(&b, &b_link.parent_library_id, true, true)
        .await
        .unwrap();
    b_sync.unlisted_grace = Duration::ZERO;
    *fail.lock().unwrap() = Some("Author/".to_owned());
    for pass in 1..=3 {
        b_sync.sync_once().await.unwrap();
        for product in ["b1", "b2"] {
            assert!(shares(&a, product).await, "{product} on outage pass {pass}");
        }
    }

    // A title whose files can never be listed, while others list, holds a
    // pass from the start open only for its grace: then it is skipped, the
    // pass ends, and the library withdraws it.
    *fail.lock().unwrap() = Some(format!("Author/{first}/"));
    b_sync.sync_once().await.unwrap();
    b_sync.sync_once().await.unwrap();
    assert!(!shares(&a, &first).await, "skipped once out of grace");
    let other = if first == "b1" { "b2" } else { "b1" };
    assert!(shares(&a, other).await);
}

/// A store account's key of title `product_id` held by `holding_id`.
fn own_key(holding_id: &str, account_id: &str, product_id: &str) -> super::AcquiredTitleKey {
    super::AcquiredTitleKey {
        holding_id: holding_id.to_owned(),
        edition_id: "edition-1".to_owned(),
        source: "audible".to_owned(),
        plugin_key: "audible".to_owned(),
        account_id: account_id.to_owned(),
        marketplace: "us".to_owned(),
        product_id: product_id.to_owned(),
        updated_at: chrono::DateTime::UNIX_EPOCH,
    }
}

/// Two accounts hold one title: the first holding represents it, but a
/// later sibling's newer request moves the entry past the cursor.
#[test]
fn a_later_siblings_newer_change_moves_the_titles_entry() {
    let reference = super::CatalogRef {
        store: super::store_id("audible"),
        product_id: "B000TEST01".to_owned(),
        marketplace: "us".to_owned(),
    };
    let cursor = chrono::DateTime::parse_from_rfc3339("2026-11-01T00:00:00Z")
        .map(|at| at.with_timezone(&chrono::Utc))
        .unwrap();
    let asked = cursor + chrono::Duration::days(1);
    let mut out = Vec::new();
    let mut own = std::collections::BTreeMap::new();
    let first = own_key("holding-a", "owner", "B000TEST01");
    assert!(super::push_own(
        &mut out,
        &mut own,
        reference.clone(),
        first,
        cursor - chrono::Duration::days(1),
    ));
    let sibling = own_key("holding-b", "member", "B000TEST01");
    assert!(!super::push_own(
        &mut out,
        &mut own,
        reference.clone(),
        sibling,
        asked,
    ));
    // An older sibling never moves the entry back.
    let older = own_key("holding-c", "other", "B000TEST01");
    assert!(!super::push_own(
        &mut out, &mut own, reference, older, cursor
    ));
    assert_eq!(out.len(), 1);
    let entry = &out[0];
    assert_eq!(entry.order, super::own_order(asked, "holding-a"));
    assert!(entry.order.as_str() > super::own_order(cursor, "").as_str());
    match &entry.source {
        super::Source::Own(key) => assert_eq!(key.holding_id, "holding-a"),
        super::Source::Branch(_) => panic!("an own title became a branch entry"),
    }
}

/// A wanted reference with no marketplace (from a library that names none)
/// finds the one title with its store and product id, and neither of two
/// marketplace copies.
#[test]
fn a_wanted_reference_without_a_marketplace_finds_its_only_copy() {
    use std::collections::BTreeMap;

    use bookclerk_node_proto::CatalogRef;

    let reference = |product_id: &str, marketplace: &str| CatalogRef {
        store: "audible".to_owned(),
        product_id: product_id.to_owned(),
        marketplace: marketplace.to_owned(),
    };
    let entry = |product_id: &str, marketplace: &str| super::Entry {
        order: format!("{product_id}{marketplace}"),
        reference: reference(product_id, marketplace),
        source: super::Source::Own(own_key("h", "acct", product_id)),
    };
    let entries = [entry("one", "us"), entry("two", "us"), entry("two", "uk")];
    let by_ref: BTreeMap<CatalogRef, &super::Entry> = entries
        .iter()
        .map(|entry| (entry.reference.clone(), entry))
        .collect();
    let found = |wanted: CatalogRef| {
        super::wanted_entry(&by_ref, &wanted).map(|entry| entry.reference.clone())
    };
    assert_eq!(found(reference("one", "us")), Some(reference("one", "us")));
    assert_eq!(found(reference("one", "")), Some(reference("one", "us")));
    assert_eq!(found(reference("two", "uk")), Some(reference("two", "uk")));
    assert_eq!(found(reference("two", "")), None, "two copies: neither");
    assert_eq!(
        found(reference("one", "uk")),
        None,
        "a named marketplace is exact"
    );
}
