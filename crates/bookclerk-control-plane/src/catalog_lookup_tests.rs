//! Catalog lookup between libraries: the library stores questions per
//! branch and sends each once (again after the resend window), the branch
//! answers by identifier from the books its listing settings allow, and the
//! library keeps only answers that land on a stored edition of the asked
//! work, as `branch:<node>` listings that later answers can expire.

use bookclerk_node_proto::{
    Availability, CatalogMetadata, LookupAnswer, LookupEdition, LookupIdentifier,
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, PaginatorTrait};

use super::*;
use crate::entities::{node_credentials, nodes};
use crate::master_key::master_key_test_lock_async;
use crate::models::UserRole;
use crate::store::{LibraryStore, NewBook};
use crate::{set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule};

const PLUGIN: &str = "path:file:///tmp/store#audible";
const BRANCH: &str = "branch-b";

async fn store_in(dir: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.join("library.db"))
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    crate::configure_master_key(dir).expect("master key");
    LibraryStore::from_connection(db)
}

async fn add_branch(store: &LibraryStore, node_id: &str, owner: i64) {
    let now = Utc::now().to_rfc3339();
    nodes::ActiveModel {
        node_id: Set(node_id.into()),
        library_id: Set("library".into()),
        created_at: Set(now.clone()),
        incarnation: Set("test".into()),
        heartbeat_at: Set(now.clone()),
        software_version: Set("1.0.0".into()),
        schema_state: Set("current".into()),
        compatible: Set(1),
        target: Set(String::new()),
        labels_json: Set("[]".into()),
        kind: Set("branch".into()),
        owner_user_id: Set(Some(owner)),
        owner_confirmed: Set(1),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    node_credentials::ActiveModel {
        node_id: Set(node_id.into()),
        sign_public_key: Set(vec![1; 32]),
        box_public_key: Set(vec![2; 32]),
        link_id: Set(format!("link-{node_id}")),
        enrolled_at: Set(now),
        revoked_at: Set(None),
        last_connected_at: Set(None),
    }
    .insert(store.db())
    .await
    .unwrap();
}

fn book(account: &str, asin: &str, title: &str) -> NewBook {
    NewBook {
        product_id: asin.into(),
        plugin_key: PLUGIN.into(),
        source: "audible".into(),
        account_id: account.into(),
        asin: Some(asin.into()),
        isbn: None,
        marketplace: "us".into(),
        title: title.into(),
        authors: Some("Ann Author".into()),
        narrators: Some("Ned Narrator".into()),
        series: None,
        series_index: None,
        series_asin: None,
        purchased_at: None,
        publisher: None,
        length_minutes: Some(600),
        is_abridged: false,
        content_kind: "book".into(),
        categories: None,
        subtitle: None,
        published_at: None,
    }
}

/// Records `asin` as a book of `user` (on their own account) and returns
/// its work id.
async fn hold(store: &LibraryStore, user: i64, account: &str, asin: &str) -> String {
    store
        .upsert_account(PLUGIN, account, "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, PLUGIN, account, "test")
        .await
        .unwrap();
    let record = store
        .upsert_book(&book(account, asin, &format!("Title {asin}")))
        .await
        .unwrap();
    store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// A library with a member who owns branch node [`BRANCH`].
async fn library(dir: &std::path::Path) -> (LibraryStore, i64) {
    let store = store_in(dir).await;
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    add_branch(&store, BRANCH, member).await;
    (store, member)
}

fn edition(asin: &str) -> LookupEdition {
    LookupEdition {
        store: "audible".into(),
        marketplace: "us".into(),
        product_id: asin.into(),
        availability: Availability::Owned,
        formats: Vec::new(),
        metadata: CatalogMetadata {
            title: format!("Title {asin}"),
            authors: Some("Ann Author".into()),
            narrators: Some("Ned Narrator".into()),
            asin: Some(asin.into()),
            ..CatalogMetadata::default()
        },
    }
}

async fn recorded(
    store: &LibraryStore,
    answers: &[LookupAnswer],
    missing: &[String],
) -> AnswerReport {
    match record_answers(store, BRANCH, answers, missing)
        .await
        .unwrap()
    {
        AnswersRecorded::Recorded(report) => report,
        other => panic!("expected the answers recorded: {other:?}"),
    }
}

#[tokio::test]
async fn questions_go_out_once_and_answers_become_branch_listings() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    let work = hold(&store, member, "riley-acct", "B0ASIN0001").await;

    let asked = ask_branches(&store, &[work.clone(), "no-such-work".into()])
        .await
        .unwrap();
    assert_eq!(
        asked,
        AskReport {
            branches: 1,
            asked: 1
        }
    );

    let questions = pending_questions(&store, BRANCH).await.unwrap().unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].work, work);
    assert!(questions[0].identifiers.iter().any(|id| {
        id.scheme == LookupScheme::Asin && id.value == "B0ASIN0001" && id.marketplace == "us"
    }));
    assert_eq!(questions[0].problem(), None);
    // Sent: not sent again within the resend window.
    assert!(pending_questions(&store, BRANCH)
        .await
        .unwrap()
        .unwrap()
        .is_empty());

    let report = recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![edition("B0ASIN0001")],
        }],
        &[],
    )
    .await;
    assert_eq!(report.works, 1);
    assert_eq!(report.listings, 1);
    assert_eq!(report.dropped, 0);

    let listings = branch_listings_for_works(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    assert_eq!(listings.len(), 1);
    assert_eq!(listings[0].node_id, BRANCH);
    assert_eq!(listings[0].work_id, work);
    assert_eq!(listings[0].store, "audible");
    assert_eq!(listings[0].product_id, "B0ASIN0001");

    // Answered recently: asking again changes nothing.
    let again = ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    assert_eq!(again.asked, 0);
    // A second answer for a settled question is dropped.
    let late = recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![edition("B0ASIN0001")],
        }],
        &[],
    )
    .await;
    assert_eq!((late.works, late.listings, late.dropped), (0, 0, 1));
}

