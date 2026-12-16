//! A person's Discover picks cross a branch link, end to end in one
//! process: branch B sends its feed over the node socket to library A,
//! A stores B's picks for the person and answers with its own, and the
//! link is not traded on again until it is due.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::control_plane::{
    load_library_link_keys, set_library_link_person, LibraryLink,
};
use bookclerk_library::{DiscoverSubject, LibraryStore, UserRole};
use bookclerk_node_client::{HostClient, HostClientConfig, HostClientHandle};
use bookclerk_node_proto::{CatalogMetadata, LinkedCard, LinkedEdition, LinkedPrice};
use tokio::sync::watch;

use super::super::person_sync::library_link;
use super::super::remote_bindings::RemoteCatalog;
use super::super::tests::{
    connected, host_store, join, owner_account, public_origin, serve, timing, FixedSampler,
};
use super::super::TransportRunner;
use super::*;
use crate::job_handler::{JobCommand, JobExecCtx, JobTransport};
use crate::node_api::host_person::node_link;

/// A link client that claims no jobs.
struct NoJobs;

impl JobTransport for NoJobs {
    async fn execute(&self, _cmd: JobCommand, _ctx: JobExecCtx) -> anyhow::Result<String> {
        anyhow::bail!("this test claims no jobs")
    }
}

/// Counts the rankings asked for.
#[derive(Default, Clone)]
struct CountingRanker(Arc<AtomicUsize>);

impl FeedRanker for CountingRanker {
    async fn rank(&self, _user_id: i64) {
        self.0.fetch_add(1, Ordering::SeqCst);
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
            share: None,
            claim_kinds: Vec::new(),
            claims_after_refresh: false,
            timing: timing(Duration::from_millis(200)),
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

/// A pick B ranked itself.
fn pick(origin: &str, asin: &str) -> LinkedCard {
    LinkedCard {
        origin: origin.into(),
        origin_label: None,
        hops: 1,
        position: 0,
        catalog: None,
        metadata: CatalogMetadata {
            title: format!("Pick {asin}"),
            ..CatalogMetadata::default()
        },
        cover_url: None,
        editions: vec![LinkedEdition {
            store: "audible".into(),
            marketplace: "us".into(),
            product_id: asin.into(),
            asin: Some(asin.into()),
            isbn: None,
            url: Some(format!("https://www.audible.com/pd/{asin}")),
            price: Some(LinkedPrice {
                cents: 1999,
                currency: "USD".into(),
                label: None,
            }),
        }],
    }
}

/// The linked candidates `user` holds in `store`.
async fn linked_rows(store: &LibraryStore, user: i64) -> Vec<String> {
    store
        .list_discover_candidates(&DiscoverSubject::User(user))
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.store_key)
        .filter(|key| key.starts_with("linked:"))
        .collect()
}

#[tokio::test]
async fn picks_cross_a_branch_link_and_wait_until_due() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    // A: the library, with Riley, who joined from branch B.
    let a_files = tempfile::tempdir().unwrap();
    let (a_state, a) = crate::node_api::tests::test_state(&a_files).await;
    let a_addr = serve(crate::api::router(Arc::clone(&a_state), None)).await;
    let a_origin = public_origin(&a_state, &format!("http://127.0.0.1:{}", a_addr.port())).await;
    let (riley, _token) = owner_account(&a, b"riley-token-v1").await;

    // B: the branch, where Riley is a local member.
    let b_files = tempfile::tempdir().unwrap();
    let b = host_store(b_files.path()).await;
    let b_riley = b
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    let link = join(&a, &b, riley, &a_origin, None).await.unwrap();
    assert!(set_library_link_person(
        &b,
        &link.parent_library_id,
        &link.remote_node_id,
        Some(b_riley)
    )
    .await
    .unwrap());
    let (handle, _stop) = start(&b, &link).await;
    let ranker = CountingRanker::default();
    let sync = LinkedFeedSync {
        library: b.clone(),
        library_id: link.parent_library_id.clone(),
        handle: handle.clone(),
        ranker: ranker.clone(),
    };

    // Until the person sync binds the link, nothing is due.
    assert_eq!(sync.exchange_once().await.unwrap(), None);
    b.bind_person_link(&library_link(&link.parent_library_id), b_riley)
        .await
        .unwrap();

    // Neither side has ranked a feed yet: nothing to store, and B asks
    // for its own ranking.
    assert_eq!(sync.exchange_once().await.unwrap(), Some(0));
    assert!(ranker.0.load(Ordering::SeqCst) >= 1);
    // Traded just now: not due again for a while.
    assert_eq!(sync.exchange_once().await.unwrap(), None);

    // What B sends is stored at A for Riley under B's node link, once the
    // link is due; A's own picks and three hops are dropped.
    let b_origin = crate::node_api::host_person::origin(&b).await.unwrap();
    let a_own = crate::node_api::host_person::origin(&a).await.unwrap();
    let a_link = node_link(handle.node_id());
    a.forget_person_link(&a_link).await.unwrap();
    let (cards, refreshing) = handle
        .discover_feed(vec![
            pick(&b_origin, "B0PICKB001"),
            pick(&a_own, "B0PICKA001"),
        ])
        .await
        .unwrap();
    assert!(cards.is_empty());
    assert!(refreshing, "A has no stored feed yet");
    let rows = linked_rows(&a, riley).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].starts_with(&format!("linked:{a_link}|1|{b_origin}")));

    // A malformed list is refused before anything is stored.
    let mut bad = pick(&b_origin, "B0PICKB002");
    bad.hops = 3;
    assert!(handle.discover_feed(vec![bad]).await.is_err());

    // Leaving takes the link's picks with it.
    a.forget_person_link(&a_link).await.unwrap();
    assert!(linked_rows(&a, riley).await.is_empty());
}
