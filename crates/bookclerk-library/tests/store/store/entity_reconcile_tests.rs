use std::collections::BTreeSet;

use bookclerk_resolve as resolve;
use sea_orm::{
    ActiveModelTrait as _, ActiveValue::Set, ColumnTrait as _, EntityTrait as _,
    IntoActiveModel as _, QueryFilter as _,
};

use super::*;
use crate::entities::{
    contributors, domain_events, entity_merges, expressions, series, series_entries,
    store_listings, works,
};
use crate::store::work_join::JoinEvidence;
use crate::test_support::{sqlite::memory, Profile};
use crate::EntitiesJoined;

/// A narrated book as `store` sells it.
struct Sold {
    /// The store's plugin key.
    store: &'static str,
    /// Its product id there.
    product: &'static str,
    /// Its title there.
    title: &'static str,
    /// The subtitle the store gives apart from it.
    subtitle: Option<&'static str>,
    /// Its authors, each with the store's id for them when it has one.
    authors: &'static [(&'static str, &'static str)],
    /// Who reads it.
    narrators: &'static [&'static str],
    /// Its series and its place there.
    series: Option<(&'static str, &'static str)>,
    /// The store's id for that series.
    series_id: Option<&'static str>,
    /// Another series it is in, and its place there.
    also_in: Option<(&'static str, &'static str)>,
    /// How it is performed.
    kind: resolve::ExpressionKind,
    /// Whose word it is.
    said_by: resolve::Reporter,
}

impl Default for Sold {
    fn default() -> Self {
        Self {
            store: "audible",
            product: "",
            title: "",
            subtitle: None,
            authors: &[],
            narrators: &[],
            series: None,
            series_id: None,
            also_in: None,
            kind: resolve::ExpressionKind::Narration,
            said_by: resolve::Reporter::Library,
        }
    }
}

/// Records what a store sells.
async fn sold(store: &LibraryStore, book: Sold) -> String {
    let credits = book
        .authors
        .iter()
        .map(|(name, _)| ((*name).to_string(), resolve::CreditRole::Author, None))
        .chain(
            book.narrators
                .iter()
                .map(|name| ((*name).to_string(), resolve::CreditRole::Narrator, None)),
        )
        .collect();
    let listing =
        resolve::Listing::from_draft(&resolve::ListingDraft {
            plugin_key: book.store.into(),
            marketplace: Some("us".into()),
            product_id: book.product.into(),
            reported_by: book.said_by,
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(book.kind),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            abridgement: Some(resolve::Abridgement::Unabridged),
            title: book.title.into(),
            subtitle: book.subtitle.map(str::to_string),
            credits,
            series: book
                .series
                .into_iter()
                .chain(book.also_in)
                .map(|(name, place)| (name.to_string(), Some(place.to_string())))
                .collect(),
            store_ids: book
                .authors
                .iter()
                .filter(|(_, id)| !id.is_empty())
                .map(|(name, id)| resolve::DraftStoreId {
                    kind: Some(resolve::StoreEntityKind::Contributor),
                    name: (*name).into(),
                    value: (*id).into(),
                })
                .chain(book.series.zip(book.series_id).map(|((name, _), id)| {
                    resolve::DraftStoreId {
                        kind: Some(resolve::StoreEntityKind::Series),
                        name: name.into(),
                        value: id.into(),
                    }
                }))
                .collect(),
            ..resolve::ListingDraft::default()
        })
        .unwrap();
    let edition = store
        .record_catalog_listing(&listing)
        .await
        .unwrap()
        .listing
        .edition_id;
    store.work_of_edition(&edition).await.unwrap().unwrap()
}

/// How many rows people named `name` have.
async fn people(store: &LibraryStore, name: &str) -> usize {
    contributors::Entity::find()
        .filter(contributors::Column::Name.eq(name))
        .all(store.db())
        .await
        .unwrap()
        .len()
}

