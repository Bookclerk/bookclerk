//! Branch-node enrollment: mint, redeem, revoke, and the enrollment switch.

use std::time::Duration;

use bookclerk_config::Config;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};
use tempfile::TempDir;

use super::*;
use crate::entities::{
    bookclerk_receipts, domain_events, event_subscriber_nodes, node_credentials,
    node_enrollment_links,
};
use crate::error::LibraryError;
use crate::master_key::master_key_test_lock_async;
use crate::models::{UserRole, UserStatus};
use crate::store::LibraryStore;

async fn file_store(path: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_migrated(path)
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    LibraryStore::from_connection(db)
}

fn operator() -> EnrollmentActor {
    EnrollmentActor::Operator { id: "cli".into() }
}

fn config_operator() -> ConfigActor {
    ConfigActor::Operator { id: "cli".into() }
}

/// A store with a library identity, plus its files directory.
async fn library() -> (LibraryStore, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(&dir.path().join("library.db")).await;
    bootstrap(&store, &dir).await;
    (store, dir)
}

async fn bootstrap(store: &LibraryStore, dir: &TempDir) -> ControlPlaneSession {
    bootstrap_control_plane(
        store,
        dir.path(),
        &dir.path().join("cache"),
        None,
        &Config::default(),
    )
    .await
    .expect("bootstrap")
}

async fn user(store: &LibraryStore, role: UserRole, name: &str) -> i64 {
    store.create_user(role, Some(name), None).await.unwrap().id
}

/// A redeem of `minted` with keys derived from `seed`.
fn redeem_request(minted: &MintedLink, seed: u8) -> RedeemRequest {
    signed_redeem(minted, minted.secret.expose(), seed)
}

/// [`redeem_request`], signed with the key of `secret`.
fn signed_redeem(minted: &MintedLink, secret: &str, seed: u8) -> RedeemRequest {
    let sign_public_key = bookclerk_node_proto::sign_public_key(&[seed; NODE_PUBLIC_KEY_LEN]);
    let box_public_key =
        bookclerk_node_proto::box_public_key(&[seed.wrapping_add(1); NODE_PUBLIC_KEY_LEN]);
    let sig = bookclerk_node_proto::sign_invite(
        secret,
        &bookclerk_node_proto::InviteContext {
            library_key: &minted.library_key,
            link_id: &minted.link.link_id,
            sign_public_key: &sign_public_key,
            box_public_key: &box_public_key,
            software_version: "1.2.3",
        },
    );
    RedeemRequest {
        link_id: minted.link.link_id.clone(),
        proof: RedeemProof::Invite { sig },
        sign_public_key: sign_public_key.to_vec(),
        box_public_key: box_public_key.to_vec(),
        software_version: "1.2.3".into(),
    }
}

fn assert_forbidden(err: &LibraryError) {
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");
}

#[tokio::test]
async fn a_link_redeems_once_into_a_branch_node_owned_by_its_user() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let minted = mint_enrollment_link(&store, &operator(), riley, "desk", None)
        .await
        .unwrap();
    assert_eq!(minted.link.for_user_id, riley);
    assert_eq!(minted.link.created_by, "operator:cli");
    assert_eq!(minted.link.state(chrono::Utc::now()), "pending");

    let enrolled = redeem_enrollment_link(&store, &redeem_request(&minted, 7))
        .await
        .unwrap();
    assert!(!enrolled.replayed);
    assert_eq!(enrolled.owner_user_id, riley);
    let node = load_node(&store, &enrolled.node_id).await.unwrap();
    assert_eq!(node.kind, NodeKind::Branch);
    assert_eq!(node.owner_user_id, Some(riley));
    assert_eq!(node.library_id, enrolled.library_id);
    assert_eq!(node.software_version, "1.2.3");
    let credential = load_node_credential(&store, &enrolled.node_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        credential.sign_public_key,
        bookclerk_node_proto::sign_public_key(&[7; 32])
    );
    assert_eq!(
        credential.box_public_key,
        bookclerk_node_proto::box_public_key(&[8; 32])
    );
    assert_eq!(credential.link_id, minted.link.link_id);
    assert!(credential.revoked_at.is_none());

    // A retry with the same secret and keys returns the same node.
    let again = redeem_enrollment_link(&store, &redeem_request(&minted, 7))
        .await
        .unwrap();
    assert!(again.replayed);
    assert_eq!(again.node_id, enrolled.node_id);
    // Different keys cannot reuse the link.
    let other = redeem_enrollment_link(&store, &redeem_request(&minted, 9))
        .await
        .unwrap_err();
    assert_forbidden(&other);
    // Neither can a wrong secret.
    let wrong = signed_redeem(&minted, "not-the-secret", 7);
    assert_forbidden(&redeem_enrollment_link(&store, &wrong).await.unwrap_err());
    // Nor can someone who saw the redeem on its way put in their own keys.
    let mut swapped = redeem_request(&minted, 9);
    swapped.proof = redeem_request(&minted, 7).proof;
    assert_forbidden(&redeem_enrollment_link(&store, &swapped).await.unwrap_err());
    let hosts: Vec<_> = list_nodes(&store)
        .await
        .unwrap()
        .into_iter()
        .filter(|node| node.kind == NodeKind::Branch)
        .collect();
    assert_eq!(hosts.len(), 1);

    let links = list_enrollment_links(&store, &operator()).await.unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].state(chrono::Utc::now()), "redeemed");
    assert_eq!(
        links[0].redeemed_node_id.as_deref(),
        Some(enrolled.node_id.as_str())
    );
}

