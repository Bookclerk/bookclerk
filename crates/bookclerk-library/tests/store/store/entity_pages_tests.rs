//! The series, person and Library browse reads, under every database
//! profile: pages follow merges, read in series order and find people at
//! every credit level; browse lists count only held works inside a scope.

use std::collections::BTreeSet;

use bookclerk_resolve as resolve;
use chrono::{Duration, TimeZone as _, Utc};
use sea_orm::{ActiveModelTrait as _, ColumnTrait as _, EntityTrait as _, QueryFilter as _, Set};

use super::{BrowseKind, EntityBrowseCursor, PersonRole};
use crate::entities::{credits, editions, entity_merges, expressions};
use crate::store::library_index::{facet_key, WorkFacet};
use crate::store::store_entities::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
use crate::store::{LibraryStore, NewBook};
use crate::test_support::Profile;
use crate::WorkScope;

/// A store over a fresh in-memory library under `profile`.
async fn store_under(profile: Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// Book `n` of The Expanse at Audible US, with the series' and author's
/// store ids and a narrator without one.
fn expanse(product: &str, title: &str, isbn: &str, n: &str) -> resolve::Listing {
    resolve::Listing::from_draft(&expanse_draft(product, title, isbn, n)).unwrap()
}

/// The draft [`expanse`] makes its listing of.
fn expanse_draft(product: &str, title: &str, isbn: &str, n: &str) -> resolve::ListingDraft {
    resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: title.into(),
        identifiers: vec![(resolve::IdentifierScheme::Isbn, isbn.into(), None)],
        credits: vec![
            (
                "James S. A. Corey".into(),
                resolve::CreditRole::Author,
                None,
            ),
            ("Jefferson Mays".into(), resolve::CreditRole::Narrator, None),
        ],
        series: vec![("The Expanse".into(), Some(n.into()))],
        store_ids: vec![
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "The Expanse".into(),
                value: "SER-EXP".into(),
            },
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Contributor),
                name: "James S. A. Corey".into(),
                value: "AU-COREY".into(),
            },
        ],
        ..resolve::ListingDraft::default()
    }
}

/// The ids of the series rows, sorted.
async fn series_ids(store: &LibraryStore) -> Vec<String> {
    use sea_orm::{EntityTrait as _, QueryOrder as _};
    crate::entities::series::Entity::find()
        .order_by_asc(crate::entities::series::Column::Id)
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect()
}

/// The Audible US store id of `kind` with `value`.
fn key(kind: StoreEntityKindKey, value: &str) -> StoreEntityKey {
    StoreEntityKey {
        kind,
        scheme: "audible".into(),
        marketplace: "us".into(),
        value: value.into(),
    }
}

