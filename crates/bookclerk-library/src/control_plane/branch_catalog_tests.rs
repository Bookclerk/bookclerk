//! Branches of branches on the library side: titles a branch shares land
//! as its owner's, deduplicated by provenance, store and product id; a
//! stale fence, a branch that stopped sharing, left or is no longer
//! trusted records nothing; titles the library already holds for that
//! user are not echoed back; a full pass withdraws what it no longer
//! names; and catalog uploads commit only under the live fence.

use bookclerk_node_proto::{
    CatalogFile, CatalogMetadata, CatalogRef, CatalogTitle, FileCopy, UploadFile, CATALOG_ITEM,
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set};

use super::*;
use crate::control_plane::*;
use crate::entities::{node_credentials, nodes};
use crate::master_key::master_key_test_lock_async;
use crate::models::UserRole;
use crate::store::{FileOwner, FileRole, LibraryStore, NewBook};

const PLUGIN: &str = "path:file:///tmp/store#store";
const BRANCH: &str = "branch-b";

async fn store_in(dir: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open(&dir.join("library.db"))
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    crate::configure_master_key(dir).expect("master key");
    LibraryStore::from_connection(db)
}

async fn add_node(store: &LibraryStore, node_id: &str, kind: &str, owner: Option<i64>) {
    let now = chrono::Utc::now().to_rfc3339();
    nodes::ActiveModel {
        node_id: Set(node_id.into()),
        library_id: Set("library".into()),
        created_at: Set(now.clone()),
        incarnation: Set("test".into()),
        heartbeat_at: Set(now.clone()),
        software_version: Set("1.0.0".into()),
        schema_state: Set("current".into()),
        compatible: Set(1),
        target: Set(String::new()),
        labels_json: Set("[]".into()),
        kind: Set(kind.into()),
        owner_user_id: Set(owner),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    if kind == "branch" {
        node_credentials::ActiveModel {
            node_id: Set(node_id.into()),
            sign_public_key: Set(vec![1; 32]),
            box_public_key: Set(vec![2; 32]),
            link_id: Set(format!("link-{node_id}")),
            enrolled_at: Set(now),
            revoked_at: Set(None),
            last_connected_at: Set(None),
        }
        .insert(store.db())
        .await
        .unwrap();
    }
}

/// An owner library with a member who owns the branch node.
async fn world(dir: &std::path::Path) -> (LibraryStore, i64) {
    let store = store_in(dir).await;
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    add_node(&store, BRANCH, "branch", Some(member.id)).await;
    (store, member.id)
}

fn title(product: &str, size: u64) -> CatalogTitle {
    let key = format!("Author/{product}/{product}.m4b");
    CatalogTitle {
        store: "audible".into(),
        product_id: product.into(),
        marketplace: "us".into(),
        metadata: CatalogMetadata {
            title: format!("Title {product}"),
            authors: Some("Author".into()),
            ..CatalogMetadata::default()
        },
        primary_key: key.clone(),
        pdf_key: None,
        files: vec![CatalogFile {
            key,
            size,
            content_type: Some("audio/mp4".into()),
            version: None,
        }],
    }
}

fn reference(product: &str) -> CatalogRef {
    CatalogRef {
        store: "audible".into(),
        product_id: product.into(),
        marketplace: "us".into(),
    }
}

async fn open(store: &LibraryStore, share: bool, include: bool) -> CatalogSessionOpened {
    match begin_catalog(store, BRANCH, share, include).await.unwrap() {
        CatalogBegin::Opened(opened) => opened,
        other => panic!("expected a session: {other:?}"),
    }
}

async fn accepted(
    store: &LibraryStore,
    fence: i64,
    cursor: &str,
    done: bool,
    titles: &[CatalogTitle],
) -> (u64, u64, Vec<CatalogRef>) {
    match accept_catalog_batch(store, BRANCH, fence, cursor, done, titles)
        .await
        .unwrap()
    {
        CatalogAccept::Accepted {
            upserted,
            skipped,
            wanted,
        } => (upserted, skipped, wanted),
        other => panic!("expected the batch accepted: {other:?}"),
    }
}

#[tokio::test]
async fn shared_titles_land_as_the_branch_owners_and_deduplicate() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;

    let session = open(&store, true, true).await;
    assert_eq!(session.fence, 1);
    assert_eq!(session.cursor, "");
    let (upserted, skipped, wanted) = accepted(
        &store,
        session.fence,
        "c1",
        false,
        &[title("p1", 10), title("p2", 20)],
    )
    .await;
    assert_eq!((upserted, skipped), (2, 0));
    assert_eq!(wanted, vec![reference("p1"), reference("p2")]);

    // The same titles again: still one row each.
    accepted(&store, session.fence, "c2", false, &[title("p1", 10)]).await;
    let rows = list_branch_titles(&store, Some(BRANCH), 100).await.unwrap();
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row.owner_user_id, Some(member), "attributed to the owner");
        assert_eq!(row.provenance, format!("node:{BRANCH}"));
        assert!(!row.delivered);
    }

    // Reopening resumes after the cursor and asks again for the files.
    let again = open(&store, true, true).await;
    assert_eq!(again.fence, 2);
    assert_eq!(again.cursor, "c2");
    let mut wanted = again.wanted.clone();
    wanted.sort();
    assert_eq!(wanted, vec![reference("p1"), reference("p2")]);
    // A batch under the old fence is lost and writes nothing.
    assert_eq!(
        accept_catalog_batch(&store, BRANCH, 1, "c3", false, &[title("p3", 1)])
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
    assert_eq!(
        list_branch_titles(&store, Some(BRANCH), 100)
            .await
            .unwrap()
            .len(),
        2
    );
}

/// One product sold in two marketplaces is two titles: both are recorded
/// and asked for, each under its own reference, and an upload names the
/// one it delivers.
#[tokio::test]
async fn a_second_marketplace_copy_of_a_product_is_its_own_title() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    let mut uk = title("p1", 11);
    uk.marketplace = "uk".into();
    uk.primary_key = "Author/p1 (uk)/p1.m4b".into();
    uk.files[0].key = uk.primary_key.clone();
    let uk_ref = CatalogRef {
        marketplace: "uk".into(),
        ..reference("p1")
    };
    let (upserted, skipped, wanted) = accepted(
        &store,
        session.fence,
        "c1",
        false,
        &[title("p1", 10), uk.clone()],
    )
    .await;
    assert_eq!((upserted, skipped), (2, 0));
    let mut wanted = wanted;
    wanted.sort();
    assert_eq!(wanted, vec![uk_ref.clone(), reference("p1")]);
    assert_eq!(
        list_branch_titles(&store, Some(BRANCH), 100)
            .await
            .unwrap()
            .len(),
        2
    );
    let again = open(&store, true, true).await;
    let mut wanted = again.wanted.clone();
    wanted.sort();
    assert_eq!(wanted, vec![uk_ref.clone(), reference("p1")]);
    // The upload of the UK copy is checked against the UK manifest.
    let destinations = vec![GrantedDestination::new("local", 0)];
    let files = vec![UploadFile {
        copies: vec![FileCopy {
            destination: "local".into(),
            key: uk.primary_key.clone(),
        }],
        size: 11,
        sha256: "ab".repeat(32),
        content_type: None,
        probe: None,
    }];
    assert!(matches!(
        grant_catalog_upload(
            &store,
            BRANCH,
            again.fence,
            "shared-node",
            &uk_ref,
            &files,
            &destinations,
        )
        .await
        .unwrap(),
        UploadGrant::Granted { .. }
    ));
}

/// A share reference names the marketplace only when there is one, and
/// a product id holding `:` or `@` reads back whole.
#[test]
fn share_refs_round_trip() {
    for reference in [
        reference("p1"),
        CatalogRef {
            marketplace: String::new(),
            ..reference("p1")
        },
        CatalogRef {
            product_id: "urn:isbn:978@1".into(),
            ..reference("p1")
        },
    ] {
        assert_eq!(split_share_ref(&share_ref(&reference)), reference);
    }
    assert_eq!(
        share_ref(&CatalogRef {
            marketplace: String::new(),
            ..reference("p1")
        }),
        "audible:p1",
        "a title without a marketplace keeps the earlier form"
    );
    assert_eq!(share_ref(&reference("p1")), "audible@us:p1");
}

/// A limited listing is a prefix of the full listing (by holding id).
#[tokio::test]
async fn branch_title_limits_are_prefixes_of_the_full_listing() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(
        &store,
        session.fence,
        "c1",
        false,
        &[title("p3", 30), title("p1", 10), title("p2", 20)],
    )
    .await;
    let products = |rows: Vec<BranchTitle>| -> Vec<String> {
        rows.into_iter().map(|row| row.product_id).collect()
    };
    let full = products(list_branch_titles(&store, Some(BRANCH), 100).await.unwrap());
    let mut sorted = full.clone();
    sorted.sort();
    assert_eq!(sorted, ["p1", "p2", "p3"]);
    for limit in 1..=4u64 {
        let page = products(
            list_branch_titles(&store, Some(BRANCH), limit)
                .await
                .unwrap(),
        );
        assert_eq!(page, full[..usize::try_from(limit).unwrap().min(3)]);
    }
}

#[tokio::test]
async fn only_a_trusted_branch_may_share() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "shared_branch", "shared", Some(member)).await;
    for node in ["shared_branch", "nobody"] {
        assert_eq!(
            begin_catalog(&store, node, true, true).await.unwrap(),
            CatalogBegin::Refused("not_a_branch"),
            "{node}"
        );
    }
    let session = open(&store, true, true).await;
    // A malformed title refuses the whole batch.
    let mut bad = title("p2", 1);
    bad.primary_key = "elsewhere.m4b".into();
    assert_eq!(
        accept_catalog_batch(
            &store,
            BRANCH,
            session.fence,
            "c",
            false,
            &[title("p1", 1), bad]
        )
        .await
        .unwrap(),
        CatalogAccept::Refused("invalid_manifest")
    );
    assert_eq!(
        accept_catalog_batch(
            &store,
            BRANCH,
            session.fence,
            "c",
            false,
            &[title("p1", 1), title("p1", 1)]
        )
        .await
        .unwrap(),
        CatalogAccept::Refused("duplicate_title")
    );
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
    // A disabled owner makes the fence useless.
    store
        .set_user_status(member, crate::models::UserStatus::Disabled)
        .await
        .unwrap();
    assert_eq!(
        accept_catalog_batch(&store, BRANCH, session.fence, "c", false, &[title("p1", 1)])
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
}

