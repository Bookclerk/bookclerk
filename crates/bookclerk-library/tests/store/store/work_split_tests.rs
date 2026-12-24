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
    merged_as(store, "FULL", "SHORT").await
}

/// [`merged`] with the two listings' ASINs.
async fn merged_as(
    store: &LibraryStore,
    full_asin: &str,
    short_asin: &str,
) -> (String, String, String) {
    let full = store
        .record_catalog_listing(&dune(full_asin, false))
        .await
        .unwrap();
    let short = store
        .record_catalog_listing(&dune(short_asin, true))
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

        for (user, post) in [(ana.id, Some(1)), (ben.id, Some(0))] {
            let review = |work: &str| user_reviews::Entity::find_by_id((user, work.to_string()));
            let old = review(&work).one(store.db()).await.unwrap().unwrap();
            let copy = review(&new).one(store.db()).await.unwrap().unwrap();
            assert_eq!(old.post_to_store, post, "{name}: the original keeps it");
            assert_eq!(
                copy.post_to_store, None,
                "{name}: no choice made for the copy"
            );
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

/// The ASIN of the unabridged Dune, the one the merged work's records are
/// keyed by.
const FULL_ASIN: &str = "B0SPLIT001";
/// The ASIN of the abridged Dune.
const SHORT_ASIN: &str = "B0SPLIT002";

/// One linked library of the split tests.
struct Linked {
    /// Its store.
    store: LibraryStore,
    /// The person's user id there.
    user: i64,
    /// Its library id, the origin of its records.
    origin: &'static str,
    /// The link it exchanges the person's state over.
    link: &'static str,
    /// The unabridged expression.
    full: String,
    /// The abridged expression.
    short: String,
}

impl Linked {
    /// A library that holds both Dunes as one work.
    async fn new(profile: Profile, origin: &'static str, link: &'static str) -> Self {
        let store = sqlite::memory(profile).await.into_store();
        let user = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        let (_, full, short) = merged_as(&store, FULL_ASIN, SHORT_ASIN).await;
        store.bind_person_link(link, user).await.unwrap();
        Self {
            store,
            user,
            origin,
            link,
            full,
            short,
        }
    }

    /// Splits `moved` off its work.
    async fn split(&self, moved: &str) {
        let work = work_of(&self.store, moved).await;
        let outcome = self
            .store
            .split_work(&work, &[moved.to_string()], None)
            .await
            .unwrap();
        assert!(matches!(outcome, SplitOutcome::Split { .. }), "{outcome:?}");
    }

    /// Saves the person's shelf, rating and review, posted or not, on the
    /// work of `expression`.
    async fn record(&self, expression: &str, text: &str, post: bool) {
        let work = work_of(&self.store, expression).await;
        self.store
            .edit_title_state_and_review(
                self.user,
                &work,
                &UserStateEdit {
                    reading_status: FieldEdit::Set(crate::models::ReadingShelf::Read),
                    finished_on: FieldEdit::Set("2026-01-09".into()),
                    rating_overall: FieldEdit::Set(4.5),
                    ..UserStateEdit::default()
                },
                Some((
                    Some(&crate::store::personal_merge::Review {
                        title: None,
                        text: text.into(),
                    }),
                    Some(post),
                )),
            )
            .await
            .unwrap();
    }

    /// The review on the work of `expression`: its text and whether it may
    /// be posted.
    async fn review(&self, expression: &str) -> Option<(String, bool)> {
        let work = work_of(&self.store, expression).await;
        self.store
            .user_review(self.user, &work)
            .await
            .unwrap()
            .map(|r| (r.review.text, r.post_to_store))
    }

    /// The title-state row on the work of `expression`.
    async fn state(&self, expression: &str) -> Option<crate::entities::user_title_state::Model> {
        let work = work_of(&self.store, expression).await;
        crate::entities::user_title_state::Entity::find_by_id((self.user, work))
            .one(self.store.db())
            .await
            .unwrap()
    }

    /// Turns local writes into records and answers what waits on the link,
    /// taking it off.
    async fn outgoing(&self) -> Vec<bookclerk_node_proto::PersonRecord> {
        self.store
            .materialize_person_changes(self.origin, wall_ms())
            .await
            .unwrap();
        let page = self.store.person_outbox_page(self.link, 0).await.unwrap();
        self.store
            .person_outbox_page(self.link, page.next)
            .await
            .unwrap();
        assert_eq!(
            bookclerk_node_proto::person_records_problem(&page.records, wall_ms()),
            None
        );
        page.records
    }

    /// Sends what waits here to `other`, which writes it.
    async fn send(&self, other: &Self) -> usize {
        let records = self.outgoing().await;
        other
            .store
            .materialize_person_changes(other.origin, wall_ms())
            .await
            .unwrap();
        other
            .store
            .receive_person_records(other.link, other.user, &records)
            .await
            .unwrap();
        other.apply().await;
        records.len()
    }

    /// Writes the records that wait here.
    async fn apply(&self) {
        self.store.apply_pending_person_records(None).await.unwrap();
    }
}

/// Wall-clock milliseconds.
fn wall_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap()
}

/// A review's text and posting choice as [`Linked::review`] answers them.
fn said(text: &str, post: bool) -> Option<(String, bool)> {
    Some((text.to_string(), post))
}

/// Whichever title moves, a library with two works hears of the one it had
/// nothing for, with the original change times, and only the review it had
/// may be posted.
#[tokio::test]
async fn a_split_reaches_a_library_with_separate_works_under_every_profile() {
    for profile in Profile::ALL {
        for move_full in [false, true] {
            let name = format!("{}, full moved: {move_full}", profile.name());
            let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
            let lib = Linked::new(profile, "lib-l", "node:n1").await;
            lib.split(&lib.short).await;
            branch.record(&branch.full, "Sand.", true).await;
            assert_eq!(branch.send(&lib).await, 2, "{name}");
            assert_eq!(lib.review(&lib.full).await, said("Sand.", true), "{name}");
            assert_eq!(lib.review(&lib.short).await, None, "{name}");

            let moved = if move_full {
                &branch.full
            } else {
                &branch.short
            };
            branch.split(moved).await;
            assert_eq!(branch.send(&lib).await, 2, "{name}: one state, one review");

            assert_eq!(lib.review(&lib.full).await, said("Sand.", true), "{name}");
            assert_eq!(lib.review(&lib.short).await, said("Sand.", false), "{name}");
            let (from, to) = (
                branch.state(&branch.short).await.unwrap(),
                lib.state(&lib.short).await.expect("state crossed"),
            );
            assert_eq!(to.reading_status.as_deref(), Some("read"), "{name}");
            assert_eq!(to.finished_on.as_deref(), Some("2026-01-09"), "{name}");
            assert_eq!(to.rating_overall, Some(4.5), "{name}");
            let ms = |at: Option<String>| {
                chrono::DateTime::parse_from_rfc3339(&at.unwrap())
                    .unwrap()
                    .timestamp_millis()
            };
            assert_eq!(
                ms(to.reading_status_changed_at),
                ms(from.reading_status_changed_at),
                "{name}"
            );
            assert!(lib.outgoing().await.is_empty(), "{name}: no echo");
            assert!(branch.outgoing().await.is_empty(), "{name}: sent once");

            // From here each work's own changes reach its own book.
            let old = branch.full.clone();
            let work = work_of(&branch.store, &branch.short).await;
            branch
                .store
                .write_user_review(branch.user, &work, None, None)
                .await
                .unwrap();
            branch.send(&lib).await;
            assert_eq!(lib.review(&lib.short).await, None, "{name}");
            assert_eq!(lib.review(&lib.full).await, said("Sand.", true), "{name}");
            let work = work_of(&branch.store, &old).await;
            branch
                .store
                .write_user_review(branch.user, &work, None, None)
                .await
                .unwrap();
            branch.send(&lib).await;
            assert_eq!(lib.review(&lib.full).await, None, "{name}");
        }
    }
}

/// A library that still holds both titles as one work keeps the choice to
/// post, also when it is linked only after the split.
#[tokio::test]
async fn a_split_keeps_the_posting_choice_where_the_titles_are_one_work_under_every_profile() {
    for profile in Profile::ALL {
        for move_full in [false, true] {
            let name = format!("{}, full moved: {move_full}", profile.name());
            let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
            let lib = Linked::new(profile, "lib-l", "node:n1").await;
            branch.record(&branch.full, "Sand.", true).await;
            branch.send(&lib).await;
            let moved = if move_full {
                &branch.full
            } else {
                &branch.short
            };
            branch.split(moved).await;
            branch.send(&lib).await;
            assert_eq!(lib.review(&lib.full).await, said("Sand.", true), "{name}");

            // Unticking there still crosses back.
            lib.record(&lib.full, "Sand.", false).await;
            lib.send(&branch).await;
            assert_eq!(
                branch.review(&branch.full).await,
                said("Sand.", false),
                "{name}"
            );

            // Bound for the first time after the split: every row is new.
            let mut late = Linked::new(profile, "lib-b", "library:lib-l").await;
            late.store.forget_person_link(late.link).await.unwrap();
            late.record(&late.full, "Sand.", true).await;
            let moved = if move_full { &late.full } else { &late.short };
            late.split(moved).await;
            late.link = "library:lib-m";
            late.store
                .bind_person_link(late.link, late.user)
                .await
                .unwrap();
            let other = Linked::new(profile, "lib-m", "node:n2").await;
            late.send(&other).await;
            assert_eq!(
                other.review(&other.full).await,
                said("Sand.", true),
                "{name}"
            );
        }
    }
}

/// What the person said about the split-off book on another library, or
/// changed there since, is not replaced by the copy.
#[tokio::test]
async fn a_split_copy_never_replaces_what_the_person_said_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
        let lib = Linked::new(profile, "lib-l", "node:n1").await;
        lib.split(&lib.short).await;
        lib.record(&lib.short, "The short one drags.", false).await;
        lib.send(&branch).await;
        branch.record(&branch.full, "Sand.", true).await;
        branch.send(&lib).await;
        branch.split(&branch.short).await;
        // The shelf and rating are the library's own words about the short
        // one, which the branch only repeated: they are not sent back.
        assert_eq!(branch.send(&lib).await, 0, "{name}");
        assert!(lib.state(&lib.full).await.is_none(), "{name}");
        // The branch has them back too, instead of the copy.
        branch.apply().await;
        assert_eq!(
            branch.review(&branch.short).await,
            said("The short one drags.", false),
            "{name}"
        );
        assert_eq!(
            branch.review(&branch.full).await,
            said("Sand.", true),
            "{name}"
        );
        assert!(branch.outgoing().await.is_empty(), "{name}");
        assert_eq!(
            lib.review(&lib.short).await,
            said("The short one drags.", false),
            "{name}"
        );
        assert_eq!(lib.review(&lib.full).await, said("Sand.", true), "{name}");

        // Changed there after the original was last written, not yet sent
        // when the split happened: the copy is the older one.
        let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
        let lib = Linked::new(profile, "lib-l", "node:n1").await;
        lib.split(&lib.short).await;
        branch.record(&branch.full, "Sand.", true).await;
        branch.send(&lib).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        lib.record(&lib.short, "Better than the long one.", false)
            .await;
        branch.split(&branch.short).await;
        branch.send(&lib).await;
        assert_eq!(
            lib.review(&lib.short).await,
            said("Better than the long one.", false),
            "{name}"
        );
    }
}

