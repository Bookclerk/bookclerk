use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::*;
use crate::entities::{accounts, domain_events};
use crate::test_support::{sqlite, Profile};
use crate::{Reporter, HOLDING_ADDED, HOLDING_REMOVED};

/// The plugin every test listing is sold by.
const PLUGIN: &str = "plugin:audible";

/// An audiobook listing of `product`, titled after it.
fn listing(product: &str) -> resolve::Listing {
    resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: PLUGIN.into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        title: format!("Title {product}"),
        identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
        ..resolve::ListingDraft::default()
    })
    .unwrap()
}

/// A purchase held by account `id`.
fn held_by(id: &str) -> resolve::HoldingDraft {
    resolve::HoldingDraft {
        holder: resolve::Holder::Account(id.into()),
        entitlement: resolve::Entitlement::Purchase,
        access: Some(resolve::HoldingAccess::Available),
        purchased_at: None,
    }
}

/// A store under `profile` with account `a1` holding `products`.
async fn library(profile: Profile, products: &[&str]) -> LibraryStore {
    let store = sqlite::memory(profile).await.into_store();
    store
        .upsert_account(PLUGIN, "a1", "us", None, true, "audible")
        .await
        .unwrap();
    for product in products {
        store
            .record_listing(&listing(product), &held_by("a1"))
            .await
            .unwrap();
    }
    store
}

/// `(product id, holder)` of every holding, sorted.
async fn held(store: &LibraryStore) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for h in crate::test_support::uncapped(holdings::Entity::find().all(store.db()))
        .await
        .unwrap()
    {
        let listing = store_listings::Entity::find_by_id(h.listing_id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        out.push((listing.product_id, h.holder));
    }
    out.sort();
    out
}