/// Two parts of one GraphicAudio series credit one author, one cast and one
/// `A Full Cast`, whom the store gives no ids.
#[tokio::test]
async fn one_series_at_one_store_has_one_author_and_one_cast() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        for (product, title, place) in [
            ("GA1", "The Way of Kings (1 of 5)", "1"),
            ("GA2", "Words of Radiance (2 of 5)", "2"),
        ] {
            sold(
                &store,
                Sold {
                    store: "graphicaudio",
                    product,
                    title,
                    authors: &[("Brandon Sanderson", "")],
                    narrators: &["Danny Gavigan", "A Full Cast"],
                    series: Some(("The Stormlight Archive", place)),
                    kind: resolve::ExpressionKind::Dramatisation,
                    ..Sold::default()
                },
            )
            .await;
        }
        // Another book with nothing but the names in common.
        sold(
            &store,
            Sold {
                store: "chirp",
                product: "C1",
                title: "Tax Law for Beginners",
                authors: &[("Brandon Sanderson", "")],
                narrators: &["A Full Cast"],
                ..Sold::default()
            },
        )
        .await;
        assert_eq!(people(&store, "Brandon Sanderson").await, 3, "{name}");
        let joined = store.reconcile_entities().await.unwrap();
        assert_eq!(people(&store, "Brandon Sanderson").await, 1, "{name}");
        assert_eq!(people(&store, "Danny Gavigan").await, 1, "{name}");
        assert_eq!(people(&store, "A Full Cast").await, 1, "{name}");
        assert_eq!(joined.series, 1, "{name}: one series of one author");
        assert_eq!(joined.works, 0, "{name}");
        assert_eq!(
            series::Entity::find().all(store.db()).await.unwrap().len(),
            1,
            "{name}"
        );
        assert_eq!(
            entity_merges::Entity::find()
                .all(store.db())
                .await
                .unwrap()
                .len(),
            joined.total(),
            "{name}: every retired id leads on"
        );
        // Each merge of a row a book names tells the indexes of that book.
        let merges = entity_merges::Entity::find().all(store.db()).await.unwrap();
        for merge in merges {
            let events = crate::test_support::uncapped(
                domain_events::Entity::find()
                    .filter(domain_events::Column::DedupKey.ends_with(merge.id.as_str()))
                    .all(store.db()),
            )
            .await
            .unwrap();
            assert_eq!(events.len(), 1, "{name}: {} named one book", merge.kind);
            let payload: serde_json::Value = serde_json::from_str(&events[0].payload).unwrap();
            let work = store
                .work_of_edition(payload["editionId"].as_str().unwrap())
                .await
                .unwrap();
            assert_eq!(work.as_ref(), Some(&events[0].correlation_id), "{name}");
        }
        assert_eq!(
            store.reconcile_entities().await.unwrap(),
            EntitiesJoined::default(),
            "{name}: nothing is left to join"
        );
    }
}

/// Two series of one name that a store's ids tell apart do not show that
/// their namesake authors are one; two books of one of them do.
#[tokio::test]
async fn a_series_name_the_store_gives_twice_joins_no_authors() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        for (product, title, authors, series_id) in [
            ("A1", "Old Money", &[("John Smith", "JS1")], "LEGACY-1"),
            ("A2", "Star Seed", &[("John Smith", "JS2")], "LEGACY-2"),
            ("A3", "New Money", &[("John Smith", "")], "LEGACY-1"),
        ] {
            sold(
                &store,
                Sold {
                    product,
                    title,
                    authors,
                    series: Some(("Legacy", "1")),
                    series_id: Some(series_id),
                    ..Sold::default()
                },
            )
            .await;
        }
        assert_eq!(people(&store, "John Smith").await, 3, "{name}");
        let joined = store.reconcile_entities().await.unwrap();
        assert_eq!(joined.people, 1, "{name}: the two of one series");
        assert_eq!(joined.series, 0, "{name}");
        assert_eq!(people(&store, "John Smith").await, 2, "{name}");
    }
}

