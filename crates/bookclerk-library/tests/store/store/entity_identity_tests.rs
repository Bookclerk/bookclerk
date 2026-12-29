//! Series and contributor identity: two records are one entity only through
//! a store id or a work they share, never by name alone
//! (`docs/adr/entity-identity.md`).

use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder};

use crate::entities::{
    contributor_identifiers, contributors, credits, entity_merges, series, series_entries,
    series_identifiers,
};
use crate::test_support::Profile;
use crate::LibraryStore;

/// A narrated audiobook draft of `title` sold by `plugin` as `product`,
/// with an author, a narrator and one series entry.
fn book(
    plugin: &str,
    product: &str,
    title: &str,
    isbn: &str,
    position: &str,
) -> resolve::ListingDraft {
    resolve::ListingDraft {
        plugin_key: plugin.into(),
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
        series: vec![("The Expanse".into(), Some(position.into()))],
        ..resolve::ListingDraft::default()
    }
}

/// `draft` with store ids for its series and author.
fn with_ids(mut draft: resolve::ListingDraft, series: &str, author: &str) -> resolve::ListingDraft {
    draft.store_ids = vec![
        resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Series),
            name: "The Expanse".into(),
            value: series.into(),
        },
        resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Contributor),
            name: "James S. A. Corey".into(),
            value: author.into(),
        },
    ];
    draft
}

const LEVIATHAN: (&str, &str) = ("Leviathan Wakes", "9781478951711");
const CALIBAN: (&str, &str) = ("Caliban's War", "9781478951728");

/// Records `draft` as a catalog listing (no holding).
async fn record(store: &LibraryStore, draft: &resolve::ListingDraft) {
    let listing = resolve::Listing::from_draft(draft).unwrap();
    store.record_catalog_listing(&listing).await.unwrap();
}

/// The ids of the series rows, sorted.
async fn series_ids(store: &LibraryStore) -> Vec<String> {
    series::Entity::find()
        .order_by_asc(series::Column::Id)
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect()
}

/// The ids of the contributors named `name`, sorted.
async fn people_named(store: &LibraryStore, name: &str) -> Vec<String> {
    contributors::Entity::find()
        .filter(contributors::Column::Name.eq(name))
        .order_by_asc(contributors::Column::Id)
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect()
}

/// A store over a fresh in-memory library under `profile`.
async fn store_under(profile: Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

#[tokio::test]
async fn a_name_alone_joins_nothing_across_works() {
    let store = store_under(Profile::FirstParty).await;
    record(&store, &book("libro", "L1", LEVIATHAN.0, LEVIATHAN.1, "1")).await;
    record(&store, &book("libro", "L2", CALIBAN.0, CALIBAN.1, "2")).await;
    // Two works, no store ids and no shared work: two series and two
    // people of each name, until something joins them.
    assert_eq!(series_ids(&store).await.len(), 2);
    assert_eq!(people_named(&store, "James S. A. Corey").await.len(), 2);
}

#[tokio::test]
async fn two_stores_listing_one_work_share_its_series_and_people() {
    let store = store_under(Profile::FirstParty).await;
    record(&store, &book("libro", "L1", LEVIATHAN.0, LEVIATHAN.1, "1")).await;
    record(
        &store,
        &with_ids(
            book("audible", "B1", LEVIATHAN.0, LEVIATHAN.1, "1"),
            "SER-EXP",
            "AU-COREY",
        ),
    )
    .await;
    let series = series_ids(&store).await;
    assert_eq!(series.len(), 1);
    let people = people_named(&store, "James S. A. Corey").await;
    assert_eq!(people.len(), 1);
    // The Audible listing's ids were attached to the rows the work had.
    let sid = series_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(sid.len(), 1);
    assert_eq!(sid[0].series_id, series[0]);
    assert_eq!(
        (sid[0].scheme.as_str(), sid[0].value.as_str()),
        ("audible", "SER-EXP")
    );
    let cid = contributor_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(cid.len(), 1);
    assert_eq!(cid[0].contributor_id, people[0]);
}

#[tokio::test]
async fn a_store_id_joins_works_and_merges_what_a_name_made() {
    // Reads below return one row each (counts and single rows), so the
    // smallest profile's one-row results hold them too.
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        // Chirp lists book 2 first: its series and author are its own rows.
        record(&store, &book("chirp", "C2", CALIBAN.0, CALIBAN.1, "2")).await;
        // Audible lists book 1 with ids: new rows named by those ids.
        record(
            &store,
            &with_ids(
                book("audible", "B1", LEVIATHAN.0, LEVIATHAN.1, "1"),
                "SER-EXP",
                "AU-COREY",
            ),
        )
        .await;
        let count = series::Entity::find().count(store.db()).await.unwrap();
        assert_eq!(count, 2, "{profile:?}");
        // Audible lists book 2 with the same ids: book 2's rows are the
        // ids' rows, so Chirp's are merged into them.
        record(
            &store,
            &with_ids(
                book("audible", "B2", CALIBAN.0, CALIBAN.1, "2"),
                "SER-EXP",
                "AU-COREY",
            ),
        )
        .await;
        let count = series::Entity::find().count(store.db()).await.unwrap();
        assert_eq!(count, 1, "{profile:?}");
        let survivor = series_identifiers::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .series_id;
        let entries = series_entries::Entity::find()
            .filter(series_entries::Column::SeriesId.eq(survivor.clone()))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(entries, 2, "{profile:?}");
        let corey = contributors::Entity::find()
            .filter(contributors::Column::Name.eq("James S. A. Corey"))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(corey, 1, "{profile:?}");
        let person = contributor_identifiers::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .contributor_id;
        let credited = credits::Entity::find()
            .filter(credits::Column::ContributorId.eq(person.clone()))
            .count(store.db())
            .await
            .unwrap();
        assert!(credited >= 2, "{profile:?}");
        // Each merge is recorded, so the old ids still lead somewhere.
        for (kind, into) in [("series", &survivor), ("contributor", &person)] {
            let merge = entity_merges::Entity::find()
                .filter(entity_merges::Column::Kind.eq(kind))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&merge.survivor_id, into, "{profile:?}");
        }
        // The narrator, named by no id, stays one person per work.
        let mays = contributors::Entity::find()
            .filter(contributors::Column::Name.eq("Jefferson Mays"))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(mays, 2, "{profile:?}");
    }
}