/// `(event type, holder)` of every holding event, in publish order.
async fn holding_events(store: &LibraryStore) -> Vec<(String, String)> {
    domain_events::Entity::find()
        .filter(domain_events::Column::EventType.is_in([HOLDING_ADDED, HOLDING_REMOVED]))
        .order_by_asc(domain_events::Column::CreatedAt)
        .order_by_asc(domain_events::Column::EventType)
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|e| {
            let payload: serde_json::Value = serde_json::from_str(&e.payload).unwrap();
            (
                e.event_type,
                payload["holder"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Count of events of `event_type`.
async fn count(store: &LibraryStore, event_type: &str) -> usize {
    crate::test_support::uncapped(
        domain_events::Entity::find()
            .filter(domain_events::Column::EventType.eq(event_type))
            .all(store.db()),
    )
    .await
    .unwrap()
    .len()
}

fn ids(products: &[&str]) -> Vec<String> {
    products.iter().map(|p| (*p).to_string()).collect()
}

/// A holding names its account in typed columns, and is never written
/// for an account the library does not have.
#[tokio::test]
async fn a_holding_carries_its_typed_holder_and_needs_its_account() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1"]).await;
        let row = holdings::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.holder, "account:a1");
        assert_eq!(row.holder_kind, "account");
        assert_eq!(row.plugin_key.as_deref(), Some(PLUGIN));
        assert_eq!(row.account_id.as_deref(), Some("a1"));
        assert_eq!(row.node_id, None);

        store
            .record_listing(&listing("B2"), &held_by("ghost"))
            .await
            .unwrap();
        assert_eq!(held(&store).await.len(), 1, "{profile:?}: no ghost holding");
        assert_eq!(count(&store, HOLDING_ADDED).await, 1, "{profile:?}");
    }
}

/// Deleting an account row drops its holdings through the foreign key.
#[tokio::test]
async fn deleting_an_account_cascades_to_its_holdings() {
    let store = library(Profile::FirstParty, &["B1", "B2"]).await;
    accounts::Entity::delete_many()
        .filter(accounts::Column::AccountId.eq("a1"))
        .exec(store.db())
        .await
        .unwrap();
    assert!(held(&store).await.is_empty());
}

/// A branch holding names its node in typed columns, is written only
/// while the node exists, and goes with it.
#[tokio::test]
async fn a_node_holding_needs_its_node() {
    use sea_orm::ConnectionTrait;
    for profile in Profile::ALL {
        let store = library(profile, &[]).await;
        let by_node = resolve::HoldingDraft {
            holder: resolve::Holder::Node("n1".into()),
            entitlement: resolve::Entitlement::Purchase,
            access: Some(resolve::HoldingAccess::Available),
            purchased_at: None,
        };
        store
            .record_listing(&listing("B1"), &by_node)
            .await
            .unwrap();
        assert!(held(&store).await.is_empty(), "{profile:?}: no node yet");

        store
            .db()
            .execute_unprepared(
                "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
                     heartbeat_at, software_version, schema_state, compatible) VALUES \
                     ('n1', 'c1', '2026-01-01T00:00:00Z', 'i', '2026-01-01T00:00:00Z', \
                     'v', 's', 1)",
            )
            .await
            .unwrap();
        store
            .record_listing(&listing("B1"), &by_node)
            .await
            .unwrap();
        assert!(
            held(&store).await.is_empty(),
            "{profile:?}: a node that does not share holds nothing"
        );
        store
            .db()
            .execute_unprepared("UPDATE nodes SET share_books = 1 WHERE node_id = 'n1'")
            .await
            .unwrap();
        store
            .db()
            .execute_unprepared(
                "INSERT INTO node_credentials (node_id, sign_public_key, box_public_key, \
                     link_id, enrolled_at, revoked_at) VALUES ('n1', x'00', x'00', 'l1', \
                     '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z')",
            )
            .await
            .unwrap();
        store
            .record_listing(&listing("B1"), &by_node)
            .await
            .unwrap();
        assert!(
            held(&store).await.is_empty(),
            "{profile:?}: a revoked node holds nothing"
        );
        store
            .db()
            .execute_unprepared(
                "UPDATE node_credentials SET revoked_at = NULL WHERE node_id = 'n1'",
            )
            .await
            .unwrap();
        store
            .record_listing(&listing("B1"), &by_node)
            .await
            .unwrap();
        let row = holdings::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.holder, "node:n1", "{profile:?}");
        assert_eq!(row.holder_kind, "node");
        assert_eq!(row.node_id.as_deref(), Some("n1"));
        assert_eq!(row.plugin_key, None);
        assert_eq!(row.account_id, None);

        // A pass that is no longer the node's removes nothing.
        assert_eq!(
            store
                .remove_node_holdings(
                    "n1",
                    NodeHoldingSelection::UnseenBy {
                        pass: "p1",
                        fence: 0
                    }
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(count(&store, HOLDING_REMOVED).await, 0, "{profile:?}");
        store
            .db()
            .execute_unprepared(
                "UPDATE nodes SET catalog_pass_started_at = 'p1' WHERE node_id = 'n1'",
            )
            .await
            .unwrap();
        // Under a catalog fence that is no longer the node's, nothing.
        store
            .remove_node_holdings(
                "n1",
                NodeHoldingSelection::UnseenBy {
                    pass: "p1",
                    fence: 1,
                },
            )
            .await
            .unwrap();
        assert_eq!(count(&store, HOLDING_REMOVED).await, 0, "{profile:?}");
        // A node holding goes with its own event naming no account.
        assert_eq!(
            store
                .remove_node_holdings(
                    "n1",
                    NodeHoldingSelection::UnseenBy {
                        pass: "p1",
                        fence: 0
                    }
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(count(&store, HOLDING_REMOVED).await, 1, "{profile:?}");
        store
            .record_listing(&listing("B1"), &by_node)
            .await
            .unwrap();
        store
            .db()
            .execute_unprepared("UPDATE holdings SET seen_pass = 'p2'")
            .await
            .unwrap();
        store
            .db()
            .execute_unprepared(
                "UPDATE nodes SET catalog_pass_started_at = 'p2' WHERE node_id = 'n1'",
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .remove_node_holdings(
                    "n1",
                    NodeHoldingSelection::UnseenBy {
                        pass: "p2",
                        fence: 0
                    }
                )
                .await
                .unwrap(),
            0,
            "{profile:?}: a holding the pass named stays"
        );

        store
            .db()
            .execute_unprepared("DELETE FROM nodes WHERE node_id = 'n1'")
            .await
            .unwrap();
        assert!(held(&store).await.is_empty(), "{profile:?}: cascades");
    }
}

/// A delta page's removed ids drop exactly those holdings, each with
/// one `holding_removed`; a second removal publishes nothing.
#[tokio::test]
async fn removed_products_lose_their_holdings_once() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2", "B3"]).await;
        // A guest's padded spelling meets the stored listing.
        let gone = ids(&[" B2 ", "B3", "B3", "never-held"]);
        let n = store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::Products(&gone))
            .await
            .unwrap();
        assert_eq!(n, 2, "{profile:?}");
        assert_eq!(
            held(&store).await,
            [("B1".to_string(), "account:a1".to_string())]
        );
        assert_eq!(count(&store, HOLDING_REMOVED).await, 2, "{profile:?}");
        store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::Products(&gone))
            .await
            .unwrap();
        assert_eq!(count(&store, HOLDING_REMOVED).await, 2, "{profile:?}");
    }
}