#[tokio::test]
async fn answers_off_the_asked_work_are_dropped_and_missing_expires() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    let work = hold(&store, member, "riley-acct", "B0ASIN0001").await;
    let other = hold(&store, member, "riley-acct", "B0ASIN0002").await;
    assert_ne!(work, other);

    ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    pending_questions(&store, BRANCH).await.unwrap().unwrap();
    // An edition of another work, and one this library has never seen
    // (it would need a new edition, so a title match), are both dropped.
    let report = recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![
                edition("B0ASIN0001"),
                edition("B0ASIN0002"),
                edition("B0UNKNOWN9"),
            ],
        }],
        &[],
    )
    .await;
    assert_eq!((report.listings, report.dropped), (1, 2));
    assert!(
        branch_listings_for_works(&store, std::slice::from_ref(&other))
            .await
            .unwrap()
            .is_empty()
    );

    // Asked again later, the branch no longer has it: the listing expires.
    let old = stamp(Utc::now() - LOOKUP_ANSWER_TTL - chrono::Duration::minutes(1));
    run_batches(
        &store,
        "test",
        vec![exec(
            "UPDATE catalog_lookups SET answered_at = ?",
            vec![text(&old)],
        )],
    )
    .await
    .unwrap();
    assert_eq!(
        ask_branches(&store, std::slice::from_ref(&work))
            .await
            .unwrap()
            .asked,
        1
    );
    pending_questions(&store, BRANCH).await.unwrap().unwrap();
    let gone = recorded(&store, &[], std::slice::from_ref(&work)).await;
    assert_eq!((gone.works, gone.expired), (1, 1));
    assert!(
        branch_listings_for_works(&store, std::slice::from_ref(&work))
            .await
            .unwrap()
            .is_empty()
    );
}