/// Records `product` as a book of this library on an account `member`
/// owns, so a branch of theirs naming it is not echoed back.
async fn hold_for(store: &LibraryStore, member: i64, product: &str) {
    store
        .upsert_account(PLUGIN, "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, PLUGIN, "riley-acct", "test")
        .await
        .unwrap();
    store
        .scope(PLUGIN, "audible")
        .upsert_book(&NewBook {
            product_id: product.into(),
            plugin_key: PLUGIN.into(),
            source: "audible".into(),
            account_id: "riley-acct".into(),
            asin: None,
            isbn: None,
            marketplace: "us".into(),
            title: product.into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_title_the_library_holds_for_that_user_is_not_echoed_back() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    hold_for(&store, member, "mine").await;
    let session = open(&store, true, true).await;
    let (upserted, skipped, wanted) = accepted(
        &store,
        session.fence,
        "c",
        false,
        &[title("mine", 1), title("theirs", 1)],
    )
    .await;
    assert_eq!((upserted, skipped), (1, 1));
    assert_eq!(wanted, vec![reference("theirs")]);
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].product_id, "theirs");
}

/// A title a full pass skips because the library now holds it for the
/// branch's owner is still one the branch names: its holding is not
/// withdrawn as if the branch had dropped it.
#[tokio::test]
async fn a_full_pass_does_not_withdraw_a_title_it_skips_as_held_here() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    let first = open(&store, true, true).await;
    accepted(
        &store,
        first.fence,
        "c",
        true,
        &[title("held", 1), title("gone", 1)],
    )
    .await;
    hold_for(&store, member, "held").await;
    // A new pass from the start names "held" again (skipped as held
    // here) but no longer "gone".
    let second = open(&store, true, false).await;
    assert_eq!(second.cursor, "");
    let (upserted, skipped, _) =
        accepted(&store, second.fence, "c", true, &[title("held", 1)]).await;
    assert_eq!((upserted, skipped), (0, 1));
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    let products: Vec<&str> = rows.iter().map(|row| row.product_id.as_str()).collect();
    assert_eq!(products, ["held"], "only the title no longer named went");
}

#[tokio::test]
async fn stopping_sharing_or_leaving_removes_the_branchs_holdings() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &[title("p1", 1)]).await;

    let stopped = open(&store, false, true).await;
    assert!(stopped.wanted.is_empty());
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(removed_events(&store).await, 1);
    // While sharing is off, nothing new is recorded.
    assert_eq!(
        accept_catalog_batch(&store, BRANCH, stopped.fence, "c", false, &[title("p2", 1)])
            .await
            .unwrap(),
        CatalogAccept::Lost
    );

    // Sharing again restores the title the branch names again.
    let resumed = open(&store, true, true).await;
    assert_eq!(resumed.cursor, "", "a settings change restarts the pass");
    accepted(&store, resumed.fence, "c", false, &[title("p1", 1)]).await;
    assert_eq!(
        branch_title_counts(&store, BRANCH).await.unwrap(),
        BranchTitleCounts {
            shared: 1,
            delivered: 0,
            detached: 0,
        }
    );

    // Leaving removes everything it shared.
    assert!(super::super::record_node_left(&store, BRANCH)
        .await
        .unwrap());
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(removed_events(&store).await, 2);
    // A retried leave finds the credential revoked and redoes only the
    // idempotent cleanup; an unknown node is still answered false.
    assert!(!super::super::record_node_left(&store, BRANCH)
        .await
        .unwrap());
    assert!(!super::super::record_node_left(&store, "no-such-node")
        .await
        .unwrap());
    assert_eq!(
        begin_catalog(&store, BRANCH, true, true).await.unwrap(),
        CatalogBegin::Refused("not_a_branch")
    );
    // No files arrived, so nothing was left behind to forget.
    assert_eq!(
        remove_detached_branch_titles(&store, Some(BRANCH))
            .await
            .unwrap(),
        0
    );
}

/// `holding_removed` events published so far.
async fn removed_events(store: &LibraryStore) -> usize {
    crate::entities::domain_events::Entity::find()
        .filter(crate::entities::domain_events::Column::EventType.eq(crate::store::HOLDING_REMOVED))
        .count(store.db())
        .await
        .unwrap()
        .try_into()
        .unwrap()
}

#[tokio::test]
async fn a_full_pass_withdraws_what_it_no_longer_names() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let first = open(&store, true, true).await;
    accepted(
        &store,
        first.fence,
        "c",
        true,
        &[title("own", 1), title("from-below", 1)],
    )
    .await;
    // "Include books from my own branches" turned off: a new pass from
    // the start names only the branch's own title.
    let second = open(&store, true, false).await;
    assert_eq!(second.cursor, "");
    accepted(&store, second.fence, "c", true, &[title("own", 1)]).await;
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    let products: Vec<&str> = rows.iter().map(|row| row.product_id.as_str()).collect();
    assert_eq!(products, ["own"]);
    assert_eq!(removed_events(&store).await, 1);
}

/// A batch of `p1` and `p2`, read and checked under `fence` but not yet
/// written.
async fn prepared_batch(store: &LibraryStore, fence: i64) -> PreparedCatalogBatch {
    match prepare_catalog_batch(
        store,
        BRANCH,
        fence,
        "b",
        true,
        &[title("p1", 1), title("p2", 1)],
    )
    .await
    .unwrap()
    {
        Ok(prepared) => prepared,
        Err(other) => panic!("expected a prepared batch: {other:?}"),
    }
}

/// A batch read under a live fence whose branch stops sharing or leaves
/// before it is written records nothing: the branch holds nothing here
/// afterwards, and the cursor does not move.
#[tokio::test]
async fn a_batch_overtaken_by_a_detach_records_nothing() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "a", false, &[title("p1", 1)]).await;

    // Sharing turned off between the read and the write.
    let prepared = prepared_batch(&store, session.fence).await;
    open(&store, false, true).await;
    assert_eq!(
        apply_catalog_batch(&store, BRANCH, session.fence, prepared)
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());

    // The branch left between the read and the write.
    let resumed = open(&store, true, true).await;
    accepted(&store, resumed.fence, "a", false, &[title("p1", 1)]).await;
    let prepared = prepared_batch(&store, resumed.fence).await;
    assert!(super::super::record_node_left(&store, BRANCH)
        .await
        .unwrap());
    assert_eq!(
        apply_catalog_batch(&store, BRANCH, resumed.fence, prepared)
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
    let node = nodes::Entity::find_by_id(BRANCH.to_string())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.catalog_cursor, "a", "the cursor did not move");
    assert!(
        node.catalog_pass_started_at.is_some(),
        "the pass did not end"
    );
}

/// Sessions resume after a completed pass, but a day after it the library
/// asks for a full pass again, so titles a branch no longer has are
/// withdrawn; a pass still under way is never restarted.
#[tokio::test]
async fn a_full_pass_is_asked_for_again_a_day_later() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let first = open(&store, true, true).await;
    accepted(&store, first.fence, "a", false, &[title("gone", 1)]).await;
    // Under way: a reconnect resumes it.
    assert_eq!(open(&store, true, true).await.cursor, "a");
    let resumed = open(&store, true, true).await;
    accepted(&store, resumed.fence, "b", true, &[]).await;
    assert_eq!(open(&store, true, true).await.cursor, "b");

    let long_ago = (chrono::Utc::now() - FULL_CATALOG_PASS_EVERY - chrono::Duration::minutes(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    nodes::Entity::update_many()
        .col_expr(
            nodes::Column::CatalogFullPassAt,
            sea_orm::sea_query::Expr::value(long_ago),
        )
        .filter(nodes::Column::NodeId.eq(BRANCH))
        .exec(store.db())
        .await
        .unwrap();
    let full = open(&store, true, true).await;
    assert_eq!(full.cursor, "", "a day later the pass starts over");
    accepted(&store, full.fence, "c", true, &[]).await;
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(open(&store, true, true).await.cursor, "c");
}

#[tokio::test]
async fn a_catalog_upload_commits_only_under_the_live_fence() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &[title("p1", 3)]).await;
    let destinations = vec![
        GrantedDestination::new("local", 0),
        GrantedDestination::new("s3", 0),
    ];
    let file = |key: &str, size: u64| UploadFile {
        copies: destinations
            .iter()
            .map(|destination| FileCopy {
                destination: destination.id.clone(),
                key: key.into(),
            })
            .collect(),
        size,
        sha256: "ab".repeat(32),
        content_type: None,
        probe: None,
    };
    let key = "Author/p1/p1.m4b";
    let grant = |files: Vec<UploadFile>, fence: i64| {
        let store = store.clone();
        let destinations = destinations.clone();
        async move {
            grant_catalog_upload(
                &store,
                BRANCH,
                fence,
                "shared-node",
                &reference("p1"),
                &files,
                &destinations,
            )
            .await
            .unwrap()
        }
    };
    assert!(matches!(
        grant(vec![file(key, 4)], session.fence).await,
        UploadGrant::Refused("manifest_changed")
    ));
    assert!(matches!(
        grant(vec![file("other.m4b", 3)], session.fence).await,
        UploadGrant::Refused("manifest_changed")
    ));
    assert!(matches!(
        grant(vec![file(key, 3)], session.fence + 1).await,
        UploadGrant::Lost
    ));
    assert!(matches!(
        grant_catalog_upload(
            &store,
            BRANCH,
            session.fence,
            "shared-node",
            &reference("nope"),
            &[file(key, 3)],
            &destinations
        )
        .await
        .unwrap(),
        UploadGrant::Refused("unknown_title")
    ));
    let UploadGrant::Granted {
        upload_id, token, ..
    } = grant(vec![file(key, 3)], session.fence).await
    else {
        panic!("expected a grant");
    };
    let upload = authorize_upload(&store, &upload_id, &token, false)
        .await
        .unwrap()
        .expect("the token opens the upload");
    assert!(upload.is_catalog());
    assert_eq!(upload.job_id, CATALOG_ITEM);
    assert!(upload_fence_live(&store, &upload).await.unwrap());
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert_eq!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Committed {
            job_completed: false
        }
    );
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    assert!(rows[0].delivered, "the files arrived");
    assert!(pending_deliveries(&store, BRANCH, 10)
        .await
        .unwrap()
        .is_empty());

    // A second upload whose fence moves on before the commit is lost.
    accepted(&store, session.fence, "c", false, &[title("p1", 5)]).await;
    let UploadGrant::Granted { upload_id, .. } = grant(vec![file(key, 5)], session.fence).await
    else {
        panic!("expected a grant");
    };
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    let reopened = open(&store, true, true).await;
    assert_eq!(reopened.wanted, vec![reference("p1")]);
    assert_eq!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Lost
    );
    assert!(!list_branch_titles(&store, None, 10).await.unwrap()[0].delivered);

    // Once the branch stops sharing, the files it delivered are entries
    // the owner may forget; the files themselves stay.
    open(&store, false, true).await;
    assert_eq!(
        branch_title_counts(&store, BRANCH).await.unwrap(),
        BranchTitleCounts {
            shared: 0,
            delivered: 0,
            detached: 1,
        }
    );
    assert_eq!(
        remove_detached_branch_titles(&store, None).await.unwrap(),
        1
    );
    assert_eq!(
        branch_title_counts(&store, BRANCH).await.unwrap().detached,
        0
    );
}