#[tokio::test]
async fn the_database_holds_only_the_key_the_secret_derives() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let minted = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();
    let secret = minted.secret.expose().to_string();
    assert!(secret.len() >= 43, "32 random bytes, base64url");
    assert!(!format!("{minted:?}").contains(&secret));
    let url = minted.url("https://owner.example/", None);
    assert_eq!(
        url.as_str(),
        format!(
            "https://owner.example/enroll#bcn1.{}.{secret}.{}",
            minted.link.link_id, minted.library_key
        )
    );
    let parsed = parse_enrollment_token(&url).unwrap();
    assert_eq!(parsed.link_id, minted.link.link_id);
    assert_eq!(parsed.secret.expose(), secret);
    assert_eq!(parsed.library_key, minted.library_key);
    assert_eq!(parsed.spki_pin, None);
    let pinned = parse_enrollment_token(&minted.token(Some("abc_-1"))).unwrap();
    assert_eq!(pinned.spki_pin.as_deref(), Some("abc_-1"));
    assert!(parse_enrollment_token("bcn2.x.y").is_err());
    let keyless = format!("bcn1.{}.{secret}", minted.link.link_id);
    assert!(parse_enrollment_token(&keyless).is_err());

    redeem_enrollment_link(&store, &redeem_request(&minted, 3))
        .await
        .unwrap();
    let row = node_enrollment_links::Entity::find_by_id(minted.link.link_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    use base64::Engine as _;
    assert_eq!(
        row.invite_key,
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(bookclerk_node_proto::invite_public_key(&secret))
    );
    // No stored text anywhere in the rows this flow wrote carries the secret.
    let mut stored = format!("{row:?}");
    for receipt in bookclerk_receipts::Entity::find()
        .all(store.db())
        .await
        .unwrap()
    {
        stored.push_str(&format!("{receipt:?}"));
    }
    for credential in node_credentials::Entity::find()
        .all(store.db())
        .await
        .unwrap()
    {
        stored.push_str(&format!("{credential:?}"));
    }
    assert!(!stored.contains(&secret), "secret leaked into {stored}");
}

#[tokio::test]
async fn an_expired_or_revoked_link_does_not_redeem() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let expiring = mint_enrollment_link(&store, &operator(), riley, "", Some(MIN_LINK_TTL))
        .await
        .unwrap();
    node_enrollment_links::Entity::update_many()
        .col_expr(
            node_enrollment_links::Column::ExpiresAt,
            Expr::value("2000-01-01T00:00:00.000000Z"),
        )
        .filter(node_enrollment_links::Column::LinkId.eq(expiring.link.link_id.as_str()))
        .exec(store.db())
        .await
        .unwrap();
    assert_forbidden(
        &redeem_enrollment_link(&store, &redeem_request(&expiring, 1))
            .await
            .unwrap_err(),
    );

    let revoked = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();
    let after = revoke_enrollment_link(&store, &operator(), &revoked.link.link_id)
        .await
        .unwrap();
    assert_eq!(after.state(chrono::Utc::now()), "revoked");
    assert_forbidden(
        &redeem_enrollment_link(&store, &redeem_request(&revoked, 1))
            .await
            .unwrap_err(),
    );

    // A link for a user who was disabled since does not redeem either.
    let later = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();
    store
        .set_user_status(riley, UserStatus::Disabled)
        .await
        .unwrap();
    assert_forbidden(
        &redeem_enrollment_link(&store, &redeem_request(&later, 1))
            .await
            .unwrap_err(),
    );

    // Ttl bounds.
    store
        .set_user_status(riley, UserStatus::Active)
        .await
        .unwrap();
    for ttl in [
        Duration::from_secs(60),
        MAX_LINK_TTL + Duration::from_secs(1),
    ] {
        let err = mint_enrollment_link(&store, &operator(), riley, "", Some(ttl))
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
    }
    assert!(list_nodes(&store)
        .await
        .unwrap()
        .iter()
        .all(|node| node.kind == NodeKind::Shared));
}

