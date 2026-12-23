use bookclerk_plugin_abi::{PersonBiography, PersonPicture};
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ActiveModelTrait as _, ColumnTrait as _, EntityTrait as _, QueryFilter as _, Set};

use super::{BiographyText, PersonProfile, PersonToLookUp, PERSON_REFRESH};
use crate::entities::{contributors, entity_merges, expressions};
use crate::store::entity_pages::PersonRole;
use crate::store::store_entities::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
use crate::store::{LibraryStore, NewBook};
use crate::test_support::Profile;

fn at() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-23T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

/// A library under `profile` holding one book by Frank Herbert, read by
/// Scott Brick.
async fn library(profile: Profile) -> LibraryStore {
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut book = NewBook::minimal("B001", "acct", "us", "Dune");
    book.authors = Some("Frank Herbert".into());
    book.narrators = Some("Scott Brick".into());
    book.isbn = Some("9780441013593".into());
    let saved = store.upsert_book(&book).await.unwrap();
    let work = store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .unwrap();
    expressions::Entity::update_many()
        .set(expressions::ActiveModel {
            language: Set(Some("EN".into())),
            ..Default::default()
        })
        .filter(expressions::Column::WorkId.eq(work.clone()))
        .exec(store.db())
        .await
        .unwrap();
    store.refresh_library_works(&[work]).await.unwrap();
    store
}

fn biography(text: &str) -> PersonBiography {
    PersonBiography {
        language: "en".into(),
        text: text.into(),
        source_name: "Wikipedia".into(),
        source_url: Some("https://en.wikipedia.org/w/index.php?oldid=1".into()),
        revision: Some("1".into()),
        licence: Some("CC-BY-SA-4.0".into()),
    }
}

fn picture(url: &str) -> PersonPicture {
    PersonPicture {
        image_url: url.into(),
        source_name: "Wikimedia Commons".into(),
        source_url: Some("https://commons.wikimedia.org/wiki/File:A.jpg".into()),
        credit: Some("A. Photographer".into()),
        licence: Some("CC BY-SA 4.0".into()),
    }
}

fn profile(
    provider: &str,
    biography: Option<PersonBiography>,
    picture: Option<PersonPicture>,
) -> PersonProfile {
    PersonProfile {
        provider: provider.into(),
        biography,
        picture,
    }
}

/// The providers the tests' nodes run, by key.
fn both() -> Vec<String> {
    vec!["audnexus".into(), "wikipedia".into()]
}

async fn due(store: &LibraryStore, now: DateTime<Utc>) -> Vec<PersonToLookUp> {
    due_with(store, &both(), now).await
}

async fn due_with(
    store: &LibraryStore,
    providers: &[String],
    now: DateTime<Utc>,
) -> Vec<PersonToLookUp> {
    store
        .people_due_for_lookup(providers, now, 10)
        .await
        .unwrap()
}

fn named<'a>(people: &'a [PersonToLookUp], name: &str) -> &'a PersonToLookUp {
    people.iter().find(|p| p.name == name).unwrap()
}

