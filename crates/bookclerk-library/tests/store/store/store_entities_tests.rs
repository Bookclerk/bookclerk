//! Store ids of held and wished books wait for the fill job, which lists
//! each one, records what the store said and counts its calls.

use bookclerk_resolve as resolve;
use chrono::{Duration, TimeZone as _, Utc};
use sea_orm::EntityTrait;

use super::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
use crate::entities::series_entries;
use crate::test_support::Profile;
use crate::LibraryStore;

/// An empty library under `profile`'s limits.
async fn store_under(profile: Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// A narrated Audible book with store ids for its series and author.
fn book() -> resolve::Listing {
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: "B000000001".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        title: "Leviathan Wakes".into(),
        credits: vec![
            (
                "James S. A. Corey".into(),
                resolve::CreditRole::Author,
                None,
            ),
            ("Jefferson Mays".into(), resolve::CreditRole::Narrator, None),
        ],
        series: vec![("The Expanse".into(), Some("1".into()))],
        store_ids: vec![
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "The Expanse".into(),
                value: "SERIES1".into(),
            },
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Contributor),
                name: "James S. A. Corey".into(),
                value: "AUTHOR1".into(),
            },
        ],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

/// The audible store id `value` of `kind` in the `us` marketplace.
fn key(kind: StoreEntityKindKey, value: &str) -> StoreEntityKey {
    StoreEntityKey {
        kind,
        scheme: "audible".into(),
        marketplace: "us".into(),
        value: value.into(),
    }
}

