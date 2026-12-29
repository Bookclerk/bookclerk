use bookclerk_resolve as resolve;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
};

use super::*;
use crate::entities::{
    contributors, credits, domain_events, embeddings, entity_merges, expressions, person_changes,
    person_records, playback_queue, removed_reviews, series_entries, title_requests, user_reviews,
    user_title_state, user_work_tags, work_identifiers, works,
};
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile};
use crate::{FieldEdit, UserStateEdit};

/// The scheme the tests' works share an id of.
const WORK: resolve::IdentifierScheme = resolve::IdentifierScheme::CatalogWork;
/// The original's catalog id.
const ORIGINAL_ID: &str = "W01J9Z3NDEKTSV4RRFFQ69G5FA1";
/// The translation's own catalog id.
const TRANSLATION_ID: &str = "W01J9Z3NDEKTSV4RRFFQ69G5FA2";

/// A catalog listing of an audiobook by `author` in series `series`.
fn listing(product: &str, title: &str, language: &str, author: &str) -> resolve::Listing {
    listing_by(product, title, language, &[author.to_string()])
}

/// [`listing`] of a book by several authors.
fn listing_by(product: &str, title: &str, language: &str, authors: &[String]) -> resolve::Listing {
    resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: "plugin:audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some(language.into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: title.into(),
        identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
        credits: authors
            .iter()
            .map(|author| (author.clone(), resolve::CreditRole::Author, None))
            .collect(),
        series: vec![("Dune".into(), Some("1".into()))],
        ..resolve::ListingDraft::default()
    })
    .unwrap()
}

/// Stores `listing` and answers its work.
async fn stored(store: &LibraryStore, listing: &resolve::Listing) -> String {
    let outcome = store.record_catalog_listing(listing).await.unwrap();
    store
        .work_of_edition(&outcome.listing.edition_id)
        .await
        .unwrap()
        .unwrap()
}

/// A library with "Dune" and its German translation as two works, the
/// original already under its catalog id: `(original, translation)`.
async fn two_works(store: &LibraryStore) -> (String, String) {
    let original = stored(store, &listing("B0JOIN0001", "Dune", "en", "Frank Herbert")).await;
    let translation = stored(
        store,
        &listing("B0JOIN0002", "Der Wüstenplanet", "de", "Frank Herbert"),
    )
    .await;
    assert_ne!(original, translation, "two titles, two works");
    let kept = store
        .add_work_identifier(&original, WORK, ORIGINAL_ID)
        .await
        .unwrap();
    assert_eq!(kept, original);
    let kept = store
        .add_work_identifier(&translation, WORK, TRANSLATION_ID)
        .await
        .unwrap();
    assert_eq!(kept, translation);
    (original, translation)
}

/// Whether `work_id` has a row.
async fn exists(store: &LibraryStore, work_id: &str) -> bool {
    works::Entity::find_by_id(work_id.to_string())
        .one(store.db())
        .await
        .unwrap()
        .is_some()
}

/// A new user of `store`.
async fn person(store: &LibraryStore, name: &str) -> i64 {
    store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id
}

