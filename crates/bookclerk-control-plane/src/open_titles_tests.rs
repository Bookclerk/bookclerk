//! The body of a free title request, and the account a patron holds free
//! titles through, under every database profile.

use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile};
use crate::{changed_topics, live_revisions};

/// The open store the tests take titles from.
const STORE: &str = "path:file:///plugins/source-librivox";

/// A new member's portal identity id.
async fn identity(store: &LibraryStore, name: &str) -> i64 {
    let user = store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap();
    store
        .ensure_local_portal_identity(user.id, None)
        .await
        .unwrap()
        .id
}

#[test]
fn a_body_names_one_product_of_one_store() {
    assert_eq!(
        parse_take_title(br#"{"store":"librivox","product_id":"47"}"#).unwrap(),
        TakeTitleAsk {
            store: "librivox".into(),
            product_id: "47".into()
        }
    );
    for body in [
        &b"[\"librivox\",\"47\"]"[..],
        b"{}",
        b"{\"store\":\"librivox\"}",
        b"{\"store\":\"Libri Vox\",\"product_id\":\"47\"}",
        b"{\"store\":\"librivox\",\"product_id\":\"\"}",
        b"{\"store\":\"librivox\",\"product_id\":\" 47\"}",
        b"{\"store\":\"librivox\",\"product_id\":47}",
        b"{\"store\":\"librivox\",\"product_id\":\"47\",\"account\":\"x\"}",
        b"{\"store\":\"librivox\",\"product_id\":\"47\",\"product_id\":\"48\"}",
    ] {
        assert!(
            matches!(parse_take_title(body), Err(LibraryError::Invalid(_))),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
}

#[tokio::test]
async fn each_patron_has_one_account_no_scan_reads() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let sam = identity(store, "Sam").await;
        let kim = identity(store, "Kim").await;

        let before = live_revisions(store).await.unwrap();
        let first = open_store_account(store, Some(sam), STORE, "librivox", "us")
            .await
            .unwrap();
        assert!(
            changed_topics(&before, &live_revisions(store).await.unwrap())
                .contains(&LiveTopic::Accounts),
            "{name}"
        );
        assert!(first.starts_with("librivox-"), "{name}: {first}");
        let account = store.get_account(STORE, &first).await.unwrap().unwrap();
        assert!(!account.scan_enabled, "{name}");
        assert_eq!(account.connection_status, "active", "{name}");

        let again = open_store_account(store, Some(sam), STORE, "librivox", "us")
            .await
            .unwrap();
        assert_eq!(again, first, "{name}");
        let theirs = open_store_account(store, Some(kim), STORE, "librivox", "us")
            .await
            .unwrap();
        assert_ne!(theirs, first, "{name}");
        assert_eq!(
            store.list_account_links(sam).await.unwrap().len(),
            1,
            "{name}"
        );

        // Revoked by the operator, it is used again for the next title.
        store.revoke_credentials(STORE, &first).await.unwrap();
        let reused = open_store_account(store, Some(sam), STORE, "librivox", "us")
            .await
            .unwrap();
        assert_eq!(reused, first, "{name}");
        let account = store.get_account(STORE, &first).await.unwrap().unwrap();
        assert_eq!(account.connection_status, "active", "{name}");
        assert!(!account.scan_enabled, "{name}");

        // Disconnected, the account stays with its books; the next title
        // starts another.
        super::super::revoke_account_link(store, sam, STORE, &first)
            .await
            .unwrap();
        let next = open_store_account(store, Some(sam), STORE, "librivox", "us")
            .await
            .unwrap();
        assert_ne!(next, first, "{name}");
    }
}

#[tokio::test]
async fn the_operator_holds_titles_through_an_unlinked_account() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        for _ in 0..2 {
            assert_eq!(
                open_store_account(store, None, STORE, "librivox", "us")
                    .await
                    .unwrap(),
                "librivox-library",
                "{}",
                profile.name()
            );
        }
        let account = store
            .get_account(STORE, "librivox-library")
            .await
            .unwrap()
            .unwrap();
        assert!(!account.scan_enabled);
        store
            .revoke_credentials(STORE, "librivox-library")
            .await
            .unwrap();
        open_store_account(store, None, STORE, "librivox", "us")
            .await
            .unwrap();
        let account = store
            .get_account(STORE, "librivox-library")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(account.connection_status, "active");
    }
}