/// Removing the copy leaves the review on a library that holds both titles
/// as one work; removing the original's still removes it.
#[tokio::test]
async fn removing_a_split_copy_keeps_the_review_of_a_joined_work_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
        let lib = Linked::new(profile, "lib-l", "node:n1").await;
        branch.record(&branch.full, "Sand.", true).await;
        branch.send(&lib).await;
        branch.split(&branch.short).await;
        branch.send(&lib).await;
        for (expression, left) in [(&branch.short, said("Sand.", true)), (&branch.full, None)] {
            let work = work_of(&branch.store, expression).await;
            branch
                .store
                .write_user_review(branch.user, &work, None, None)
                .await
                .unwrap();
            assert_eq!(branch.send(&lib).await, 1, "{name}");
            assert_eq!(lib.review(&lib.full).await, left, "{name}");
        }
    }
}

/// Removing the review where both titles are one work removes the split's
/// copy of it too, whichever title moved.
#[tokio::test]
async fn removing_the_review_of_a_joined_work_removes_both_copies_under_every_profile() {
    for profile in Profile::ALL {
        for move_full in [false, true] {
            let name = format!("{}, full moved: {move_full}", profile.name());
            let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
            let lib = Linked::new(profile, "lib-l", "node:n1").await;
            branch.record(&branch.full, "Sand.", true).await;
            branch.send(&lib).await;
            let moved = if move_full {
                &branch.full
            } else {
                &branch.short
            };
            branch.split(moved).await;
            branch.send(&lib).await;
            let work = work_of(&lib.store, &lib.full).await;
            lib.store
                .write_user_review(lib.user, &work, None, None)
                .await
                .unwrap();
            lib.send(&branch).await;
            assert_eq!(branch.review(&branch.full).await, None, "{name}");
            assert_eq!(branch.review(&branch.short).await, None, "{name}");
        }
    }
}