#[tokio::test]
async fn a_series_page_reads_its_books_in_order_and_follows_a_merge() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        // Recorded out of order: the series position orders the page.
        for listing in [
            expanse("B2", "Caliban's War", "9781478951728", "2"),
            expanse("B1", "Leviathan Wakes", "9781478951711", "1"),
        ] {
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let series = store
            .library_entities_page(BrowseKind::Series, None, 10, None, None)
            .await
            .unwrap();
        assert!(series.rows.is_empty(), "nothing is held: {profile:?}");

        let people = store
            .people_of_works(&[], PersonRole::Author)
            .await
            .unwrap();
        assert!(people.is_empty());
        let all_series = series_ids(&store).await;
        assert_eq!(all_series.len(), 1, "{profile:?}");
        let id = all_series[0].clone();

        let page = store.series_page_rows(&id).await.unwrap().unwrap();
        assert_eq!(page.series.name, "The Expanse");
        let positions: Vec<_> = page
            .entries
            .iter()
            .map(|e| e.place_in(None).position)
            .collect();
        assert_eq!(
            positions,
            [Some("1".to_string()), Some("2".to_string())],
            "{profile:?}"
        );
        assert_eq!(
            page.store.keys,
            [key(StoreEntityKindKey::Series, "SER-EXP")]
        );
        assert_eq!(page.store.profile, None);
        assert_eq!(page.store.oldest_fill, None);

        // A link to a merged-away id reads the survivor's page.
        entity_merges::ActiveModel {
            id: Set("m1".into()),
            kind: Set("series".into()),
            loser_id: Set("gone".into()),
            survivor_id: Set(id.clone()),
            merged_at: Set(Utc::now().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();
        assert_eq!(
            store.resolve_series("gone").await.unwrap().map(|s| s.id),
            Some(id.clone()),
            "{profile:?}"
        );
        assert!(store.series_page_rows("nope").await.unwrap().is_none());
        assert!(store.resolve_contributor("nope").await.unwrap().is_none());

        // Each work's pool listings, and the series and people of the list.
        let works: Vec<String> = page.entries.iter().map(|e| e.work_id.clone()).collect();
        let pool = store.pool_listings_of_works(&works).await.unwrap();
        assert_eq!(pool.len(), 2, "{profile:?}");
        assert!(pool.values().all(|ids| ids.len() == 1));
        let groups = store.series_of_works(&works, None).await.unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].entity.id, id);
        assert_eq!(groups[0].work_ids.len(), 2);
        let authors = store
            .people_of_works(&works, PersonRole::Author)
            .await
            .unwrap();
        assert_eq!(authors.len(), 1, "one author through the store id");
        assert_eq!(authors[0].work_ids.len(), 2);
        // The narrator has no store id: one person per work.
        let narrators = store
            .people_of_works(&works, PersonRole::Narrator)
            .await
            .unwrap();
        assert_eq!(narrators.len(), 2, "{profile:?}");
        assert!(store
            .wished_among(&works, None, None)
            .await
            .unwrap()
            .is_empty());

        // The author's page lists both works; a narrator's lists theirs.
        let author = store
            .person_page_rows(&authors[0].entity.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(author.work_ids().len(), 2, "{profile:?}");
        let wrote = BTreeSet::from([PersonRole::Author]);
        assert!(author.works.values().all(|roles| *roles == wrote));
        assert_eq!(crate::main_role(author.works.values()), PersonRole::Author);
        assert_eq!(
            author.store.keys,
            [key(StoreEntityKindKey::Contributor, "AU-COREY")]
        );
        let narrator = store
            .person_page_rows(&narrators[0].entity.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(narrator.work_ids().len(), 1, "{profile:?}");
        let read = BTreeSet::from([PersonRole::Narrator]);
        assert!(narrator.works.values().all(|roles| *roles == read));
        assert_eq!(
            crate::main_role(narrator.works.values()),
            PersonRole::Narrator
        );
    }
}

/// Both roles somebody has on one record are read, also where a page of the
/// read ends between them.
#[tokio::test]
async fn a_person_keeps_every_role_on_one_work() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for listing in [
            expanse("B2", "Caliban's War", "9781478951728", "2"),
            expanse("B1", "Leviathan Wakes", "9781478951711", "1"),
        ] {
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let wrote = credits::Entity::find()
            .filter(credits::Column::Role.eq("author"))
            .all(store.db())
            .await
            .unwrap();
        assert!(!wrote.is_empty(), "{profile:?}");
        for credit in &wrote {
            let mut read: credits::ActiveModel = credit.clone().into();
            read.role = Set("narrator".into());
            credits::Entity::insert(read)
                .exec(store.db())
                .await
                .unwrap();
        }
        let person = store
            .person_page_rows(&wrote[0].contributor_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(person.works.len(), 2, "{profile:?}");
        let both = BTreeSet::from(PersonRole::ALL);
        assert!(
            person.works.values().all(|roles| *roles == both),
            "{profile:?}: {:?}",
            person.works
        );
    }
}

#[tokio::test]
async fn the_works_of_many_are_read_at_once_as_each_page_reads_them() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for listing in [
            expanse("B2", "Caliban's War", "9781478951728", "2"),
            expanse("B1", "Leviathan Wakes", "9781478951711", "1"),
        ] {
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let id = series_ids(&store).await[0].clone();
        let page = store.series_page_rows(&id).await.unwrap().unwrap();
        let works: Vec<String> = page.entries.into_iter().map(|e| e.work_id).collect();
        let of_series = store
            .works_of_series(&[id.clone(), "nope".into()])
            .await
            .unwrap();
        assert_eq!(of_series.len(), 1, "{profile:?}");
        assert_eq!(of_series[&id], works, "in reading order: {profile:?}");

        // A person credited on the recording alone is found through it.
        let author = store
            .people_of_works(&works, PersonRole::Author)
            .await
            .unwrap()
            .remove(0)
            .entity
            .id;
        let narrator = store
            .people_of_works(&works[..1], PersonRole::Narrator)
            .await
            .unwrap()
            .remove(0)
            .entity
            .id;
        let mut sorted = works.clone();
        sorted.sort();
        let people = [author.clone(), narrator.clone()];
        let written = store
            .works_of_people(&people, PersonRole::Author)
            .await
            .unwrap();
        assert_eq!(written.len(), 1, "{profile:?}");
        assert_eq!(written[&author], sorted, "{profile:?}");
        let read = store
            .works_of_people(&people, PersonRole::Narrator)
            .await
            .unwrap();
        assert_eq!(read.len(), 1, "{profile:?}");
        assert_eq!(read[&narrator], works[..1], "{profile:?}");

        // Each listing's work, and none for one the pool does not hold.
        let pool = store.pool_listings_of_works(&works).await.unwrap();
        let listings: Vec<String> = pool
            .values()
            .flatten()
            .cloned()
            .chain(["gone".into()])
            .collect();
        let of_listings = store.work_by_listing(&listings).await.unwrap();
        assert_eq!(of_listings.len(), 2, "{profile:?}");
        for (work, ids) in &pool {
            assert_eq!(&of_listings[&ids[0]], work, "{profile:?}");
        }

        // No picture until a store gives one.
        assert!(store.person_pictures(&people).await.unwrap().is_empty());
        let pictured = StoreEntityProfile {
            found: true,
            name: Some("James S. A. Corey".into()),
            description: None,
            image_url: Some("https://img.example/corey.jpg".into()),
            page_url: None,
            book_count: None,
        };
        store
            .record_store_entity_fill(
                &key(StoreEntityKindKey::Contributor, "AU-COREY"),
                &pictured,
                Utc::now(),
            )
            .await
            .unwrap();
        let images = store.person_pictures(&people).await.unwrap();
        assert_eq!(images.len(), 1, "{profile:?}");
        assert_eq!(images[&author], "https://img.example/corey.jpg");
    }
}