#[tokio::test]
async fn people_of_held_works_come_due_once_and_again_after_their_answer_ages() {
    for db in Profile::ALL {
        let store = library(db).await;
        // Someone no held work credits is not looked up on their own.
        contributors::ActiveModel {
            id: Set("stranger".into()),
            name: Set("A Stranger".into()),
            sort_name: Set("Stranger, A".into()),
            name_key: Set("a stranger".into()),
            created_at: Set(at().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();

        let people = due(&store, at()).await;
        assert_eq!(people.len(), 2, "{db:?}: {people:?}");
        let author = named(&people, "Frank Herbert").clone();
        let narrator = named(&people, "Scott Brick").clone();
        assert_eq!(author.roles, [PersonRole::Author]);
        assert_eq!(narrator.roles, [PersonRole::Narrator]);
        assert!(
            author
                .work_identifiers
                .iter()
                .any(|id| id.value == "9780441013593"),
            "{author:?}"
        );
        assert_eq!(author.languages, ["en"], "{db:?}");
        assert_eq!(
            store
                .people_due_for_lookup(&both(), at(), 1)
                .await
                .unwrap()
                .len(),
            1
        );

        let known = [
            profile("audnexus", Some(biography("From Audnexus.")), None),
            profile(
                "wikipedia",
                None,
                Some(picture("https://img.example/a.jpg")),
            ),
        ];
        store
            .record_person_lookup(&author.contributor_id, &known, &[], at())
            .await
            .unwrap();
        store
            .record_person_lookup(
                &narrator.contributor_id,
                &[profile("audnexus", None, None)],
                &["wikipedia".into()],
                at(),
            )
            .await
            .unwrap();
        assert!(due(&store, at()).await.is_empty(), "{db:?}");
        let stored = store.person_profiles(&author.contributor_id).await.unwrap();
        assert_eq!(stored, known, "{db:?}");

        // The failure is due after its backoff, which doubles.
        let failed_again = at() + Duration::minutes(5);
        let again = due(&store, failed_again).await;
        assert_eq!(again.len(), 1, "{db:?}");
        assert_eq!(again[0].name, "Scott Brick");
        store
            .record_person_lookup(
                &narrator.contributor_id,
                &[],
                &["wikipedia".into()],
                failed_again,
            )
            .await
            .unwrap();
        assert!(due(&store, failed_again + Duration::minutes(5))
            .await
            .is_empty());
        let later = failed_again + Duration::minutes(10);
        assert_eq!(due(&store, later).await.len(), 1, "{db:?}");
        let nothing = [
            profile("audnexus", None, None),
            profile("wikipedia", None, None),
        ];
        store
            .record_person_lookup(&narrator.contributor_id, &nothing, &[], later)
            .await
            .unwrap();
        assert!(due(&store, later + Duration::days(1)).await.is_empty());

        // A month on both are asked about again. A provider that fails
        // keeps what it said; one that knows nothing any more loses it.
        let month = later + PERSON_REFRESH;
        assert_eq!(due(&store, month).await.len(), 2, "{db:?}");
        store
            .record_person_lookup(
                &author.contributor_id,
                &[profile("wikipedia", Some(biography("Newer.")), None)],
                &["audnexus".into()],
                month,
            )
            .await
            .unwrap();
        let stored = store.person_profiles(&author.contributor_id).await.unwrap();
        assert_eq!(stored[0], known[0], "{db:?}");
        assert_eq!(stored[1].picture, None, "{db:?}");
        store
            .record_person_lookup(&author.contributor_id, &nothing, &[], month)
            .await
            .unwrap();
        assert!(store
            .person_profiles(&author.contributor_id)
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn each_provider_is_asked_on_its_own_and_keeps_what_it_said() {
    for db in Profile::ALL {
        let store = library(db).await;
        let only = |provider: &str| vec![provider.to_string()];
        let (audnexus, wikipedia) = (only("audnexus"), only("wikipedia"));
        assert!(due_with(&store, &[], at()).await.is_empty(), "{db:?}");
        for person in due_with(&store, &audnexus, at()).await {
            let nothing = [profile("audnexus", None, None)];
            store
                .record_person_lookup(&person.contributor_id, &nothing, &[], at())
                .await
                .unwrap();
        }
        assert!(due_with(&store, &audnexus, at()).await.is_empty());

        // A provider turned on later, or on another node, is asked about
        // everyone at once, and an opened page waits for it.
        let people = due_with(&store, &wikipedia, at()).await;
        assert_eq!(people.len(), 2, "{db:?}");
        assert_eq!(due(&store, at()).await.len(), 2, "{db:?}");
        let id = &people[0].contributor_id;
        assert!(!store.want_person_lookup(id, &audnexus, at()).await.unwrap());
        assert!(store.want_person_lookup(id, &both(), at()).await.unwrap());
        let known = [profile("wikipedia", Some(biography("Known.")), None)];
        store
            .record_person_lookup(id, &known, &[], at())
            .await
            .unwrap();

        // The other provider's next answer leaves it alone.
        let month = at() + PERSON_REFRESH;
        store
            .record_person_lookup(id, &[profile("audnexus", None, None)], &[], month)
            .await
            .unwrap();
        store.prune_person_lookups(&audnexus, month).await.unwrap();
        assert_eq!(store.person_profiles(id).await.unwrap(), known, "{db:?}");

        // Turned off, it is asked no more, and its answer goes a month
        // after it came due.
        let gone = month + PERSON_REFRESH + Duration::seconds(1);
        // A node that still runs it keeps the answer until it asks again.
        store.prune_person_lookups(&both(), gone).await.unwrap();
        assert_eq!(store.person_profiles(id).await.unwrap(), known, "{db:?}");
        store.prune_person_lookups(&audnexus, gone).await.unwrap();
        assert!(store.person_profiles(id).await.unwrap().is_empty());
        assert_eq!(due_with(&store, &wikipedia, gone).await.len(), 2);
    }
}

#[tokio::test]
async fn an_opened_page_goes_first_and_waits_only_while_a_lookup_is_due() {
    for db in Profile::ALL {
        let store = library(db).await;
        let people = due(&store, at()).await;
        let last = people[1].clone();
        assert!(store
            .want_person_lookup(&last.contributor_id, &both(), at())
            .await
            .unwrap());
        let people = due(&store, at()).await;
        assert_eq!(people.len(), 2, "{db:?}");
        assert_eq!(people[0].name, last.name, "{db:?}");

        store
            .record_person_lookup(&people[0].contributor_id, &[], &both(), at())
            .await
            .unwrap();
        // It failed just now, so opening the page again waits for nothing.
        assert!(!store
            .want_person_lookup(&last.contributor_id, &both(), at())
            .await
            .unwrap());
        assert!(store
            .want_person_lookup(&last.contributor_id, &both(), at() + Duration::minutes(5),)
            .await
            .unwrap());

        // A person who merged away is dropped, not asked about.
        assert!(store
            .want_person_lookup("gone", &both(), at())
            .await
            .unwrap());
        assert!(due(&store, at())
            .await
            .iter()
            .all(|p| p.contributor_id != "gone"));
        store.prune_person_lookups(&both(), at()).await.unwrap();
        let waiting = due(&store, at() + Duration::minutes(5)).await;
        assert_eq!(waiting[0].name, last.name, "{db:?}");
    }
}

#[tokio::test]
async fn a_written_biography_is_found_through_a_merge() {
    for db in Profile::ALL {
        let store = library(db).await;
        let person = due(&store, at()).await[0].contributor_id.clone();
        let text = |s: &str| BiographyText::parse(s).unwrap();
        let read = || async {
            store
                .written_biography(&person)
                .await
                .unwrap()
                .map(|b| b.text)
        };
        assert_eq!(read().await, None);
        store
            .set_written_biography("retired", Some(&text("Of the retired id.")), at())
            .await
            .unwrap();
        entity_merges::ActiveModel {
            id: Set("m1".into()),
            kind: Set("contributor".into()),
            loser_id: Set("retired".into()),
            survivor_id: Set(person.clone()),
            merged_at: Set(at().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();
        store.prune_person_lookups(&both(), at()).await.unwrap();
        assert_eq!(
            read().await.as_deref(),
            Some("Of the retired id."),
            "{db:?}"
        );

        store
            .set_written_biography(&person, Some(&text("Written here.")), at())
            .await
            .unwrap();
        let written = store.written_biography(&person).await.unwrap().unwrap();
        assert_eq!(written.text, "Written here.", "{db:?}");
        assert_eq!(written.updated_at, at());
        store
            .set_written_biography(&person, None, at())
            .await
            .unwrap();
        // The retired id's text went with it.
        assert_eq!(read().await, None, "{db:?}");
    }
}

#[tokio::test]
async fn a_tile_shows_a_stores_picture_before_a_providers() {
    for db in Profile::ALL {
        let store = library(db).await;
        let people = due(&store, at()).await;
        let ids: Vec<String> = people.iter().map(|p| p.contributor_id.clone()).collect();
        assert!(store.person_pictures(&ids).await.unwrap().is_empty());
        for person in &people {
            store
                .record_person_lookup(
                    &person.contributor_id,
                    &[
                        profile("audnexus", Some(biography("No picture.")), None),
                        profile(
                            "wikipedia",
                            None,
                            Some(picture("https://img.example/w.jpg")),
                        ),
                    ],
                    &[],
                    at(),
                )
                .await
                .unwrap();
        }
        crate::entities::contributor_identifiers::ActiveModel {
            scheme: Set("audible".into()),
            marketplace: Set("us".into()),
            value: Set("B000APNEKI".into()),
            contributor_id: Set(ids[0].clone()),
            created_at: Set(at().to_rfc3339()),
        }
        .insert(store.db())
        .await
        .unwrap();
        let key = StoreEntityKey {
            kind: StoreEntityKindKey::Contributor,
            scheme: "audible".into(),
            marketplace: "us".into(),
            value: "B000APNEKI".into(),
        };
        store
            .refresh_store_entities(std::slice::from_ref(&key), at(), at() - Duration::days(7))
            .await
            .unwrap();
        store
            .record_store_entity_fill(
                &key,
                &StoreEntityProfile {
                    found: true,
                    image_url: Some("https://img.example/a.jpg".into()),
                    ..StoreEntityProfile::default()
                },
                at(),
            )
            .await
            .unwrap();
        let pictures = store.person_pictures(&ids).await.unwrap();
        assert_eq!(pictures[&ids[0]], "https://img.example/a.jpg", "{db:?}");
        assert_eq!(pictures[&ids[1]], "https://img.example/w.jpg", "{db:?}");
    }
}

#[test]
fn a_biography_is_bounded_plain_text() {
    assert_eq!(
        BiographyText::parse(" One.\r\n\r\nTwo. ").unwrap().as_str(),
        "One.\n\nTwo."
    );
    for refused in ["", " \n ", "a\u{0}b", "a\rb"] {
        assert!(BiographyText::parse(refused).is_err(), "{refused:?}");
    }
    assert!(BiographyText::parse(&"x".repeat(32_768)).is_ok());
    assert!(BiographyText::parse(&"x".repeat(32_769)).is_err());
}
