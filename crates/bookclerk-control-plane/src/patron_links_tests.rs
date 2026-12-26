//! Patron links: a patron's token is sealed and read back only while the
//! link is active and the branch is joined to that library, the person
//! the branch's own link binds is refused, a live link is unlinked before
//! it is linked again, one library account has one live patron link, and
//! signing out or deleting the patron drops the token.

use super::*;
use crate::master_key::master_key_test_lock_async;
use crate::models::UserRole;
use crate::{record_library_link, set_library_link_person, LibraryLinkKeys, NewLibraryLink};

/// A token that passes [`bookclerk_node_proto::is_clerk_token`].
fn card(fill: char) -> LibraryCard {
    LibraryCard::new(std::iter::repeat_n(fill, 43).collect()).expect("a card")
}

/// `user`'s link to library `alpha` as remote user `remote`.
fn link(user: i64, remote: i64) -> NewPatronLink {
    NewPatronLink {
        library_id: "alpha".into(),
        user_id: user,
        remote_user_id: remote,
        display_name: Some("Pat".into()),
    }
}

/// Joins library `alpha` as node `node-a`, bound to `owner`.
async fn join(store: &LibraryStore, owner: i64) {
    record_library_link(
        store,
        &NewLibraryLink {
            parent_library_id: "alpha".into(),
            owner_origin: "https://alpha.example".into(),
            remote_node_id: "node-a".into(),
            spki_pin: None,
            library_key: bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
        },
        &LibraryLinkKeys::generate(),
    )
    .await
    .unwrap();
    assert!(
        set_library_link_person(store, "alpha", "node-a", Some(owner))
            .await
            .unwrap()
    );
}

/// Runs `body` on a fresh store under every database test profile,
/// refusing interactive transactions.
macro_rules! under_every_profile {
    ($body:ident) => {{
        let _lock = master_key_test_lock_async().await;
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let dir = tempfile::tempdir().unwrap();
            crate::configure_master_key(dir.path()).expect("master key");
            $body(kit.store()).await;
            assert_eq!(
                kit.refused_begins(),
                0,
                "{profile:?} took an interactive transaction"
            );
        }
    }};
}

#[test]
fn a_patron_link_names_its_library_and_patron() {
    assert_eq!(patron_person_link("alpha", 7), "patron:alpha:7");
    assert_eq!(
        PatronLinkState::from_column("weird"),
        PatronLinkState::SignedOut
    );
}

#[tokio::test]
async fn a_patron_link_round_trips_until_it_is_signed_out() {
    under_every_profile!(round_trip);
}

