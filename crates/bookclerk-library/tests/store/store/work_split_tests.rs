use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::*;
use crate::entities::{credits, domain_events, resolution_overrides, series_entries};
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile};
use crate::{FieldEdit, UserStateEdit};

#[test]
fn a_split_body_is_validated_like_the_route_reads_it() {
    let ok = parse_work_split_request(br#"{"expression_ids": ["b", "a", "b"]}"#).unwrap();
    assert_eq!(ok.expression_ids(), ["a", "b"], "sorted, distinct");
    let most: Vec<String> = (0..MAX_SPLIT_EXPRESSIONS)
        .map(|i| format!("e{i:03}"))
        .collect();
    let body = serde_json::json!({ "expression_ids": most }).to_string();
    assert_eq!(
        parse_work_split_request(body.as_bytes())
            .unwrap()
            .expression_ids()
            .len(),
        MAX_SPLIT_EXPRESSIONS
    );
    let longest = serde_json::json!({ "expression_ids": ["x".repeat(64)] }).to_string();
    assert!(parse_work_split_request(longest.as_bytes()).is_ok());
    let too_many: Vec<String> = (0..=MAX_SPLIT_EXPRESSIONS)
        .map(|i| format!("e{i:03}"))
        .collect();
    for refused in [
        serde_json::json!({ "expression_ids": too_many }).to_string(),
        serde_json::json!({ "expression_ids": [] }).to_string(),
        serde_json::json!({ "expression_ids": [""] }).to_string(),
        serde_json::json!({ "expression_ids": ["x".repeat(65)] }).to_string(),
        r#"{"expression_ids": ["a"], "extra": 1}"#.into(),
        r#"{"expression_ids": ["a"], "expression_ids": ["b"]}"#.into(),
        r#"[["a"]]"#.into(),
        r#"{"expression_ids": "a"}"#.into(),
        "{}".into(),
        "not json".into(),
    ] {
        assert!(
            matches!(
                parse_work_split_request(refused.as_bytes()),
                Err(LibraryError::Invalid(_))
            ),
            "{refused}"
        );
    }
}

/// A catalog listing of "Dune" by Frank Herbert in series "Dune": an
/// unabridged audiobook (`abridged` false) or an abridged one, each
/// with its own ASIN, so one work with two expressions.
fn dune(product: &str, abridged: bool) -> resolve::Listing {
    resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: "plugin:audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        abridgement: Some(if abridged {
            resolve::Abridgement::Abridged
        } else {
            resolve::Abridgement::Unabridged
        }),
        title: "Dune".into(),
        identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
        credits: vec![("Frank Herbert".into(), resolve::CreditRole::Author, None)],
        series: vec![("Dune".into(), Some("1".into()))],
        ..resolve::ListingDraft::default()
    })
    .unwrap()
}