/// An edition a branch names by ISBN only (a Libro.fm title) is kept on
/// the one edition of the asked work that carries that ISBN here, without
/// the resolver and without creating anything (#926). An ISBN no edition
/// of the work carries is still dropped.
#[tokio::test]
async fn an_isbn_only_answer_lands_on_the_edition_with_that_isbn() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    store
        .upsert_account(PLUGIN, "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, PLUGIN, "riley-acct", "test")
        .await
        .unwrap();
    let record = store
        .upsert_book(&NewBook {
            isbn: Some("978-0-306-40615-7".into()),
            ..book("riley-acct", "B0ASIN0001", "Title B0ASIN0001")
        })
        .await
        .unwrap();
    let work = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let editions_before = crate::entities::editions::Entity::find()
        .count(store.db())
        .await
        .unwrap();

    ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    pending_questions(&store, BRANCH).await.unwrap().unwrap();
    let by_isbn = |isbn: &str| LookupEdition {
        store: "libro".into(),
        marketplace: String::new(),
        product_id: isbn.into(),
        availability: Availability::Owned,
        formats: Vec::new(),
        metadata: CatalogMetadata {
            title: "Title B0ASIN0001".into(),
            authors: Some("Ann Author".into()),
            isbn: Some(isbn.into()),
            ..CatalogMetadata::default()
        },
    };
    let report = recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![by_isbn("9780306406157"), by_isbn("9781861972712")],
        }],
        &[],
    )
    .await;
    assert_eq!((report.listings, report.dropped), (1, 1));
    let listings = branch_listings_for_works(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    assert_eq!(listings.len(), 1);
    assert_eq!(listings[0].store, "libro");
    assert_eq!(listings[0].product_id, "9780306406157");
    assert_eq!(
        crate::entities::editions::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        editions_before,
        "no edition was created"
    );
}

/// An ISBN two editions of the asked work carry places no answer, read in
/// pages of one row under a plugin that returns one row per reply.
#[tokio::test]
async fn an_isbn_on_two_editions_of_the_work_is_dropped() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    let mut caps = store.db_capabilities().clone();
    caps.max_result_rows = 1;
    let store = store.with_db_capabilities(caps);
    store
        .upsert_account(PLUGIN, "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, PLUGIN, "riley-acct", "test")
        .await
        .unwrap();
    let record = store
        .upsert_book(&NewBook {
            isbn: Some("978-0-306-40615-7".into()),
            ..book("riley-acct", "B0ASIN0001", "Title B0ASIN0001")
        })
        .await
        .unwrap();
    let work = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    // A second edition of the same work carrying the same ISBN.
    let isbn_row = crate::entities::edition_identifiers::Entity::find()
        .filter(crate::entities::edition_identifiers::Column::Scheme.eq("isbn"))
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut twin = crate::entities::editions::Entity::find_by_id(isbn_row.edition_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    twin.id = "twin-edition".into();
    crate::entities::editions::ActiveModel::from(twin)
        .reset_all()
        .insert(store.db())
        .await
        .unwrap();
    let mut twin_isbn = isbn_row.clone();
    twin_isbn.edition_id = "twin-edition".into();
    crate::entities::edition_identifiers::ActiveModel::from(twin_isbn)
        .reset_all()
        .insert(store.db())
        .await
        .unwrap();

    ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    pending_questions(&store, BRANCH).await.unwrap().unwrap();
    let report = recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![LookupEdition {
                store: "libro".into(),
                marketplace: String::new(),
                product_id: "9780306406157".into(),
                availability: Availability::Owned,
                formats: Vec::new(),
                metadata: CatalogMetadata {
                    title: "Title B0ASIN0001".into(),
                    isbn: Some("9780306406157".into()),
                    ..CatalogMetadata::default()
                },
            }],
        }],
        &[],
    )
    .await;
    assert_eq!((report.listings, report.dropped), (0, 1));
}

#[tokio::test]
async fn an_untrusted_node_gets_no_questions_and_records_nothing() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    // A patron with a reading limit has a branch that is asked nothing.
    assert_eq!(trusted_branches(&store).await.unwrap(), [BRANCH]);
    let scope = PatronScope {
        rules: vec![ScopeRule {
            field: ScopeField::Genre,
            value: "Horror".into(),
            effect: RuleEffect::Exclude,
        }],
        explicit: Default::default(),
    };
    set_patron_scope(&store, member, Some(scope)).await.unwrap();
    assert!(trusted_branches(&store).await.unwrap().is_empty());
    assert_eq!(
        pending_questions(&store, BRANCH).await.unwrap(),
        Some(Vec::new())
    );
    assert_eq!(
        record_answers(&store, BRANCH, &[], &[]).await.unwrap(),
        AnswersRecorded::Refused("reading_limit")
    );
    assert_eq!(pending_questions(&store, "stranger").await.unwrap(), None);
    assert_eq!(
        record_answers(&store, "stranger", &[], &[]).await.unwrap(),
        AnswersRecorded::Refused("not_a_branch")
    );
    let bad = LookupAnswer {
        work: "w w".into(),
        editions: vec![edition("B0ASIN0001")],
    };
    assert!(matches!(
        record_answers(&store, BRANCH, &[bad], &[]).await,
        Err(LibraryError::Invalid(_))
    ));
}