#[tokio::test]
async fn ancestry_lists_this_library_then_every_parent_and_refuses_cycles() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(dir.path()).await;
    assert!(library_ancestry(&store).await.unwrap().is_empty());
    assert_eq!(join_cycle(&store, &["x".into()]).await.unwrap(), None);
    super::super::align_library_root(&store, dir.path(), None)
        .await
        .unwrap();
    let own = super::super::load_library_row(&store)
        .await
        .unwrap()
        .unwrap()
        .library_id;
    assert_eq!(library_ancestry(&store).await.unwrap(), vec![own.clone()]);
    record_library_link(
        &store,
        &NewLibraryLink {
            parent_library_id: "parent".into(),
            owner_origin: "https://parent.example".into(),
            remote_node_id: "node-1".into(),
            spki_pin: None,
        },
        &LibraryLinkKeys::generate(),
    )
    .await
    .unwrap();
    set_library_link_ancestry(&store, "parent", &["parent".into(), "root".into()])
        .await
        .unwrap();
    assert!(
        set_library_link_ancestry(&store, "parent", &["not ok".into()])
            .await
            .is_err()
    );
    assert_eq!(
        library_ancestry(&store).await.unwrap(),
        vec![own.clone(), "parent".to_string(), "root".to_string()]
    );
    assert_eq!(
        join_cycle(&store, &["c".into(), own.clone(), "root".into()])
            .await
            .unwrap(),
        Some(own.clone())
    );
    assert_eq!(join_cycle(&store, &["root".into()]).await.unwrap(), None);
    // The settings default on and are kept.
    let link = load_library_link(&store, "parent").await.unwrap().unwrap();
    assert!(link.share_books && link.include_branches);
    assert!(set_library_link_sharing(&store, "parent", false, true)
        .await
        .unwrap());
    let link = load_library_link(&store, "parent").await.unwrap().unwrap();
    assert!(!link.share_books && link.include_branches);
    // Settings → Library writes every setting at once, keeping the ones it
    // leaves out.
    let settings = LibraryLinkSettings {
        share_books: true,
        include_branches: false,
        list_members_books: Some(false),
        work_for_members: Some(true),
        keep_member_copies: None,
        keep_copies: Some(false),
    };
    assert!(set_library_link_settings(&store, "parent", settings)
        .await
        .unwrap());
    let link = load_library_link(&store, "parent").await.unwrap().unwrap();
    assert!(link.share_books && !link.include_branches && !link.list_members_books);
    assert!(link.work_for_members && !link.keep_member_copies);
    assert!(!link.keep_copies, "keep copies is written with the rest");
    assert!(!set_library_link_settings(&store, "elsewhere", settings)
        .await
        .unwrap());
    // A left link no longer counts.
    leave_library_link(&store, "parent", None).await.unwrap();
    assert_eq!(library_ancestry(&store).await.unwrap(), vec![own]);
}

/// A join that would leave this library more ancestors than an ancestry
/// can name is refused, not cut short: the farthest ancestor would drop
/// out of what this library reports, and a loop through it could form.
#[tokio::test]
async fn a_join_past_the_ancestry_limit_is_refused() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(dir.path()).await;
    let chain = |len: usize| -> Vec<String> { (0..len).map(|at| format!("lib{at}")).collect() };
    let limit = bookclerk_node_proto::MAX_ANCESTRY;
    // Without a library identity yet, the one this install gets counts.
    assert!(!join_overflows_ancestry(&store, &chain(limit - 1))
        .await
        .unwrap());
    assert!(join_overflows_ancestry(&store, &chain(limit))
        .await
        .unwrap());
    super::super::align_library_root(&store, dir.path(), None)
        .await
        .unwrap();
    assert!(!join_overflows_ancestry(&store, &chain(limit - 1))
        .await
        .unwrap());
    // A parent at the limit (perhaps already cut there) leaves no room.
    assert!(join_overflows_ancestry(&store, &chain(limit))
        .await
        .unwrap());
    // Another parent's ancestry counts too; one already named does not.
    record_library_link(
        &store,
        &NewLibraryLink {
            parent_library_id: "other".into(),
            owner_origin: "https://other.example".into(),
            remote_node_id: "node-1".into(),
            spki_pin: None,
        },
        &LibraryLinkKeys::generate(),
    )
    .await
    .unwrap();
    set_library_link_ancestry(&store, "other", &["other".into(), "lib0".into()])
        .await
        .unwrap();
    assert!(join_overflows_ancestry(&store, &chain(limit - 1))
        .await
        .unwrap());
    assert!(!join_overflows_ancestry(&store, &chain(limit - 2))
        .await
        .unwrap());
}

/// A branch's files never land on a key another title here uses: one of
/// this library's own books (its audio, or a file beside it with the same
/// stem) or another branch's title; `%` and `_` in a key match only
/// themselves.
#[tokio::test]
async fn a_catalog_upload_never_overwrites_another_titles_files() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    store
        .upsert_account(PLUGIN, "someone-else", "us", None, true, "test")
        .await
        .unwrap();
    let own = store
        .scope(PLUGIN, "store")
        .upsert_book(&NewBook {
            product_id: "own".into(),
            plugin_key: PLUGIN.into(),
            source: "store".into(),
            account_id: "someone-else".into(),
            asin: None,
            isbn: None,
            marketplace: "us".into(),
            title: "Own".into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
    store
        .set_acquire_status(
            &own.holding_id,
            "someone-else",
            crate::models::AcquireStatus::Acquired,
            Some("Author/own/own.mp3"),
            None,
        )
        .await
        .unwrap();
    let keyed = |product: &str, key: &str| CatalogTitle {
        primary_key: key.into(),
        files: vec![CatalogFile {
            key: key.into(),
            size: 1,
            content_type: None,
            version: None,
        }],
        ..title(product, 1)
    };
    let titles = [
        keyed("same-stem", "Author/own/own.m4b"),
        keyed("wild", "Author/o_n/o_n.m4b"),
        keyed("free", "Author/free/free.m4b"),
    ];
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &titles).await;
    let destinations = vec![GrantedDestination::new("local", 0)];
    let grant = |branch: &'static str, fence: i64, product: &'static str, key: &'static str| {
        let store = store.clone();
        let destinations = destinations.clone();
        async move {
            let files = vec![UploadFile {
                copies: vec![FileCopy {
                    destination: "local".into(),
                    key: key.into(),
                }],
                size: 1,
                sha256: "ab".repeat(32),
                content_type: None,
                probe: None,
            }];
            grant_catalog_upload(
                &store,
                branch,
                fence,
                "shared-node",
                &reference(product),
                &files,
                &destinations,
            )
            .await
            .unwrap()
        }
    };
    let asked = || {
        let store = store.clone();
        async move {
            pending_deliveries(&store, BRANCH, 10)
                .await
                .unwrap()
                .into_iter()
                .map(|r| r.product_id)
                .collect::<Vec<_>>()
        }
    };
    assert!(asked().await.contains(&"same-stem".to_string()));
    assert!(matches!(
        grant(BRANCH, session.fence, "same-stem", "Author/own/own.m4b").await,
        UploadGrant::Refused("key_in_use")
    ));
    // Refused for good: not asked for again on every session (#321)...
    assert!(!asked().await.contains(&"same-stem".to_string()));
    // ...until a day has passed (or the manifest changes).
    holdings::Entity::update_many()
        .col_expr(
            holdings::Column::RefusedAt,
            sea_orm::sea_query::Expr::value("2000-01-01T00:00:00Z"),
        )
        .filter(holdings::Column::RefusedDigest.is_not_null())
        .exec(store.db())
        .await
        .unwrap();
    assert!(asked().await.contains(&"same-stem".to_string()));
    assert!(matches!(
        grant(BRANCH, session.fence, "wild", "Author/o_n/o_n.m4b").await,
        UploadGrant::Granted { .. }
    ));
    assert!(matches!(
        grant(BRANCH, session.fence, "free", "Author/free/free.m4b").await,
        UploadGrant::Granted { .. }
    ));

    // Another branch offering a key a first branch's title holds.
    let other = match begin_catalog(&store, "branch-c", true, true).await.unwrap() {
        CatalogBegin::Opened(opened) => opened,
        other => panic!("expected a session: {other:?}"),
    };
    match accept_catalog_batch(
        &store,
        "branch-c",
        other.fence,
        "c",
        false,
        &[
            keyed("free", "Author/free/free.m4b"),
            keyed("free-c", "Author/free/free.m4b"),
        ],
    )
    .await
    .unwrap()
    {
        CatalogAccept::Accepted { upserted: 2, .. } => {}
        other => panic!("expected the batch accepted: {other:?}"),
    }
    // The same edition already has its audio from the first branch: it is
    // delivered once.
    assert!(matches!(
        grant("branch-c", other.fence, "free", "Author/free/free.m4b").await,
        UploadGrant::Refused("edition_has_files")
    ));
    // Another edition on the same key.
    assert!(matches!(
        grant("branch-c", other.fence, "free-c", "Author/free/free.m4b").await,
        UploadGrant::Refused("key_in_use")
    ));
}