/// A co-author shows that two rows are one person, unless the store lists
/// them as two.
#[tokio::test]
async fn a_shared_co_author_joins_what_the_store_does_not_tell_apart() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        for (product, title, authors) in [
            ("B1", "First", &[("Ann Lee", ""), ("Max Roe", "MAX")]),
            ("B2", "Second", &[("Ann Lee", ""), ("Max Roe", "MAX")]),
            ("B3", "Third", &[("Jo Fox", "JO1"), ("Max Roe", "MAX")]),
            ("B4", "Fourth", &[("Jo Fox", "JO2"), ("Max Roe", "MAX")]),
        ] {
            sold(
                &store,
                Sold {
                    product,
                    title,
                    authors,
                    narrators: &["Kim Voice"],
                    ..Sold::default()
                },
            )
            .await;
        }
        store.reconcile_entities().await.unwrap();
        assert_eq!(people(&store, "Ann Lee").await, 1, "{name}");
        assert_eq!(people(&store, "Jo Fox").await, 2, "{name}");
        assert_eq!(
            people(&store, "Kim Voice").await,
            1,
            "{name}: one author was read by them all"
        );
    }
}

/// Stores without ids give an author a row for every book. One name is one
/// person, as author and as narrator, with the store's id when one has it,
/// until a store lists two of that name.
#[tokio::test]
async fn one_name_is_one_person() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let mut written = store.entities_written();
        let mut books = Vec::new();
        for (shop, product, title, authors, narrators) in [
            (
                "chirp",
                "C1",
                "James",
                &[("Percival Everett", "")],
                &["Dominic Hoffman"],
            ),
            (
                "libro",
                "L1",
                "Erasure",
                &[("Percival Everett", "")],
                &["Sean Crisden"],
            ),
            (
                "audible",
                "A1",
                "The Trees",
                &[("Percival Everett", "PE1")],
                &["Dominic Hoffman"],
            ),
            (
                "chirp",
                "C2",
                "Bleak Lodge",
                &[("Anthony Gilbert", "")],
                &["Percival Everett"],
            ),
            // Two of this name to the store, and one whose is not known.
            (
                "audible",
                "A2",
                "Salt",
                &[("John Smith", "JS1")],
                &["Ann Voice"],
            ),
            (
                "audible",
                "A3",
                "Harbour",
                &[("John Smith", "JS2")],
                &["Bob Voice"],
            ),
            ("chirp", "C3", "Bread", &[("John Smith", "")], &["Cy Voice"]),
        ]
            as [(_, _, _, &'static [_], &'static [_]); 7]
        {
            books.push(
                sold(
                    &store,
                    Sold {
                        store: shop,
                        product,
                        title,
                        authors,
                        narrators,
                        ..Sold::default()
                    },
                )
                .await,
            );
        }
        assert_eq!(people(&store, "Percival Everett").await, 4, "{name}");
        assert!(written.has_changed().unwrap(), "{name}: new names are told");
        written.mark_unchanged();
        store.reconcile_entities().await.unwrap();
        assert_eq!(people(&store, "Percival Everett").await, 1, "{name}");
        assert_eq!(people(&store, "Dominic Hoffman").await, 1, "{name}");
        assert_eq!(people(&store, "John Smith").await, 3, "{name}");
        let authors = store
            .people_of_works(&books[..3], crate::PersonRole::Author)
            .await
            .unwrap();
        assert_eq!(authors.len(), 1, "{name}: one author of all three");
        assert_eq!(authors[0].work_ids.len(), 3, "{name}");
        assert_eq!(
            store.reconcile_entities().await.unwrap(),
            EntitiesJoined::default(),
            "{name}: nothing is left to join"
        );
        assert!(
            !written.has_changed().unwrap(),
            "{name}: a join is not news"
        );
    }
}