/// A complete full pass removes the holdings it did not stamp, and
/// leaves those it did, including one stamped by a later pass.
#[tokio::test]
async fn a_full_pass_removes_what_it_did_not_list() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2", "B3", "B4"]).await;
        store
            .mark_holdings_seen(
                PLUGIN,
                "a1",
                "pass-1",
                &ids(&[" B1", "B3 "]),
                Reporter::Library,
            )
            .await
            .unwrap();
        // A concurrent pass listed B4 after this pass read it.
        store
            .mark_holdings_seen(PLUGIN, "a1", "pass-2", &ids(&["B4"]), Reporter::Library)
            .await
            .unwrap();
        let n = store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::UnseenBy("pass-1"))
            .await
            .unwrap();
        assert_eq!(n, 2, "{profile:?}: B2 and B4 read as unseen");
        assert_eq!(
            held(&store)
                .await
                .into_iter()
                .map(|(p, _)| p)
                .collect::<Vec<_>>(),
            ["B1", "B3"],
            "{profile:?}"
        );
        assert_eq!(count(&store, HOLDING_REMOVED).await, 2, "{profile:?}");
    }
}

/// The guard re-checks the pass: a holding stamped between the read
/// and the delete stays, and publishes nothing.
#[tokio::test]
async fn a_holding_stamped_after_the_read_is_kept() {
    let store = library(Profile::FirstParty, &["B1"]).await;
    let row = holdings::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    store
        .mark_holdings_seen(PLUGIN, "a1", "pass-1", &ids(&["B1"]), Reporter::Library)
        .await
        .unwrap();
    let doomed = [Doomed {
        id: row.id,
        listing_id: row.listing_id,
        holder: row.holder,
        account_id: "a1".into(),
        source: PLUGIN.into(),
        ids: crate::store::listing_ids::ListingIds::default(),
    }];
    store
        .delete_holdings(
            Scope::Account {
                plugin_key: PLUGIN,
                account_id: "a1",
            },
            &doomed,
            DeleteGuard::UnseenBy("pass-1"),
        )
        .await
        .unwrap();
    assert_eq!(held(&store).await.len(), 1);
    assert_eq!(count(&store, HOLDING_REMOVED).await, 0);
}

/// Many holdings are removed in keyset pages and size-limited batches.
#[tokio::test]
async fn a_large_removal_pages_through_every_holding() {
    let products: Vec<String> = (0..30).map(|i| format!("P{i:02}")).collect();
    let refs: Vec<&str> = products.iter().map(String::as_str).collect();
    for profile in Profile::ALL {
        let store = library(profile, &refs).await;
        let n = store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::All)
            .await
            .unwrap();
        assert_eq!(n, 30, "{profile:?}");
        assert!(held(&store).await.is_empty(), "{profile:?}");
        assert_eq!(count(&store, HOLDING_REMOVED).await, 30, "{profile:?}");
    }
}