/// Two branches that pass the once-per-edition check for one edition at
/// the same moment, under different keys, cannot both be granted: the
/// grant checks again once its own keys are claimed, so the one that
/// finds the other's claims gives its own back and is refused.
#[tokio::test]
async fn overlapping_grants_of_one_edition_grant_one() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    let keyed = |key: &str| CatalogTitle {
        primary_key: key.into(),
        files: vec![CatalogFile {
            key: key.into(),
            size: 1,
            content_type: None,
            version: None,
        }],
        ..title("free", 1)
    };
    let fence_b = open_branch(&store, BRANCH, &[keyed("Author/free/free.m4b")]).await;
    let fence_c = open_branch(&store, "branch-c", &[keyed("Author/free2/free.m4b")]).await;
    // Branch C's grant read the edition before branch B claimed it: its
    // preflight passed, and it goes on to open its upload.
    let (row_c, edition, shared_c) = shared_holding(&store, "branch-c", &reference("free"))
        .await
        .unwrap()
        .expect("branch C shares the title");
    assert!(
        !edition_has_other_audio(&store, "branch-c", &edition, &row_c.id)
            .await
            .unwrap()
    );
    let UploadGrant::Granted { upload_id: b, .. } =
        grant_branch_local(&store, BRANCH, fence_b, "free", &["Author/free/free.m4b"]).await
    else {
        panic!("branch B is granted first");
    };
    let files = local_files(&["Author/free2/free.m4b"]);
    let destinations = [UploadDestination {
        id: "local".into(),
        title_folders: vec!["Author/free2".into()],
        title_names: None,
        config_revision: 0,
    }];
    let request = UploadGrantRequest {
        holding_id: &row_c.id,
        primary_key: &shared_c.primary_key,
        pdf_key: None,
        files: &files,
        destinations: &destinations,
    };
    let digest = row_c.share_digest.clone().unwrap_or_default();
    let late = super::super::uploads::open_upload_session(
        &store,
        "branch-c",
        bookclerk_node_proto::CATALOG_ITEM,
        fence_c,
        "shared-node",
        &request,
        super::super::uploads::OpenAs::Catalog { digest: &digest },
    )
    .await
    .unwrap();
    assert!(
        matches!(late, UploadGrant::Refused("edition_has_files")),
        "{late:?}"
    );
    assert!(
        store
            .edition_file("local", "Author/free2/free.m4b")
            .await
            .unwrap()
            .is_none(),
        "the refused grant gave its key back"
    );
    let held = store
        .edition_file("local", "Author/free/free.m4b")
        .await
        .unwrap()
        .expect("branch B keeps its claim");
    assert_eq!(held.writer, b);
}

/// Adds a book of `product` to the library under `account`, acquired with
/// its audio at `key`; answers its uuid.
async fn acquired_book(store: &LibraryStore, account: &str, product: &str, key: &str) -> String {
    store
        .upsert_account(PLUGIN, account, "us", None, true, "test")
        .await
        .unwrap();
    let book = store
        .scope(PLUGIN, "store")
        .upsert_book(&NewBook {
            product_id: product.into(),
            plugin_key: PLUGIN.into(),
            source: "store".into(),
            account_id: account.into(),
            asin: None,
            isbn: None,
            marketplace: "us".into(),
            title: format!("Title {product}"),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
    store
        .set_acquire_status(
            &book.holding_id,
            account,
            crate::models::AcquireStatus::Acquired,
            Some(key),
            None,
        )
        .await
        .unwrap();
    book.holding_id
}

/// A shared title of `product` whose primary audio is `primary`, with
/// `extra` keys declared beside it, each one byte.
fn title_with(product: &str, primary: &str, extra: &[&str]) -> CatalogTitle {
    CatalogTitle {
        primary_key: primary.into(),
        files: std::iter::once(primary)
            .chain(extra.iter().copied())
            .map(|key| CatalogFile {
                key: key.into(),
                size: 1,
                content_type: None,
                version: None,
            })
            .collect(),
        ..title(product, 1)
    }
}

/// The upload files of `keys`, each one byte copied to `local`.
fn local_files(keys: &[&str]) -> Vec<UploadFile> {
    keys.iter()
        .map(|key| UploadFile {
            copies: vec![FileCopy {
                destination: "local".into(),
                key: (*key).into(),
            }],
            size: 1,
            sha256: "ab".repeat(32),
            content_type: None,
            probe: None,
        })
        .collect()
}

/// Grants [`BRANCH`]'s upload of `product` with `keys` onto `local`.
async fn grant_local(
    store: &LibraryStore,
    fence: i64,
    product: &str,
    keys: &[&str],
) -> UploadGrant {
    grant_branch_local(store, BRANCH, fence, product, keys).await
}

/// Grants `branch`'s upload of `product` with `keys` onto `local`.
async fn grant_branch_local(
    store: &LibraryStore,
    branch: &str,
    fence: i64,
    product: &str,
    keys: &[&str],
) -> UploadGrant {
    grant_catalog_upload(
        store,
        branch,
        fence,
        "shared-node",
        &reference(product),
        &local_files(keys),
        &[GrantedDestination::new("local", 0)],
    )
    .await
    .unwrap()
}

/// Grants, receives and commits `branch`'s upload of `product` with
/// `keys` onto `local`: the title is delivered.
async fn deliver_local(
    store: &LibraryStore,
    branch: &str,
    fence: i64,
    product: &str,
    keys: &[&str],
) {
    let UploadGrant::Granted { upload_id, .. } =
        grant_branch_local(store, branch, fence, product, keys).await
    else {
        panic!("expected {product} granted");
    };
    for index in 0..keys.len() {
        assert!(record_upload_file(store, &upload_id, index).await.unwrap());
    }
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert_eq!(
        commit_upload(store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Committed {
            job_completed: false
        }
    );
}

/// Opens `branch`'s catalog session and records `titles` as shared by it.
async fn open_branch(store: &LibraryStore, branch: &str, titles: &[CatalogTitle]) -> i64 {
    let opened = match begin_catalog(store, branch, true, true).await.unwrap() {
        CatalogBegin::Opened(opened) => opened,
        other => panic!("expected a session: {other:?}"),
    };
    match accept_catalog_batch(store, branch, opened.fence, "c", false, titles)
        .await
        .unwrap()
    {
        CatalogAccept::Accepted { .. } => {}
        other => panic!("expected the batch accepted: {other:?}"),
    }
    opened.fence
}

/// A branch cannot declare files in another title's folder: neither a
/// sidecar of a library book (its cover, `.cue`, chapter or metadata JSON,
/// none recorded in `edition_files`), nor any other name in, or in a folder
/// below, a folder that holds a library book's audio or another branch's
/// delivered title's audio.
#[tokio::test]
async fn a_catalog_upload_never_writes_into_another_titles_folder() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    acquired_book(
        &store,
        "someone-else",
        "other",
        "Other Author/Other Book/Other Book.m4b",
    )
    .await;
    let sidecars = [
        "Other Author/Other Book/Other Book.jpg",
        "Other Author/Other Book/Other Book.cue",
        "Other Author/Other Book/Other Book.chapters.json",
        "Other Author/Other Book/Other Book.bookclerk-meta.json",
    ];
    let mut titles: Vec<CatalogTitle> = sidecars
        .iter()
        .enumerate()
        .map(|(index, key)| {
            title_with(
                &format!("side{index}"),
                &format!("Mine/side{index}/side{index}.m4b"),
                &[key],
            )
        })
        .collect();
    titles.push(title_with(
        "neighbour",
        "Mine/neighbour/neighbour.m4b",
        &["Other Author/Other Book/notes.txt"],
    ));
    titles.push(title_with(
        "deep",
        "Mine/deep/deep.m4b",
        &["Other Author/Other Book/sub/x"],
    ));
    titles.push(title_with(
        "second",
        "Mine/second/second.m4b",
        &["Shared/first/extra.txt"],
    ));
    titles.push(title_with(
        "free",
        "Mine/free/free.m4b",
        &["Mine/free/free.jpg"],
    ));
    // Another branch's title, delivered.
    let other = open_branch(
        &store,
        "branch-c",
        &[title_with("first", "Shared/first/first.m4b", &[])],
    )
    .await;
    deliver_local(
        &store,
        "branch-c",
        other,
        "first",
        &["Shared/first/first.m4b"],
    )
    .await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &titles).await;

    for (index, key) in sidecars.iter().enumerate() {
        let primary = format!("Mine/side{index}/side{index}.m4b");
        assert!(
            matches!(
                grant_local(
                    &store,
                    session.fence,
                    &format!("side{index}"),
                    &[&primary, key]
                )
                .await,
                UploadGrant::Refused("key_of_another_title")
            ),
            "{key} is the library book's sidecar"
        );
    }
    assert!(matches!(
        grant_local(
            &store,
            session.fence,
            "neighbour",
            &[
                "Mine/neighbour/neighbour.m4b",
                "Other Author/Other Book/notes.txt"
            ],
        )
        .await,
        UploadGrant::Refused("folder_of_another_book")
    ));
    assert!(matches!(
        grant_local(
            &store,
            session.fence,
            "deep",
            &["Mine/deep/deep.m4b", "Other Author/Other Book/sub/x"],
        )
        .await,
        UploadGrant::Refused("folder_of_another_book")
    ));
    assert!(matches!(
        grant_local(
            &store,
            session.fence,
            "second",
            &["Mine/second/second.m4b", "Shared/first/extra.txt"],
        )
        .await,
        UploadGrant::Refused("folder_of_another_book")
    ));
    assert!(matches!(
        grant_local(
            &store,
            session.fence,
            "free",
            &["Mine/free/free.m4b", "Mine/free/free.jpg"],
        )
        .await,
        UploadGrant::Granted { .. }
    ));
}

/// A key a shared title's upload claimed is its edition's: another
/// edition's upload (a branch's or a job's) cannot take it, a job upload of
/// the same edition takes it over (as an acquire run here would), and a
/// catalog upload whose key was taken since its grant is refused at
/// commit.
#[tokio::test]
async fn a_shared_titles_keys_stay_its_own() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let other = acquired_book(&store, "someone-else", "own", "Own/own/own.m4b").await;
    // An account of the store the branch names: its book of `p1` is the
    // same listing, so the same edition, as the shared title.
    store
        .upsert_account(PLUGIN, "same-store", "us", None, true, "audible")
        .await
        .unwrap();
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &[title("p1", 1)]).await;
    let same = store
        .scope(PLUGIN, "audible")
        .upsert_book(&NewBook {
            plugin_key: PLUGIN.into(),
            ..NewBook::minimal("p1", "same-store", "us", "Title p1")
        })
        .await
        .unwrap()
        .holding_id;
    assert_eq!(
        owner_of(&store, &same).await,
        store
            .file_owner_of_holding(&list_branch_titles(&store, None, 1).await.unwrap()[0].uuid)
            .await
            .unwrap()
            .unwrap(),
        "the book and the shared title are one edition"
    );
    let key = "Author/p1/p1.m4b";
    let UploadGrant::Granted { upload_id, .. } =
        grant_local(&store, session.fence, "p1", &[key]).await
    else {
        panic!("expected a grant");
    };
    let held = store.edition_file("local", key).await.unwrap();
    assert_eq!(
        held.as_ref().map(|held| held.writer.as_str()),
        Some(upload_id.as_str())
    );
    for (owner, writer, title, catalog) in [
        (
            FileOwner::Edition("another-edition".into()),
            "catalog-upload",
            "another-holding",
            true,
        ),
        (
            owner_of(&store, &other).await,
            "job-upload",
            other.as_str(),
            false,
        ),
    ] {
        assert!(
            !store
                .claim_edition_file(
                    "local",
                    key,
                    &owner,
                    writer,
                    FileRole::Audio,
                    None,
                    held.as_ref(),
                    title,
                    catalog,
                    false,
                )
                .await
                .unwrap(),
            "another edition's upload cannot take the shared title's key ({writer})"
        );
        assert_eq!(store.edition_file("local", key).await.unwrap(), held);
    }
    assert!(
        store
            .claim_edition_file(
                "local",
                key,
                &owner_of(&store, &same).await,
                "job-upload",
                FileRole::Audio,
                None,
                held.as_ref(),
                same.as_str(),
                false,
                false,
            )
            .await
            .unwrap(),
        "a job upload of the same edition takes the delivered key over"
    );
    store
        .release_edition_file("local", key, "job-upload", held.as_ref())
        .await
        .unwrap();
    assert_eq!(store.edition_file("local", key).await.unwrap(), held);

    // An acquire of the edition run here writes the key anyway; the catalog
    // upload no longer holds it and is refused at commit.
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    record_for_book(&store, "local", key, &same).await.unwrap();
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert_eq!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Refused("key_taken")
    );
    assert!(!list_branch_titles(&store, None, 10).await.unwrap()[0].delivered);
}