#[tokio::test]
async fn a_disable_after_the_switch_read_mints_nothing() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    // The mint read the switch as enabled, then a disable committed.
    let seen = load_branch_enrollment(&store).await.unwrap();
    assert!(seen.body.enabled);
    set_branch_enrollment_enabled(&store, &config_operator(), false)
        .await
        .unwrap();
    let row = super::enrollment::NewLink {
        link_id: "stale-switch",
        invite_key: "00",
        for_user_id: riley,
        label: "",
        created_by: "operator:cli",
        created_at: "2026-01-01T00:00:00Z",
        expires_at: "2099-01-01T00:00:00Z",
        owner_confirmed: false,
    };
    let inserted = super::enrollment::insert_link_while_switch_holds(&store, &seen, &row)
        .await
        .unwrap();
    assert!(!inserted);
    assert!(node_enrollment_links::Entity::find_by_id("stale-switch")
        .one(store.db())
        .await
        .unwrap()
        .is_none());

    // Re-enabling bumps the revision, so the stale read still mints nothing.
    set_branch_enrollment_enabled(&store, &config_operator(), true)
        .await
        .unwrap();
    let inserted = super::enrollment::insert_link_while_switch_holds(&store, &seen, &row)
        .await
        .unwrap();
    assert!(!inserted);
    let current = load_branch_enrollment(&store).await.unwrap();
    assert!(
        super::enrollment::insert_link_while_switch_holds(&store, &current, &row)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn disabling_enrollment_refuses_mint_and_redeem() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let owner = user(&store, UserRole::Owner, "Olive").await;
    let admin = user(&store, UserRole::Administrator, "Ada").await;
    let defaults = load_branch_enrollment(&store).await.unwrap();
    assert!(defaults.body.enabled);
    assert_eq!(defaults.revision, None);
    let minted = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();

    // Only the operator or an Owner flips the switch.
    let member_actor = ConfigActor::Member {
        id: riley.to_string(),
    };
    assert_forbidden(
        &set_branch_enrollment_enabled(&store, &member_actor, false)
            .await
            .unwrap_err(),
    );
    assert_forbidden(&verify_library_owner(&store, admin).await.unwrap_err());
    let owner_actor = verify_library_owner(&store, owner).await.unwrap();
    let off = set_branch_enrollment_enabled(&store, &owner_actor, false)
        .await
        .unwrap();
    assert!(!off.body.enabled);
    assert_eq!(off.updated_by, format!("owner:{owner}"));
    // The Owner's actor writes nothing else.
    let events_write = replace_events(
        &store,
        &owner_actor,
        1,
        &EventsSettingsV1 {
            retention_days: 3,
            dead_letter_retention_days: 30,
            concurrency: 1,
        },
        "owner-events",
    )
    .await
    .unwrap_err();
    assert_forbidden(&events_write);

    assert_forbidden(
        &mint_enrollment_link(&store, &operator(), riley, "", None)
            .await
            .unwrap_err(),
    );
    assert_forbidden(
        &redeem_enrollment_link(&store, &redeem_request(&minted, 1))
            .await
            .unwrap_err(),
    );

    let on = set_branch_enrollment_enabled(&store, &config_operator(), true)
        .await
        .unwrap();
    assert!(on.body.enabled);
    assert!(on.revision > off.revision);
    let enrolled = redeem_enrollment_link(&store, &redeem_request(&minted, 1))
        .await
        .unwrap();
    assert_eq!(enrolled.owner_user_id, riley);
}

#[tokio::test]
async fn a_user_mints_for_themselves_and_only_an_owner_for_others() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let sam = user(&store, UserRole::Member, "Sam").await;
    let admin = user(&store, UserRole::Administrator, "Ada").await;
    let owner = user(&store, UserRole::Owner, "Olive").await;
    let as_user = |user_id| EnrollmentActor::User { user_id };

    let own = mint_enrollment_link(&store, &as_user(riley), riley, "laptop", None)
        .await
        .unwrap();
    assert_eq!(own.link.created_by, format!("user:{riley}"));
    assert_forbidden(
        &mint_enrollment_link(&store, &as_user(riley), sam, "", None)
            .await
            .unwrap_err(),
    );
    // A member probing an unknown user id reads the same refusal.
    assert_forbidden(
        &mint_enrollment_link(&store, &as_user(riley), 999_999, "", None)
            .await
            .unwrap_err(),
    );
    assert_forbidden(
        &mint_enrollment_link(&store, &as_user(admin), sam, "", None)
            .await
            .unwrap_err(),
    );
    let for_sam = mint_enrollment_link(&store, &as_user(owner), sam, "", None)
        .await
        .unwrap();
    assert_eq!(for_sam.link.created_by, format!("owner:{owner}"));

    // Listings and revocation are scoped the same way.
    let mine = list_enrollment_links(&store, &as_user(riley))
        .await
        .unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].link_id, own.link.link_id);
    assert_eq!(
        list_enrollment_links(&store, &as_user(owner))
            .await
            .unwrap()
            .len(),
        2
    );
    let hidden = revoke_enrollment_link(&store, &as_user(riley), &for_sam.link.link_id)
        .await
        .unwrap_err();
    assert!(matches!(hidden, LibraryError::NotFound(_)), "{hidden}");
    revoke_enrollment_link(&store, &as_user(sam), &for_sam.link.link_id)
        .await
        .unwrap();

    // A disabled user mints nothing, even for themselves.
    store
        .set_user_status(riley, UserStatus::Disabled)
        .await
        .unwrap();
    assert_forbidden(
        &mint_enrollment_link(&store, &as_user(riley), riley, "", None)
            .await
            .unwrap_err(),
    );
    // The operator cannot mint for a disabled user.
    let err = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
}

#[tokio::test]
async fn revoking_a_node_marks_its_credential_and_wakes_every_node() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let sam = user(&store, UserRole::Member, "Sam").await;
    let minted = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();
    let enrolled = redeem_enrollment_link(&store, &redeem_request(&minted, 5))
        .await
        .unwrap();
    // The owning user reaches its node's runtime document without a role.
    verify_node_owner(&store, riley, &enrolled.node_id)
        .await
        .unwrap();

    let stranger = revoke_node_credential(
        &store,
        &EnrollmentActor::User { user_id: sam },
        &enrolled.node_id,
    )
    .await
    .unwrap_err();
    assert!(matches!(stranger, LibraryError::NotFound(_)), "{stranger}");
    let revoked = revoke_node_credential(
        &store,
        &EnrollmentActor::User { user_id: riley },
        &enrolled.node_id,
    )
    .await
    .unwrap();
    let first = revoked.revoked_at.clone().unwrap();
    let again = revoke_node_credential(&store, &operator(), &enrolled.node_id)
        .await
        .unwrap();
    assert_eq!(again.revoked_at.as_deref(), Some(first.as_str()));
    let messages = domain_events::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.payload.contains("node.revoked"))
        .count();
    assert!(messages >= 1, "no node.revoked message published");

    // A shared node has no credential to revoke.
    let shared_node = list_nodes(&store)
        .await
        .unwrap()
        .into_iter()
        .find(|node| node.kind == NodeKind::Shared)
        .unwrap();
    let err = revoke_node_credential(&store, &operator(), &shared_node.node_id)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
}