#[tokio::test]
async fn a_page_wants_missing_or_stale_store_text_listed_again() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "9781478951711", "1"))
            .await
            .unwrap();
        let series = key(StoreEntityKindKey::Series, "SER-EXP");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();

        // Never listed: due at its store.
        let due = store
            .refresh_store_entities(std::slice::from_ref(&series), t0, t0)
            .await
            .unwrap();
        assert_eq!(due.into_iter().collect::<Vec<_>>(), ["audible"]);

        let listed = StoreEntityProfile {
            found: true,
            name: Some("The Expanse".into()),
            description: Some("A blurb.".into()),
            image_url: None,
            page_url: None,
            book_count: Some(9),
        };
        store
            .record_store_entity_fill(&series, &listed, t0)
            .await
            .unwrap();
        let id = series_ids(&store).await[0].clone();
        let page = store.series_page_rows(&id).await.unwrap().unwrap();
        assert_eq!(page.store.profile, Some(listed.clone()), "{profile:?}");
        assert_eq!(page.store.oldest_fill, Some(t0));

        // Fresh: nothing due, the text stays.
        let due = store
            .refresh_store_entities(
                std::slice::from_ref(&series),
                t0 + Duration::days(1),
                t0 - Duration::days(6),
            )
            .await
            .unwrap();
        assert!(due.is_empty(), "{profile:?}");
        assert!(store
            .series_page_rows(&id)
            .await
            .unwrap()
            .unwrap()
            .store
            .profile
            .is_some());

        // Stale: due again, and the old text stays until a fill replaces it.
        let due = store
            .refresh_store_entities(
                std::slice::from_ref(&series),
                t0 + Duration::days(8),
                t0 + Duration::days(1),
            )
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
        let page = store.series_page_rows(&id).await.unwrap().unwrap();
        assert_eq!(page.store.profile, Some(listed.clone()), "{profile:?}");
        assert_eq!(
            store.store_entity_profile(&series).await.unwrap(),
            Some(listed.clone())
        );

        // Wanted, the fill lists it although it is not a month old, and
        // opening the page again meanwhile keeps its place in the queue.
        let fill_due = || async {
            store
                .due_store_entities("audible", &[StoreEntityKindKey::Series], t0, 10)
                .await
                .unwrap()
                .len()
        };
        let wanted_at = || async {
            crate::entities::store_entities::Entity::find()
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .wanted_at
        };
        assert_eq!(fill_due().await, 1, "{profile:?}");
        let queued = wanted_at().await;
        let due = store
            .refresh_store_entities(
                std::slice::from_ref(&series),
                t0 + Duration::days(9),
                t0 + Duration::days(2),
            )
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
        assert_eq!(wanted_at().await, queued, "{profile:?}");

        // A fill that fails leaves it due with its text; one that lists it
        // ends the wait.
        store
            .defer_store_entity(&series, t0 + Duration::days(9))
            .await
            .unwrap();
        assert_eq!(fill_due().await, 1, "{profile:?}");
        assert!(store.store_entity_profile(&series).await.unwrap().is_some());
        store
            .record_store_entity_fill(&series, &listed, t0 + Duration::days(10))
            .await
            .unwrap();
        assert_eq!(fill_due().await, 0, "{profile:?}");
    }
}