/// A branch may lay several of its own titles out in one folder (a flat
/// `{Author}/{Title}.m4b` template, podcast episodes saved together), and
/// another branch's declared title whose files never arrived holds no
/// folder; once delivered, it does.
#[tokio::test]
async fn shared_folders_hold_only_against_other_branches_delivered_titles() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    let other = open_branch(
        &store,
        "branch-c",
        &[
            title_with("theirs", "Theirs/theirs.m4b", &[]),
            title_with("late", "Late/late.m4b", &[]),
        ],
    )
    .await;
    let session = open(&store, true, true).await;
    accepted(
        &store,
        session.fence,
        "c",
        false,
        &[
            title_with("one", "Flat/one.m4b", &["Flat/one.jpg"]),
            title_with("two", "Flat/two.m4b", &["Flat/two.jpg"]),
            title_with("near", "Theirs/near.m4b", &[]),
            title_with("later", "Late/later.m4b", &[]),
        ],
    )
    .await;
    deliver_local(
        &store,
        BRANCH,
        session.fence,
        "one",
        &["Flat/one.m4b", "Flat/one.jpg"],
    )
    .await;
    deliver_local(
        &store,
        BRANCH,
        session.fence,
        "two",
        &["Flat/two.m4b", "Flat/two.jpg"],
    )
    .await;
    deliver_local(&store, BRANCH, session.fence, "near", &["Theirs/near.m4b"]).await;

    // This branch's delivered title now holds its folder against
    // branch-c; and once branch-c's title is delivered in a folder, that
    // folder is no longer free to this branch.
    assert!(matches!(
        grant_branch_local(&store, "branch-c", other, "theirs", &["Theirs/theirs.m4b"]).await,
        UploadGrant::Refused("folder_of_another_book")
    ));
    deliver_local(&store, "branch-c", other, "late", &["Late/late.m4b"]).await;
    assert!(matches!(
        grant_local(&store, session.fence, "later", &["Late/later.m4b"]).await,
        UploadGrant::Refused("folder_of_another_book")
    ));
}

/// Of two branches reaching one folder before either delivered there, the
/// first to write holds it: one branch's extra file in the folder another
/// branch's undelivered title declares keeps that title out, and the
/// other way round.
#[tokio::test]
async fn the_first_branch_to_write_a_folder_holds_it() {
    let _lock = master_key_test_lock_async().await;
    for a_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (store, member) = world(dir.path()).await;
        add_node(&store, "branch-c", "branch", Some(member)).await;
        let a_keys = ["Mine/x.m4b", "BAuthor/BBook/evil.mp3"];
        let b_keys = ["BAuthor/BBook/BBook.m4b"];
        let b = open_branch(&store, "branch-c", &[title_with("bbook", b_keys[0], &[])]).await;
        let a = open(&store, true, true).await.fence;
        accepted(
            &store,
            a,
            "c",
            false,
            &[title_with("x", a_keys[0], &a_keys[1..])],
        )
        .await;
        if a_first {
            deliver_local(&store, BRANCH, a, "x", &a_keys).await;
            assert!(matches!(
                grant_branch_local(&store, "branch-c", b, "bbook", &b_keys).await,
                UploadGrant::Refused("folder_of_another_book")
            ));
        } else {
            deliver_local(&store, "branch-c", b, "bbook", &b_keys).await;
            assert!(matches!(
                grant_local(&store, a, "x", &a_keys).await,
                UploadGrant::Refused("folder_of_another_book")
            ));
        }
    }
}

/// A catalog commit overtaken by an identical commit that landed first
/// answers committed, not lost.
#[tokio::test]
async fn a_duplicate_catalog_commit_answers_committed() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &[title("p1", 1)]).await;
    let UploadGrant::Granted { upload_id, .. } =
        grant_local(&store, session.fence, "p1", &["Author/p1/p1.m4b"]).await
    else {
        panic!("expected a grant");
    };
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    // Read while still open, as a racing commit would have read it.
    let stale = load_upload(&store, &upload_id).await.unwrap().unwrap();
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert_eq!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Committed {
            job_completed: false
        }
    );
    assert_eq!(
        commit_catalog_upload(&store, &stale).await.unwrap(),
        UploadCommit::Committed {
            job_completed: false
        }
    );
}

/// The edition owner `book_uuid`'s files are recorded under; a uuid with no
/// edition (no such book) reads as an edition id that does not exist, so
/// its record is a stale owner's.
async fn owner_of(store: &LibraryStore, book_uuid: &str) -> FileOwner {
    store
        .file_owner_of_holding(book_uuid)
        .await
        .unwrap()
        .unwrap_or_else(|| FileOwner::Edition(book_uuid.to_owned()))
}

/// Records `key` on `destination` as an acquire of `book_uuid`'s edition
/// wrote it.
async fn record_for_book(
    store: &LibraryStore,
    destination: &str,
    key: &str,
    book_uuid: &str,
) -> crate::Result<()> {
    let owner = owner_of(store, book_uuid).await;
    store
        .record_edition_file(destination, key, &owner, FileRole::for_key(key, None))
        .await
        .map(|recorded| assert!(recorded, "{key} is another edition's"))
}