/// Two redeems of one link race on `stores`; exactly one node results.
async fn race_two_redeems(stores: [LibraryStore; 2], minted: &MintedLink) {
    let mut tasks = Vec::new();
    for (index, store) in stores.iter().enumerate() {
        let store = store.clone();
        let req = redeem_request(minted, 10 + u8::try_from(index).unwrap() * 2);
        tasks.push(bookclerk_config::task::spawn(async move {
            redeem_enrollment_link(&store, &req).await
        }));
    }
    let mut won = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => won += 1,
            Err(err) => assert_forbidden(&err),
        }
    }
    assert_eq!(won, 1, "exactly one concurrent redeem wins");
    let hosts = list_nodes(&stores[0])
        .await
        .unwrap()
        .into_iter()
        .filter(|node| node.kind == NodeKind::Branch)
        .count();
    assert_eq!(hosts, 1);
    let credentials = node_credentials::Entity::find()
        .filter(node_credentials::Column::LinkId.eq(minted.link.link_id.as_str()))
        .all(stores[1].db())
        .await
        .unwrap()
        .len();
    assert_eq!(credentials, 1);
}

#[tokio::test]
async fn concurrent_redeems_on_two_sqlite_connections_create_one_node() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let store_a = file_store(&path).await;
    bootstrap(&store_a, &dir).await;
    let store_b = file_store(&path).await;
    let riley = user(&store_a, UserRole::Member, "Riley").await;
    for _ in 0..4 {
        let minted = mint_enrollment_link(&store_a, &operator(), riley, "", None)
            .await
            .unwrap();
        race_two_redeems([store_a.clone(), store_b.clone()], &minted).await;
        // Next round starts from no branch nodes.
        store_a
            .db()
            .execute_unprepared("DELETE FROM nodes WHERE kind = 'branch'")
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_redeems_on_two_pools_create_one_node() {
    let Ok(url) = std::env::var("BOOKCLERK_TEST_POSTGRES_URL") else {
        return;
    };
    if url.trim().is_empty() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let db_name = format!("enroll_{}", uuid::Uuid::new_v4().as_simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect admin");
    admin
        .execute_raw(sea_orm::Statement::from_string(
            admin.get_database_backend(),
            format!("CREATE DATABASE {db_name}"),
        ))
        .await
        .expect("create database");
    let (base, query) = url
        .split_once('?')
        .map_or((url.as_str(), None), |(b, q)| (b, Some(q)));
    let head = &base.trim_end_matches('/')[..base.trim_end_matches('/').rfind('/').unwrap()];
    let target = match query {
        Some(q) => format!("{head}/{db_name}?{q}"),
        None => format!("{head}/{db_name}"),
    };
    let db_a = sea_orm::Database::connect(target.as_str()).await.unwrap();
    crate::apply_host_schema(&db_a).await.expect("schema");
    let db_b = sea_orm::Database::connect(target.as_str()).await.unwrap();
    let store_a = LibraryStore::from_connection(db_a).with_in_process_sql();
    let store_b = LibraryStore::from_connection(db_b).with_in_process_sql();
    let dir = tempfile::tempdir().unwrap();
    bootstrap(&store_a, &dir).await;
    let riley = user(&store_a, UserRole::Member, "Riley").await;
    let minted = mint_enrollment_link(&store_a, &operator(), riley, "", None)
        .await
        .unwrap();
    race_two_redeems([store_a, store_b], &minted).await;
}

#[tokio::test]
async fn redeem_refuses_keys_that_are_not_prime_order_points() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let minted = mint_enrollment_link(&store, &operator(), riley, "", None)
        .await
        .unwrap();
    // The Ed25519 identity (small order), an X25519 twist point, and a
    // short key.
    let mut identity = [0u8; NODE_PUBLIC_KEY_LEN];
    identity[0] = 1;
    let mut twist = [0u8; NODE_PUBLIC_KEY_LEN];
    twist[0] = 2;
    let good = redeem_request(&minted, 7);
    for (sign, boxed) in [
        (identity.to_vec(), good.box_public_key.clone()),
        (good.sign_public_key.clone(), twist.to_vec()),
        (good.sign_public_key.clone(), vec![9; 31]),
    ] {
        let mut req = good.clone();
        req.sign_public_key = sign;
        req.box_public_key = boxed;
        let err = redeem_enrollment_link(&store, &req).await.unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
    }
    // Refused keys do not spend the link.
    let enrolled = redeem_enrollment_link(&store, &good).await.unwrap();

    // A connection stamps the credential until it is revoked.
    assert!(record_node_connected(&store, &enrolled.node_id)
        .await
        .unwrap());
    let stamped = load_node_credential(&store, &enrolled.node_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stamped.last_connected_at.is_some());
    revoke_node_credential(&store, &operator(), &enrolled.node_id)
        .await
        .unwrap();
    assert!(!record_node_connected(&store, &enrolled.node_id)
        .await
        .unwrap());
    assert!(!record_node_connected(&store, "no-such-node").await.unwrap());
}

/// External database adapters refuse interactive transactions, so the
/// removal goes to the plugin as one guarded batch (#733): every delete is
/// conditioned on the heartbeat checked first, and the node's rows go while
/// this node's stay.
#[tokio::test]
async fn shared_node_removal_is_one_batch_without_an_interactive_transaction() {
    let _guard = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store().clone();
        let dir = tempfile::tempdir().unwrap();
        bootstrap(&store, &dir).await;
        let this_node = load_or_create_node_identity(dir.path()).unwrap().node_id;
        let owner = user(&store, UserRole::Owner, "Morgan").await;
        let minted = mint_enrollment_link(&store, &operator(), owner, "rack", None)
            .await
            .unwrap();
        let enrolled =
            redeem_enrollment_link_as(&store, &redeem_request(&minted, 7), NodeKind::Shared)
                .await
                .unwrap();
        for node in [&enrolled.node_id, &this_node] {
            store
                .db()
                .execute_unprepared(&format!(
                    "INSERT INTO event_subscriber_nodes (node_id, plugin_id, subscriptions_json, heartbeat_at) \
                     VALUES ('{node}', 'p', '[]', '2026-01-01T00:00:00Z')"
                ))
                .await
                .unwrap();
        }
        let as_owner = EnrollmentActor::User { user_id: owner };

        // A stale heartbeat row: the status delete, the guarded deletes and
        // the nodes counter bump last.
        let beat = NodeSampler::new(dir.path()).sample();
        record_node_heartbeat(&store, &enrolled.node_id, &beat)
            .await
            .unwrap();
        store
            .db()
            .execute_unprepared(&format!(
                "UPDATE node_status SET heartbeat_ms = 0 WHERE node_id = '{}'",
                enrolled.node_id
            ))
            .await
            .unwrap();
        let batches_before = kit.batch_sizes().len();
        remove_shared_node(&store, &as_owner, &enrolled.node_id, &this_node)
            .await
            .unwrap();
        assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
        assert_eq!(
            &kit.batch_sizes()[batches_before..],
            [8],
            "{}",
            profile.name()
        );
        assert!(matches!(
            load_node(&store, &enrolled.node_id).await.unwrap_err(),
            LibraryError::NotFound(_)
        ));
        assert!(load_node_status(&store, &enrolled.node_id)
            .await
            .unwrap()
            .is_none());
        let subscribers = event_subscriber_nodes_for(&store).await;
        assert_eq!(subscribers, vec![this_node.clone()], "{}", profile.name());

        // No status row at all: the row lock, five statements each
        // guarded on none having appeared, and the counter bump.
        let minted = mint_enrollment_link(&store, &operator(), owner, "rack-2", None)
            .await
            .unwrap();
        let second =
            redeem_enrollment_link_as(&store, &redeem_request(&minted, 8), NodeKind::Shared)
                .await
                .unwrap();
        let batches_before = kit.batch_sizes().len();
        remove_shared_node(&store, &as_owner, &second.node_id, &this_node)
            .await
            .unwrap();
        assert_eq!(
            &kit.batch_sizes()[batches_before..],
            [7],
            "{}",
            profile.name()
        );
        assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
    }
}