#[tokio::test]
async fn an_answer_to_a_question_not_yet_sent_is_dropped() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    let work = hold(&store, member, "riley-acct", "B0ASIN0001").await;
    ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    let answer = LookupAnswer {
        work: work.clone(),
        editions: vec![edition("B0ASIN0001")],
    };
    let early = recorded(&store, std::slice::from_ref(&answer), &[]).await;
    assert_eq!((early.works, early.listings, early.dropped), (0, 0, 1));
    assert!(
        branch_listings_for_works(&store, std::slice::from_ref(&work))
            .await
            .unwrap()
            .is_empty()
    );
    // Once sent, the same answer is recorded.
    assert_eq!(
        pending_questions(&store, BRANCH)
            .await
            .unwrap()
            .unwrap()
            .len(),
        1
    );
    let sent = recorded(&store, &[answer], &[]).await;
    assert_eq!((sent.works, sent.listings), (1, 1));
}

#[tokio::test]
async fn a_branch_lists_members_books_unless_turned_off_or_opted_out() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(dir.path()).await;
    let owner = store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    hold(&store, owner.id, "owner-acct", "B0OWNED001").await;
    hold(&store, member.id, "riley-acct", "B0MEMBER01").await;
    let question = |work: &str, asin: &str| LookupWork {
        work: work.into(),
        identifiers: vec![LookupIdentifier {
            scheme: LookupScheme::Asin,
            value: asin.into(),
            marketplace: "us".into(),
        }],
    };
    let questions = vec![
        question("x-owner", "B0OWNED001"),
        question("x-member", "B0MEMBER01"),
        question("x-none", "B0NOTHERE1"),
    ];

    let (answers, missing) = answer_questions(&store, &questions, true).await.unwrap();
    let answered: Vec<&str> = answers.iter().map(|a| a.work.as_str()).collect();
    assert_eq!(answered, ["x-owner", "x-member"]);
    assert_eq!(missing, ["x-none"]);
    assert_eq!(answers[1].editions[0].product_id, "B0MEMBER01");
    assert_eq!(answers[1].editions[0].availability, Availability::Owned);
    assert_eq!(found_problem(&answers, &missing), None);
    // Nothing names an account or a user.
    let text = serde_json::to_string(&answers).unwrap();
    assert!(!text.contains("acct") && !text.contains("Riley"), "{text}");

    // A book on an account linked to no one (disconnected) is never listed.
    store
        .upsert_account(PLUGIN, "loose-acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_book(&book("loose-acct", "B0LOOSE001", "Loose"))
        .await
        .unwrap();
    let (answers, missing) = answer_questions(&store, &[question("x-loose", "B0LOOSE001")], true)
        .await
        .unwrap();
    assert!(answers.is_empty());
    assert_eq!(missing, ["x-loose"]);

    // The link setting off: only the owner's book is listed.
    let (answers, missing) = answer_questions(&store, &questions, false).await.unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].work, "x-owner");
    assert_eq!(missing, ["x-member", "x-none"]);

    // The member opts out: the same with the setting on.
    set_catalog_listing_opt_out(&store, member.id, true)
        .await
        .unwrap();
    assert!(catalog_listing_opted_out(&store, member.id).await.unwrap());
    let (answers, _) = answer_questions(&store, &questions, true).await.unwrap();
    assert_eq!(answers.len(), 1);
    set_catalog_listing_opt_out(&store, member.id, false)
        .await
        .unwrap();
    let (answers, _) = answer_questions(&store, &questions, true).await.unwrap();
    assert_eq!(answers.len(), 2);
}