/// *Children of Ruin* from two stores that title it differently is one
/// book; a box set, a part, a dramatisation and another book at its place
/// stay what they are.
#[tokio::test]
async fn one_place_in_one_series_is_one_book_from_every_store() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let by = &[("Adrian Tchaikovsky", "")];
        let at = |place| Some(("Children of Time", place));
        let audible = sold(
            &store,
            Sold {
                product: "A2",
                title: "Children of Ruin: Children of Time, Book 2",
                authors: &[("Adrian Tchaikovsky", ""), ("Ann First", "")],
                series: at("2"),
                ..Sold::default()
            },
        )
        .await;
        // The book both stores title alike makes the author one.
        for (shop, product) in [("audible", "A1"), ("chirp", "C1")] {
            sold(
                &store,
                Sold {
                    store: shop,
                    product,
                    title: "Children of Time",
                    authors: by,
                    series: at("1"),
                    ..Sold::default()
                },
            )
            .await;
        }
        let chirp = sold(
            &store,
            Sold {
                store: "chirp",
                product: "C2",
                title: "Children of Ruin",
                authors: &[("Adrian Tchaikovsky", ""), ("Mel Second", "")],
                series: at("2"),
                ..Sold::default()
            },
        )
        .await;
        assert_ne!(audible, chirp, "{name}: two titles, two works");
        let mut apart = Vec::new();
        for (product, title, kind) in [
            (
                "C3",
                "Children of Time Box Set",
                resolve::ExpressionKind::Narration,
            ),
            (
                "C4",
                "Children of Ruin, Part 1 of 2",
                resolve::ExpressionKind::Narration,
            ),
            (
                "C5",
                "Children of Ruin [Dramatized Adaptation]",
                resolve::ExpressionKind::Dramatisation,
            ),
            (
                "C6",
                "A Companion to Ruin",
                resolve::ExpressionKind::Narration,
            ),
        ] {
            apart.push(
                sold(
                    &store,
                    Sold {
                        store: "chirp",
                        product,
                        title,
                        authors: by,
                        series: at("2"),
                        kind,
                        ..Sold::default()
                    },
                )
                .await,
            );
        }
        // A title that fits two books which differ joins neither.
        for (product, title) in [
            ("C7", "Children of Memory"),
            ("C8", "Children of Memory: The Descent"),
            ("C9", "Children of Memory: The Return"),
        ] {
            apart.push(
                sold(
                    &store,
                    Sold {
                        store: "chirp",
                        product,
                        title,
                        authors: by,
                        series: at("3"),
                        ..Sold::default()
                    },
                )
                .await,
            );
        }
        let before = works::Entity::find().all(store.db()).await.unwrap().len();
        let joined = store.reconcile_entities().await.unwrap();
        assert_eq!(joined.works, 1, "{name}");
        let after = works::Entity::find().all(store.db()).await.unwrap().len();
        assert_eq!(after, before - 1, "{name}");
        let now = store.current_work_id(&audible).await.unwrap().unwrap();
        assert_eq!(
            store.current_work_id(&chirp).await.unwrap().as_ref(),
            Some(&now),
            "{name}"
        );
        assert!(!apart.contains(&chirp), "{name}: other works");
        for work in &apart {
            assert_eq!(
                store.current_work_id(work).await.unwrap().as_ref(),
                Some(work),
                "{name}"
            );
        }
        assert_eq!(
            store
                .people_of_works(std::slice::from_ref(&now), crate::PersonRole::Author)
                .await
                .unwrap()
                .len(),
            3,
            "{name}: an author only one store names is kept"
        );
        let recordings = store
            .work_recordings(std::slice::from_ref(&now))
            .await
            .unwrap();
        let listed: usize = recordings[&now].iter().map(|x| x.listing_ids.len()).sum();
        assert!(listed >= 2, "{name}: both stores sell it");
        assert_eq!(
            store.reconcile_entities().await.unwrap(),
            EntitiesJoined::default(),
            "{name}"
        );
    }
}