/// The work, unabridged expression and abridged expression of two
/// recorded Dune listings.
async fn merged(store: &LibraryStore) -> (String, String, String) {
    let full = store
        .record_catalog_listing(&dune("FULL", false))
        .await
        .unwrap();
    let short = store
        .record_catalog_listing(&dune("SHORT", true))
        .await
        .unwrap();
    let full_edition = editions::Entity::find_by_id(full.listing.edition_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let short_edition = editions::Entity::find_by_id(short.listing.edition_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(full_edition.expression_id, short_edition.expression_id);
    let work = store
        .work_of_edition(&full_edition.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .work_of_edition(&short_edition.id)
            .await
            .unwrap()
            .as_deref(),
        Some(work.as_str()),
        "one work before the split"
    );
    (
        work,
        full_edition.expression_id,
        short_edition.expression_id,
    )
}

/// The work `expression_id` belongs to.
async fn work_of(store: &LibraryStore, expression_id: &str) -> String {
    expressions::Entity::find_by_id(expression_id.to_string())
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .work_id
}

#[tokio::test]
async fn a_split_moves_expressions_to_an_isolated_copy() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (work, full, short) = merged(store).await;
        let ana = store
            .create_user(UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        store
            .edit_user_title_state(
                ana.id,
                &work,
                &UserStateEdit {
                    is_finished: Some(true),
                    tags: FieldEdit::Set("classic".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();

        let outcome = store
            .split_work(&work, &[short.clone(), short.clone()], Some(ana.id))
            .await
            .unwrap();
        let SplitOutcome::Split { work_id: new } = outcome else {
            panic!("{name}: {outcome:?}");
        };
        assert_eq!(work_of(store, &short).await, new, "{name}");
        assert_eq!(work_of(store, &full).await, work, "{name}");

        let copy = works::Entity::find_by_id(new.clone())
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let original = works::Entity::find_by_id(work.clone())
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(copy.title, original.title, "{name}");
        assert_eq!(copy.match_key, original.match_key, "{name}");
        let authors = credits::Entity::find()
            .filter(credits::Column::TargetKind.eq("work"))
            .filter(credits::Column::TargetId.eq(new.as_str()))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(authors.len(), 1, "{name}: the author is copied");
        let series = series_entries::Entity::find()
            .filter(series_entries::Column::WorkId.eq(new.as_str()))
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(series.len(), 1, "{name}: the series entry is copied");
        let state = store.user_title_state(ana.id, &new).await.unwrap().unwrap();
        assert!(state.is_finished, "{name}: own state is copied");
        assert_eq!(state.tags.as_deref(), Some("classic"), "{name}");
        let isolated = resolution_overrides::Entity::find()
            .filter(resolution_overrides::Column::SubjectKind.eq("work"))
            .filter(resolution_overrides::Column::SubjectId.eq(new.as_str()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(isolated.action, "isolate", "{name}");
        assert_eq!(isolated.created_by_user_id, Some(ana.id), "{name}");
        let updated = crate::test_support::uncapped(
            domain_events::Entity::find()
                .filter(domain_events::Column::EventType.eq("edition_updated"))
                .filter(domain_events::Column::DedupKey.ends_with(isolated.revision.as_str()))
                .all(store.db()),
        )
        .await
        .unwrap();
        assert_eq!(updated.len(), 2, "{name}: one edition on each side");

        // A new listing with the same title joins the original work,
        // not the isolated copy.
        let again = store
            .record_catalog_listing(&dune("THIRD", false))
            .await
            .unwrap();
        assert_eq!(
            store
                .work_of_edition(&again.listing.edition_id)
                .await
                .unwrap()
                .as_deref(),
            Some(work.as_str()),
            "{name}"
        );
    }
}

/// The copy carries each person's shelf, reading days and review with the
/// times they changed; only the original's review may still be posted.
#[tokio::test]
async fn a_split_copies_reading_state_and_reviews_without_posting_them() {
    use crate::entities::{user_reviews, user_title_state};
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (work, _, short) = merged(store).await;
        let ana = store
            .create_user(UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        let ben = store
            .create_user(UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        store
            .edit_user_title_state(
                ana.id,
                &work,
                &UserStateEdit {
                    reading_status: FieldEdit::Set(crate::models::ReadingShelf::Read),
                    started_on: FieldEdit::Set("2026-01-02".into()),
                    finished_on: FieldEdit::Set("2026-01-09".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        for (user, post) in [(ana.id, true), (ben.id, false)] {
            store
                .write_user_review(
                    user,
                    &work,
                    Some(&crate::store::personal_merge::Review {
                        title: Some("Sand".into()),
                        text: format!("Review by {user}"),
                    }),
                    Some(post),
                )
                .await
                .unwrap();
        }
        // Ben's review is from before its change time was kept.
        user_reviews::Entity::update_many()
            .col_expr(
                user_reviews::Column::ChangedAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .filter(user_reviews::Column::UserId.eq(ben.id))
            .exec(store.db())
            .await
            .unwrap();

        let outcome = store
            .split_work(&work, std::slice::from_ref(&short), None)
            .await
            .unwrap();
        let SplitOutcome::Split { work_id: new } = outcome else {
            panic!("{name}: {outcome:?}");
        };

        let state = |work: &str| user_title_state::Entity::find_by_id((ana.id, work.to_string()));
        let old = state(&work).one(store.db()).await.unwrap().unwrap();
        let copy = state(&new).one(store.db()).await.unwrap().unwrap();
        assert_eq!(copy.reading_status.as_deref(), Some("read"), "{name}");
        assert_eq!(copy.started_on.as_deref(), Some("2026-01-02"), "{name}");
        assert!(old.reading_status_changed_at.is_some(), "{name}");
        assert!(old.reading_dates_changed_at.is_some(), "{name}");
        assert_eq!(
            user_title_state::Model {
                work_id: work.clone(),
                updated_at: old.updated_at.clone(),
                ..copy
            },
            old,
            "{name}: every field and change time is copied"
        );

        for (user, post) in [(ana.id, 1), (ben.id, 0)] {
            let review = |work: &str| user_reviews::Entity::find_by_id((user, work.to_string()));
            let old = review(&work).one(store.db()).await.unwrap().unwrap();
            let copy = review(&new).one(store.db()).await.unwrap().unwrap();
            assert_eq!(old.post_to_store, post, "{name}: the original keeps it");
            assert_eq!(copy.post_to_store, 0, "{name}: the copy is not posted");
            assert_eq!(copy.title, old.title, "{name}");
            assert_eq!(copy.body, old.body, "{name}");
            assert_eq!(
                copy.changed_at,
                old.changed_at.or(Some(old.updated_at)),
                "{name}: the split does not make the text look new"
            );
        }
    }
}

#[tokio::test]
async fn a_split_refuses_what_it_cannot_do() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (work, full, short) = merged(store).await;

        assert_eq!(
            store
                .split_work("nope", std::slice::from_ref(&short), None)
                .await
                .unwrap(),
            SplitOutcome::UnknownWork,
            "{name}"
        );
        assert_eq!(
            store.split_work(&work, &[], None).await.unwrap(),
            SplitOutcome::BadCount,
            "{name}"
        );
        let many: Vec<String> = (0..=MAX_SPLIT_EXPRESSIONS)
            .map(|n| format!("x{n}"))
            .collect();
        assert_eq!(
            store.split_work(&work, &many, None).await.unwrap(),
            SplitOutcome::BadCount,
            "{name}"
        );
        assert_eq!(
            store
                .split_work(&work, &[short.clone(), "elsewhere".into()], None)
                .await
                .unwrap(),
            SplitOutcome::NotOfWork(vec!["elsewhere".into()]),
            "{name}"
        );
        assert_eq!(
            store
                .split_work(&work, &[short.clone(), full.clone()], None)
                .await
                .unwrap(),
            SplitOutcome::WouldEmpty,
            "{name}"
        );
        assert_eq!(work_of(store, &short).await, work, "{name}: nothing moved");

        // The batch itself writes nothing once the work no longer has
        // another expression to keep.
        let statements = split_statements(&SplitWrite {
            work_id: &work,
            new_id: "new-work",
            moved: &[full.clone(), short.clone()],
            user_id: None,
            revision: "r1",
            now: &now_str(),
            published: Vec::new(),
        });
        store
            .execute_host_batch(batch::request("split-all", statements))
            .await
            .unwrap();
        assert!(
            works::Entity::find_by_id("new-work".to_string())
                .one(store.db())
                .await
                .unwrap()
                .is_none(),
            "{name}"
        );
        assert_eq!(work_of(store, &full).await, work, "{name}");
    }
}

/// The most expressions a split may name, each with the longest id the
/// body admits, move in one host batch under every profile: the D1-era
/// cap of 12 is gone and the widest statement still fits the minimums.
#[tokio::test]
async fn the_most_expressions_a_split_names_move_in_one_batch_under_every_profile() {
    use sea_orm::{ActiveValue::Set, PaginatorTrait};
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let (work, full, short) = merged(store).await;
        let extra: Vec<String> = (1..MAX_SPLIT_EXPRESSIONS)
            .map(|i| format!("{i:0>width$}", width = MAX_SPLIT_EXPRESSION_ID_BYTES))
            .collect();
        for part in extra.chunks(64) {
            expressions::Entity::insert_many(part.iter().map(|id| expressions::ActiveModel {
                id: Set(id.clone()),
                work_id: Set(work.clone()),
                kind: Set("narration".into()),
                language: Set(Some("en".into())),
                abridgement: Set("unknown".into()),
                credit_key: Set(String::new()),
                created_at: Set(now_str()),
                updated_at: Set(now_str()),
            }))
            .exec(store.db())
            .await
            .unwrap();
        }
        let mut moved = extra;
        moved.push(short);
        assert_eq!(moved.len(), MAX_SPLIT_EXPRESSIONS, "{name}");
        let batches = kit.batch_sizes().len();
        let outcome = store.split_work(&work, &moved, None).await.unwrap();
        assert!(
            matches!(outcome, SplitOutcome::Split { .. }),
            "{name}: {outcome:?}"
        );
        assert_eq!(kit.batch_sizes().len() - batches, 1, "{name}: one batch");
        let left = expressions::Entity::find()
            .filter(expressions::Column::WorkId.eq(work.as_str()))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(left, 1, "{name}: only the unabridged expression stays");
        assert_eq!(work_of(store, &full).await, work, "{name}");
    }
}