/// Two works that share their only name (an ISBN) share a record: removing
/// the copy says nothing about the original.
#[tokio::test]
async fn removing_a_copy_that_shares_its_name_keeps_the_original_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let mut branch = Linked::new(profile, "lib-b", "library:lib-l").await;
        crate::entities::edition_identifiers::Entity::delete_many()
            .exec(branch.store.db())
            .await
            .unwrap();
        for expression in [&branch.full, &branch.short] {
            let edition = editions::Entity::find()
                .filter(editions::Column::ExpressionId.eq(expression.as_str()))
                .one(branch.store.db())
                .await
                .unwrap()
                .unwrap();
            branch
                .store
                .execute_host_batch(batch::request(
                    &format!("isbn-{expression}"),
                    vec![batch::exec(
                        "INSERT INTO edition_identifiers \
                         (edition_id, scheme, value, marketplace, strength, created_at) \
                         VALUES (?, 'isbn', '9780000000002', '', 'weak', ?)",
                        vec![batch::text(&edition.id), batch::text(&now_str())],
                    )],
                ))
                .await
                .unwrap();
        }
        branch.record(&branch.full, "Sand.", true).await;
        assert_eq!(branch.outgoing().await.len(), 2, "{name}");
        let short = std::mem::take(&mut branch.short);
        branch.split(&short).await;
        assert!(branch.outgoing().await.is_empty(), "{name}: one name");
        let work = work_of(&branch.store, &short).await;
        branch
            .store
            .write_user_review(branch.user, &work, None, None)
            .await
            .unwrap();
        assert!(branch.outgoing().await.is_empty(), "{name}");
        assert_eq!(
            branch.review(&branch.full).await,
            said("Sand.", true),
            "{name}"
        );
    }
}