/// Records `product` as a node holding of [`BRANCH`] straight through the
/// library model, with its share state written as a catalog batch would
/// (`shared`), its files delivered or not; answers the holding id.
async fn insert_node_holding(
    store: &LibraryStore,
    product: &str,
    shared: bool,
    delivered: bool,
) -> String {
    use sea_orm::ConnectionTrait;
    store
        .db()
        .execute_unprepared(&format!(
            "INSERT OR IGNORE INTO nodes (node_id, library_id, created_at, incarnation, \
             heartbeat_at, software_version, schema_state, compatible, kind, share_books) \
             VALUES ('{BRANCH}', 'c', '2026-01-01T00:00:00Z', 'i', '2026-01-01T00:00:00Z', \
             'v', 's', 1, 'branch', 1)"
        ))
        .await
        .unwrap();
    store
        .db()
        .execute_unprepared(&format!(
            "INSERT OR IGNORE INTO node_credentials (node_id, sign_public_key, \
             box_public_key, link_id, enrolled_at) VALUES ('{BRANCH}', x'00', x'00', \
             'link-{BRANCH}', '2026-01-01T00:00:00Z')"
        ))
        .await
        .unwrap();
    let shared_title = title(product, 1);
    let listing = listing_from_catalog_title(&shared_title, "audible").unwrap();
    let plan = store
        .record_listing(
            &listing,
            &bookclerk_resolve::HoldingDraft {
                holder: bookclerk_resolve::Holder::Node(BRANCH.into()),
                entitlement: bookclerk_resolve::Entitlement::Purchase,
                purchased_at: None,
            },
        )
        .await
        .unwrap();
    let holding = crate::entities::holdings::Entity::find()
        .filter(crate::entities::holdings::Column::ListingId.eq(&plan.listing.id))
        .one(store.db())
        .await
        .unwrap()
        .expect("the node holds it");
    if shared {
        let digest = shared_title.manifest_digest();
        crate::entities::holdings::Entity::update_many()
            .col_expr(
                crate::entities::holdings::Column::ShareRef,
                sea_orm::sea_query::Expr::value(format!("audible:{product}")),
            )
            .col_expr(
                crate::entities::holdings::Column::ShareTitle,
                sea_orm::sea_query::Expr::value(serde_json::to_string(&shared_title).unwrap()),
            )
            .col_expr(
                crate::entities::holdings::Column::ShareDigest,
                sea_orm::sea_query::Expr::value(digest.clone()),
            )
            .col_expr(
                crate::entities::holdings::Column::DeliveredDigest,
                sea_orm::sea_query::Expr::value(delivered.then_some(digest)),
            )
            .filter(crate::entities::holdings::Column::Id.eq(&holding.id))
            .exec(store.db())
            .await
            .unwrap();
    }
    holding.id
}

/// The keyset walk names every shared title once, columns bound by name,
/// marks which may be passed on, and leaves out a holding with no share
/// state; the single-title read returns only a forwardable one. Checked
/// under every database profile.
#[tokio::test]
async fn forwardable_keys_page_by_id_and_bind_columns_by_name() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let t1 = insert_node_holding(&store, "t1", true, true).await;
        let t2 = insert_node_holding(&store, "t2", true, false).await;
        let t3 = insert_node_holding(&store, "t3", false, false).await;
        insert_node_holding(&store, "t4", true, true).await;

        let mut walked = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = forwardable_branch_title_keys_page(&store, after.as_deref(), 1)
                .await
                .unwrap();
            let Some(last) = page.last() else { break };
            after = Some(last.id.clone());
            walked.extend(page);
        }
        let ids: Vec<&str> = walked.iter().map(|k| k.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted, "{name}: by holding id");
        let mut seen: Vec<(&str, &str, bool)> = walked
            .iter()
            .map(|k| {
                (
                    k.reference.store.as_str(),
                    k.reference.product_id.as_str(),
                    k.delivered,
                )
            })
            .collect();
        seen.sort_unstable();
        assert_eq!(
            seen,
            vec![
                ("audible", "t1", true),
                ("audible", "t2", false),
                ("audible", "t4", true),
            ],
            "{name}"
        );
        assert!(walked.iter().all(|k| !k.updated_at.is_empty()), "{name}");

        let one = forwardable_branch_title(&store, &t1).await.unwrap();
        assert_eq!(
            one.map(|row| row.title.product_id),
            Some("t1".into()),
            "{name}"
        );
        for gone in [t2.as_str(), t3.as_str(), "missing"] {
            assert!(
                forwardable_branch_title(&store, gone)
                    .await
                    .unwrap()
                    .is_none(),
                "{name}: {gone}"
            );
        }
    }
}

/// A title a branch shares again after a pause is held under a new id; its
/// earlier delivery stays its own, so it is asked for and delivered again.
/// The files it left behind are kept while another holder here still
/// holds their edition.
#[tokio::test]
async fn a_title_shared_again_is_delivered_again_and_its_files_kept_while_held() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    // An account of the store the branch names, so its book of `p1` is
    // the same listing as the shared title.
    store
        .upsert_account(PLUGIN, "same-store", "us", None, true, "audible")
        .await
        .unwrap();
    let key = "Author/p1/p1.m4b";
    let fence = open_branch(&store, BRANCH, &[title_with("p1", key, &[])]).await;
    deliver_local(&store, BRANCH, fence, "p1", &[key]).await;
    let first = list_branch_titles(&store, None, 1).await.unwrap()[0]
        .uuid
        .clone();

    open(&store, false, true).await;
    assert_eq!(
        branch_title_counts(&store, BRANCH).await.unwrap().detached,
        1
    );

    let resumed = open(&store, true, true).await;
    let (_, _, wanted) = accepted(
        &store,
        resumed.fence,
        "c",
        false,
        &[title_with("p1", key, &[])],
    )
    .await;
    assert_eq!(
        wanted,
        vec![reference("p1")],
        "its own delivery is no other's"
    );
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    assert_ne!(rows[0].uuid, first, "held again under a new id");
    deliver_local(&store, BRANCH, resumed.fence, "p1", &[key]).await;
    assert!(list_branch_titles(&store, None, 10).await.unwrap()[0].delivered);

    // An account here holds the same edition: when the branch stops
    // sharing again, the delivered files stay that edition's.
    store
        .scope(PLUGIN, "audible")
        .upsert_book(&NewBook {
            plugin_key: PLUGIN.into(),
            ..NewBook::minimal("p1", "same-store", "us", "Title p1")
        })
        .await
        .unwrap();
    open(&store, false, true).await;
    assert_eq!(
        branch_title_counts(&store, BRANCH).await.unwrap().detached,
        0
    );
    assert_eq!(
        remove_detached_branch_titles(&store, None).await.unwrap(),
        0
    );
    assert!(store.edition_file("local", key).await.unwrap().is_some());
}

/// A title that resolves to another listing (here its store's listings
/// are filed under a plugin connected since) replaces the branch's
/// earlier holding of it.
#[tokio::test]
async fn a_title_on_a_new_listing_replaces_its_earlier_holding() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "c", false, &[title("p1", 1)]).await;
    // A store account connected here now files the store's listings under
    // its plugin: the same title resolves to a listing of that plugin.
    store
        .upsert_account(PLUGIN, "store-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let moved = title("p1", 1);
    accepted(&store, session.fence, "d", false, &[moved]).await;
    let rows = list_branch_titles(&store, None, 10).await.unwrap();
    assert_eq!(rows.len(), 1, "one holding per shared title");
    assert_eq!(removed_events(&store).await, 1);
}

/// A batch read under one fence and written after a newer connection
/// opened (and the branch still shares) leaves the holding its link
/// created without share state: it is not listed, and a later session's
/// start removes it once no batch can still be writing it. A recent one is
/// kept, since a newer connection's batch may be about to write it.
#[tokio::test]
async fn a_batch_overtaken_by_a_newer_connection_leaves_no_title_behind() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "a", false, &[title("p1", 1)]).await;

    // `p1` is shared already; `p2` is linked by this batch only.
    let prepared = prepared_batch(&store, session.fence).await;
    open(&store, true, true).await;
    assert_eq!(
        apply_catalog_batch(&store, BRANCH, session.fence, prepared)
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
    let listed = || async {
        list_branch_titles(&store, None, 10)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.product_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed().await, ["p1"]);
    let held = || async {
        holdings::Entity::find()
            .filter(holdings::Column::NodeId.eq(BRANCH))
            .count(store.db())
            .await
            .unwrap()
    };
    // A session starting now keeps the recent unshared holding.
    open(&store, true, true).await;
    assert_eq!(held().await, 2);

    // Once older than the grace period, the next session removes it.
    let old = (chrono::Utc::now() - UNSHARED_GRACE - chrono::Duration::minutes(1)).to_rfc3339();
    holdings::Entity::update_many()
        .col_expr(
            holdings::Column::CreatedAt,
            sea_orm::sea_query::Expr::value(old),
        )
        .filter(holdings::Column::ShareDigest.is_null())
        .exec(store.db())
        .await
        .unwrap();
    open(&store, true, true).await;
    assert_eq!(held().await, 1, "p2's holding is gone");
    assert_eq!(listed().await, ["p1"]);
    assert_eq!(removed_events(&store).await, 1);
}

/// A replaced holding is removed only while the replacing batch's fence is
/// still the node's: a newer connection may have taken it up again.
#[tokio::test]
async fn a_replaced_holding_stays_once_a_newer_connection_opened() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "a", false, &[title("p1", 1)]).await;
    let id = list_branch_titles(&store, None, 1).await.unwrap()[0]
        .uuid
        .clone();
    open(&store, true, true).await;
    store
        .remove_node_holdings(
            BRANCH,
            NodeHoldingSelection::Replaced {
                ids: std::slice::from_ref(&id),
                fence: session.fence,
            },
        )
        .await
        .unwrap();
    assert_eq!(list_branch_titles(&store, None, 10).await.unwrap().len(), 1);
    assert_eq!(removed_events(&store).await, 0);
}