async fn round_trip(store: &LibraryStore) {
    let owner = store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let patron = store
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    // Not joined yet: nothing to link to.
    assert!(matches!(
        record_patron_link(store, &link(patron.id, 9), &card('a')).await,
        Err(LibraryError::Conflict(_))
    ));
    join(store, owner.id).await;
    // The person the branch's link binds already follows it.
    assert!(matches!(
        record_patron_link(store, &link(owner.id, 3), &card('a')).await,
        Err(LibraryError::Conflict(_))
    ));

    let held = record_patron_link(store, &link(patron.id, 9), &card('a'))
        .await
        .unwrap();
    assert!(held.is_active());
    assert_eq!(
        load_patron_card(store, &held).await.unwrap().expose(),
        card('a').expose()
    );
    assert_eq!(patron_links_of(store, patron.id).await.unwrap().len(), 1);
    assert!(patron_links_of(store, owner.id).await.unwrap().is_empty());

    // A live link is unlinked before it is linked again.
    assert!(matches!(
        record_patron_link(store, &link(patron.id, 9), &card('b')).await,
        Err(LibraryError::Conflict(_))
    ));
    // Another patron can't take the same account while it is linked.
    let other = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    assert!(matches!(
        record_patron_link(store, &link(other.id, 9), &card('d')).await,
        Err(LibraryError::Conflict(_))
    ));
    // Once signed out, the patron links another account.
    sign_out_patron_link(store, "alpha", patron.id, &held.created_at)
        .await
        .unwrap()
        .expect("the link");
    // A sign-out whose clean-up stopped half way, then a relink to the
    // same account: what the old link brought goes before its row.
    let held_again = record_patron_link(store, &link(patron.id, 9), &card('f'))
        .await
        .unwrap();
    sign_out_patron_link(store, "alpha", patron.id, &held_again.created_at)
        .await
        .unwrap()
        .expect("the link");
    store
        .bind_person_link(&patron_person_link("alpha", patron.id), patron.id)
        .await
        .unwrap();
    let same = record_patron_link(store, &link(patron.id, 9), &card('g'))
        .await
        .unwrap();
    assert!(store
        .person_link(&patron_person_link("alpha", patron.id))
        .await
        .unwrap()
        .is_none());
    sign_out_patron_link(store, "alpha", patron.id, &same.created_at)
        .await
        .unwrap()
        .expect("the link");
    let relinked = record_patron_link(store, &link(patron.id, 10), &card('c'))
        .await
        .unwrap();
    assert_eq!(relinked.remote_user_id, 10);
    assert!(relinked.is_active());
    // A stale sign-out (an older generation) leaves the new link alone.
    assert!(
        sign_out_patron_link(store, "alpha", patron.id, &held.created_at)
            .await
            .unwrap()
            .is_none()
    );
    assert!(load_patron_link(store, "alpha", patron.id)
        .await
        .unwrap()
        .expect("the link")
        .is_active());
    // A signed-out link gives way to another patron of the same account.
    sign_out_patron_link(store, "alpha", patron.id, &relinked.created_at)
        .await
        .unwrap()
        .expect("the link");
    // Its clean-up failed half way: what crossed is still here.
    store
        .bind_person_link(&patron_person_link("alpha", patron.id), patron.id)
        .await
        .unwrap();
    let taken = record_patron_link(store, &link(other.id, 10), &card('e'))
        .await
        .unwrap();
    assert!(taken.is_active());
    // Giving way forgets it, before the row the sweep finishes from goes.
    assert!(store
        .person_link(&patron_person_link("alpha", patron.id))
        .await
        .unwrap()
        .is_none());
    assert!(load_patron_link(store, "alpha", patron.id)
        .await
        .unwrap()
        .is_none());
    let out = sign_out_patron_link(store, "alpha", other.id, &taken.created_at)
        .await
        .unwrap()
        .expect("the link");
    assert!(
        forget_patron_link(store, "alpha", out.user_id, &out.created_at)
            .await
            .unwrap()
    );
    let again = record_patron_link(store, &link(patron.id, 10), &card('c'))
        .await
        .unwrap();

    // An active link is not forgotten; signing out drops its token and
    // what crossed.
    store
        .bind_person_link(&patron_person_link("alpha", patron.id), patron.id)
        .await
        .unwrap();
    assert!(matches!(
        forget_patron_link(store, "alpha", patron.id, &again.created_at).await,
        Err(LibraryError::Conflict(_))
    ));
    let out = sign_out_patron_link(store, "alpha", patron.id, &again.created_at)
        .await
        .unwrap()
        .expect("the link");
    assert!(!out.is_active());
    assert!(load_patron_card(store, &out).await.is_err());
    assert!(store
        .person_link(&patron_person_link("alpha", patron.id))
        .await
        .unwrap()
        .is_none());
    // Signing out again stores nothing new.
    let twice = sign_out_patron_link(store, "alpha", patron.id, &again.created_at)
        .await
        .unwrap()
        .expect("the link");
    assert_eq!(twice.updated_at, out.updated_at);
    assert_eq!(finish_signed_out_patron_links(store).await.unwrap(), 0);
    // A clean-up that stopped half way (a token and what crossed left
    // behind) is finished later.
    let leftover = build_sealed_record(
        card('g').expose().as_bytes(),
        secret_kind::PATRON_CARD,
        "alpha",
        secret_account_type::USER,
        &patron.id.to_string(),
        PATRON_CARD_NAME,
    )
    .unwrap();
    crate::secrets::upsert_secret(store.db(), &leftover)
        .await
        .unwrap();
    store
        .bind_person_link(&patron_person_link("alpha", patron.id), patron.id)
        .await
        .unwrap();
    assert_eq!(finish_signed_out_patron_links(store).await.unwrap(), 1);
    assert!(get_secret(
        store.db(),
        secret_kind::PATRON_CARD,
        Some("alpha"),
        secret_account_type::USER,
        Some(&patron.id.to_string()),
        PATRON_CARD_NAME,
    )
    .await
    .unwrap()
    .is_none());
    assert!(store
        .person_link(&patron_person_link("alpha", patron.id))
        .await
        .unwrap()
        .is_none());
    assert_eq!(finish_signed_out_patron_links(store).await.unwrap(), 0);
    assert!(
        forget_patron_link(store, "alpha", patron.id, &again.created_at)
            .await
            .unwrap()
    );
    assert!(list_patron_links(store).await.unwrap().is_empty());
    assert!(
        sign_out_patron_link(store, "alpha", patron.id, &again.created_at)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn deleting_a_patron_drops_their_links() {
    under_every_profile!(deleted_patron);
}

async fn deleted_patron(store: &LibraryStore) {
    let owner = store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let patron = store
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    join(store, owner.id).await;
    let held = record_patron_link(store, &link(patron.id, 9), &card('a'))
        .await
        .unwrap();
    store.delete_user(patron.id).await.unwrap();
    assert!(load_patron_link(store, "alpha", patron.id)
        .await
        .unwrap()
        .is_none());
    // The token went with the patron, even read for the old row.
    assert!(load_patron_card(store, &held).await.is_err());
}

#[tokio::test]
async fn racing_links_for_one_patron_keep_one_token_and_its_row() {
    under_every_profile!(racing_links);
}

/// Two callbacks for one patron, each for another library account than
/// the patron's signed-out link: one lands, the other is refused before
/// it clears anything, and the token read back is the one that landed
/// with the row.
async fn racing_links(store: &LibraryStore) {
    let owner = store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let patron = store
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    join(store, owner.id).await;
    let earlier = record_patron_link(store, &link(patron.id, 10), &card('d'))
        .await
        .unwrap();
    sign_out_patron_link(store, "alpha", patron.id, &earlier.created_at)
        .await
        .unwrap();
    let (one, two) = (link(patron.id, 11), link(patron.id, 12));
    let (card_one, card_two) = (card('e'), card('f'));
    let (first, second) = tokio::join!(
        record_patron_link(store, &one, &card_one),
        record_patron_link(store, &two, &card_two),
    );
    let (held, token) = match (first, second) {
        (Ok(held), Err(LibraryError::Conflict(_))) => (held, card('e')),
        (Err(LibraryError::Conflict(_)), Ok(held)) => (held, card('f')),
        other => panic!("expected one link to land: {other:?}"),
    };
    let stored = patron_links_of(store, patron.id).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].remote_user_id, held.remote_user_id);
    assert_eq!(
        load_patron_card(store, &stored[0]).await.unwrap().expose(),
        token.expose()
    );
}