#[tokio::test]
async fn a_held_books_store_ids_wait_until_listed_then_come_due_again() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store.record_catalog_listing(&book()).await.unwrap();
        let work = series_entries::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .work_id;
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();

        let schemes = store
            .want_store_entities_for_works(std::slice::from_ref(&work), t0)
            .await
            .unwrap();
        assert_eq!(
            schemes.into_iter().collect::<Vec<_>>(),
            ["audible"],
            "{profile:?}"
        );
        let both = [StoreEntityKindKey::Series, StoreEntityKindKey::Contributor];
        let due = store
            .due_store_entities("audible", &both, t0, 10)
            .await
            .unwrap();
        let mut named: Vec<(StoreEntityKey, Option<String>)> =
            due.into_iter().map(|t| (t.key, t.name)).collect();
        named.sort();
        assert_eq!(
            named,
            [
                (
                    key(StoreEntityKindKey::Series, "SERIES1"),
                    Some("The Expanse".into())
                ),
                (
                    key(StoreEntityKindKey::Contributor, "AUTHOR1"),
                    Some("James S. A. Corey".into())
                ),
            ],
            "{profile:?}"
        );
        // A store that lists only series is asked only for series.
        let series_only = store
            .due_store_entities("audible", &[StoreEntityKindKey::Series], t0, 10)
            .await
            .unwrap();
        assert_eq!(series_only.len(), 1, "{profile:?}");
        assert!(store
            .due_store_entities("chirp", &both, t0, 10)
            .await
            .unwrap()
            .is_empty());

        let profile_text = StoreEntityProfile {
            found: true,
            name: Some("The Expanse".into()),
            description: Some("A blurb.".into()),
            image_url: Some("https://img.example/e.jpg".into()),
            page_url: Some("https://www.audible.com/series/SERIES1".into()),
            book_count: Some(9),
        };
        let series = key(StoreEntityKindKey::Series, "SERIES1");
        store
            .record_store_entity_fill(&series, &profile_text, t0)
            .await
            .unwrap();
        assert_eq!(
            store.store_entity_profile(&series).await.unwrap(),
            Some(profile_text.clone()),
            "{profile:?}"
        );
        // An answer without the text and picture keeps the ones it had; an
        // id the store does not find any more loses them.
        let bare = StoreEntityProfile {
            description: None,
            image_url: None,
            book_count: Some(10),
            ..profile_text.clone()
        };
        store
            .record_store_entity_fill(&series, &bare, t0)
            .await
            .unwrap();
        assert_eq!(
            store.store_entity_profile(&series).await.unwrap(),
            Some(StoreEntityProfile {
                book_count: Some(10),
                ..profile_text
            }),
            "{profile:?}"
        );
        store
            .record_store_entity_fill(&series, &StoreEntityProfile::default(), t0)
            .await
            .unwrap();
        assert_eq!(
            store.store_entity_profile(&series).await.unwrap(),
            Some(StoreEntityProfile::default()),
            "{profile:?}"
        );
        // Wanting the work again does not reset a listed row.
        store
            .want_store_entities_for_works(&[work], t0 + Duration::days(1))
            .await
            .unwrap();
        let due = store
            .due_store_entities("audible", &both, t0, 10)
            .await
            .unwrap();
        assert_eq!(
            due.into_iter().map(|t| t.key).collect::<Vec<_>>(),
            [key(StoreEntityKindKey::Contributor, "AUTHOR1")],
            "{profile:?}"
        );
        // Once the listing is older than the cutoff it is due again.
        let later = store
            .due_store_entities("audible", &both, t0 + Duration::seconds(1), 10)
            .await
            .unwrap();
        assert_eq!(later.len(), 2, "{profile:?}");
        assert_eq!(
            store
                .store_entity_profile(&key(StoreEntityKindKey::Contributor, "AUTHOR1"))
                .await
                .unwrap(),
            None,
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn held_and_wished_works_are_read_back() {
    let store = store_under(Profile::FirstParty).await;
    assert_eq!(
        store.held_works_page(None, 10).await.unwrap(),
        (vec![], None)
    );
    assert!(store.wished_works(10).await.unwrap().is_empty());
    assert!(store
        .want_store_entities_for_works(&[], Utc::now())
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn fill_calls_are_counted_per_store_and_day() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        assert_eq!(
            store
                .catalog_fill_calls_on("audible", "2026-12-01")
                .await
                .unwrap(),
            0
        );
        store
            .add_catalog_fill_calls("audible", "2026-12-01", 3)
            .await
            .unwrap();
        store
            .add_catalog_fill_calls("audible", "2026-12-01", 2)
            .await
            .unwrap();
        store
            .add_catalog_fill_calls("chirp", "2026-12-01", 1)
            .await
            .unwrap();
        store
            .add_catalog_fill_calls("audible", "2026-12-01", 0)
            .await
            .unwrap();
        assert_eq!(
            store
                .catalog_fill_calls_on("audible", "2026-12-01")
                .await
                .unwrap(),
            5,
            "{profile:?}"
        );
        // A new day starts from zero and drops the store's older counts.
        store
            .add_catalog_fill_calls("audible", "2026-12-02", 1)
            .await
            .unwrap();
        assert_eq!(
            store
                .catalog_fill_calls_on("audible", "2026-12-01")
                .await
                .unwrap(),
            0,
            "{profile:?}"
        );
        assert_eq!(
            store
                .catalog_fill_calls_on("chirp", "2026-12-01")
                .await
                .unwrap(),
            1,
            "{profile:?}"
        );
    }
}

/// Many store ids wanted together are inserted in chunks within every
/// profile's bind limit, and a failed id moved to the back of the queue
/// lets the ids behind it come first.
#[tokio::test]
async fn many_store_ids_are_wanted_together_and_a_deferred_one_waits() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let authors: Vec<String> = (0..20).map(|n| format!("Author {n:02}")).collect();
        let draft = resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B000000002".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "An Anthology".into(),
            credits: authors
                .iter()
                .map(|name| (name.clone(), resolve::CreditRole::Author, None))
                .collect(),
            store_ids: authors
                .iter()
                .enumerate()
                .map(|(n, name)| resolve::DraftStoreId {
                    kind: Some(resolve::StoreEntityKind::Contributor),
                    name: name.clone(),
                    value: format!("AUTHOR{n:02}"),
                })
                .collect(),
            ..resolve::ListingDraft::default()
        };
        let listing = resolve::Listing::from_draft(&draft).unwrap();
        store.record_catalog_listing(&listing).await.unwrap();
        let works: Vec<String> = crate::entities::works::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(works.len(), 1, "{profile:?}");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        store
            .want_store_entities_for_works(&works, t0)
            .await
            .unwrap();
        let people = [StoreEntityKindKey::Contributor];
        // The keyset reader pages for the minimum profile's one result row
        // per statement.
        let all = store
            .due_store_entities("audible", &people, t0, 50)
            .await
            .unwrap();
        assert_eq!(all.len(), 20, "{profile:?}");

        let first = all[0].key.clone();
        store
            .defer_store_entity(&first, t0 + Duration::seconds(1))
            .await
            .unwrap();
        let next = store
            .due_store_entities("audible", &people, t0, 1)
            .await
            .unwrap();
        assert_ne!(next[0].key, first, "{profile:?}");
        let last = store
            .due_store_entities("audible", &people, t0, 50)
            .await
            .unwrap();
        assert_eq!(last.last().map(|t| &t.key), Some(&first), "{profile:?}");
    }
}