/// What only a Member's branch says makes no two authors of one name one,
/// and keeps no two copies of the library's book apart.
#[tokio::test]
async fn outside_word_neither_joins_nor_keeps_apart() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        for (product, title, authors, series) in [
            (
                "S1",
                "A History of Salt",
                &[("John Smith", "JS1")],
                "Minerals",
            ),
            (
                "S2",
                "The Last Lighthouse",
                &[("John Smith", "JS2")],
                "Harbour Crimes",
            ),
        ] {
            sold(
                &store,
                Sold {
                    product,
                    title,
                    authors,
                    series: Some((series, "1")),
                    ..Sold::default()
                },
            )
            .await;
        }
        // One made-up book in both series would tie the two authors.
        sold(
            &store,
            Sold {
                product: "S3",
                title: "Salt at the Lighthouse",
                authors: &[("John Smith", "")],
                series: Some(("Minerals", "7")),
                also_in: Some(("Harbour Crimes", "7")),
                said_by: resolve::Reporter::Outside,
                ..Sold::default()
            },
        )
        .await;
        let at = Some(("Children of Time", "2"));
        let audible = sold(
            &store,
            Sold {
                product: "A2",
                title: "Children of Ruin: Children of Time, Book 2",
                authors: &[("Adrian Tchaikovsky", ""), ("Ann First", "")],
                series: at,
                ..Sold::default()
            },
        )
        .await;
        let chirp = sold(
            &store,
            Sold {
                store: "chirp",
                product: "C2",
                title: "Children of Ruin",
                authors: &[("Adrian Tchaikovsky", ""), ("Mel Second", "")],
                series: at,
                ..Sold::default()
            },
        )
        .await;
        assert_ne!(audible, chirp, "{name}");
        // The book both stores title alike makes the author and series one.
        for (shop, product) in [("audible", "A1"), ("chirp", "C1")] {
            sold(
                &store,
                Sold {
                    store: shop,
                    product,
                    title: "Children of Time",
                    authors: &[("Adrian Tchaikovsky", "")],
                    series: Some(("Children of Time", "1")),
                    ..Sold::default()
                },
            )
            .await;
        }
        // Two made-up books the shorter title fits as well.
        let mut outside = Vec::new();
        for (product, title) in [
            ("C8", "Children of Ruin: The Descent"),
            ("C9", "Children of Ruin: The Return"),
        ] {
            outside.push(
                sold(
                    &store,
                    Sold {
                        store: "chirp",
                        product,
                        title,
                        authors: &[("Adrian Tchaikovsky", "")],
                        series: at,
                        said_by: resolve::Reporter::Outside,
                        ..Sold::default()
                    },
                )
                .await,
            );
        }
        let before = people(&store, "John Smith").await;
        let joined = store.reconcile_entities().await.unwrap();
        assert_eq!(people(&store, "John Smith").await, before, "{name}");
        assert_eq!(
            people(&store, "Adrian Tchaikovsky").await,
            1 + outside.len(),
            "{name}: a name only outside word gives joins nothing"
        );
        assert_eq!(joined.works, 1, "{name}");
        assert_eq!(
            store.current_work_id(&chirp).await.unwrap(),
            store.current_work_id(&audible).await.unwrap(),
            "{name}: one book"
        );
        for work in &outside {
            assert_eq!(
                store.current_work_id(work).await.unwrap().as_ref(),
                Some(work),
                "{name}"
            );
        }
    }
}

/// *Star Wars* joined with *Star Wars: Alliances* keeps both titles, and
/// *Star Wars: Treason*, found later, is not one with it by the first.
#[tokio::test]
async fn a_later_book_is_compared_with_every_title_of_a_joined_one() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let copy = |shop, product, title, place| Sold {
            store: shop,
            product,
            title,
            authors: &[("Timothy Zahn", "")],
            series: Some(("Thrawn", place)),
            ..Sold::default()
        };
        // The book both stores title alike makes the author one.
        for (shop, product, title, place) in [
            ("audible", "A1", "Thrawn", "1"),
            ("chirp", "C1", "Thrawn", "1"),
            ("audible", "A2", "Star Wars: Alliances", "2"),
            ("chirp", "C2", "Star Wars", "2"),
        ] {
            sold(&store, copy(shop, product, title, place)).await;
        }
        store.reconcile_entities().await.unwrap();
        let works = || async { works::Entity::find().all(store.db()).await.unwrap().len() };
        assert_eq!(works().await, 2, "{name}: one book of two stores");
        sold(&store, copy("chirp", "C3", "Star Wars: Treason", "2")).await;
        store.reconcile_entities().await.unwrap();
        assert_eq!(works().await, 3, "{name}: another book");
        sold(
            &store,
            copy("libro", "L1", "Star Wars: Alliances (Unabridged)", "2"),
        )
        .await;
        store.reconcile_entities().await.unwrap();
        assert_eq!(works().await, 3, "{name}: a third copy of the first");
    }
}

