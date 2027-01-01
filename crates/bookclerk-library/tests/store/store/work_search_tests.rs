//! Tests of the works search document.

use crate::store::holdings::HoldingSelection;
use crate::store::{LibraryStore, NewBook};
use crate::test_support::Profile;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

/// A store under `profile` with one account.
async fn store(profile: Profile) -> LibraryStore {
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
}

#[tokio::test]
async fn a_held_work_reads_its_titles_people_series_and_ids() {
    for profile in Profile::ALL {
        let store = store(profile).await;
        let mut book = NewBook::minimal("B0DUNE", "acct", "us", "Dune");
        book.subtitle = Some("Deluxe Edition".into());
        book.authors = Some("Frank Herbert, Brian Herbert".into());
        book.narrators = Some("Scott Brick, Orlagh Cassidy".into());
        book.series = Some("Dune Chronicles".into());
        book.isbn = Some("9780000000001".into());
        let saved = store.upsert_book(&book).await.unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();

        let (top, doc) = store.work_search_document(&work).await.unwrap();
        assert_eq!(top, work, "{profile:?}");
        let doc = doc.expect("a held work has a document");
        assert_eq!(doc.title, "Dune");
        assert!(
            doc.other_titles.contains(&"Deluxe Edition".to_string()),
            "{doc:?}"
        );
        assert!(!doc.other_titles.contains(&"Dune".to_string()), "{doc:?}");
        // Two author credits read in pages under the one-row profile.
        assert_eq!(
            doc.authors,
            ["Brian Herbert", "Frank Herbert"],
            "{profile:?}"
        );
        assert_eq!(doc.narrators, ["Orlagh Cassidy", "Scott Brick"]);
        assert!(
            doc.series.contains(&"Dune Chronicles".to_string()),
            "{doc:?}"
        );
        assert!(doc.identifiers.contains(&"b0dune".to_string()), "{doc:?}");
    }
}

/// Language changes published for just this edition.
async fn language_events(store: &LibraryStore, edition_id: &str) -> usize {
    use crate::entities::domain_events;
    let events = crate::test_support::uncapped(
        domain_events::Entity::find()
            .filter(domain_events::Column::EventType.eq("edition_updated"))
            .all(store.db()),
    )
    .await
    .unwrap();
    let expected = serde_json::json!({"editionId": edition_id, "fields": ["language"]});
    events
        .iter()
        .filter(|event| {
            serde_json::from_str::<serde_json::Value>(&event.payload).unwrap() == expected
        })
        .count()
}

#[tokio::test]
async fn a_language_fill_announces_the_held_edition_only_once() {
    for profile in Profile::ALL {
        let store = store(profile).await;
        let saved = store
            .upsert_book(&NewBook::minimal("B0DUNE", "acct", "us", "Dune"))
            .await
            .unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        for language in ["en", "en", "fr"] {
            let fill = crate::EditionEnrichment {
                language: Some(language.into()),
                source: "catalog".into(),
                confidence: 1.0,
                ..Default::default()
            };
            assert!(store
                .enrich_edition(&saved.edition_id, &fill)
                .await
                .unwrap());
        }
        let doc = store.work_search_document(&work).await.unwrap().1.unwrap();
        assert_eq!(doc.languages, ["en"], "{profile:?}");
        assert_eq!(
            language_events(&store, &saved.edition_id).await,
            1,
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn a_language_fill_refreshes_a_show_held_through_a_sibling_episode() {
    for profile in Profile::ALL {
        let store = store(profile).await;
        let mut show = NewBook::minimal("B0SHOW", "acct", "us", "Show");
        show.content_kind = "podcast".into();
        let show = store.upsert_book(&show).await.unwrap();
        let episode = |product, title| {
            let mut book = NewBook::minimal(product, "acct", "us", title);
            book.content_kind = "episode".into();
            book.series_asin = Some("B0SHOW".into());
            book
        };
        let first = store
            .upsert_book(&episode("B0EP1", "Trailer"))
            .await
            .unwrap();
        let second = store
            .upsert_book(&episode("B0EP2", "Interview"))
            .await
            .unwrap();
        let removed = store
            .remove_account_holdings(
                "audible",
                "acct",
                HoldingSelection::Products(&["B0SHOW".into(), "B0EP1".into()]),
            )
            .await
            .unwrap();
        assert_eq!(removed, 2, "{profile:?}");

        let fill = crate::EditionEnrichment {
            language: Some("fr".into()),
            source: "catalog".into(),
            confidence: 1.0,
            ..Default::default()
        };
        assert!(store
            .enrich_edition(&first.edition_id, &fill)
            .await
            .unwrap());
        let work = store
            .work_of_edition(&first.edition_id)
            .await
            .unwrap()
            .unwrap();
        let (top, doc) = store.work_search_document(&work).await.unwrap();
        assert_eq!(
            Some(top),
            store.work_of_edition(&show.edition_id).await.unwrap()
        );
        assert_eq!(doc.unwrap().languages, ["fr"], "{profile:?}");
        assert_eq!(
            language_events(&store, &first.edition_id).await,
            1,
            "{profile:?}"
        );

        store
            .remove_account_holdings("audible", "acct", HoldingSelection::All)
            .await
            .unwrap();
        assert!(store
            .enrich_edition(&second.edition_id, &fill)
            .await
            .unwrap());
        assert_eq!(
            language_events(&store, &second.edition_id).await,
            0,
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn an_unheld_or_missing_work_has_no_document() {
    let store = store(Profile::FirstParty).await;
    let saved = store
        .upsert_book(&NewBook::minimal("B0GONE", "acct", "us", "Gone"))
        .await
        .unwrap();
    let work = store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .unwrap();
    store
        .remove_account_holdings("audible", "acct", HoldingSelection::All)
        .await
        .unwrap();
    assert_eq!(
        store.work_search_document(&work).await.unwrap(),
        (work.clone(), None)
    );
    assert_eq!(
        store.work_search_document("no-such-work").await.unwrap(),
        ("no-such-work".to_string(), None)
    );
}