/// Wanting the store ids of more works than one lookup chunk holds reads
/// their credits in statements within every profile's bind limit, keyset
/// cursor included.
#[tokio::test]
async fn the_store_ids_of_many_works_are_wanted_at_once() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for n in 0..40 {
            let name = format!("Writer {n:02}");
            let draft = resolve::ListingDraft {
                plugin_key: "audible".into(),
                marketplace: Some("us".into()),
                product_id: format!("B0000001{n:02}"),
                work_kind: Some(resolve::WorkKind::Book),
                expression_kind: Some(resolve::ExpressionKind::Narration),
                media_kind: Some(resolve::MediaKind::Audio),
                title: format!("Book {n:02}"),
                credits: vec![
                    (name.clone(), resolve::CreditRole::Author, None),
                    (
                        format!("Reader {n:02}"),
                        resolve::CreditRole::Narrator,
                        None,
                    ),
                ],
                store_ids: vec![resolve::DraftStoreId {
                    kind: Some(resolve::StoreEntityKind::Contributor),
                    name,
                    value: format!("WRITER{n:02}"),
                }],
                ..resolve::ListingDraft::default()
            };
            store
                .record_catalog_listing(&resolve::Listing::from_draft(&draft).unwrap())
                .await
                .unwrap();
        }
        // Read in keyset pages: the minimum profile answers one row a time.
        let works: Vec<String> = crate::store::keyset::read_keyset(
            &store,
            crate::entities::works::Entity::find(),
            &[crate::entities::works::Column::Id],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
        assert_eq!(works.len(), 40, "{profile:?}");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        store
            .want_store_entities_for_works(&works, t0)
            .await
            .unwrap();
        let due = store
            .due_store_entities("audible", &[StoreEntityKindKey::Contributor], t0, 100)
            .await
            .unwrap();
        assert_eq!(due.len(), 40, "{profile:?}");
    }
}

/// A store profile wider than the session's cells is cut to fit, so the
/// row (and the due list that reads it) still reads back.
#[tokio::test]
async fn a_long_profile_is_cut_to_the_cell_limit() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store.record_catalog_listing(&book()).await.unwrap();
        let work = series_entries::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .work_id;
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        store
            .want_store_entities_for_works(std::slice::from_ref(&work), t0)
            .await
            .unwrap();
        let wide = "é".repeat(40_000);
        let series = key(StoreEntityKindKey::Series, "SERIES1");
        store
            .record_store_entity_fill(
                &series,
                &StoreEntityProfile {
                    found: true,
                    name: Some("The Expanse".into()),
                    description: Some(wide.clone()),
                    image_url: Some(format!("https://img.example/{wide}")),
                    page_url: Some("https://www.audible.com/series/SERIES1".into()),
                    book_count: Some(9),
                },
                t0,
            )
            .await
            .unwrap();
        let read = store.store_entity_profile(&series).await.unwrap().unwrap();
        let cap = store.db_capabilities().max_cell_bytes;
        let description = read.description.unwrap();
        assert!(wide.starts_with(&description), "{profile:?}");
        if cap > 0 {
            let cap = usize::try_from(cap).unwrap();
            assert!(description.len() <= cap, "{profile:?}");
            // A link too wide for a cell is dropped, never cut.
            let link = format!("https://img.example/{wide}");
            let fits = link.len() <= cap;
            assert_eq!(read.image_url, fits.then_some(link), "{profile:?}");
        }
        // The due list reads the row too, once it is stale.
        let due = store
            .due_store_entities(
                "audible",
                &[StoreEntityKindKey::Series],
                t0 + Duration::seconds(1),
                10,
            )
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
    }
}