/// Marks `work_id` finished for `user`.
async fn finish(store: &LibraryStore, user: i64, work_id: &str) {
    store
        .edit_user_title_state(
            user,
            work_id,
            &UserStateEdit {
                is_finished: Some(true),
                tags: FieldEdit::Set("classic".into()),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
}

/// Reviews `work_id` as `user`, or removes the review (`None`).
async fn review(store: &LibraryStore, user: i64, work_id: &str, text: Option<&str>) {
    let review = text.map(|text| crate::store::personal_merge::Review {
        title: None,
        text: text.into(),
    });
    store
        .write_user_review(user, work_id, review.as_ref(), None)
        .await
        .unwrap();
}

/// An open wish of nobody in particular for `work_id`.
async fn wish(store: &LibraryStore, uuid: &str, work_id: &str) {
    title_requests::ActiveModel {
        uuid: Set(uuid.into()),
        work_id: Set(work_id.into()),
        status: Set("open".into()),
        created_at: Set(crate::store::now_str()),
        updated_at: Set(crate::store::now_str()),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// The translation's record names the original's id: its recording moves
/// under the original with everything people keep for it, and the retired
/// id still opens the book.
#[tokio::test]
async fn a_translation_joins_its_original_under_every_profile() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (original, translation) = two_works(store).await;
        let (ana, ben) = (person(store, "Ana").await, person(store, "Ben").await);
        finish(store, ana, &translation).await;
        review(store, ana, &translation, Some("Sand.")).await;
        finish(store, ben, &original).await;
        store
            .set_playback_queue(ana, std::slice::from_ref(&translation))
            .await
            .unwrap();
        store
            .set_playback_queue(ben, &[original.clone(), translation.clone()])
            .await
            .unwrap();
        wish(store, "11111111-1111-4111-8111-111111111111", &translation).await;
        store
            .set_work_enrichment(
                &translation,
                &crate::WorkEnrichment {
                    description: Some("x".repeat(3 * 1024 * 1024 / 2)),
                    cover_url: Some("https://covers.example/de.jpg".into()),
                    ..crate::WorkEnrichment::default()
                },
            )
            .await
            .unwrap();
        store
            .set_work_enrichment(
                &original,
                &crate::WorkEnrichment {
                    cover_url: Some("https://covers.example/en.jpg".into()),
                    ..crate::WorkEnrichment::default()
                },
            )
            .await
            .unwrap();

        let now = store
            .add_work_identifier(&translation, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        assert_eq!(now, original, "{name}");
        assert!(!exists(store, &translation).await, "{name}");

        let mut languages: Vec<_> = expressions::Entity::find()
            .filter(expressions::Column::WorkId.eq(original.as_str()))
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|x| x.language.unwrap_or_default())
            .collect();
        languages.sort();
        assert_eq!(languages, ["de", "en"], "{name}");
        let ids = work_identifiers::Entity::find()
            .filter(work_identifiers::Column::WorkId.eq(original.as_str()))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(ids.len(), 2, "{name}: both catalog ids are the work's");

        // What people keep.
        let states = user_title_state::Entity::find()
            .filter(user_title_state::Column::WorkId.eq(original.as_str()))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(states.len(), 2, "{name}");
        assert_eq!(
            store
                .user_review(ana, &original)
                .await
                .unwrap()
                .unwrap()
                .review
                .text,
            "Sand.",
            "{name}"
        );
        for user in [ana, ben] {
            assert_eq!(
                store.playback_queue(user).await.unwrap(),
                std::slice::from_ref(&original),
                "{name}: queued once"
            );
        }
        let wishes = title_requests::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(wishes[0].work_id, original, "{name}");

        // One author and one series, although each listing made its own.
        let authors = credits::Entity::find()
            .filter(credits::Column::TargetKind.eq("work"))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(authors.len(), 1, "{name}: {authors:?}");
        assert_eq!(authors[0].target_id, original, "{name}");
        let people = contributors::Entity::find().all(store.db()).await.unwrap();
        assert_eq!(people.len(), 1, "{name}: {people:?}");
        let series = series_entries::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(series.len(), 2, "{name}: one a language, {series:?}");
        assert_eq!(series[0].series_id, series[1].series_id, "{name}");

        // The survivor's own texts stand; the missing one is filled.
        let detail = store
            .library_work_detail(&translation)
            .await
            .unwrap()
            .expect("the retired id opens the book");
        assert_eq!(detail.id, original, "{name}");
        assert_eq!(
            store.current_work_id(&translation).await.unwrap(),
            Some(original.clone()),
            "{name}"
        );
        assert_eq!(
            store
                .works_joined_into(std::slice::from_ref(&original))
                .await
                .unwrap(),
            std::slice::from_ref(&translation),
            "{name}"
        );
        let mut row = [works::Entity::find_by_id(original.clone())
            .one(store.db())
            .await
            .unwrap()
            .unwrap()];
        store.complete_work_texts(&mut row).await.unwrap();
        assert_eq!(
            row[0].description.as_ref().map(String::len),
            Some(3 * 1024 * 1024 / 2),
            "{name}"
        );
        assert_eq!(
            row[0].cover_url.as_deref(),
            Some("https://covers.example/en.jpg"),
            "{name}"
        );

        let join = entity_merges::Entity::find()
            .filter(entity_merges::Column::Kind.eq("work"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let events = crate::test_support::uncapped(
            domain_events::Entity::find()
                .filter(domain_events::Column::DedupKey.ends_with(join.id.as_str()))
                .all(store.db()),
        )
        .await
        .unwrap();
        assert_eq!(events.len(), 1, "{name}: the indexes hear of it");

        // The next scan of either listing changes nothing, and a caller
        // that still holds the retired id writes to the survivor.
        assert_eq!(
            stored(
                store,
                &listing("B0JOIN0002", "Der Wüstenplanet", "de", "Frank Herbert")
            )
            .await,
            original,
            "{name}"
        );
        assert_eq!(
            store
                .add_work_identifier(
                    &translation,
                    resolve::IdentifierScheme::OpenLibraryWork,
                    "OL893415W"
                )
                .await
                .unwrap(),
            original,
            "{name}"
        );
    }
}

/// An anthology has more authors in two rows than one batch can merge; the
/// join takes them in several and leaves one row for each.
#[tokio::test]
async fn an_anthology_with_many_split_authors_joins_under_every_profile() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let (store, name) = (kit.store(), profile.name());
        let authors: Vec<String> = (0..20).map(|n| format!("Writer {n}")).collect();
        let original = stored(store, &listing_by("B0JOIN0001", "Tales", "en", &authors)).await;
        let translation = stored(
            store,
            &listing_by("B0JOIN0002", "Geschichten", "de", &authors),
        )
        .await;
        let people = || async {
            contributors::Entity::find()
                .all(store.db())
                .await
                .unwrap()
                .len()
        };
        assert_eq!(people().await, 40, "{name}: two rows for each author");
        for work in [&original, &translation] {
            store
                .add_work_identifier(work, WORK, ORIGINAL_ID)
                .await
                .unwrap();
        }
        assert_eq!(
            store.current_work_id(&translation).await.unwrap(),
            Some(original),
            "{name}"
        );
        assert_eq!(people().await, 20, "{name}: one row for each author");
    }
}

/// A work already joined stays reachable when the survivor is joined into
/// yet another.
#[tokio::test]
async fn joins_in_a_row_leave_every_id_on_the_last_work() {
    let kit = sqlite::memory(Profile::FirstParty).await;
    let store = kit.store();
    let (original, translation) = two_works(store).await;
    let third = stored(store, &listing("B0JOIN0003", "Duna", "es", "Frank Herbert")).await;
    store
        .add_work_identifier(&third, resolve::IdentifierScheme::OpenLibraryWork, "OL1W")
        .await
        .unwrap();
    store
        .add_work_identifier(&translation, WORK, ORIGINAL_ID)
        .await
        .unwrap();
    let now = store
        .add_work_identifier(
            &original,
            resolve::IdentifierScheme::OpenLibraryWork,
            "OL1W",
        )
        .await
        .unwrap();
    assert_eq!(now, third);
    for retired in [&original, &translation] {
        assert_eq!(
            store.current_work_id(retired).await.unwrap().as_ref(),
            Some(&third)
        );
    }
    assert_eq!(store.current_work_id("no-such-work").await.unwrap(), None);
}

/// Every reason to keep two works apart, under one shared identifier.
#[tokio::test]
async fn works_stay_apart_when_something_says_so_under_every_profile() {
    /// What keeps them apart.
    #[derive(Debug, Clone, Copy)]
    enum Reason {
        /// An Administrator's split on the original (`true`) or the other.
        Isolated(bool),
        /// One person finished both.
        State,
        /// One person reviewed both.
        Reviews,
        /// Two open wishes of one asker.
        Wishes,
        /// The other is a podcast.
        Podcast,
        /// Another author.
        Author,
    }
    for profile in Profile::ALL {
        for reason in [
            Reason::Isolated(true),
            Reason::Isolated(false),
            Reason::State,
            Reason::Reviews,
            Reason::Wishes,
            Reason::Podcast,
            Reason::Author,
        ] {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = format!("{}, {reason:?}", profile.name());
            let (original, mut other) = two_works(store).await;
            let ana = person(store, "Ana").await;
            match reason {
                Reason::Isolated(first) => {
                    crate::entities::resolution_overrides::ActiveModel {
                        subject_kind: Set("work".into()),
                        subject_id: Set(if first {
                            original.clone()
                        } else {
                            other.clone()
                        }),
                        action: Set("isolate".into()),
                        created_at: Set(crate::store::now_str()),
                        revision: Set("r1".into()),
                        ..Default::default()
                    }
                    .insert(store.db())
                    .await
                    .unwrap();
                }
                Reason::State => {
                    finish(store, ana, &original).await;
                    finish(store, ana, &other).await;
                }
                Reason::Reviews => {
                    review(store, ana, &original, Some("Sand.")).await;
                    review(store, ana, &other, Some("Sand, auf Deutsch.")).await;
                }
                Reason::Wishes => {
                    wish(store, "11111111-1111-4111-8111-111111111111", &original).await;
                    wish(store, "22222222-2222-4222-8222-222222222222", &other).await;
                }
                Reason::Podcast => {
                    works::Entity::update_many()
                        .col_expr(
                            works::Column::Kind,
                            sea_orm::sea_query::Expr::value("podcast"),
                        )
                        .filter(works::Column::Id.eq(other.as_str()))
                        .exec(store.db())
                        .await
                        .unwrap();
                }
                Reason::Author => {
                    other = stored(
                        store,
                        &listing("B0JOIN0004", "Dune Encyclopedia", "en", "Willis McNelly"),
                    )
                    .await;
                }
            }
            let now = store
                .add_work_identifier(&other, WORK, ORIGINAL_ID)
                .await
                .unwrap();
            assert_eq!(now, other, "{name}");
            assert!(exists(store, &original).await, "{name}");
            assert!(exists(store, &other).await, "{name}");
            let authors = credits::Entity::find()
                .filter(credits::Column::TargetId.is_in([original.as_str(), other.as_str()]))
                .all(store.db())
                .await
                .unwrap();
            assert_eq!(authors.len(), 2, "{name}: nothing moved");
            let owner = work_identifiers::Entity::find()
                .filter(work_identifiers::Column::Value.eq(ORIGINAL_ID))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(owner.work_id, original, "{name}");
            assert_eq!(
                entity_merges::Entity::find()
                    .all(store.db())
                    .await
                    .unwrap()
                    .len(),
                0,
                "{name}"
            );
        }
    }
}

/// A review the person removed from one work does not hide the one they
/// wrote on the other, and what neither work could keep twice is kept once.
#[tokio::test]
async fn a_join_keeps_one_of_what_both_works_have() {
    let kit = sqlite::memory(Profile::FirstParty).await;
    let store = kit.store();
    let (original, translation) = two_works(store).await;
    let (ana, ben) = (person(store, "Ana").await, person(store, "Ben").await);
    for (user, removed) in [(ana, &original), (ben, &translation)] {
        removed_reviews::ActiveModel {
            user_id: Set(user),
            work_id: Set(removed.clone()),
            removed_at: Set(crate::store::now_str()),
        }
        .insert(store.db())
        .await
        .unwrap();
    }
    for (user, reviewed) in [(ana, &translation), (ben, &original)] {
        user_reviews::ActiveModel {
            user_id: Set(user),
            work_id: Set(reviewed.clone()),
            body: Set("Sand.".into()),
            updated_at: Set(crate::store::now_str()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
    }
    for work in [&original, &translation] {
        user_work_tags::ActiveModel {
            user_id: Set(ana),
            work_id: Set(work.clone()),
            tag_key: Set("classic".into()),
            tag: Set("Classic".into()),
        }
        .insert(store.db())
        .await
        .unwrap();
        embeddings::ActiveModel {
            target_kind: Set("work".into()),
            target_id: Set(work.clone()),
            model: Set("m".into()),
            revision: Set("1".into()),
            packs: Set(String::new()),
            dims: Set(1),
            vector: Set(vec![0; 4]),
            text_hash: Set("h".into()),
            created_at: Set(crate::store::now_str()),
            updated_at: Set(crate::store::now_str()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
    }
    store
        .add_work_identifier(&translation, WORK, ORIGINAL_ID)
        .await
        .unwrap();
    assert!(!exists(store, &translation).await);
    assert_eq!(
        removed_reviews::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .len(),
        0
    );
    let reviews = user_reviews::Entity::find().all(store.db()).await.unwrap();
    assert_eq!(reviews.len(), 2);
    assert!(reviews.iter().all(|r| r.work_id == original));
    let tags = user_work_tags::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].work_id, original);
    let vectors = embeddings::Entity::find().all(store.db()).await.unwrap();
    assert_eq!(vectors.len(), 1);
    assert_eq!(vectors[0].target_id, original);
    let queued = playback_queue::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert!(queued.is_empty());
}

/// Of two removals of a review the later stays, whichever work it is on.
#[tokio::test]
async fn a_join_keeps_the_later_removal_of_a_review_under_every_profile() {
    let (early, late) = ("2026-12-01T00:00:00Z", "2026-12-20T00:00:00Z");
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let (original, translation) = two_works(store).await;
        let (ana, ben) = (person(store, "Ana").await, person(store, "Ben").await);
        for (user, work, at) in [
            (ana, &original, early),
            (ana, &translation, late),
            (ben, &original, late),
            (ben, &translation, early),
        ] {
            removed_reviews::ActiveModel {
                user_id: Set(user),
                work_id: Set(work.clone()),
                removed_at: Set(at.into()),
            }
            .insert(store.db())
            .await
            .unwrap();
        }
        store
            .add_work_identifier(&translation, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        let removed = removed_reviews::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(removed.len(), 2, "{}", profile.name());
        assert!(
            removed
                .iter()
                .all(|r| r.work_id == original && r.removed_at == late),
            "{}",
            profile.name()
        );
    }
}

/// A linked person's words about the joined work stay theirs: the join
/// itself tells no library anything, a change still waiting goes out, and
/// removing the review later removes it where it was sent.
#[tokio::test]
async fn a_join_keeps_a_linked_persons_records_under_every_profile() {
    const LINK: &str = "library:lib-l";
    let wall_ms = || u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (original, translation) = two_works(store).await;
        let ana = person(store, "Ana").await;
        store.bind_person_link(LINK, ana).await.unwrap();
        review(store, ana, &translation, Some("Sand.")).await;
        store
            .materialize_person_changes("lib-b", wall_ms())
            .await
            .unwrap();
        let sent = store.person_outbox_page(LINK, 0).await.unwrap();
        assert_eq!(sent.records.len(), 1, "{name}");
        // A finish made just before the join has no record yet.
        finish(store, ana, &translation).await;

        store
            .add_work_identifier(&translation, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        assert!(!exists(store, &translation).await, "{name}");
        let records = person_records::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert!(
            records
                .iter()
                .all(|r| r.target.as_deref() == Some(original.as_str())),
            "{name}: {records:?}"
        );
        let waiting = person_changes::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert!(
            waiting.iter().all(|c| c.local_ref == original),
            "{name}: {waiting:?}"
        );

        store
            .materialize_person_changes("lib-b", wall_ms())
            .await
            .unwrap();
        let after = store.person_outbox_page(LINK, sent.next).await.unwrap();
        assert_eq!(after.records.len(), 1, "{name}: only the finish");
        assert!(
            matches!(
                after.records[0].record,
                bookclerk_node_proto::PersonState::TitleState { .. }
            ),
            "{name}"
        );

        review(store, ana, &original, None).await;
        store
            .materialize_person_changes("lib-b", wall_ms())
            .await
            .unwrap();
        let removed = store.person_outbox_page(LINK, after.next).await.unwrap();
        assert!(
            removed
                .records
                .iter()
                .any(|r| r.record.is_tombstone() && r.record.key() == sent.records[0].record.key()),
            "{name}: {:?}",
            removed.records
        );
    }
}

/// The survivor has the joined work's texts before the batch deletes them:
/// a join whose batch writes nothing loses none, and the next one finishes.
#[tokio::test]
async fn texts_are_kept_before_the_joined_work_goes_under_every_profile() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (original, translation) = two_works(store).await;
        store
            .set_work_enrichment(
                &translation,
                &crate::WorkEnrichment {
                    description: Some("Sand.".into()),
                    ..crate::WorkEnrichment::default()
                },
            )
            .await
            .unwrap();
        // Any write of the row between the read and the batch: here one that
        // the survivor's own text write sets off.
        store
            .db()
            .execute_unprepared(&format!(
                "CREATE TRIGGER late_write AFTER UPDATE OF description ON works \
                 WHEN NEW.id = '{original}' \
                 BEGIN UPDATE works SET updated_at = 'later' WHERE id = '{translation}'; END"
            ))
            .await
            .unwrap();
        let now = store
            .add_work_identifier(&translation, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        assert_eq!(now, translation, "{name}");
        assert!(exists(store, &translation).await, "{name}");
        let kept = |id: String| async move {
            works::Entity::find_by_id(id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .description
        };
        assert_eq!(kept(original.clone()).await.as_deref(), Some("Sand."));

        let now = store
            .add_work_identifier(&translation, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        assert_eq!(now, original, "{name}");
        assert!(!exists(store, &translation).await, "{name}");
        assert_eq!(kept(original).await.as_deref(), Some("Sand."), "{name}");
    }
}

/// Discover's kept titles lose the joined work at once, whether or not
/// somebody held the work it was joined into, and hold the survivor's as
/// the library has it once its row was refreshed.
#[tokio::test]
async fn kept_taste_titles_drop_the_joined_work_under_every_profile() {
    for profile in Profile::ALL {
        for survivor_held in [true, false] {
            let name = format!("{}, survivor held: {survivor_held}", profile.name());
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let (original, translation) = two_works(store).await;
            store
                .upsert_account("audible", "acct-1", "us", None, true, "audible")
                .await
                .unwrap();
            let mut held = vec![("B0JOIN0002", "Der Wüstenplanet", &translation)];
            if survivor_held {
                held.push(("B0JOIN0001", "Dune", &original));
            }
            for (product, title, work) in &held {
                let mut book = crate::store::NewBook::minimal(*product, "acct-1", "us", *title);
                book.asin = Some((*product).into());
                book.authors = Some("Frank Herbert".into());
                let row = store.upsert_book(&book).await.unwrap();
                let holds = store.work_of_holding(&row.holding_id).await.unwrap();
                assert_eq!(holds.as_ref(), Some(*work), "{name}");
                store
                    .refresh_taste_work_rows(&[(*work).clone()])
                    .await
                    .unwrap();
            }
            store.finish_library_index_build().await.unwrap();
            assert_eq!(
                store.taste_titles().await.unwrap().len(),
                held.len(),
                "{name}"
            );

            store
                .add_work_identifier(&translation, WORK, ORIGINAL_ID)
                .await
                .unwrap();
            assert!(!exists(store, &translation).await, "{name}");
            let kept = store.taste_titles().await.unwrap();
            assert!(
                kept.iter().all(|title| title.work_id != translation),
                "{name}: {kept:?}"
            );

            store
                .refresh_taste_work_rows(std::slice::from_ref(&original))
                .await
                .unwrap();
            let titles = store.taste_titles().await.unwrap();
            assert_eq!(titles.len(), 1, "{name}");
            assert_eq!(titles, store.read_taste_titles().await.unwrap(), "{name}");
        }
    }
}

/// A book only a Member's branch has reported never joins one the library
/// vouches for, whichever of them the provider named first. The library's
/// work takes the id from the other.
#[tokio::test]
async fn outside_word_never_joins_a_vouched_work_under_every_profile() {
    for profile in Profile::ALL {
        for outside_first in [true, false] {
            let name = format!("{}, outside first: {outside_first}", profile.name());
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let own = stored(store, &listing("B0JOIN0001", "Dune", "en", "Frank Herbert")).await;
            let mut claim = listing("B0JOIN0002", "Der Wüstenplanet", "de", "Frank Herbert");
            claim.reported_by = resolve::Reporter::Outside;
            let outside = stored(store, &claim).await;
            assert_ne!(own, outside, "{name}");

            let order = if outside_first {
                [&outside, &own]
            } else {
                [&own, &outside]
            };
            for work in order {
                let kept = store
                    .add_work_identifier(work, WORK, ORIGINAL_ID)
                    .await
                    .unwrap();
                assert_eq!(&kept, work, "{name}");
            }

            assert!(exists(store, &own).await, "{name}");
            assert!(exists(store, &outside).await, "{name}");
            let ids = work_identifiers::Entity::find()
                .all(store.db())
                .await
                .unwrap();
            assert_eq!(ids.len(), 1, "{name}");
            assert_eq!(ids[0].work_id, own, "{name}");
            assert_eq!(ids[0].vouched, 1, "{name}");
        }
    }
}

/// The library confirms two works while a join outside word led to merges
/// their authors in several batches: the batches still to come merge no
/// one, like the join itself.
#[tokio::test]
async fn a_join_of_works_confirmed_meanwhile_merges_no_authors_under_every_profile() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let (store, name) = (kit.store(), profile.name());
        let authors = ["Writer".to_string()];
        let own = [
            listing_by("B0JOIN0001", "Tales", "en", &authors),
            listing_by("B0JOIN0002", "Geschichten", "de", &authors),
        ];
        let mut ids = Vec::new();
        for listing in &own {
            let mut claim = listing.clone();
            claim.reported_by = resolve::Reporter::Outside;
            ids.push(stored(store, &claim).await);
        }
        let [survivor, loser] = [&ids[0], &ids[1]];
        let row = || async {
            works::Entity::find_by_id(loser.clone())
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
        };
        let read = row().await;
        assert_eq!(read.vouched, 0, "{name}");
        for listing in &own {
            stored(store, listing).await;
        }
        let confirmed = row().await;
        assert_eq!(confirmed.vouched, 1, "{name}");

        // One author's row on each work.
        let mut rows = Vec::new();
        for work in [survivor, loser] {
            let credit = credits::Entity::find()
                .filter(credits::Column::TargetKind.eq("work"))
                .filter(credits::Column::TargetId.eq(work))
                .filter(credits::Column::Role.eq("author"))
                .filter(credits::Column::Position.eq(0))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            rows.push(credit.contributor_id);
        }
        assert_ne!(rows[0], rows[1], "{name}: two rows for the author");
        let pairs = [EntityPair {
            table: crate::sql_plan::EntityTable::Contributor,
            loser_id: rows[1].clone(),
            survivor_id: rows[0].clone(),
        }];
        store
            .add_work_identifier(survivor, WORK, ORIGINAL_ID)
            .await
            .unwrap();
        let key = resolve::IdentifierKey::new(WORK, ORIGINAL_ID, None, "").unwrap();
        for (updated_at, merged) in [(&read.updated_at, 0), (&confirmed.updated_at, 1)] {
            let statements = pairs_ahead_statements(&JoinWrite {
                survivor,
                loser,
                loser_updated_at: updated_at,
                evidence: JoinEvidence::Identifier(&key),
                join_id: "join",
                now: "2026-12-28T00:00:00Z",
                pairs: &pairs,
                published: None,
            });
            store
                .execute_host_batch(crate::store_support::batch::request("ahead", statements))
                .await
                .unwrap();
            let merges = entity_merges::Entity::find().all(store.db()).await.unwrap();
            assert_eq!(merges.len(), merged, "{name}");
        }
    }
}