const NEMESIS: (&str, &str) = ("Nemesis Games", "9781478951735");

/// `draft` with only a series store id.
fn with_series_id(mut draft: resolve::ListingDraft, id: &str) -> resolve::ListingDraft {
    draft.store_ids = vec![resolve::DraftStoreId {
        kind: Some(resolve::StoreEntityKind::Series),
        name: "The Expanse".into(),
        value: id.into(),
    }];
    draft
}

#[tokio::test]
async fn an_older_merge_follows_its_survivor_into_a_later_merge() {
    let store = store_under(Profile::FirstParty).await;
    // Book 1 from Libro: a series of its own (L).
    record(&store, &book("libro", "L1", LEVIATHAN.0, LEVIATHAN.1, "1")).await;
    let first = series_ids(&store).await;
    // Audible's id X on book 2, then on book 1: L merges into X.
    record(
        &store,
        &with_series_id(book("audible", "B2", CALIBAN.0, CALIBAN.1, "2"), "X"),
    )
    .await;
    record(
        &store,
        &with_series_id(book("audible", "B1", LEVIATHAN.0, LEVIATHAN.1, "1"), "X"),
    )
    .await;
    let middle = series_ids(&store).await;
    assert_eq!(middle.len(), 1);
    // Chirp's id Y on book 5, then on book 2: X merges into Y.
    record(
        &store,
        &with_series_id(book("chirp", "C5", NEMESIS.0, NEMESIS.1, "5"), "Y"),
    )
    .await;
    record(
        &store,
        &with_series_id(book("chirp", "C2", CALIBAN.0, CALIBAN.1, "2"), "Y"),
    )
    .await;
    let last = series_ids(&store).await;
    assert_eq!(last.len(), 1);
    assert_ne!(last, middle);
    // Both merges now lead to the last survivor, which carries both ids.
    let merges = entity_merges::Entity::find()
        .order_by_asc(entity_merges::Column::MergedAt)
        .all(store.db())
        .await
        .unwrap();
    let losers: Vec<&str> = merges.iter().map(|m| m.loser_id.as_str()).collect();
    assert!(losers.contains(&first[0].as_str()));
    assert!(losers.contains(&middle[0].as_str()));
    assert!(merges.iter().all(|m| m.survivor_id == last[0]));
    let ids = series_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|i| i.series_id == last[0]));
    let entries = series_entries::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| e.series_id == last[0]));
}

/// The id of the work titled `title`.
async fn work_titled(store: &LibraryStore, title: &str) -> String {
    crate::entities::works::Entity::find()
        .filter(crate::entities::works::Column::Title.eq(title))
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .id
}