/// A shared title larger than one cell the smallest database profile may
/// return (but within one request) is still listed, asked for, delivered, passed on and removed:
/// its stored title is read in pieces.
#[tokio::test]
async fn a_large_shared_title_works_under_every_profile() {
    let _lock = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let member = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        add_node(&store, BRANCH, "branch", Some(member.id)).await;
        let key = "Author/p1/p1.m4b";
        let mut big = title_with("p1", key, &[]);
        big.metadata.title = "Ä long title ".repeat(60);
        big.metadata.subtitle = Some("é".repeat(300));
        // Past the smallest profile's cell, within its request.
        let size = serde_json::to_string(&big).unwrap().len();
        assert!((1500..2500).contains(&size), "{name}: {size}");
        let opened = match begin_catalog(&store, BRANCH, true, true).await.unwrap() {
            CatalogBegin::Opened(opened) => opened,
            other => panic!("{name}: expected a session: {other:?}"),
        };
        let (_, _, wanted) =
            accepted(&store, opened.fence, "c", false, std::slice::from_ref(&big)).await;
        assert_eq!(wanted, vec![reference("p1")], "{name}");
        let rows = list_branch_titles(&store, None, 10).await.unwrap();
        assert_eq!(rows[0].title, big.metadata.title, "{name}");
        let reopened = match begin_catalog(&store, BRANCH, true, true).await.unwrap() {
            CatalogBegin::Opened(opened) => opened,
            other => panic!("{name}: expected a session: {other:?}"),
        };
        assert_eq!(reopened.wanted, vec![reference("p1")], "{name}");
        deliver_local(&store, BRANCH, reopened.fence, "p1", &[key]).await;
        let forwarded = forwardable_branch_title(&store, &rows[0].uuid)
            .await
            .unwrap()
            .expect("delivered, so passed on");
        assert_eq!(forwarded.title, big, "{name}");
        open(&store, false, true).await;
        assert!(
            list_branch_titles(&store, None, 10)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

/// The detached count and Remove answer in one aggregate, so they work
/// under every database profile however many editions were left behind.
#[tokio::test]
async fn left_behind_counts_and_removal_work_under_every_profile() {
    let _lock = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let member = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        add_node(&store, BRANCH, "branch", Some(member.id)).await;
        let titles = [
            title_with("p1", "Author/p1/p1.m4b", &[]),
            title_with("p2", "Author/p2/p2.m4b", &[]),
        ];
        let fence = open_branch(&store, BRANCH, &titles).await;
        deliver_local(&store, BRANCH, fence, "p1", &["Author/p1/p1.m4b"]).await;
        deliver_local(&store, BRANCH, fence, "p2", &["Author/p2/p2.m4b"]).await;
        let counts = branch_title_counts(&store, BRANCH).await.unwrap();
        assert_eq!((counts.shared, counts.delivered), (2, 2), "{name}");

        open(&store, false, true).await;
        assert_eq!(
            branch_title_counts(&store, BRANCH).await.unwrap().detached,
            2,
            "{name}"
        );
        assert_eq!(
            remove_detached_branch_titles(&store, None).await.unwrap(),
            2,
            "{name}"
        );
        assert_eq!(
            branch_title_counts(&store, BRANCH).await.unwrap().detached,
            0,
            "{name}"
        );
    }
}

/// The stop-sharing cleanup is guarded on the connection that stopped
/// sharing: a newer connection that shares again keeps what it links.
#[tokio::test]
async fn a_stop_sharing_cleanup_keeps_a_newer_sharing_sessions_titles() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let stale = open(&store, true, true).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "a", false, &[title("p1", 1)]).await;
    store
        .remove_node_holdings(BRANCH, NodeHoldingSelection::AllUnderFence(stale.fence))
        .await
        .unwrap();
    assert_eq!(list_branch_titles(&store, None, 10).await.unwrap().len(), 1);
    assert_eq!(removed_events(&store).await, 0);
    store
        .remove_node_holdings(BRANCH, NodeHoldingSelection::AllUnderFence(session.fence))
        .await
        .unwrap();
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .is_empty());
}

/// Twenty titles moved to new listings in one batch replace their earlier
/// holdings under every database profile: the replaced read is chunked and
/// paged to the backend's limits, and the replaced holdings' share state is
/// retired in a few statements, so the batch stays within the minimum
/// profile's statement count.
#[tokio::test]
async fn replaced_holdings_are_found_under_every_profile() {
    let _lock = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let member = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        add_node(&store, BRANCH, "branch", Some(member.id)).await;
        let opened = match begin_catalog(&store, BRANCH, true, true).await.unwrap() {
            CatalogBegin::Opened(opened) => opened,
            other => panic!("{name}: expected a session: {other:?}"),
        };
        let us: Vec<CatalogTitle> = (0..20).map(|n| title(&format!("p{n}"), 1)).collect();
        accepted(&store, opened.fence, "a", false, &us).await;
        // A store account connected since files the store's listings under
        // its plugin: every title resolves to a new listing.
        store
            .upsert_account(PLUGIN, "store-acct", "us", None, true, "audible")
            .await
            .unwrap();
        accepted(&store, opened.fence, "b", false, &us).await;
        let held = holdings::Entity::find()
            .filter(holdings::Column::NodeId.eq(BRANCH))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(held, 20, "{name}: one holding per title");
        assert_eq!(removed_events(&store).await, 20, "{name}");
    }
}

/// A catalog upload is recorded as delivered only while the holding's
/// listing still sells the edition whose keys it was granted.
#[tokio::test]
async fn a_catalog_upload_is_refused_once_its_listing_sells_another_edition() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(
        &store,
        session.fence,
        "c",
        false,
        &[title("p1", 3), title("p2", 3)],
    )
    .await;
    let destinations = vec![GrantedDestination::new("local", 0)];
    let files = [UploadFile {
        copies: vec![FileCopy {
            destination: "local".into(),
            key: "Author/p1/p1.m4b".into(),
        }],
        size: 3,
        sha256: "ab".repeat(32),
        content_type: None,
        probe: None,
    }];
    let UploadGrant::Granted { upload_id, .. } = grant_catalog_upload(
        &store,
        BRANCH,
        session.fence,
        "shared-node",
        &reference("p1"),
        &files,
        &destinations,
    )
    .await
    .unwrap() else {
        panic!("expected a grant");
    };
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    // p1's listing now sells p2's edition.
    let edition_of = |product: &str| {
        let store = store.clone();
        let product = product.to_string();
        async move {
            store_listings::Entity::find()
                .filter(store_listings::Column::ProductId.eq(product))
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
        }
    };
    let p1 = edition_of("p1").await;
    let p2 = edition_of("p2").await;
    assert_ne!(p1.edition_id, p2.edition_id);
    store_listings::Entity::update_many()
        .col_expr(
            store_listings::Column::EditionId,
            sea_orm::sea_query::Expr::value(p2.edition_id.clone()),
        )
        .filter(store_listings::Column::Id.eq(p1.id.clone()))
        .exec(store.db())
        .await
        .unwrap();
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert_eq!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Refused("edition_changed")
    );
    assert!(list_branch_titles(&store, None, 10)
        .await
        .unwrap()
        .iter()
        .all(|row| !row.delivered));
}

/// A delivered title whose listing then moves to another edition (an
/// Administrator pins it there) no longer reads as delivered: its files
/// belong to the edition it sold before.
#[tokio::test]
async fn a_delivered_title_whose_listing_moves_is_asked_for_again() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(
        &store,
        session.fence,
        "c",
        false,
        &[title("p1", 3), title("p2", 3)],
    )
    .await;
    let files = [UploadFile {
        copies: vec![FileCopy {
            destination: "local".into(),
            key: "Author/p1/p1.m4b".into(),
        }],
        size: 3,
        sha256: "ab".repeat(32),
        content_type: None,
        probe: None,
    }];
    let UploadGrant::Granted { upload_id, .. } = grant_catalog_upload(
        &store,
        BRANCH,
        session.fence,
        "shared-node",
        &reference("p1"),
        &files,
        &[GrantedDestination::new("local", 0)],
    )
    .await
    .unwrap() else {
        panic!("expected a grant");
    };
    assert!(record_upload_file(&store, &upload_id, 0).await.unwrap());
    let limits = JobClaimLimits {
        class: 1,
        plugin_instance: 1,
    };
    assert!(matches!(
        commit_upload(&store, &upload_id, None, limits)
            .await
            .unwrap(),
        UploadCommit::Committed { .. }
    ));
    let delivered = |product: &'static str| {
        let store = store.clone();
        async move {
            list_branch_titles(&store, None, 10)
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.product_id == product)
                .unwrap()
                .delivered
        }
    };
    assert!(delivered("p1").await);
    let edition_of = |product: &'static str| {
        let store = store.clone();
        async move {
            store_listings::Entity::find()
                .filter(store_listings::Column::ProductId.eq(product))
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .edition_id
        }
    };
    let listing = store_listings::Entity::find()
        .filter(store_listings::Column::ProductId.eq("p1"))
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let target = edition_of("p2").await;
    assert_ne!(listing.edition_id, target);
    assert!(matches!(
        store.pin_listing(&listing.id, &target, None).await.unwrap(),
        crate::PinOutcome::Moved { .. }
    ));
    assert_eq!(edition_of("p1").await, target, "the listing moved");
    assert!(!delivered("p1").await, "no longer delivered");
}

/// Two shared titles of one edition are delivered once: the branch's
/// delivery for one title it still shares counts as the edition's audio
/// for the other.
#[tokio::test]
async fn a_branchs_two_listings_of_one_edition_are_delivered_once() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let fence = open_branch(
        &store,
        BRANCH,
        &[
            title_with("p1", "Author/p1/p1.m4b", &[]),
            title_with("p2", "Author/p2/p2.m4b", &[]),
        ],
    )
    .await;
    deliver_local(&store, BRANCH, fence, "p1", &["Author/p1/p1.m4b"]).await;
    let listing = |product: &str| {
        let store = store.clone();
        let product = product.to_string();
        async move {
            store_listings::Entity::find()
                .filter(store_listings::Column::ProductId.eq(product))
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
        }
    };
    let p1 = listing("p1").await;
    let p2 = listing("p2").await;
    store_listings::Entity::update_many()
        .col_expr(
            store_listings::Column::EditionId,
            sea_orm::sea_query::Expr::value(p1.edition_id.clone()),
        )
        .filter(store_listings::Column::Id.eq(p2.id.clone()))
        .exec(store.db())
        .await
        .unwrap();
    assert!(
        pending_deliveries(&store, BRANCH, 10)
            .await
            .unwrap()
            .is_empty(),
        "p2's edition already has p1's audio"
    );
}