/// Two books that differ only in the subtitle the store gives apart from
/// the title stay two; a copy titled with the first one's joins it.
#[tokio::test]
async fn a_subtitle_stored_apart_tells_two_books_apart() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let copy = |product, title, subtitle, authors| Sold {
            product,
            title,
            subtitle,
            authors,
            series: Some(("Saga", "1")),
            ..Sold::default()
        };
        let mut found = Vec::new();
        for book in [
            copy("A1", "Journey", Some("Dawn"), &[("Ann Lee", "AL")]),
            copy(
                "A2",
                "Journey",
                Some("Dusk"),
                &[("Ann Lee", "AL"), ("Jo Fox", "JF")],
            ),
            copy(
                "A3",
                "Journey: Dawn",
                None,
                &[("Ann Lee", "AL"), ("Kim Roe", "KR")],
            ),
        ] {
            found.push(sold(&store, book).await);
        }
        assert_eq!(BTreeSet::from_iter(&found).len(), 3, "{name}");
        assert_eq!(store.reconcile_entities().await.unwrap().works, 1, "{name}");
        let left: BTreeSet<String> = works::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|work| work.id)
            .collect();
        assert_eq!(left.len(), 2, "{name}");
        assert!(left.contains(&found[1]), "{name}: the other book stays");
    }
}

/// *Journey* and *Journey (Dawn)*, two editions of one recording or two
/// listings of one edition, are both compared, so *Journey (Dusk)* is not
/// one with it by the first.
#[tokio::test]
async fn every_edition_and_listing_says_which_book_it_is() {
    for profile in Profile::ALL {
        let name = profile.name();
        for (titles, listed) in [
            (["Journey", "Journey (Dawn)"], None),
            (["Journey (Dawn)", "Journey"], None),
            (["Journey", "Journey"], Some("Journey (Dawn)")),
        ] {
            let store = memory(profile).await.into_store();
            let copy = |product, title, authors| Sold {
                product,
                title,
                authors,
                narrators: &["Sam Hale"],
                series: Some(("Saga", "1")),
                ..Sold::default()
            };
            let ann: &[_] = &[("Ann Lee", "AL")];
            let first = sold(&store, copy("A1", titles[0], ann)).await;
            let second = sold(&store, copy("A2", titles[1], ann)).await;
            assert_eq!(first, second, "{name}: one work");
            if let Some(title) = listed {
                store_listings::Entity::update_many()
                    .col_expr(store_listings::Column::Title, title.into())
                    .filter(store_listings::Column::ProductId.eq("A2"))
                    .exec(store.db())
                    .await
                    .unwrap();
            }
            let read = store
                .work_recordings(std::slice::from_ref(&first))
                .await
                .unwrap();
            let [recording] = read[&first].as_slice() else {
                panic!("{name}: one recording, not {read:?}");
            };
            assert_eq!(
                BTreeSet::from_iter(recording.titles.iter().map(String::as_str)),
                BTreeSet::from(["Journey", "Journey (Dawn)"]),
                "{name}"
            );
            let with_jo: &[_] = &[("Ann Lee", "AL"), ("Jo Fox", "JF")];
            let dusk = sold(&store, copy("A3", "Journey (Dusk)", with_jo)).await;
            assert_ne!(first, dusk, "{name}");
            assert_eq!(store.reconcile_entities().await.unwrap().works, 0, "{name}");
        }
    }
}