/// Stamping and removing by long product ids (UUIDs) sends only
/// statements the backend admits: the chunks narrow whenever a
/// bind-count-wide chunk of UUIDs would pass `maxPayloadBytes`.
#[tokio::test]
async fn long_product_ids_fit_the_payload_cap_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2", "B3"]).await;
        let mut listed: Vec<String> = (0..300).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        listed.push("B1".into());
        listed.push("B3".into());
        store
            .mark_holdings_seen(PLUGIN, "a1", "pass-1", &listed, Reporter::Library)
            .await
            .unwrap();
        store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::UnseenBy("pass-1"))
            .await
            .unwrap();
        assert_eq!(
            held(&store).await,
            [
                ("B1".to_string(), "account:a1".to_string()),
                ("B3".to_string(), "account:a1".to_string())
            ],
            "{profile:?}: B2 went, the stamped ones stayed"
        );

        let mut gone: Vec<String> = (0..300).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        gone.push("B3".into());
        let n = store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::Products(&gone))
            .await
            .unwrap();
        assert_eq!(n, 1, "{profile:?}");
        assert_eq!(held(&store).await.len(), 1, "{profile:?}");
    }
}

/// A title removed and held again publishes `holding_added` again.
#[tokio::test]
async fn a_holding_held_again_announces_itself_again() {
    let store = library(Profile::FirstParty, &["B1"]).await;
    store
        .remove_account_holdings(PLUGIN, "a1", HoldingSelection::All)
        .await
        .unwrap();
    store
        .record_listing(&listing("B1"), &held_by("a1"))
        .await
        .unwrap();
    assert_eq!(
        holding_events(&store).await,
        [
            (HOLDING_ADDED.to_string(), "account:a1".to_string()),
            (HOLDING_REMOVED.to_string(), "account:a1".to_string()),
            (HOLDING_ADDED.to_string(), "account:a1".to_string()),
        ]
    );
}

/// Revoking an account removes its holdings and its sync token, so the
/// next pass is full and adds them back.
#[tokio::test]
async fn revoking_an_account_removes_its_holdings_and_token() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2"]).await;
        store
            .finish_scan_pass(PLUGIN, "a1", "tok", true)
            .await
            .unwrap();
        store.revoke_credentials(PLUGIN, "a1").await.unwrap();
        assert!(held(&store).await.is_empty(), "{profile:?}");
        assert_eq!(count(&store, HOLDING_REMOVED).await, 2, "{profile:?}");
        let state = store.scan_state(PLUGIN, "a1").await.unwrap().unwrap();
        assert_eq!(state.sync_token, "", "{profile:?}");

        // A page still in flight when the account was revoked adds
        // nothing back; reconnecting lets the next scan hold it again.
        store
            .record_listing(&listing("B1"), &held_by("a1"))
            .await
            .unwrap();
        assert!(held(&store).await.is_empty(), "{profile:?}: revoked");
        store.mark_connection_active(PLUGIN, "a1").await.unwrap();
        store
            .record_listing(&listing("B1"), &held_by("a1"))
            .await
            .unwrap();
        assert_eq!(held(&store).await.len(), 1, "{profile:?}: reconnected");
    }
}

/// Metadata from elsewhere updates a title without holding it again.
#[tokio::test]
async fn a_metadata_update_does_not_hold_a_removed_title() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1"]).await;
        store
            .remove_account_holdings(PLUGIN, "a1", HoldingSelection::All)
            .await
            .unwrap();
        let mut book = crate::NewBook::minimal("B1", "a1", "us", "Title B1");
        book.plugin_key = PLUGIN.into();
        store
            .update_book_metadata(&book, crate::Reporter::Library)
            .await
            .unwrap();
        assert!(held(&store).await.is_empty(), "{profile:?}");
        store.upsert_book(&book).await.unwrap();
        assert_eq!(held(&store).await.len(), 1, "{profile:?}: upsert holds it");
    }
}