/// More works than one statement may bind are asked, sent in batches of at
/// most [`MAX_LOOKUP_WORKS`], answered, and answered on the branch side,
/// under every database profile.
#[tokio::test]
async fn many_works_are_asked_and_answered_within_every_profiles_limits() {
    const WORKS: usize = 110;
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let owner = store
            .create_user(UserRole::Owner, Some("Owner"), None)
            .await
            .unwrap();
        add_branch(&store, BRANCH, owner.id).await;
        store
            .upsert_account(PLUGIN, "owner-acct", "us", None, true, "audible")
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(owner.id, None)
            .await
            .unwrap();
        store
            .link_account(identity.id, PLUGIN, "owner-acct", "test")
            .await
            .unwrap();
        let mut works = Vec::new();
        for n in 0..WORKS {
            let asin = format!("B0MANY{n:04}");
            let record = store
                .upsert_book(&book("owner-acct", &asin, &format!("Title {asin}")))
                .await
                .unwrap();
            works.push(
                store
                    .work_of_holding(&record.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }

        let asked = ask_branches(&store, &works).await.unwrap();
        assert_eq!(asked.asked, u64::try_from(WORKS).unwrap(), "{name}");
        assert_eq!(
            works_of_interest(&store, 10).await.unwrap(),
            Vec::<String>::new(),
            "{name}: no wishes or candidates"
        );

        let first = pending_questions(&store, BRANCH).await.unwrap().unwrap();
        assert_eq!(first.len(), MAX_LOOKUP_WORKS, "{name}");
        // The branch side looks a full batch up in one pass.
        let (answers, missing) = answer_questions(&store, &first, true).await.unwrap();
        assert_eq!(answers.len(), MAX_LOOKUP_WORKS, "{name}");
        assert!(missing.is_empty(), "{name}");
        let gone: Vec<String> = first.iter().map(|q| q.work.clone()).collect();
        let report = recorded(&store, &[], &gone).await;
        assert_eq!(
            report.works,
            u64::try_from(MAX_LOOKUP_WORKS).unwrap(),
            "{name}"
        );

        let rest = pending_questions(&store, BRANCH).await.unwrap().unwrap();
        assert_eq!(rest.len(), WORKS - MAX_LOOKUP_WORKS, "{name}");
        assert!(
            branch_listings_for_works(&store, &works)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn offers_name_the_branch_owner_and_listings_find_their_work_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let member = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        add_branch(&store, BRANCH, member).await;
        let work = hold(&store, member, "riley-acct", "B0OFFER001").await;
        let other = hold(&store, member, "riley-acct", "B0OFFER002").await;

        assert!(
            branch_offers_for_works(&store, std::slice::from_ref(&work))
                .await
                .unwrap()
                .is_empty(),
            "{name}: nothing answered yet"
        );
        ask_branches(&store, std::slice::from_ref(&work))
            .await
            .unwrap();
        pending_questions(&store, BRANCH).await.unwrap().unwrap();
        recorded(
            &store,
            &[LookupAnswer {
                work: work.clone(),
                editions: vec![edition("B0OFFER001")],
            }],
            &[],
        )
        .await;

        let offers = branch_offers_for_works(&store, &[work.clone(), other.clone()])
            .await
            .unwrap();
        assert_eq!(offers.len(), 1, "{name}: only the answered work");
        assert_eq!(
            offers.get(&work).cloned().unwrap_or_default(),
            vec![BranchOffer {
                node_id: BRANCH.into(),
                owner_name: Some("Riley".into()),
                store: "audible".into(),
                product_id: "B0OFFER001".into(),
            }],
            "{name}"
        );

        let works = works_of_listings(
            &store,
            &[
                (PLUGIN.into(), " B0OFFER001".into()),
                (PLUGIN.into(), "B0OFFER002".into()),
                (PLUGIN.into(), "B0NOTPOOLED".into()),
                ("other-store".into(), "B0OFFER001".into()),
                (branch_listing_key(BRANCH), "audible:B0OFFER001".into()),
            ],
        )
        .await
        .unwrap();
        assert_eq!(works.len(), 2, "{name}: {works:?}");
        assert_eq!(
            works.get(&(PLUGIN.to_string(), " B0OFFER001".to_string())),
            Some(&work),
            "{name}: matched in stored spelling, keyed as asked"
        );
        assert_eq!(
            works.get(&(PLUGIN.to_string(), "B0OFFER002".to_string())),
            Some(&other),
            "{name}"
        );
    }
}

#[tokio::test]
async fn offers_leave_out_branches_no_longer_trusted() {
    let _lock = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, member) = library(dir.path()).await;
    let work = hold(&store, member, "riley-acct", "B0OFFER003").await;
    ask_branches(&store, std::slice::from_ref(&work))
        .await
        .unwrap();
    pending_questions(&store, BRANCH).await.unwrap().unwrap();
    recorded(
        &store,
        &[LookupAnswer {
            work: work.clone(),
            editions: vec![edition("B0OFFER003")],
        }],
        &[],
    )
    .await;
    assert_eq!(
        branch_offers_for_works(&store, std::slice::from_ref(&work))
            .await
            .unwrap()
            .len(),
        1
    );
    let credential = node_credentials::Entity::find_by_id(BRANCH.to_string())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut revoked: node_credentials::ActiveModel = credential.into();
    revoked.revoked_at = Set(Some(Utc::now().to_rfc3339()));
    revoked.update(store.db()).await.unwrap();
    assert!(branch_offers_for_works(&store, std::slice::from_ref(&work))
        .await
        .unwrap()
        .is_empty());
}

/// A page the plugin refuses for its result bytes is read again at fewer
/// rows (three rows of about 1,500 bytes against a 4,096-byte cap read two
/// at a time), and a row too wide alone, or another error, is returned.
#[tokio::test]
async fn a_page_refused_for_its_bytes_is_read_again_smaller() {
    use bookclerk_plugin_abi::LimitExceeded;
    let rows: Vec<u64> = (0..7).collect();
    let asked = std::sync::Mutex::new(Vec::new());
    let fetch = |width: u64| {
        let rows = &rows;
        let asked = &asked;
        move |offset: u64, limit: u64| {
            asked.lock().unwrap().push(limit);
            let start = usize::try_from(offset).unwrap().min(rows.len());
            let end = usize::try_from(offset + limit).unwrap().min(rows.len());
            let page = rows[start..end].to_vec();
            let used = width * u64::try_from(page.len()).unwrap();
            async move {
                if used > 4096 {
                    Err(LibraryError::LimitExceeded(LimitExceeded::new(
                        "maxResultBytes",
                        4096,
                        used,
                    )))
                } else {
                    Ok(page)
                }
            }
        }
    };

    let got = read_shrinking(3, None, fetch(1500)).await.unwrap();
    assert_eq!(got, rows);
    assert_eq!(*asked.lock().unwrap(), vec![3, 1, 1, 1, 1, 1, 1, 1, 1]);

    asked.lock().unwrap().clear();
    let got = read_shrinking(3, Some(5), fetch(1500)).await.unwrap();
    assert_eq!(got, rows[..5]);

    asked.lock().unwrap().clear();
    let got = read_shrinking(8, None, fetch(1000)).await.unwrap();
    assert_eq!(got, rows);
    assert_eq!(*asked.lock().unwrap(), vec![8, 4, 4]);

    // A streaming adapter's refusal shrinks the page the same way.
    let streamed = std::sync::Mutex::new(0u32);
    let got = read_shrinking(4, None, |offset: u64, limit: u64| {
        let start = usize::try_from(offset).unwrap().min(rows.len());
        let end = usize::try_from(offset + limit).unwrap().min(rows.len());
        let page = rows[start..end].to_vec();
        let refused = limit > 2;
        if refused {
            *streamed.lock().unwrap() += 1;
        }
        async move {
            if refused {
                Err(LibraryError::LimitExceeded(LimitExceeded::new(
                    "maxStreamedResultBytes",
                    4096,
                    6000,
                )))
            } else {
                Ok(page)
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(got, rows);
    assert_eq!(*streamed.lock().unwrap(), 1);

    let err = read_shrinking(3, None, fetch(5000)).await.unwrap_err();
    assert!(err.limit().is_some(), "{err}");

    let err = read_shrinking::<u64, _, _>(3, None, |_, _| async {
        Err(LibraryError::LimitExceeded(LimitExceeded::new(
            "maxResultRows",
            1,
            3,
        )))
    })
    .await
    .unwrap_err();
    assert_eq!(err.limit().unwrap().limit, "maxResultRows");
}