/// Settling one work's changes leaves the others waiting.
#[tokio::test]
async fn one_works_changes_settle_ahead_of_the_rest() {
    use crate::entities::person_changes;
    use sea_orm::PaginatorTrait as _;
    let side = Linked::new(Profile::FirstParty, "lib-b", "library:lib-l").await;
    side.split(&side.short).await;
    side.record(&side.short, "Short.", false).await;
    side.record(&side.full, "Full.", false).await;
    let work = work_of(&side.store, &side.full).await;
    let stored = side
        .store
        .settle_work_changes(&work, side.origin, wall_ms())
        .await
        .unwrap();
    assert_eq!(stored, 2);
    let left = person_changes::Entity::find()
        .filter(person_changes::Column::LocalRef.ne(work.as_str()))
        .count(side.store.db())
        .await
        .unwrap();
    assert_eq!(left, 2, "the short one's still wait");
}

/// State that came over a link stays that link's after a split: an edit
/// made there meanwhile wins, a later one lands on its own book, and
/// leaving takes both copies back.
#[tokio::test]
async fn a_split_of_state_from_a_link_stays_with_the_link_under_every_profile() {
    for profile in Profile::ALL {
        for move_full in [false, true] {
            let name = format!("{}, full moved: {move_full}", profile.name());
            let branch = Linked::new(profile, "lib-b", "library:lib-l").await;
            let lib = Linked::new(profile, "lib-l", "node:n1").await;
            lib.record(&lib.full, "Sand.", true).await;
            lib.send(&branch).await;
            lib.record(&lib.full, "More sand.", true).await;
            let moved = if move_full {
                &branch.full
            } else {
                &branch.short
            };
            branch.split(moved).await;
            assert_eq!(branch.send(&lib).await, 0, "{name}: nothing to tell");
            assert_eq!(
                lib.review(&lib.full).await,
                said("More sand.", true),
                "{name}"
            );

            lib.send(&branch).await;
            assert_eq!(
                branch.review(&branch.full).await,
                said("More sand.", true),
                "{name}"
            );
            // The original keeps the tick, whichever title that is.
            assert_eq!(
                branch.review(&branch.short).await,
                said("Sand.", move_full),
                "{name}"
            );

            branch.store.forget_person_link(branch.link).await.unwrap();
            assert_eq!(branch.review(&branch.full).await, None, "{name}");
            assert_eq!(branch.review(&branch.short).await, None, "{name}");
        }
    }
}