#[tokio::test]
async fn a_catalog_author_id_joins_the_people_of_two_works() {
    // Reads below return one row each, so every profile holds them.
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        record(&store, &book("libro", "L1", LEVIATHAN.0, LEVIATHAN.1, "1")).await;
        record(&store, &book("libro", "L2", CALIBAN.0, CALIBAN.1, "2")).await;
        let corey = ("James S. A. Corey".to_string(), "OL7A".to_string());
        // A name the work does not credit attaches nothing.
        let stranger = ("Nobody Here".to_string(), "OL9A".to_string());
        for title in [LEVIATHAN.0, CALIBAN.0] {
            let work = work_titled(&store, title).await;
            store
                .attach_catalog_contributor_ids(
                    &work,
                    "openlibrary",
                    &[corey.clone(), stranger.clone()],
                    crate::Reporter::Library,
                )
                .await
                .unwrap();
        }
        let people = people_named(&store, "James S. A. Corey").await;
        assert_eq!(people.len(), 1, "{profile:?}");
        let ids = contributor_identifiers::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(ids.len(), 1, "{profile:?}");
        assert_eq!(
            (
                ids[0].scheme.as_str(),
                ids[0].marketplace.as_str(),
                ids[0].value.as_str(),
                ids[0].contributor_id.as_str()
            ),
            ("openlibrary", "", "OL7A", people[0].as_str()),
            "{profile:?}"
        );
        assert!(people_named(&store, "Nobody Here").await.is_empty());
        // The narrator, named by no id, stays one person per work.
        let mays = contributors::Entity::find()
            .filter(contributors::Column::Name.eq("Jefferson Mays"))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(mays, 2, "{profile:?}");
        // An author id under the narrator's name finds no author credit of
        // that name, so it attaches nothing.
        let leviathan = work_titled(&store, LEVIATHAN.0).await;
        store
            .attach_catalog_contributor_ids(
                &leviathan,
                "openlibrary",
                &[("Jefferson Mays".to_string(), "OL5A".to_string())],
                crate::Reporter::Library,
            )
            .await
            .unwrap();
        let held = contributor_identifiers::Entity::find()
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(held, 1, "{profile:?}");
    }
}

/// `product`'s draft of `title`, by the author `name`.
fn book_by(product: &str, title: (&str, &str), name: &str) -> resolve::ListingDraft {
    let mut draft = book("libro", product, title.0, title.1, "1");
    draft.credits = vec![(name.into(), resolve::CreditRole::Author, None)];
    draft
}

/// Two ids a catalog gives one name are one person, also when each is
/// already held under another spelling of it.
#[tokio::test]
async fn several_catalog_ids_of_one_name_keep_one_contributor() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let others = [
            ("L1", LEVIATHAN, "Ty Franck", "OL7A"),
            ("L2", CALIBAN, "Daniel Abraham", "OL8A"),
        ];
        for (product, title, name, id) in others {
            record(&store, &book_by(product, title, name)).await;
            let work = work_titled(&store, title.0).await;
            store
                .attach_catalog_contributor_ids(
                    &work,
                    "openlibrary",
                    &[(name.to_string(), id.to_string())],
                    crate::Reporter::Library,
                )
                .await
                .unwrap();
        }
        let third = ("Abaddon's Gate", "9781478951735");
        record(&store, &book_by("L3", third, "James S. A. Corey")).await;
        let work = work_titled(&store, third.0).await;
        let ids =
            ["OL7A", "OL8A", "OL9A"].map(|id| ("James S. A. Corey".to_string(), id.to_string()));
        // Asking again changes nothing.
        for _ in 0..2 {
            store
                .attach_catalog_contributor_ids(
                    &work,
                    "openlibrary",
                    &ids,
                    crate::Reporter::Library,
                )
                .await
                .unwrap();
            let held = contributor_identifiers::Entity::find()
                .all(store.db())
                .await
                .unwrap();
            assert_eq!(held.len(), 3, "{profile:?}");
            let person = &held[0].contributor_id;
            assert!(
                held.iter().all(|i| i.contributor_id == *person),
                "{profile:?}: {held:?}"
            );
            let credited = credits::Entity::find().all(store.db()).await.unwrap();
            assert_eq!(credited.len(), 3, "{profile:?}");
            assert!(
                credited.iter().all(|c| c.contributor_id == *person),
                "{profile:?}: {credited:?}"
            );
        }
    }
}