/// A book in two series that one pass joins with a copy in the first is
/// compared by both titles in the second.
#[tokio::test]
async fn a_book_joined_in_one_series_keeps_its_titles_for_the_next() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let copy = |shop, product, title, series, place| Sold {
            store: shop,
            product,
            title,
            authors: &[("Ann First", "")],
            series: Some((series, place)),
            ..Sold::default()
        };
        // The books both stores title alike make the author one.
        for series in ["Early Tales", "Late Tales"] {
            for shop in ["audible", "chirp"] {
                sold(&store, copy(shop, series, series, series, "1")).await;
            }
        }
        let bare = Sold {
            also_in: Some(("Late Tales", "2")),
            ..copy("audible", "A", "Journey", "Early Tales", "2")
        };
        let bare = sold(&store, bare).await;
        let dawn = copy("chirp", "B", "Journey: Dawn", "Early Tales", "2");
        let dawn = sold(&store, dawn).await;
        let dusk = copy("chirp", "C", "Journey: Dusk", "Late Tales", "2");
        let dusk = sold(&store, dusk).await;
        let places = series_entries::Entity::find()
            .filter(series_entries::Column::WorkId.eq(&bare))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(places.len(), 2, "{name}: one book in two series");
        // The oldest work is the one that stays.
        works::ActiveModel {
            id: Set(bare.clone()),
            created_at: Set("2000-01-01T00:00:00Z".into()),
            ..Default::default()
        }
        .update(store.db())
        .await
        .unwrap();
        store.reconcile_entities().await.unwrap();
        let mut now = Vec::new();
        for work in [&bare, &dawn, &dusk] {
            now.push(store.current_work_id(work).await.unwrap().unwrap());
        }
        assert_ne!(now[1], now[2], "{name}: two books stay two");
        assert!(now[1] == now[0] || now[2] == now[0], "{name}: one joined");
    }
}

/// A translation can number a series its own way, so one number in two
/// languages is not one place.
#[tokio::test]
async fn a_place_is_shared_only_within_one_language() {
    for profile in Profile::ALL {
        let kit = memory(profile).await;
        let (store, name) = (kit.store(), profile.name());
        // English 1 and 2, whose titles could name one book; German 2 and 3.
        for (product, title, place, german) in [
            ("L1", "Journey", "1", "2"),
            ("L2", "Journey: Aftermath", "2", "3"),
        ] {
            let work = sold(
                store,
                Sold {
                    product,
                    title,
                    authors: &[("Ann First", "")],
                    series: Some(("The Road", place)),
                    ..Sold::default()
                },
            )
            .await;
            let entry = series_entries::Entity::find()
                .filter(series_entries::Column::WorkId.eq(work))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(entry.language, "en", "{name}");
            let mut translated = entry.into_active_model().reset_all();
            translated.language = Set("de".into());
            translated.position = Set(Some(german.into()));
            translated.sort_position = Set(german.parse().ok());
            translated.insert(store.db()).await.unwrap();
        }
        assert_eq!(store.reconcile_entities().await.unwrap().works, 0, "{name}");
    }
}