/// A split whose person has no link marks nothing, and a change made after
/// the split is the person's own.
#[tokio::test]
async fn a_split_marks_only_linked_people_and_a_later_change_is_theirs() {
    use crate::entities::person_changes;
    let side = Linked::new(Profile::FirstParty, "lib-b", "library:lib-l").await;
    let ben = side
        .store
        .create_user(UserRole::Member, Some("Ben"), None)
        .await
        .unwrap()
        .id;
    side.record(&side.full, "Sand.", true).await;
    side.outgoing().await;
    let work = work_of(&side.store, &side.full).await;
    side.store
        .edit_user_title_state(
            ben,
            &work,
            &UserStateEdit {
                is_finished: Some(true),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    side.split(&side.short).await;
    let markers = person_changes::Entity::find()
        .all(side.store.db())
        .await
        .unwrap();
    assert_eq!(markers.len(), 4, "both works, both kinds: {markers:?}");
    assert!(markers
        .iter()
        .all(|m| m.user_id == side.user && !m.split_with.is_empty()));

    side.record(&side.short, "Own words.", true).await;
    let new = work_of(&side.store, &side.short).await;
    let own = person_changes::Entity::find()
        .filter(person_changes::Column::LocalRef.eq(new.as_str()))
        .all(side.store.db())
        .await
        .unwrap();
    assert!(own.iter().all(|m| m.split_with.is_empty()), "{own:?}");
    let sent = side.outgoing().await;
    let ticked = sent.iter().any(|r| {
        matches!(
            &r.record,
            bookclerk_node_proto::PersonState::Review { state: Some(review), .. }
                if review.text == "Own words." && review.post_to_store == Some(true)
        )
    });
    assert!(ticked, "{sent:?}");
}