/// Ids listed under a name the work does not credit attach to nobody, even
/// when one is held by another author of the work.
#[tokio::test]
async fn catalog_ids_of_an_uncredited_name_join_nobody() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for (product, title, name, id) in [
            ("L1", LEVIATHAN, "Ty Franck", "OL7A"),
            ("L2", CALIBAN, "Daniel Abraham", "OL8A"),
        ] {
            record(&store, &book_by(product, title, name)).await;
            let work = work_titled(&store, title.0).await;
            store
                .attach_catalog_contributor_ids(
                    &work,
                    "openlibrary",
                    &[(name.to_string(), id.to_string())],
                    crate::Reporter::Library,
                )
                .await
                .unwrap();
        }
        let work = work_titled(&store, LEVIATHAN.0).await;
        let ids =
            ["OL7A", "OL8A", "OL9A"].map(|id| ("James S. A. Corey".to_string(), id.to_string()));
        store
            .attach_catalog_contributor_ids(&work, "openlibrary", &ids, crate::Reporter::Library)
            .await
            .unwrap();
        for name in ["Ty Franck", "Daniel Abraham"] {
            assert_eq!(people_named(&store, name).await.len(), 1, "{profile:?}");
        }
        let held = contributor_identifiers::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(held.len(), 2, "{profile:?}: {held:?}");
    }
}

/// An id another caller claims just as this one attaches it still joins
/// the two people: the merge runs once the id has its holder.
#[tokio::test]
async fn a_catalog_id_claimed_meanwhile_still_joins_the_people() {
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        record(&store, &book_by("L1", LEVIATHAN, "James S. A. Corey")).await;
        let rival = people_named(&store, "James S. A. Corey").await[0].clone();
        record(&store, &book_by("L2", CALIBAN, "James S. A. Corey")).await;
        assert_eq!(people_named(&store, "James S. A. Corey").await.len(), 2);
        // The other caller's attach lands right before this one's.
        store
            .db()
            .execute_unprepared(&format!(
                "CREATE TRIGGER rival_attach BEFORE INSERT ON contributor_identifiers \
                 WHEN NEW.contributor_id <> '{rival}' \
                 BEGIN INSERT INTO contributor_identifiers \
                   (contributor_id, scheme, marketplace, value, created_at) \
                 VALUES ('{rival}', NEW.scheme, NEW.marketplace, NEW.value, NEW.created_at); END"
            ))
            .await
            .unwrap();
        let work = work_titled(&store, CALIBAN.0).await;
        store
            .attach_catalog_contributor_ids(
                &work,
                "openlibrary",
                &[("James S. A. Corey".to_string(), "OL7A".to_string())],
                crate::Reporter::Library,
            )
            .await
            .unwrap();
        assert_eq!(
            people_named(&store, "James S. A. Corey").await,
            [rival],
            "{profile:?}"
        );
    }
}

/// A patron's branch may name any store id beside any name. Its word merges
/// no two people and no two series, and attaches no id.
#[tokio::test]
async fn outside_word_merges_and_identifies_no_one() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let own = book("audible", "A1", LEVIATHAN.0, LEVIATHAN.1, "1");
        record(&store, &own).await;
        let mut other = with_ids(
            book("audible", "A2", "Another Book", NEMESIS.1, "1"),
            "SER2",
            "AU2",
        );
        other.credits[0].0 = "Somebody Else".into();
        other.series[0].0 = "Another Series".into();
        other.store_ids[0].name = "Another Series".into();
        other.store_ids[1].name = "Somebody Else".into();
        record(&store, &other).await;
        let identities = async || {
            (
                contributors::Entity::find().all(store.db()).await.unwrap(),
                contributor_identifiers::Entity::find()
                    .all(store.db())
                    .await
                    .unwrap(),
                series::Entity::find().all(store.db()).await.unwrap(),
                series_identifiers::Entity::find()
                    .all(store.db())
                    .await
                    .unwrap(),
                credits::Entity::find().all(store.db()).await.unwrap(),
                entity_merges::Entity::find().all(store.db()).await.unwrap(),
            )
        };
        let before = identities().await;
        assert_eq!(before.1.len(), 1, "{profile:?}");
        for (series, author) in [("SER2", "AU2"), ("SER9", "AU9")] {
            let mut claim = with_ids(own.clone(), series, author);
            claim.reported_by = resolve::Reporter::Outside;
            record(&store, &claim).await;
            assert_eq!(identities().await, before, "{profile:?}");
        }
    }
}