/// Scans `title` (product `asin`) onto `acct-1` by `author`, in `series`
/// (name, Audible series ASIN, position) when given; returns the work id.
async fn scan(
    store: &LibraryStore,
    asin: &str,
    title: &str,
    author: &str,
    narrator: &str,
    series: Option<(&str, &str, &str)>,
) -> String {
    let mut book = NewBook::minimal(asin, "acct-1", "us", title);
    book.authors = Some(author.into());
    book.narrators = Some(narrator.into());
    if let Some((name, series_asin, position)) = series {
        book.series = Some(name.into());
        book.series_asin = Some(series_asin.into());
        book.series_index = Some(position.into());
    }
    let saved = store.upsert_book(&book).await.unwrap();
    store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a scanned title has a work")
}

#[tokio::test]
async fn browse_lists_count_held_works_inside_the_scope_and_page_by_name() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let dune = Some(("Dune", "SDUNE", "1"));
        let messiah = Some(("Dune", "SDUNE", "2"));
        let ids = vec![
            scan(&store, "B101", "Dune", "Frank Herbert", "Scott Brick", dune).await,
            scan(
                &store,
                "B102",
                "Dune Messiah",
                "Frank Herbert",
                "Scott Brick",
                messiah,
            )
            .await,
            scan(
                &store,
                "B103",
                "Piranesi",
                "Susanna Clarke",
                "Chiwetel Ejiofor",
                None,
            )
            .await,
        ];
        store.refresh_library_works(&ids).await.unwrap();
        // A series only the pool knows is not a Library tile.
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "9781478951711", "1"))
            .await
            .unwrap();

        let series = store
            .library_entities_page(BrowseKind::Series, None, 10, None, None)
            .await
            .unwrap();
        assert_eq!(series.rows.len(), 1, "{profile:?}");
        assert_eq!(series.rows[0].entity.name, "Dune");
        assert_eq!(series.rows[0].works, 2);
        assert!(!series.rows[0].work_ids.is_empty());

        // Authors by name, a page at a time: two Frank Herberts (no store
        // id joins them), then Susanna Clarke.
        let mut names = Vec::new();
        let mut after: Option<EntityBrowseCursor> = None;
        let mut pages = 0;
        loop {
            let page = store
                .library_entities_page(
                    BrowseKind::Person(PersonRole::Author),
                    after.as_ref(),
                    2,
                    None,
                    None,
                )
                .await
                .unwrap();
            pages += 1;
            names.extend(page.rows.into_iter().map(|r| (r.entity.name, r.works)));
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        // At least two pages; more where the row cap is smaller.
        assert!(pages >= 2, "{profile:?}");
        assert_eq!(
            names,
            [
                ("Frank Herbert".to_string(), 1),
                ("Frank Herbert".to_string(), 1),
                ("Susanna Clarke".to_string(), 1),
            ],
            "{profile:?}"
        );

        // A cursor that left out its name key (one too long for a token)
        // reads it again from the row and walks the same list.
        let mut again = Vec::new();
        let mut after: Option<EntityBrowseCursor> = None;
        loop {
            let page = store
                .library_entities_page(
                    BrowseKind::Person(PersonRole::Author),
                    after.as_ref(),
                    2,
                    None,
                    None,
                )
                .await
                .unwrap();
            again.extend(page.rows.into_iter().map(|r| (r.entity.name, r.works)));
            match page.next {
                Some(next) => {
                    after = Some(EntityBrowseCursor {
                        name_key: None,
                        id: next.id,
                    });
                }
                None => break,
            }
        }
        assert_eq!(again, names, "{profile:?}");
        let gone = EntityBrowseCursor {
            name_key: None,
            id: "contributor_gone".into(),
        };
        assert!(matches!(
            store
                .library_entities_page(
                    BrowseKind::Person(PersonRole::Author),
                    Some(&gone),
                    2,
                    None,
                    None
                )
                .await,
            Err(crate::LibraryError::Invalid(_))
        ));

        // A scope that hides Frank Herbert hides his series and his name.
        let scope = WorkScope {
            exclude: vec![(WorkFacet::Author, facet_key("Frank Herbert"))],
            ..WorkScope::default()
        };
        assert!(scope.hides_person(" frank HERBERT "));
        assert!(!scope.hides_series("Frank Herbert"));
        assert!(!scope.hides_person("Chiwetel Ejiofor"));
        let series = store
            .library_entities_page(BrowseKind::Series, None, 10, Some(&scope), None)
            .await
            .unwrap();
        assert!(series.rows.is_empty(), "{profile:?}");
        let narrators = store
            .library_entities_page(
                BrowseKind::Person(PersonRole::Narrator),
                None,
                10,
                Some(&scope),
                None,
            )
            .await
            .unwrap();
        let names: Vec<_> = narrators
            .rows
            .iter()
            .map(|r| r.entity.name.as_str())
            .collect();
        assert_eq!(names, ["Chiwetel Ejiofor"], "{profile:?}");
        let held = store.held_works_among(&ids, Some(&scope)).await.unwrap();
        assert_eq!(held.len(), 1, "{profile:?}");
        assert_eq!(store.held_works_among(&ids, None).await.unwrap().len(), 3);

        // A narrator credited only on an edition of a held work is still a
        // Library tile, counting that work.
        let chiwetel = narrators.rows[0].entity.id.clone();
        let recordings: Vec<String> = expressions::Entity::find()
            .filter(expressions::Column::WorkId.eq(ids[2].clone()))
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|x| x.id)
            .collect();
        let edition = editions::Entity::find()
            .filter(editions::Column::ExpressionId.is_in(recordings))
            .one(store.db())
            .await
            .unwrap()
            .expect("a scanned title has an edition");
        credits::Entity::delete_many()
            .filter(credits::Column::ContributorId.eq(chiwetel.clone()))
            .exec(store.db())
            .await
            .unwrap();
        credits::ActiveModel {
            target_kind: Set("edition".into()),
            target_id: Set(edition.id),
            contributor_id: Set(chiwetel.clone()),
            role: Set("narrator".into()),
            position: Set(0),
            created_at: Set(Utc::now().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();
        let narrators = store
            .library_entities_page(
                BrowseKind::Person(PersonRole::Narrator),
                None,
                10,
                Some(&scope),
                None,
            )
            .await
            .unwrap();
        let rows: Vec<_> = narrators
            .rows
            .iter()
            .map(|r| (r.entity.id.as_str(), r.works))
            .collect();
        assert_eq!(rows, [(chiwetel.as_str(), 1)], "{profile:?}");

        // A podcast's host is an author: credited as `host`, they are still
        // on the Authors list and among the work's authors.
        let one = [ids[2].clone()];
        let clarke = store
            .people_of_works(&one, PersonRole::Author)
            .await
            .unwrap();
        let clarke = clarke[0].entity.id.clone();
        credits::Entity::delete_many()
            .filter(credits::Column::ContributorId.eq(clarke.clone()))
            .exec(store.db())
            .await
            .unwrap();
        credits::ActiveModel {
            target_kind: Set("work".into()),
            target_id: Set(ids[2].clone()),
            contributor_id: Set(clarke.clone()),
            role: Set("host".into()),
            position: Set(0),
            created_at: Set(Utc::now().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();
        let hosts = store
            .people_of_works(&one, PersonRole::Author)
            .await
            .unwrap();
        assert_eq!(hosts.len(), 1, "{profile:?}");
        assert_eq!(hosts[0].entity.id, clarke);
        // Every page, as the row cap may split the list.
        let mut authors = Vec::new();
        let mut after: Option<EntityBrowseCursor> = None;
        loop {
            let page = store
                .library_entities_page(
                    BrowseKind::Person(PersonRole::Author),
                    after.as_ref(),
                    10,
                    None,
                    None,
                )
                .await
                .unwrap();
            authors.extend(page.rows);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert!(
            authors
                .iter()
                .any(|r| r.entity.id == clarke && r.works == 1),
            "{profile:?}"
        );
    }
}

#[test]
fn a_name_key_too_long_for_a_token_is_left_out_of_the_cursor() {
    let short = EntityBrowseCursor::after("dune", "series_1");
    assert_eq!(short.name_key.as_deref(), Some("dune"));
    assert_eq!(EntityBrowseCursor::decode(&short.encode()).unwrap(), short);
    let long_key = "a".repeat(super::MAX_BROWSE_CURSOR_FIELD_BYTES + 1);
    let long = EntityBrowseCursor::after(&long_key, "series_1");
    assert_eq!(long.name_key, None);
    assert_eq!(EntityBrowseCursor::decode(&long.encode()).unwrap(), long);
    // Within the field cap, but escaped past the token cap.
    let escaped = EntityBrowseCursor::after(&"\u{1}".repeat(1000), "series_1");
    assert_eq!(escaped.name_key, None);
}

/// `listing` read as the ebook `product` with `isbn`, published by Orbit.
fn as_ebook(listing: &resolve::ListingDraft, product: &str, isbn: &str) -> resolve::Listing {
    let mut draft = listing.clone();
    draft.product_id = product.into();
    draft.expression_kind = Some(resolve::ExpressionKind::Text);
    draft.media_kind = Some(resolve::MediaKind::Ebook);
    draft.abridgement = Some(resolve::Abridgement::Unknown);
    draft.identifiers = vec![(resolve::IdentifierScheme::Isbn, isbn.into(), None)];
    draft
        .credits
        .retain(|(_, role, _)| *role == resolve::CreditRole::Author);
    draft
        .credits
        .push(("Orbit".into(), resolve::CreditRole::Publisher, None));
    resolve::Listing::from_draft(&draft).unwrap()
}

#[tokio::test]
async fn the_library_lists_and_browses_by_the_formats_it_has() {
    use crate::store::library_index::{FacetValuesOf, WorkFilter, WorkPageQuery};
    use crate::{AcquireStatus, WorkFormat};
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let held = resolve::HoldingDraft {
            holder: resolve::Holder::Account("acct-1".into()),
            entitlement: resolve::Entitlement::Purchase,
            access: Some(resolve::HoldingAccess::Available),
            purchased_at: None,
        };
        // The first book is held in both formats; the second only as audio,
        // with an ebook the library merely knows of.
        let wakes = expanse_draft("B1", "Leviathan Wakes", "9781478951711", "1");
        let war = expanse_draft("B2", "Caliban's War", "9781478951728", "2");
        for draft in [&wakes, &war] {
            let audio = resolve::Listing::from_draft(draft).unwrap();
            store.record_listing(&audio, &held).await.unwrap();
        }
        let ebook = as_ebook(&wakes, "E1", "9780316129084");
        store.record_listing(&ebook, &held).await.unwrap();
        let known = as_ebook(&war, "E2", "9780316129060");
        store.record_catalog_listing(&known).await.unwrap();
        let mut after = None;
        loop {
            after = store
                .rebuild_library_index_page(after.as_deref())
                .await
                .unwrap();
            if after.is_none() {
                break;
            }
        }

        let page = |format| {
            let query = WorkPageQuery {
                format,
                limit: 10,
                ..WorkPageQuery::default()
            };
            let store = &store;
            async move { store.library_works_page(&query).await.unwrap().works }
        };
        let all = page(None).await;
        let shown: Vec<_> = all
            .iter()
            .map(|w| {
                (
                    w.title.as_str(),
                    w.formats.as_slice(),
                    w.held_formats
                        .iter()
                        .map(|held| held.format)
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let both = [WorkFormat::Audiobook, WorkFormat::Ebook];
        assert_eq!(
            shown,
            [
                ("Caliban's War", &both[..], both[..1].to_vec()),
                ("Leviathan Wakes", &both[..], both.to_vec()),
            ],
            "{profile:?}"
        );
        assert_eq!(page(Some(WorkFormat::Audiobook)).await.len(), 2);
        let ebooks = page(Some(WorkFormat::Ebook)).await;
        assert_eq!(ebooks.len(), 1, "{profile:?}: a known ebook is not held");
        assert_eq!(ebooks[0].title, "Leviathan Wakes");
        assert!(page(Some(WorkFormat::Print)).await.is_empty());

        let counts: Vec<_> = store
            .library_facet_values(FacetValuesOf::Format, None, 10, None)
            .await
            .unwrap()
            .values
            .into_iter()
            .map(|v| (v.value, v.works))
            .collect();
        assert_eq!(
            counts,
            [("audiobook".to_string(), 2), ("ebook".to_string(), 1)],
            "{profile:?}"
        );

        // Its recording is here, its ebook is not: each list tells of its
        // own format, and filters by its state.
        store
            .set_acquire_status(
                "B1",
                "acct-1",
                AcquireStatus::Acquired,
                Some("Wakes.m4b"),
                None,
            )
            .await
            .unwrap();
        store
            .refresh_library_works(&[ebooks[0].work_id.clone()])
            .await
            .unwrap();
        for (format, state, left) in [
            (None, AcquireStatus::Acquired, 1),
            (Some(WorkFormat::Audiobook), AcquireStatus::Acquired, 0),
            (Some(WorkFormat::Ebook), AcquireStatus::NotAcquired, 1),
        ] {
            let rows = page(format).await;
            let row = rows.iter().find(|w| w.title == "Leviathan Wakes").unwrap();
            assert_eq!(
                (row.acquire_status, row.acquirable_editions),
                (state, left),
                "{profile:?} {format:?}"
            );
            for status in [AcquireStatus::Acquired, AcquireStatus::NotAcquired] {
                for query in [
                    WorkPageQuery {
                        status: Some(status),
                        ..WorkPageQuery::default()
                    },
                    WorkPageQuery {
                        filter: Some(WorkFilter::AnyStatus(vec![status])),
                        ..WorkPageQuery::default()
                    },
                ] {
                    let query = WorkPageQuery {
                        format,
                        limit: 10,
                        ..query
                    };
                    let found = store.library_works_page(&query).await.unwrap().works;
                    assert_eq!(
                        found.iter().any(|w| w.title == "Leviathan Wakes"),
                        status == state,
                        "{profile:?} {format:?} {status:?}"
                    );
                }
            }
        }

        for (kind, format, works) in [
            (BrowseKind::Series, None, vec![2]),
            (BrowseKind::Series, Some(WorkFormat::Ebook), vec![1]),
            (
                BrowseKind::Person(PersonRole::Author),
                Some(WorkFormat::Ebook),
                vec![1],
            ),
            (
                BrowseKind::Person(PersonRole::Author),
                Some(WorkFormat::Print),
                vec![],
            ),
        ] {
            let rows = store
                .library_entities_page(kind, None, 10, None, format)
                .await
                .unwrap()
                .rows;
            let got: Vec<u64> = rows.iter().map(|r| r.works).collect();
            assert_eq!(got, works, "{profile:?} {kind:?} {format:?}");
        }

        let detail = store
            .library_work_detail(&ebooks[0].work_id)
            .await
            .unwrap()
            .unwrap();
        let of = |format| detail.editions.iter().find(|e| e.format == format).unwrap();
        let audio = of(WorkFormat::Audiobook);
        assert_eq!(audio.narrators, ["Jefferson Mays"], "{profile:?}");
        assert_eq!(audio.publisher, None);
        let ebook = of(WorkFormat::Ebook);
        assert!(ebook.narrators.is_empty());
        assert_eq!(ebook.publisher.as_deref(), Some("Orbit"), "{profile:?}");
    }
}
