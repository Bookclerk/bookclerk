//! A person's listening crosses a branch link in both directions, end to
//! end in one process: branch B pushes its member's progress over the node
//! socket to library A, A's own change comes back on the next pull, and
//! neither comes back to where it started.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::control_plane::{
    load_library_link_keys, set_library_link_person, LibraryLink,
};
use bookclerk_library::{LibraryStore, NewBook, PlaybackMs, PlaybackProgressEdit, UserRole};
use bookclerk_node_client::{HostClient, HostClientConfig, HostClientHandle};
use tokio::sync::watch;

use super::super::remote_bindings::RemoteCatalog;
use super::super::tests::{
    connected, host_store, join, owner_account, public_origin, serve, timing, FixedSampler,
};
use super::super::TransportRunner;
use super::*;
use crate::job_handler::{JobCommand, JobExecCtx, JobTransport};

/// The ASIN both libraries hold.
const ASIN: &str = "B0E2EPERS1";

/// A link client that claims no jobs.
struct NoJobs;

impl JobTransport for NoJobs {
    async fn execute(&self, _cmd: JobCommand, _ctx: JobExecCtx) -> anyhow::Result<String> {
        anyhow::bail!("this test claims no jobs")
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

/// Records [`ASIN`] in `store` on `account_id` and returns its edition id.
async fn hold(store: &LibraryStore, account_id: &str) -> String {
    let plugin = "path:file:///tmp/audible";
    store
        .upsert_account(plugin, account_id, "us", None, true, "audible")
        .await
        .unwrap();
    let book = NewBook {
        length_minutes: Some(600),
        ..NewBook::minimal(ASIN, account_id, "us", "Shared Title".to_string())
    };
    let record = store
        .scope(plugin, "audible")
        .upsert_book(&NewBook {
            plugin_key: plugin.into(),
            ..book
        })
        .await
        .unwrap();
    store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// Sets `user`'s position in `edition` to `position_ms`.
async fn listen(store: &LibraryStore, user: i64, edition: &str, position_ms: u64) {
    store
        .set_playback_progress(
            user,
            edition,
            None,
            &PlaybackProgressEdit {
                position: Some(PlaybackMs::new(position_ms).unwrap()),
                duration: None,
                finished: Some(false),
            },
        )
        .await
        .unwrap();
}

/// `user`'s position in `edition`, in milliseconds.
async fn position(store: &LibraryStore, user: i64, edition: &str) -> Option<u64> {
    store
        .playback_progress(user, edition)
        .await
        .unwrap()
        .map(|progress| progress.position.get())
}

#[tokio::test]
async fn listening_crosses_a_branch_link_both_ways_without_echo() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    // A: the library, with Riley, who joined from branch B.
    let a_files = tempfile::tempdir().unwrap();
    let (a_state, a) = crate::node_api::tests::test_state(&a_files).await;
    let a_addr = serve(crate::api::router(Arc::clone(&a_state), None)).await;
    let a_origin = public_origin(&a_state, &format!("http://127.0.0.1:{}", a_addr.port())).await;
    let (riley, _token) = owner_account(&a, b"riley-token-v1").await;
    let a_edition = hold(&a, "a-store-acct").await;

    // B: the branch, where Riley is a local member holding the same book.
    let b_files = tempfile::tempdir().unwrap();
    let b = host_store(b_files.path()).await;
    let b_riley = b
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    let b_edition = hold(&b, "b-store-acct").await;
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
    let sync = PersonSync {
        library: b.clone(),
        library_id: link.parent_library_id.clone(),
        handle,
    };

    // B to A.
    listen(&b, b_riley, &b_edition, 120_000).await;
    assert_eq!(sync.sync_once().await.unwrap(), (1, 0));
    assert_eq!(position(&a, riley, &a_edition).await, Some(120_000));
    // Applying it at A does not send it back.
    assert_eq!(sync.sync_once().await.unwrap(), (0, 0));

    // A to B.
    listen(&a, riley, &a_edition, 300_000).await;
    assert_eq!(sync.sync_once().await.unwrap(), (0, 1));
    assert_eq!(position(&b, b_riley, &b_edition).await, Some(300_000));
    // Applying it at B does not send it back.
    assert_eq!(sync.sync_once().await.unwrap(), (0, 0));

    // A batch past the limits is refused before anything is stored.
    let ahead = bookclerk_node_proto::PersonRecord {
        hlc: bookclerk_node_proto::Hlc {
            ms: now_ms() + bookclerk_node_proto::MAX_HLC_LEAD_MS + 60_000,
            counter: 0,
            origin: "lib-b".into(),
        },
        record: bookclerk_node_proto::PersonState::Exclusion {
            work: bookclerk_node_proto::ItemRef {
                catalog: None,
                ids: vec![bookclerk_node_proto::LookupIdentifier {
                    scheme: bookclerk_node_proto::LookupScheme::Asin,
                    value: ASIN.into(),
                    marketplace: "us".into(),
                }],
            },
            state: Some(bookclerk_node_proto::Present {}),
        },
    };
    assert!(sync.handle.person_push(vec![ahead]).await.is_err());

    // Leaving the library drops the link's exchange and what only it
    // brought to B.
    assert!(
        b.forget_person_link(&library_link(&link.parent_library_id))
            .await
            .unwrap()
            > 0
    );
    assert!(b
        .person_link(&library_link(&link.parent_library_id))
        .await
        .unwrap()
        .is_none());
    assert_eq!(position(&b, b_riley, &b_edition).await, None);
}

#[test]
fn only_a_person_changed_wake_starts_a_pass() {
    assert!(is_person_changed(
        &serde_json::json!({"type": "person.changed"})
    ));
    assert!(!is_person_changed(
        &serde_json::json!({"type": "catalog.asked"})
    ));
    assert_eq!(library_link("lib-1"), "library:lib-1");
}