#[tokio::test]
async fn a_held_pass_keeps_links_from_changing_under_it() {
    under_every_profile!(held_pass);
}

/// While a person pass holds patron links, a sign-out waits for it.
async fn held_pass(store: &LibraryStore) {
    let owner = store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let patron = store
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    join(store, owner.id).await;
    let held = record_patron_link(store, &link(patron.id, 9), &card('a'))
        .await
        .unwrap();
    let hold = hold_patron_links().await;
    let sign_out = sign_out_patron_link(store, "alpha", patron.id, &held.created_at);
    tokio::pin!(sign_out);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut sign_out)
            .await
            .is_err(),
        "the sign-out ran while the pass held the links"
    );
    assert!(load_patron_link(store, "alpha", patron.id)
        .await
        .unwrap()
        .expect("the link")
        .is_active());
    drop(hold);
    assert!(sign_out.await.unwrap().is_some());
}

/// A recording step whose caller stops waiting still runs to its end
/// before the next one can start.
#[tokio::test]
async fn a_recording_step_outlives_its_caller() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let done = Arc::new(AtomicBool::new(false));
    let finished = Arc::clone(&done);
    let caller = bookclerk_config::task::spawn(while_recording(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        finished.store(true, Ordering::SeqCst);
        Ok(())
    }));
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    caller.abort();
    let _hold = hold_patron_links().await;
    assert!(
        done.load(Ordering::SeqCst),
        "the lock ended before the step"
    );
}