/// A copy whose store names no language is the same book as one in English;
/// titles compared before a copy changed join nothing.
#[tokio::test]
async fn a_join_by_place_holds_only_for_what_was_read() {
    for (profile, by_hand) in Profile::ALL
        .into_iter()
        .flat_map(|p| [(p, true), (p, false)])
    {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let mut found = Vec::new();
        for (product, title, authors) in [
            ("A1", "Journey", &[("Ann Lee", "AL")][..]),
            (
                "A2",
                "Journey: Dawn",
                &[("Ann Lee", "AL"), ("Jo Fox", "JF")],
            ),
        ] {
            let book = Sold {
                product,
                title,
                authors,
                series: Some(("Saga", "1")),
                series_id: Some("S1"),
                ..Sold::default()
            };
            found.push(sold(&store, book).await);
        }
        assert_ne!(found[0], found[1], "{name}");
        let series_id = series::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .id;
        let mut read = store.work_recordings(&found).await.unwrap();
        let mut texts_of = |work: &String| -> BTreeSet<String> {
            let recordings = read.remove(work).unwrap().into_iter();
            recordings.flat_map(|one| one.evidence).collect()
        };
        let compared = [texts_of(&found[0]), texts_of(&found[1])];
        assert!(compared.iter().all(|texts| texts.len() == 1), "{name}");
        let join = |survivor_texts: BTreeSet<String>, loser_texts: BTreeSet<String>| {
            let (store, found, series_id) = (&store, &found, &series_id);
            async move {
                let evidence = JoinEvidence::SeriesPlace {
                    series_id,
                    survivor_texts: &survivor_texts,
                    loser_texts: &loser_texts,
                };
                let joined =
                    store.join_works(&found[0], &found[1], evidence, crate::Reporter::Library);
                joined.await.unwrap()
            }
        };
        // A name of either that was not compared as its own.
        let [first, second] = compared;
        for (survivor, loser) in [
            (BTreeSet::new(), second.clone()),
            (first.clone(), BTreeSet::new()),
            (second.clone(), first.clone()),
        ] {
            assert!(!join(survivor, loser).await, "{name}: a new name");
        }
        // More texts than a statement takes join nothing, and are no error.
        let mut many = first.clone();
        many.extend((0..150).map(|n| format!("{n}{}", "-".repeat(2_000))));
        assert!(!join(many, second.clone()).await, "{name}: too much");
        // A listing that changed, though its row does not say when, also to
        // the other work's name.
        for title in ["Journey: Dusk", "Journey: Dawn", "Journey"] {
            store_listings::Entity::update_many()
                .col_expr(store_listings::Column::Title, title.into())
                .filter(store_listings::Column::ProductId.eq("A1"))
                .exec(store.db())
                .await
                .unwrap();
            // The last puts it back.
            if title != "Journey" {
                let joined = join(first.clone(), second.clone()).await;
                assert!(!joined, "{name}: {title}");
            }
        }
        if by_hand {
            // `Journey|Dawn: Dusk` is not `Journey: Dawn|Dusk`, though both
            // have the same characters.
            let named = |title: &'static str, subtitle: Option<&'static str>| {
                store_listings::Entity::update_many()
                    .col_expr(store_listings::Column::Title, title.into())
                    .col_expr(store_listings::Column::Subtitle, subtitle.into())
                    .filter(store_listings::Column::ProductId.eq("A1"))
                    .exec(store.db())
            };
            named("Journey|Dawn", Some("Dusk")).await.unwrap();
            let read = store.work_recordings(&found).await.unwrap();
            let both: BTreeSet<String> = read[&found[0]]
                .iter()
                .flat_map(|one| one.evidence.clone())
                .collect();
            assert_eq!(both.len(), 2, "{name}");
            named("Journey", Some("Dawn|Dusk")).await.unwrap();
            assert!(!join(both.clone(), second.clone()).await, "{name}: moved");
            named("Journey|Dawn", Some("Dusk")).await.unwrap();
            // Nothing but that kept the two apart.
            assert!(join(both, second).await, "{name}: nothing changed");
            continue;
        }
        expressions::Entity::update_many()
            .col_expr(
                expressions::Column::Language,
                sea_orm::sea_query::Expr::value(None::<String>),
            )
            .filter(expressions::Column::WorkId.eq(&found[1]))
            .exec(store.db())
            .await
            .unwrap();
        series_entries::Entity::update_many()
            .col_expr(series_entries::Column::Language, "".into())
            .filter(series_entries::Column::WorkId.eq(&found[1]))
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(store.reconcile_entities().await.unwrap().works, 1, "{name}");
    }
}

/// A pass whose lease another node took over joins nothing.
#[tokio::test]
async fn a_pass_that_lost_its_lease_stops() {
    use crate::store_support::leases::{acquire_lease, release_lease, LeaseFence};
    let ttl = std::time::Duration::from_secs(60);
    let store = memory(Profile::ALL[0]).await.into_store();
    for product in ["A1", "A2"] {
        let book = Sold {
            product,
            title: product,
            authors: &[("Ann Lee", "")],
            series: Some(("Saga", "1")),
            ..Sold::default()
        };
        sold(&store, book).await;
    }
    let lease = acquire_lease(&store, "pass", "one", ttl)
        .await
        .unwrap()
        .unwrap();
    let mut lost = LeaseFence::new(&store, lease.clone(), ttl);
    release_lease(&store, &lease).await.unwrap();
    let next = acquire_lease(&store, "pass", "two", ttl)
        .await
        .unwrap()
        .unwrap();
    let refused = store.reconcile_entities_under(&mut lost).await;
    assert!(
        matches!(refused, Err(crate::LibraryError::Conflict(_))),
        "{refused:?}"
    );
    assert_eq!(people(&store, "Ann Lee").await, 2);
    let mut held = LeaseFence::new(&store, next, ttl);
    let joined = store.reconcile_entities_under(&mut held).await.unwrap();
    assert_eq!(joined.people, 1);
}