/// A listing first recorded without store ids gains them when the store
/// later reports them, though nothing else about it changed.
#[tokio::test]
async fn store_ids_reported_later_are_attached() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let bare = resolve::Listing {
            credits: book()
                .credits
                .into_iter()
                .map(|c| resolve::Credit {
                    store_id: None,
                    ..c
                })
                .collect(),
            series: book()
                .series
                .into_iter()
                .map(|e| resolve::SeriesEntry {
                    store_id: None,
                    ..e
                })
                .collect(),
            ..book()
        };
        store.record_catalog_listing(&bare).await.unwrap();
        let work = series_entries::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .work_id;
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        assert!(store
            .want_store_entities_for_works(std::slice::from_ref(&work), t0)
            .await
            .unwrap()
            .is_empty());

        store.record_catalog_listing(&book()).await.unwrap();
        let schemes = store
            .want_store_entities_for_works(std::slice::from_ref(&work), t0)
            .await
            .unwrap();
        assert_eq!(
            schemes.into_iter().collect::<Vec<_>>(),
            ["audible"],
            "{profile:?}"
        );
        assert_eq!(
            store
                .due_store_entities(
                    "audible",
                    &[StoreEntityKindKey::Series, StoreEntityKindKey::Contributor],
                    t0,
                    10
                )
                .await
                .unwrap()
                .len(),
            2,
            "{profile:?}"
        );
        // Recording it again, settled, still finds nothing to reconcile.
        let listing = book();
        assert!(!store.store_ids_unreconciled(&listing, &work).await.unwrap());
    }
}

/// Holdings added since a time are read a page at a time with their works,
/// and older holdings are left out, under every database profile.
#[tokio::test]
async fn works_held_since_reads_only_new_holdings() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let before = Utc::now() - Duration::seconds(5);
        // A holding is only written for an account the library has.
        store
            .upsert_account("audible", "acct-1", "us", None, true, "store")
            .await
            .unwrap();
        let mut works = Vec::new();
        for n in 1..=3 {
            let listing = resolve::Listing {
                key: resolve::ListingKey {
                    product_id: format!("B00000000{n}"),
                    ..book().key
                },
                title: format!("Book {n}"),
                ..book()
            };
            store
                .record_listing(
                    &listing,
                    &resolve::HoldingDraft {
                        holder: resolve::Holder::Account("acct-1".into()),
                        entitlement: resolve::Entitlement::Purchase,
                        access: Some(resolve::HoldingAccess::Available),
                        purchased_at: None,
                    },
                )
                .await
                .unwrap();
        }
        let mut after = None;
        loop {
            let (page, next) = store
                .works_held_since(before, after.as_ref(), 1)
                .await
                .unwrap();
            works.extend(page);
            match next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        works.sort();
        works.dedup();
        assert_eq!(works.len(), 3, "{profile:?}");
        let later = Utc::now() + Duration::seconds(5);
        assert_eq!(
            store.works_held_since(later, None, 10).await.unwrap(),
            (vec![], None),
            "{profile:?}"
        );
    }
}

/// The pool id of the audible listing `product_id`.
async fn listing_id(store: &LibraryStore, product_id: &str) -> String {
    use sea_orm::{ColumnTrait as _, QueryFilter as _};
    crate::entities::store_listings::Entity::find()
        .filter(crate::entities::store_listings::Column::ProductId.eq(product_id))
        .one(store.db())
        .await
        .unwrap()
        .expect("listing in the pool")
        .id
}