/// A remap moves holdings to the new id with an event pair each, and a
/// holding the new id already has is kept rather than duplicated.
#[tokio::test]
async fn remapping_an_account_moves_its_holdings() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2"]).await;
        store
            .upsert_account(PLUGIN, "a2", "us", None, true, "audible")
            .await
            .unwrap();
        store
            .record_listing(&listing("B2"), &held_by("a2"))
            .await
            .unwrap();
        store.remap_account_id(PLUGIN, "a1", "a2").await.unwrap();
        assert_eq!(
            held(&store).await,
            [
                ("B1".to_string(), "account:a2".to_string()),
                ("B2".to_string(), "account:a2".to_string()),
            ],
            "{profile:?}"
        );
        let moved = crate::test_support::uncapped(
            holdings::Entity::find()
                .filter(holdings::Column::AccountId.eq("a2"))
                .all(store.db()),
        )
        .await
        .unwrap();
        assert!(moved.iter().all(|h| h.account_id.as_deref() == Some("a2")));
        // B1 and B2 each leave a1; only B1 is new for a2.
        assert_eq!(count(&store, HOLDING_REMOVED).await, 2, "{profile:?}");
        assert_eq!(
            count(&store, HOLDING_ADDED).await,
            4,
            "{profile:?}: a1's two, a2's B2, and B1 moved"
        );
    }
}

/// Stamping reaches only the account's own holdings.
#[tokio::test]
async fn stamping_is_scoped_to_the_account() {
    let store = library(Profile::FirstParty, &["B1"]).await;
    store
        .upsert_account(PLUGIN, "a2", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .record_listing(&listing("B1"), &held_by("a2"))
        .await
        .unwrap();
    store
        .mark_holdings_seen(PLUGIN, "a1", "pass-1", &ids(&["B1"]), Reporter::Library)
        .await
        .unwrap();
    let rows = holdings::Entity::find()
        .order_by_asc(holdings::Column::Holder)
        .all(store.db())
        .await
        .unwrap();
    let seen: Vec<_> = rows.iter().map(|h| h.seen_pass.as_deref()).collect();
    assert_eq!(seen, [Some("pass-1"), None]);
}

/// A plugin cannot look up the library's own row ids, so a holding event
/// also names the store's product id and the edition's ASIN.
#[tokio::test]
async fn holding_events_name_the_book_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile, &["B1"]).await;
        store.revoke_credentials(PLUGIN, "a1").await.unwrap();
        for event_type in [HOLDING_ADDED, HOLDING_REMOVED] {
            let event = domain_events::Entity::find()
                .filter(domain_events::Column::EventType.eq(event_type))
                .one(store.db())
                .await
                .unwrap()
                .unwrap_or_else(|| panic!("{profile:?}: a {event_type}"));
            let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
            assert_eq!(payload["productId"], "B1", "{profile:?} {event_type}");
            assert_eq!(payload["marketplace"], "us", "{profile:?} {event_type}");
            assert_eq!(payload["asin"], "B1", "{profile:?} {event_type}");
            assert!(payload["editionId"].is_string(), "{profile:?} {event_type}");
        }
    }
}

/// An account is read whole again only while it belongs to a patron with a
/// reading limit and holds a title the library never listed itself.
#[tokio::test]
async fn a_limited_patrons_unconfirmed_titles_ask_for_a_full_scan() {
    use crate::config_documents::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    for profile in Profile::ALL {
        let store = library(profile, &["B1", "B2"]).await;
        let needs = || store.account_needs_full_scan(PLUGIN, "a1");
        assert!(!needs().await.unwrap(), "{profile:?}: nobody's account");
        let user = store
            .create_user(crate::UserRole::Member, Some("Patron"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, None)
            .await
            .unwrap();
        store
            .link_account(identity.id, PLUGIN, "a1", "test")
            .await
            .unwrap();
        assert!(!needs().await.unwrap(), "{profile:?}: no limit");
        let limit = PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Genre,
                value: "Horror".into(),
                effect: RuleEffect::Exclude,
            }],
            explicit: Default::default(),
        };
        set_patron_scope(&store, user.id, Some(limit))
            .await
            .unwrap();
        assert!(needs().await.unwrap(), "{profile:?}: limited");
        store
            .mark_holdings_seen(PLUGIN, "a1", "p1", &ids(&["B1"]), Reporter::Library)
            .await
            .unwrap();
        assert!(needs().await.unwrap(), "{profile:?}: B2 is left");
        store
            .mark_holdings_seen(PLUGIN, "a1", "p1", &ids(&["B2"]), Reporter::Library)
            .await
            .unwrap();
        assert!(!needs().await.unwrap(), "{profile:?}: all listed");
    }
}