/// A node's first heartbeat and the removal of that node order themselves
/// on the node's `nodes` row on PostgreSQL (`READ COMMITTED`): with both
/// queued behind a lock on that row, the node never ends up removed while
/// a fresh status row says it is live. Before the row lock, the heartbeat
/// inserted its first status row unseen by the removal's guard and both
/// committed.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_removal_and_a_first_heartbeat_order_on_the_node_row() {
    use sea_orm::TransactionTrait;
    /// Waits (up to 30 s) until `count` other sessions of this test's own
    /// database wait on a lock, as seen from the session holding it.
    ///
    /// # Panics
    ///
    /// Panics when they don't within the time, or the read fails.
    async fn waiters_on_the_row(holder: &sea_orm::DatabaseTransaction, count: i64) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            // A transaction keeps its first view of `pg_stat_activity` until
            // the view is cleared.
            holder
                .execute_unprepared("SELECT pg_stat_clear_snapshot()")
                .await
                .expect("clear the activity snapshot");
            let row = holder
                .query_one_raw(sea_orm::Statement::from_string(
                    holder.get_database_backend(),
                    "SELECT count(*)::bigint AS waiting FROM pg_stat_activity \
                     WHERE datname = current_database() AND pid <> pg_backend_pid() \
                     AND wait_event_type = 'Lock'",
                ))
                .await
                .expect("read pg_stat_activity")
                .expect("one row");
            let waiting: i64 = row.try_get("", "waiting").expect("waiting");
            if waiting >= count {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{waiting} of {count} sessions wait on the node row"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    if !super::tests::postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = super::tests::postgres_stores().await;
    let dir = tempfile::tempdir().unwrap();
    bootstrap(&store_a, &dir).await;
    let this_node = load_or_create_node_identity(dir.path()).unwrap().node_id;
    let owner = user(&store_a, UserRole::Owner, "Morgan").await;
    let as_owner = EnrollmentActor::User { user_id: owner };
    for seed in [7_u8, 9] {
        let minted = mint_enrollment_link(&store_a, &operator(), owner, "rack", None)
            .await
            .unwrap();
        let enrolled =
            redeem_enrollment_link_as(&store_a, &redeem_request(&minted, seed), NodeKind::Shared)
                .await
                .unwrap();
        let node_id = enrolled.node_id.clone();
        assert!(load_node_status(&store_a, &node_id)
            .await
            .unwrap()
            .is_none());
        // Hold the node's row so that the removal and the heartbeat both
        // start and wait on it, the removal first. The hold only locks the
        // row: an update would leave a newer row version that the two
        // waiters then race to lock, in no set order.
        #[allow(clippy::disallowed_methods)]
        let holder = store_b.db().begin().await.expect("hold the node row");
        holder
            .execute_unprepared(&format!(
                "SELECT 1 FROM nodes WHERE node_id = '{node_id}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let removal = {
            let (store, node, this) = (store_a.clone(), node_id.clone(), this_node.clone());
            let actor = as_owner.clone();
            bookclerk_config::task::spawn(async move {
                remove_shared_node(&store, &actor, &node, &this).await
            })
        };
        // Wait until the removal waits on the row, so it is queued first
        // however slow the runner is.
        waiters_on_the_row(&holder, 1).await;
        let heartbeat = {
            let (store, node) = (store_b.clone(), node_id.clone());
            let beat = NodeSampler::new(dir.path()).sample();
            bookclerk_config::task::spawn(async move {
                record_node_heartbeat(&store, &node, &beat).await
            })
        };
        waiters_on_the_row(&holder, 2).await;
        holder.commit().await.unwrap();
        let removed = removal.await.unwrap();
        let beat = heartbeat.await.unwrap();
        let node_left = load_node(&store_a, &node_id).await.is_ok();
        let status_left = load_node_status(&store_a, &node_id)
            .await
            .unwrap()
            .is_some();
        assert!(
            node_left || !status_left,
            "seed {seed}: removed {removed:?}, heartbeat {beat:?}: a status row outlived its node"
        );
        // The removal queued first, so it wins and the heartbeat writes
        // nothing.
        removed.unwrap();
        assert!(matches!(beat, Err(LibraryError::NotFound(_))), "{beat:?}");
        assert!(!node_left && !status_left);
    }
}

/// Log records this test binary's code wrote through the `log` crate.
///
/// No test in this crate installs a `tracing` subscriber, so `tracing`
/// events reach `log` (its fallback when no subscriber was ever set); a
/// subscriber installed by a later test would end that fallback.
struct LogRecords(std::sync::Mutex<Vec<String>>);

impl log::Log for LogRecords {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if let Ok(mut records) = self.0.lock() {
            records.push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

/// The process-wide record sink, shared by every test that reads logs.
static LOG_RECORDS: LogRecords = LogRecords(std::sync::Mutex::new(Vec::new()));

/// Installs [`LOG_RECORDS`] as the `log` logger at every level (once per
/// process) and returns every record written so far.
fn log_records() -> Vec<String> {
    let _ = log::set_logger(&LOG_RECORDS);
    log::set_max_level(log::LevelFilter::Trace);
    LOG_RECORDS.0.lock().unwrap().clone()
}

/// Removing a shared node is audited as `shared_node_removed`; when the
/// audit row cannot be written the removal still stands, and the failure
/// is logged under the same action name.
#[tokio::test]
async fn removing_a_shared_node_is_audited_or_logged() {
    let _guard = master_key_test_lock_async().await;
    log_records();
    let (store, dir) = library().await;
    let this_node = load_or_create_node_identity(dir.path()).unwrap().node_id;
    let owner = user(&store, UserRole::Owner, "Morgan").await;
    let as_owner = EnrollmentActor::User { user_id: owner };
    let mut removed = Vec::new();
    for (name, seed) in [("rack", 7), ("rack-2", 8)] {
        let minted = mint_enrollment_link(&store, &operator(), owner, name, None)
            .await
            .unwrap();
        let enrolled =
            redeem_enrollment_link_as(&store, &redeem_request(&minted, seed), NodeKind::Shared)
                .await
                .unwrap();
        removed.push(enrolled.node_id);
    }

    remove_shared_node(&store, &as_owner, &removed[0], &this_node)
        .await
        .unwrap();
    let events = store.list_security_audit_events(10).await.unwrap();
    let audited = events
        .iter()
        .find(|event| event.action == "shared_node_removed")
        .expect("the removal is audited");
    assert!(
        audited
            .detail_json
            .as_deref()
            .is_some_and(|detail| detail.contains(&removed[0])),
        "{audited:?}"
    );

    // The audit table is briefly unwritable.
    store
        .db()
        .execute_unprepared("ALTER TABLE security_audit_events RENAME TO security_audit_away")
        .await
        .unwrap();
    remove_shared_node(&store, &as_owner, &removed[1], &this_node)
        .await
        .unwrap();
    store
        .db()
        .execute_unprepared("ALTER TABLE security_audit_away RENAME TO security_audit_events")
        .await
        .unwrap();
    assert!(matches!(
        load_node(&store, &removed[1]).await.unwrap_err(),
        LibraryError::NotFound(_)
    ));
    assert!(
        log_records().iter().any(|line| line.contains(
            "removed a shared node, but could not record the shared_node_removed audit event"
        )),
        "the unaudited removal is logged"
    );
}

/// Node ids with an event-subscriber registration, sorted.
async fn event_subscriber_nodes_for(store: &LibraryStore) -> Vec<String> {
    let mut ids: Vec<String> = event_subscriber_nodes::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.node_id)
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn a_shared_branch_redeem_records_a_shared_node_with_no_socket_credential() {
    let _guard = master_key_test_lock_async().await;
    let (store, dir) = library().await;
    let this_node = load_or_create_node_identity(dir.path()).unwrap().node_id;
    let owner = user(&store, UserRole::Owner, "Morgan").await;
    let member = user(&store, UserRole::Member, "Riley").await;
    let minted = mint_enrollment_link(&store, &operator(), owner, "rack", None)
        .await
        .unwrap();
    let req = redeem_request(&minted, 7);
    let enrolled = redeem_enrollment_link_as(&store, &req, NodeKind::Shared)
        .await
        .unwrap();
    let node = load_node(&store, &enrolled.node_id).await.unwrap();
    assert_eq!(node.kind, NodeKind::Shared);
    assert!(load_node_credential(&store, &enrolled.node_id)
        .await
        .unwrap()
        .is_none());
    // The kind is part of the request: a retry as a host is refused.
    let again = redeem_enrollment_link_as(&store, &req, NodeKind::Shared)
        .await
        .unwrap();
    assert!(again.replayed);
    assert_forbidden(
        &redeem_enrollment_link_as(&store, &req, NodeKind::Branch)
            .await
            .unwrap_err(),
    );

    // Removal: a member who does not own it does not see it; this node and
    // a running node stay; then an Owner removes it.
    let as_member = EnrollmentActor::User { user_id: member };
    assert!(matches!(
        remove_shared_node(&store, &as_member, &enrolled.node_id, &this_node)
            .await
            .unwrap_err(),
        LibraryError::NotFound(_)
    ));
    let as_owner = EnrollmentActor::User { user_id: owner };
    assert!(matches!(
        remove_shared_node(&store, &as_owner, &this_node, &this_node)
            .await
            .unwrap_err(),
        LibraryError::Invalid(_)
    ));
    let beat = NodeSampler::new(dir.path()).sample();
    record_node_heartbeat(&store, &enrolled.node_id, &beat)
        .await
        .unwrap();
    assert!(matches!(
        remove_shared_node(&store, &as_owner, &enrolled.node_id, &this_node)
            .await
            .unwrap_err(),
        LibraryError::Conflict(_)
    ));
    store
        .db()
        .execute_unprepared(&format!(
            "UPDATE node_status SET heartbeat_ms = 0 WHERE node_id = '{}'",
            enrolled.node_id
        ))
        .await
        .unwrap();
    // Rows keyed by node id with no foreign key to `nodes`: the removed
    // node's go with it, this node's stay.
    let config_operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    let instance = create_plugin_instance(
        &store,
        &config_operator,
        "path:file:///tmp/shared-branch-removal#removal",
        "",
    )
    .await
    .unwrap();
    let mut deployments = Vec::new();
    for node in [&enrolled.node_id, &this_node] {
        deployments.push(
            ensure_plugin_deployment(
                &store,
                &config_operator,
                &instance.id,
                node,
                DesiredState::Absent,
            )
            .await
            .unwrap()
            .deployment_id,
        );
    }
    let mut seed = Vec::new();
    for node in [&enrolled.node_id, &this_node] {
        seed.push(format!(
            "INSERT INTO event_subscriber_nodes (node_id, plugin_id, subscriptions_json, heartbeat_at) \
             VALUES ('{node}', 'p', '[]', '2026-01-01T00:00:00Z')"
        ));
    }
    // Observations: each node of the removed node's deployment, and the
    // removed node of this node's.
    for (deployment, node) in [
        (&deployments[0], &enrolled.node_id),
        (&deployments[0], &this_node),
        (&deployments[1], &enrolled.node_id),
        (&deployments[1], &this_node),
    ] {
        seed.push(format!(
            "INSERT INTO plugin_deployment_observations \
             (deployment_id, node_id, incarnation, status, detail, observed_at) \
             VALUES ('{deployment}', '{node}', 'i', 'retired', '', '2026-01-01T00:00:00Z')"
        ));
    }
    for sql in seed {
        store.db().execute_unprepared(&sql).await.unwrap();
    }
    remove_shared_node(&store, &as_owner, &enrolled.node_id, &this_node)
        .await
        .unwrap();
    assert!(matches!(
        load_node(&store, &enrolled.node_id).await.unwrap_err(),
        LibraryError::NotFound(_)
    ));
    assert!(load_node_status(&store, &enrolled.node_id)
        .await
        .unwrap()
        .is_none());
    let count = |sql: String| {
        let store = store.clone();
        async move {
            store
                .db()
                .query_one_raw(sea_orm::Statement::from_string(
                    store.db().get_database_backend(),
                    sql,
                ))
                .await
                .unwrap()
                .map(|row| crate::column_read::only_column::<i64>(&row).unwrap())
                .unwrap()
        }
    };
    for (table, column) in [
        ("event_subscriber_nodes", "node_id"),
        ("plugin_deployments", "node_id"),
        ("plugin_deployment_observations", "node_id"),
        ("plugin_deployment_observations", "deployment_id"),
    ] {
        let gone = if column == "node_id" {
            enrolled.node_id.clone()
        } else {
            deployments[0].clone()
        };
        assert_eq!(
            count(format!(
                "SELECT COUNT(*) FROM {table} WHERE {column} = '{gone}'"
            ))
            .await,
            0,
            "{table}.{column}"
        );
    }
    assert_eq!(
        count(format!(
            "SELECT COUNT(*) FROM event_subscriber_nodes WHERE node_id = '{this_node}'"
        ))
        .await,
        1
    );
    assert_eq!(
        count(format!(
            "SELECT COUNT(*) FROM plugin_deployment_observations WHERE deployment_id = '{}' AND node_id = '{this_node}'",
            deployments[1]
        ))
        .await,
        1
    );

    // A branch (branch node) is revoked, not removed.
    let minted = mint_enrollment_link(&store, &operator(), owner, "desk", None)
        .await
        .unwrap();
    let branch = redeem_enrollment_link(&store, &redeem_request(&minted, 9))
        .await
        .unwrap();
    assert!(matches!(
        remove_shared_node(&store, &operator(), &branch.node_id, &this_node)
            .await
            .unwrap_err(),
        LibraryError::Invalid(_)
    ));
}

/// A link counts as confirmed only when its maker was asked for a second
/// factor: a Member promoted between that check and the insert still gets a
/// branch that waits for its confirmation.
#[tokio::test]
async fn a_link_made_without_a_second_factor_is_never_confirmed() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let admin = user(&store, UserRole::Administrator, "Sam").await;
    let as_admin = EnrollmentActor::User { user_id: admin };
    for (check, confirmed, device) in [(MintCheck::NotAsked, 0, 3), (MintCheck::Confirmed, 1, 4)] {
        let minted = mint_enrollment_link_after(&store, &as_admin, admin, "", None, check)
            .await
            .unwrap();
        let branch = redeem_enrollment_link(&store, &redeem_request(&minted, device))
            .await
            .unwrap();
        let node = crate::entities::nodes::Entity::find_by_id(branch.node_id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(node.owner_confirmed, confirmed, "{check:?}");
    }
}

#[tokio::test]
async fn library_contents_counts_what_an_install_holds() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let empty = library_contents(&store).await.unwrap();
    assert!(empty.is_empty(), "{empty:?}");
    assert!(empty.reasons().is_empty());
    user(&store, UserRole::Member, "Riley").await;
    user(&store, UserRole::Owner, "Morgan").await;
    let held = library_contents(&store).await.unwrap();
    assert!(!held.is_empty());
    assert_eq!(held.users, 2);
    assert_eq!(held.reasons(), ["2 users"]);
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_book(&crate::store::NewBook::minimal(
            "B0HELD0001",
            "acct",
            "us",
            "Held",
        ))
        .await
        .unwrap();
    let held = library_contents(&store).await.unwrap();
    assert_eq!((held.accounts, held.books), (1, 1));
    assert_eq!(held.reasons(), ["2 users", "1 store account", "1 book"]);
}

/// Parsing a link registers its secret for redaction, so a joining host
/// that never minted it still scrubs it from logs and diagnostics.
#[test]
fn parsing_a_link_registers_its_secret_for_redaction() {
    let _registry = bookclerk_config::secrets_registry_test_lock();
    let secret = "parsed-only-enrollment-secret_0123456789abcdefABCDEF";
    let link = format!(
        "https://owner.example/enroll#bcn1.{}.{secret}.{}",
        "a".repeat(32),
        bookclerk_node_proto::LibraryKey::of_seed(&[7; 32])
    );
    assert!(!bookclerk_config::contains_registered_secret(&link));
    parse_enrollment_token(&link).unwrap();
    assert!(bookclerk_config::contains_registered_secret(&link));
    assert!(!bookclerk_config::redact_str(&link).contains(secret));
}

#[tokio::test]
async fn a_link_for_a_missing_user_names_the_user() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let err = mint_enrollment_link(&store, &operator(), 9_999, "", None)
        .await
        .expect_err("no such user");
    assert_eq!(err.to_string(), "user 9999 not found");
}

/// What a branch may run follows what was confirmed when its link was made:
/// a link for a Member stays a Member's through a later promotion, and the
/// operator assigning a branch confirms it for a privileged owner only.
#[tokio::test]
async fn a_link_made_for_a_member_confirms_nothing_for_later() {
    let _guard = master_key_test_lock_async().await;
    let (store, _dir) = library().await;
    let riley = user(&store, UserRole::Member, "Riley").await;
    let owner = user(&store, UserRole::Owner, "Olive").await;
    let as_owner = EnrollmentActor::User { user_id: owner };
    let mut enrolled = Vec::new();
    for (tag, for_user) in [(1, riley), (2, owner)] {
        let minted = mint_enrollment_link(&store, &as_owner, for_user, "", None)
            .await
            .unwrap();
        // Promoted between the invite and the join.
        store
            .set_user_role(riley, UserRole::Administrator)
            .await
            .unwrap();
        let node = redeem_enrollment_link(&store, &redeem_request(&minted, tag))
            .await
            .unwrap();
        enrolled.push(load_node(&store, &node.node_id).await.unwrap());
    }
    assert!(!enrolled[0].owner_confirmed);
    assert!(enrolled[1].owner_confirmed);

    let node = &enrolled[1].node_id;
    let sam = user(&store, UserRole::Member, "Sam").await;
    for (to, confirmed) in [(Some(sam), false), (Some(riley), true), (None, false)] {
        let moved = set_node_owner(&store, &config_operator(), node, to)
            .await
            .unwrap();
        assert_eq!(moved.owner_confirmed, confirmed, "{to:?}");
    }
}

#[tokio::test]
async fn a_library_keeps_one_identity_key() {
    let _guard = master_key_test_lock_async().await;
    let (store, dir) = library().await;
    let (first, second) = tokio::join!(library_identity(&store), library_identity(&store));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.key(), second.key(), "two servers at once agree");
    let other = file_store(&dir.path().join("library.db")).await;
    let again = library_identity(&other).await.unwrap();
    assert_eq!(again.key(), first.key(), "a restart keeps it");
    assert_eq!(
        format!("{again:?}"),
        format!(
            "LibraryIdentity {{ library_id: {:?}, key: LibraryKey({}), .. }}",
            first.library_id(),
            first.key()
        )
    );
}