/// A branch whose title was suppressed by another branch's delivery of the
/// same edition is delivered by the files that branch left behind once it
/// stops sharing, when they are exactly its manifest (#942), so the title
/// can still be passed on. Files that are not its manifest are not adopted.
#[tokio::test]
async fn a_deduplicated_title_is_delivered_by_files_its_writer_left() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    add_node(&store, "branch-d", "branch", Some(member)).await;
    let key = "Author/p1/p1.m4b";
    let fence = open_branch(&store, BRANCH, &[title_with("p1", key, &[])]).await;
    deliver_local(&store, BRANCH, fence, "p1", &[key]).await;
    open_branch(&store, "branch-c", &[title_with("p1", key, &[])]).await;
    open_branch(&store, "branch-d", &[title_with("p1", "Other/p1.m4b", &[])]).await;
    let delivered = |node: &'static str| {
        let store = store.clone();
        async move {
            list_branch_titles(&store, None, 10)
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.node_id == node)
                .unwrap()
                .delivered
        }
    };
    // While the writer delivers, the others are suppressed and adopt
    // nothing.
    assert!(pending_deliveries(&store, "branch-c", 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!delivered("branch-c").await);
    assert!(forwardable_branch_titles_delivered(&store).await == 1);

    // The writer stops sharing; its files stay for the edition.
    open(&store, false, true).await;
    assert!(pending_deliveries(&store, "branch-c", 10)
        .await
        .unwrap()
        .is_empty());
    assert!(
        delivered("branch-c").await,
        "the same manifest adopts the files"
    );
    assert!(pending_deliveries(&store, "branch-d", 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!delivered("branch-d").await, "another manifest does not");
    assert!(forwardable_branch_titles_delivered(&store).await == 1);
}

/// Files are adopted only when the branch that wrote them left them
/// behind: not while its holding is still held under a changed manifest,
/// and never when the edition's audio was written by an acquire.
#[tokio::test]
async fn files_still_held_or_acquired_are_not_adopted() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    let key = "Author/p1/p1.m4b";
    let fence = open_branch(&store, BRANCH, &[title_with("p1", key, &[])]).await;
    deliver_local(&store, BRANCH, fence, "p1", &[key]).await;
    open_branch(&store, "branch-c", &[title_with("p1", key, &[])]).await;
    let delivered = || {
        let store = store.clone();
        async move {
            list_branch_titles(&store, None, 10)
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.node_id == "branch-c")
                .unwrap()
                .delivered
        }
    };

    // The writer still shares the title, under a manifest it has not
    // delivered yet: its files are not left behind.
    holdings::Entity::update_many()
        .col_expr(
            holdings::Column::ShareDigest,
            sea_orm::sea_query::Expr::value("changed"),
        )
        .filter(holdings::Column::NodeId.eq(BRANCH))
        .exec(store.db())
        .await
        .unwrap();
    assert!(pending_deliveries(&store, "branch-c", 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!delivered().await, "a held writer's files are not adopted");

    // The writer leaves, but the edition's audio is an acquire's.
    open(&store, false, true).await;
    edition_files::Entity::update_many()
        .col_expr(
            edition_files::Column::Writer,
            sea_orm::sea_query::Expr::value(crate::store::ACQUIRE_WRITER),
        )
        .filter(edition_files::Column::StorageKey.eq(key))
        .exec(store.db())
        .await
        .unwrap();
    assert!(pending_deliveries(&store, "branch-c", 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!delivered().await, "an acquire's files are not adopted");
}

/// How many branch holdings may be passed on now.
async fn forwardable_branch_titles_delivered(store: &LibraryStore) -> usize {
    forwardable_branch_title_keys_page(store, None, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|key| key.delivered)
        .count()
}

/// Keys claimed by another branch's upload that was abandoned hold no
/// audio: the edition is still asked for.
#[tokio::test]
async fn an_abandoned_claim_does_not_suppress_another_branchs_delivery() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = world(dir.path()).await;
    add_node(&store, "branch-c", "branch", Some(member)).await;
    let key = "Author/p1/p1.m4b";
    let fence = open_branch(&store, BRANCH, &[title_with("p1", key, &[])]).await;
    let UploadGrant::Granted { upload_id, .. } =
        grant_branch_local(&store, BRANCH, fence, "p1", &[key]).await
    else {
        panic!("expected a grant");
    };
    open_branch(&store, "branch-c", &[title_with("p1", "Other/p1.m4b", &[])]).await;
    assert!(
        pending_deliveries(&store, "branch-c", 10)
            .await
            .unwrap()
            .is_empty(),
        "an open upload's claim stands while it may still arrive"
    );
    // The upload's token lapses without its audio.
    node_upload_sessions::Entity::update_many()
        .col_expr(
            node_upload_sessions::Column::ExpiresAt,
            sea_orm::sea_query::Expr::value("2000-01-01T00:00:00Z"),
        )
        .filter(node_upload_sessions::Column::UploadId.eq(upload_id))
        .exec(store.db())
        .await
        .unwrap();
    assert_eq!(
        pending_deliveries(&store, "branch-c", 10).await.unwrap(),
        vec![reference("p1")]
    );
}

/// The batch that replaces a title's holding also stops sharing the old
/// one, so it is never chosen for the title again even when its removal
/// after the batch is skipped.
#[tokio::test]
async fn a_replaced_holding_stops_being_shared_in_the_replacing_batch() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    let session = open(&store, true, true).await;
    accepted(&store, session.fence, "a", false, &[title("p1", 1)]).await;
    // A store account connected here now files the store's listings under
    // its plugin: the same title resolves to a listing of that plugin.
    store
        .upsert_account(PLUGIN, "store-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let moved = title("p1", 1);
    let prepared = match prepare_catalog_batch(&store, BRANCH, session.fence, "b", false, &[moved])
        .await
        .unwrap()
    {
        Ok(prepared) => prepared,
        Err(other) => panic!("expected a prepared batch: {other:?}"),
    };
    assert_eq!(prepared.replaced.len(), 1);
    // Only the batch is written; the removal after it never runs.
    let reply = batch::execute_host_batch(
        &store,
        batch::request(&prepared.operation_id, prepared.statements),
    )
    .await
    .unwrap();
    assert_eq!(batch::rows_affected(&reply, 0), 1);
    let shared = holdings::Entity::find()
        .filter(holdings::Column::NodeId.eq(BRANCH))
        .filter(holdings::Column::ShareDigest.is_not_null())
        .count(store.db())
        .await
        .unwrap();
    assert_eq!(shared, 1, "only the replacing holding is shared");
    assert_eq!(list_branch_titles(&store, None, 10).await.unwrap().len(), 1);
}

/// A full batch from a branch (one statement per title, more than the
/// host minimum's 40) is recorded whole under every database profile:
/// every batch the library sends fits the profile's `maxStatements`, and
/// the cursor moves only with the last one.
#[tokio::test]
async fn a_full_catalog_batch_fits_every_profiles_statement_limit() {
    let _lock = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let member = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        add_node(store, BRANCH, "branch", Some(member.id)).await;
        let session = open(store, true, true).await;
        let titles: Vec<CatalogTitle> = (0..MAX_CATALOG_BATCH_TITLES)
            .map(|n| title(&format!("p{n:03}"), 1))
            .collect();
        let before = kit.batch_sizes().len();
        let (upserted, skipped, _) = accepted(store, session.fence, "c1", false, &titles).await;
        assert_eq!(
            (upserted, skipped),
            (u64::try_from(MAX_CATALOG_BATCH_TITLES).unwrap(), 0),
            "{name}"
        );
        let max = usize::try_from(kit.capabilities().max_statements).unwrap();
        let sizes = kit.batch_sizes();
        assert!(
            sizes[before..].iter().all(|size| *size <= max),
            "{name}: batches {:?} over {max}",
            &sizes[before..]
        );
        let shared = holdings::Entity::find()
            .filter(holdings::Column::NodeId.eq(BRANCH))
            .filter(holdings::Column::ShareDigest.is_not_null())
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(
            shared,
            u64::try_from(MAX_CATALOG_BATCH_TITLES).unwrap(),
            "{name}"
        );
        assert_eq!(open(store, true, true).await.cursor, "c1", "{name}");
    }
}

/// A batch written in parts whose gate fails before the last part moves
/// no cursor: the parts already written stand, the batch is lost, and the
/// branch sends those titles again.
#[tokio::test]
async fn a_split_catalog_batch_moves_no_cursor_when_its_gate_fails() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    crate::configure_master_key(dir.path()).expect("master key");
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::Minimum).await;
    let store = kit.store();
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    add_node(store, BRANCH, "branch", Some(member.id)).await;
    let session = open(store, true, true).await;
    let titles: Vec<CatalogTitle> = (0..MAX_CATALOG_BATCH_TITLES)
        .map(|n| title(&format!("p{n:03}"), 1))
        .collect();
    let prepared = match prepare_catalog_batch(store, BRANCH, session.fence, "c1", false, &titles)
        .await
        .unwrap()
    {
        Ok(prepared) => prepared,
        Err(other) => panic!("expected a prepared batch: {other:?}"),
    };
    // A newer connection raises the fence before the batch is written.
    open(store, true, true).await;
    assert_eq!(
        apply_catalog_batch(store, BRANCH, session.fence, prepared)
            .await
            .unwrap(),
        CatalogAccept::Lost
    );
    assert_eq!(open(store, true, true).await.cursor, "");
}

/// Two references in one batch whose listings collapse onto one holding
/// (two store ids filed under one plugin) record the first and skip the
/// second, rather than letting the second overwrite the first's share
/// state (#1373). The same reference twice is recorded once.
#[tokio::test]
async fn two_references_to_one_holding_in_a_batch_keep_the_first() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _member) = world(dir.path()).await;
    for (account, source) in [("a1", "audible"), ("a2", "audible-alias")] {
        store
            .upsert_account(PLUGIN, account, "us", None, false, source)
            .await
            .unwrap();
    }
    let alias = CatalogTitle {
        store: "audible-alias".into(),
        ..title("p1", 10)
    };
    let session = open(&store, true, true).await;
    let (upserted, skipped, wanted) = accepted(
        &store,
        session.fence,
        "c1",
        false,
        &[title("p1", 10), alias],
    )
    .await;
    assert_eq!((upserted, skipped), (1, 1));
    assert_eq!(wanted, vec![reference("p1")]);
    let shared: Vec<Option<String>> = crate::entities::holdings::Entity::find()
        .filter(crate::entities::holdings::Column::NodeId.eq(BRANCH))
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|holding| holding.share_ref)
        .collect();
    assert_eq!(shared, vec![Some("audible@us:p1".to_string())]);
}