/// A held listing waits for its related list; the list is stored in the
/// store's order, replaced by the next read, read back only while fresh,
/// and pruned with the listings it names, under every database profile.
#[tokio::test]
async fn a_held_listings_related_list_is_stored_and_replaced() {
    use super::RelationKind;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .upsert_account("audible", "acct-1", "us", None, true, "store")
            .await
            .unwrap();
        store
            .record_listing(
                &book(),
                &resolve::HoldingDraft {
                    holder: resolve::Holder::Account("acct-1".into()),
                    entitlement: resolve::Entitlement::Purchase,
                    access: Some(resolve::HoldingAccess::Available),
                    purchased_at: None,
                },
            )
            .await
            .unwrap();
        for n in 2..=4 {
            let other = resolve::Listing {
                key: resolve::ListingKey {
                    product_id: format!("B00000000{n}"),
                    ..book().key
                },
                title: format!("Related {n}"),
                ..book()
            };
            store.record_catalog_listing(&other).await.unwrap();
        }
        let held = listing_id(&store, "B000000001").await;
        let work = store
            .works_of_listings(std::slice::from_ref(&held))
            .await
            .unwrap()
            .into_iter()
            .next()
            .expect("the held listing's work");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        store
            .want_store_entities_for_works(std::slice::from_ref(&work), t0)
            .await
            .unwrap();
        let due = store
            .due_store_entities("audible", &[StoreEntityKindKey::Related], t0, 10)
            .await
            .unwrap();
        // Only the held listing has a related row; the catalog ones do not.
        assert_eq!(due.len(), 1, "{profile:?}");
        assert_eq!(due[0].key, key(StoreEntityKindKey::Related, "B000000001"));
        assert_eq!(due[0].listing_id.as_deref(), Some(held.as_str()));
        assert_eq!(due[0].name.as_deref(), Some("Leviathan Wakes"));

        // A related row whose listing no one holds or wishes for (its wish
        // closed) comes back without a listing, and can be dropped.
        let unwanted = key(StoreEntityKindKey::Related, "B000000002");
        store
            .record_store_entity_fill(
                &unwanted,
                &StoreEntityProfile::default(),
                t0 - Duration::days(60),
            )
            .await
            .unwrap();
        let due = store
            .due_store_entities("audible", &[StoreEntityKindKey::Related], t0, 10)
            .await
            .unwrap();
        let stale = due
            .iter()
            .find(|t| t.key == unwanted)
            .expect("the unwanted row is due");
        assert!(stale.listing_id.is_none(), "{profile:?}");
        store.forget_store_entity(&unwanted).await.unwrap();
        let due = store
            .due_store_entities("audible", &[StoreEntityKindKey::Related], t0, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");

        let two = listing_id(&store, "B000000002").await;
        let three = listing_id(&store, "B000000003").await;
        let four = listing_id(&store, "B000000004").await;
        // The listing itself and repeats are skipped.
        store
            .record_listing_relations(
                &held,
                RelationKind::Related,
                &[three.clone(), held.clone(), two.clone(), three.clone()],
                t0,
            )
            .await
            .unwrap();
        let read = store
            .listing_relations_from(std::slice::from_ref(&held), RelationKind::Related, t0)
            .await
            .unwrap();
        assert_eq!(
            read.get(&held),
            Some(&vec![three.clone(), two.clone()]),
            "{profile:?}"
        );
        assert!(store
            .listing_relations_from(
                std::slice::from_ref(&held),
                RelationKind::Related,
                t0 + Duration::seconds(1)
            )
            .await
            .unwrap()
            .is_empty());
        store
            .record_listing_relations(
                &held,
                RelationKind::Related,
                std::slice::from_ref(&four),
                t0,
            )
            .await
            .unwrap();
        let read = store
            .listing_relations_from(std::slice::from_ref(&held), RelationKind::Related, t0)
            .await
            .unwrap();
        assert_eq!(read.get(&held), Some(&vec![four]), "{profile:?}");
        // Pruning every unreferenced listing takes the relation with it.
        assert!(store.prune_catalog_listings_over(0).await.unwrap() >= 1);
        assert!(store
            .listing_relations_from(std::slice::from_ref(&held), RelationKind::Related, t0)
            .await
            .unwrap()
            .is_empty());
    }
}

/// A wish names the listings it wants in its sources: one that belongs to
/// another work than the wish's own still gets its related row, under every
/// database profile.
#[tokio::test]
async fn a_wished_listing_of_another_work_waits_for_its_related_list() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        // A pooled listing no wish resolves to: its own work.
        let other = resolve::Listing {
            key: resolve::ListingKey {
                product_id: "B000000009".into(),
                ..book().key
            },
            title: "Unrelated Title".into(),
            ..book()
        };
        store.record_catalog_listing(&other).await.unwrap();
        let named = listing_id(&store, "B000000009").await;
        let wish = store
            .create_title_request(&crate::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "A Wish of Its Own".into(),
                authors: Some("Wren Writer".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        let other_work = store
            .works_of_listings(std::slice::from_ref(&named))
            .await
            .unwrap();
        assert!(!other_work.contains(&wish.work_id), "{profile:?}");
        store
            .upsert_title_request_sources(
                wish.id,
                &[crate::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B000000009".into(),
                    listing_id: Some(named.clone()),
                    ..crate::NewTitleRequestSource::default()
                }],
            )
            .await
            .unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        store
            .want_store_entities_for_works(std::slice::from_ref(&wish.work_id), t0)
            .await
            .unwrap();
        let due = store
            .due_store_entities("audible", &[StoreEntityKindKey::Related], t0, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
        assert_eq!(due[0].key, key(StoreEntityKindKey::Related, "B000000009"));
        assert_eq!(due[0].listing_id.as_deref(), Some(named.as_str()));
    }
}
