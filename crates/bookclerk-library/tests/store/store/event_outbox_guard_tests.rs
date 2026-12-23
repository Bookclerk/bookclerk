//! Every edition acquire state write decides in its own batch: the holding
//! guards (#1055), the edition row's lock (#1305), the `book_acquired`
//! announce round (#1407) and the release guard (#1240).

use crate::entities::{domain_events, edition_acquisitions, holdings};
use crate::models::AcquireStatus;
use crate::store::AcquireTitle;
use crate::test_support::{sqlite, Profile};
use crate::{LibraryError, LibraryStore, NewBook};
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

/// Two accounts holding one edition; answers the edition and each
/// account's holding id.
async fn two_holders(store: &LibraryStore) -> (String, String, String) {
    let mut holdings = Vec::new();
    for account in ["a-acct", "b-acct"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
        holdings.push(
            store
                .upsert_book(&NewBook::minimal("B0SHARED", account, "us", "Shared"))
                .await
                .unwrap(),
        );
    }
    assert_eq!(holdings[0].edition_id, holdings[1].edition_id);
    (
        holdings[0].edition_id.clone(),
        holdings[0].holding_id.clone(),
        holdings[1].holding_id.clone(),
    )
}

/// The title of holding `holding_id`, as a writer reads it before its write.
async fn title_of(store: &LibraryStore, holding_id: &str) -> AcquireTitle {
    store
        .acquire_title_of_holding(holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// Deletes holding `holding_id`, as a revoke does.
async fn revoke(store: &LibraryStore, holding_id: &str) {
    holdings::Entity::delete_many()
        .filter(holdings::Column::Id.eq(holding_id))
        .exec(store.db())
        .await
        .unwrap();
}

/// The `book_acquired` events in the outbox of holding `holding_id`'s
/// account (the events never name the holding).
async fn acquired_events(store: &LibraryStore, holding_id: &str) -> usize {
    let account = title_of(store, holding_id).await.account_id;
    crate::test_support::uncapped(
        domain_events::Entity::find()
            .filter(domain_events::Column::EventType.eq("book_acquired"))
            .filter(domain_events::Column::AccountId.eq(account))
            .all(store.db()),
    )
    .await
    .unwrap()
    .len()
}

/// The issue's sequence: A reads, A's holding is revoked, B acquires, A
/// writes. A's write is not found and changes neither B's audio nor B's PDF.
#[tokio::test]
async fn a_revoked_holdings_late_write_keeps_another_holdings_acquired_edition() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, b) = two_holders(&store).await;
        // A has read its holding; then it is revoked and B acquires.
        let title_a = title_of(&store, &a).await;
        revoke(&store, &a).await;
        store
            .set_holding_acquire_status(&b, AcquireStatus::Acquired, Some("B/b.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&b, AcquireStatus::Acquired, Some("B/b.pdf"))
            .await
            .unwrap();
        // A's stale writes land now.
        let err = store
            .write_title_acquire_status(&title_a, AcquireStatus::Error, None, Some("stale"))
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{err:?} ({name})");
        store
            .write_pdf_status(&edition, &a, AcquireStatus::NotAcquired, None)
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired, "{name}");
        assert_eq!(row.storage_key.as_deref(), Some("B/b.m4b"), "{name}");
        assert_eq!(row.holding_id, b, "{name}");
        assert_eq!(row.pdf_status, AcquireStatus::Acquired, "{name}");
        assert_eq!(row.pdf_storage_key.as_deref(), Some("B/b.pdf"), "{name}");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(b.as_str()), "{name}");
    }
}

/// A holding that still holds the edition takes it over once the holding
/// that acquired it is gone, and not before.
#[tokio::test]
async fn a_live_holding_takes_over_only_from_a_holding_that_is_gone() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, b) = two_holders(&store).await;
        store
            .set_holding_acquire_status(&b, AcquireStatus::Acquired, Some("B/b.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&b, AcquireStatus::Acquired, Some("B/b.pdf"))
            .await
            .unwrap();
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&a, AcquireStatus::Acquired, Some("A/a.pdf"))
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.holding_id, b, "B still owns the audio ({name})");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(b.as_str()), "{name}");

        revoke(&store, &b).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&a, AcquireStatus::Acquired, Some("A/a.pdf"))
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.holding_id, a, "{name}");
        assert_eq!(row.storage_key.as_deref(), Some("A/a.m4b"), "{name}");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(a.as_str()), "{name}");
        assert_eq!(row.pdf_storage_key.as_deref(), Some("A/a.pdf"), "{name}");
    }
}

/// An acquire that replaced the stored copy moves the edition to its key
/// though another holding acquired it first (a branch's delivery, then a
/// forced acquire for an account under a new naming template); one that
/// replaced nothing, or only some of the copies, leaves it (#1644).
#[tokio::test]
async fn an_acquire_that_replaced_the_stored_copy_takes_the_edition_over() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, b) = two_holders(&store).await;
        for destination in ["local", "s3"] {
            store
                .set_copy_stored(
                    &edition,
                    destination,
                    &crate::CopyLabel::default(),
                    "Old/a.m4b",
                )
                .await
                .unwrap();
        }
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("Old/a.m4b"), None)
            .await
            .unwrap();
        let written_by_b = || async {
            store
                .set_holding_acquire_status(&b, AcquireStatus::Acquired, Some("New/b.m4b"), None)
                .await
                .unwrap();
            let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
            (row.holding_id, row.storage_key.unwrap_or_default())
        };
        let first = (a.clone(), "Old/a.m4b".to_owned());
        assert_eq!(written_by_b().await, first, "nothing replaced ({name})");
        store
            .set_copy_stored(&edition, "local", &crate::CopyLabel::default(), "New/b.m4b")
            .await
            .unwrap();
        assert_eq!(written_by_b().await, first, "s3 still has it ({name})");
        store
            .set_copy_stored(&edition, "s3", &crate::CopyLabel::default(), "New/b.m4b")
            .await
            .unwrap();
        // A write that names no stored copy moves nothing either way.
        store
            .set_holding_acquire_status(&b, AcquireStatus::Error, None, Some("late"))
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired, "{name}");
        assert_eq!(
            written_by_b().await,
            (b.clone(), "New/b.m4b".to_owned()),
            "every copy was replaced ({name})"
        );
    }
}

/// Two accounts holding one edition through one listing, and a third
/// holding another edition: answers the first account's title and the
/// third's.
async fn relinkable(store: &LibraryStore) -> (AcquireTitle, AcquireTitle) {
    let (_, a, _) = two_holders(store).await;
    store
        .upsert_account("audible", "c-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let other = store
        .upsert_book(&NewBook::minimal("B0OTHER", "c-acct", "us", "Other"))
        .await
        .unwrap();
    (title_of(store, &a).await, other)
}

/// A listing linked to another edition while its title is acquired: the
/// edition it left loses the unfinished state, and the acquire's late
/// writes reach neither edition (#1602, #1644).
#[tokio::test]
async fn a_relink_ends_the_unfinished_acquire_of_the_edition_left() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (title, other) = relinkable(&store).await;
        store
            .write_title_acquire_status(&title, AcquireStatus::Downloading, None, None)
            .await
            .unwrap();
        store
            .pin_listing(&title.listing_id, &other.edition_id, None)
            .await
            .unwrap();
        let left = store
            .edition_acquisition(&title.edition_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(left.status, AcquireStatus::NotAcquired, "{name}");

        let err = store
            .write_title_acquire_status(&title, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{err:?} ({name})");
        for edition in [&title.edition_id, &other.edition_id] {
            let status = store
                .edition_acquisition(edition)
                .await
                .unwrap()
                .map_or(AcquireStatus::NotAcquired, |row| row.status);
            assert_eq!(status, AcquireStatus::NotAcquired, "{name}");
        }
        assert_eq!(
            acquired_events(&store, &title.holding_id).await,
            0,
            "{name}"
        );
    }
}

/// An edition whose acquiring holding sells another edition now is free
/// for the holdings that still sell it, and no longer reads as acquired by
/// the one that left (#1602).
#[tokio::test]
async fn a_relinked_writer_no_longer_keeps_the_edition_it_left() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (title, other) = relinkable(&store).await;
        store
            .write_title_acquire_status(&title, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&title.holding_id, AcquireStatus::Acquired, Some("A/a.pdf"))
            .await
            .unwrap();
        // The two listings swap editions.
        store
            .pin_listing(&title.listing_id, &other.edition_id, None)
            .await
            .unwrap();
        store
            .pin_listing(&other.listing_id, &title.edition_id, None)
            .await
            .unwrap();
        let now = title_of(&store, &other.holding_id).await;
        assert_eq!(now.edition_id, title.edition_id, "{name}");
        assert_eq!(now.status, AcquireStatus::Acquired, "still stored ({name})");
        assert_eq!(now.acquired_by, None, "{name}");
        assert_eq!(now.pdf_acquired_by, None, "{name}");

        store
            .write_title_acquire_status(&now, AcquireStatus::Acquired, Some("C/c.m4b"), None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&now.holding_id, AcquireStatus::Acquired, Some("C/c.pdf"))
            .await
            .unwrap();
        let row = store
            .edition_acquisition(&title.edition_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.holding_id, now.holding_id, "{name}");
        assert_eq!(row.storage_key.as_deref(), Some("C/c.m4b"), "{name}");
        assert_eq!(row.pdf_storage_key.as_deref(), Some("C/c.pdf"), "{name}");
    }
}

/// An edition that loses its last stored copy turns not acquired even when
/// the holding that acquired it sells another edition now: through another
/// title of the edition, or on its own when nothing sells it any more
/// (#1602).
#[tokio::test]
async fn a_loss_releases_an_edition_its_acquiring_holding_left() {
    for profile in Profile::ALL {
        for resold in [true, false] {
            let name = format!("{} (resold: {resold})", profile.name());
            let store = sqlite::memory(profile).await.into_store();
            let (title, other) = relinkable(&store).await;
            store
                .set_copy_stored(
                    &title.edition_id,
                    "local",
                    &crate::CopyLabel::default(),
                    "A/a.m4b",
                )
                .await
                .unwrap();
            store
                .write_title_acquire_status(&title, AcquireStatus::Acquired, Some("A/a.m4b"), None)
                .await
                .unwrap();
            store
                .pin_listing(&title.listing_id, &other.edition_id, None)
                .await
                .unwrap();
            if resold {
                store
                    .pin_listing(&other.listing_id, &title.edition_id, None)
                    .await
                    .unwrap();
            }
            let lost = store
                .lose_copies(
                    "local",
                    &["A/a.m4b".into()],
                    bookclerk_config::MissingFileAction::MarkMissing,
                    chrono::Utc::now(),
                )
                .await
                .unwrap();
            assert_eq!(lost.not_acquired, 1, "{name}");
            let row = store
                .edition_acquisition(&title.edition_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.status, AcquireStatus::NotAcquired, "{name}");
            assert_eq!(row.storage_key, None, "{name}");
            // The edition the acquiring holding sells now is untouched.
            let elsewhere = store
                .edition_acquisition(&other.edition_id)
                .await
                .unwrap()
                .map_or(AcquireStatus::NotAcquired, |row| row.status);
            assert_eq!(elsewhere, AcquireStatus::NotAcquired, "{name}");
        }
    }
}

/// A crash leaves an edition downloading whose listing sells another
/// edition since: the startup pass fails the edition that was being
/// acquired, not the one its holding sells now.
#[tokio::test]
async fn an_orphaned_acquire_fails_the_edition_it_was_of() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (title, other) = relinkable(&store).await;
        store
            .write_title_acquire_status(&title, AcquireStatus::Downloading, None, None)
            .await
            .unwrap();
        // Moved without the relink's own clean-up, as a row an older build
        // left would be.
        crate::entities::store_listings::Entity::update_many()
            .col_expr(
                crate::entities::store_listings::Column::EditionId,
                sea_orm::sea_query::Expr::value(other.edition_id.as_str()),
            )
            .filter(crate::entities::store_listings::Column::Id.eq(&title.listing_id))
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(
            store.reconcile_orphaned_acquire_rows().await.unwrap(),
            1,
            "{name}"
        );
        let row = store
            .edition_acquisition(&title.edition_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.status, AcquireStatus::Error, "{name}");
        assert!(
            store
                .edition_acquisition(&other.edition_id)
                .await
                .unwrap()
                .is_none_or(|row| row.status == AcquireStatus::NotAcquired),
            "{name}"
        );
    }
}

/// A delayed `book_acquired` waits: no worker claims its delivery before it
/// is due, whatever its type (#1603).
#[tokio::test]
async fn a_delayed_book_acquired_is_not_claimable_before_it_is_due() {
    let store = sqlite::memory(Profile::ALL[0]).await.into_store();
    let created = store
        .publish_domain_event(crate::models::PublishDomainEventSpec {
            event_type: "book_acquired".into(),
            schema_version: 1,
            source: "audible".into(),
            dedup_key: "book_acquired:delayed".into(),
            payload: "{}".into(),
            delay_seconds: 3_600,
            ..crate::models::PublishDomainEventSpec::default()
        })
        .await
        .unwrap();
    let crate::PublishDomainEventOutcome::Created { id } = created else {
        panic!("a new event");
    };
    store
        .dispatch_event_deliveries(&id, &[crate::EventSubscriber::plugin("echo")], "dispatch")
        .await
        .unwrap();
    let claim = |op: &'static str| {
        let store = store.clone();
        async move {
            store
                .lease_next_event_delivery("worker", 60, op, &["echo".into()], 1, "")
                .await
                .unwrap()
        }
    };
    assert!(claim("early").await.is_none(), "not due yet");
    crate::entities::event_deliveries::Entity::update_many()
        .col_expr(
            crate::entities::event_deliveries::Column::RunAfter,
            sea_orm::sea_query::Expr::value("2000-01-01T00:00:00+00:00"),
        )
        .exec(store.db())
        .await
        .unwrap();
    assert!(claim("due").await.is_some(), "due now");
}

/// A revoked holding's write to an edition with no row yet creates none,
/// through the audio and the PDF writer alike: the insert itself reads
/// whether the holding still holds the edition.
#[tokio::test]
async fn a_revoked_holding_creates_no_edition_row() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, b) = two_holders(&store).await;
        edition_acquisitions::Entity::delete_many()
            .filter(edition_acquisitions::Column::EditionId.eq(edition.as_str()))
            .exec(store.db())
            .await
            .unwrap();
        let title_a = title_of(&store, &a).await;
        revoke(&store, &a).await;
        let err = store
            .write_title_acquire_status(&title_a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{err:?} ({name})");
        store
            .write_pdf_status(&edition, &a, AcquireStatus::Acquired, Some("A/a.pdf"))
            .await
            .unwrap();
        assert!(
            store.edition_acquisition(&edition).await.unwrap().is_none(),
            "a revoked holding recorded acquisition state ({name})"
        );

        // A live holding's PDF write creates the row with the audio not
        // acquired; its audio write then fills the audio columns.
        store
            .set_holding_pdf_status(&b, AcquireStatus::Acquired, Some("B/b.pdf"))
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::NotAcquired, "{name}");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(b.as_str()), "{name}");
        assert_eq!(row.pdf_storage_key.as_deref(), Some("B/b.pdf"), "{name}");
        store
            .set_holding_acquire_status(&b, AcquireStatus::Acquired, Some("B/b.m4b"), None)
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired, "{name}");
        assert_eq!(row.holding_id, b, "{name}");
        assert_eq!(row.storage_key.as_deref(), Some("B/b.m4b"), "{name}");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(b.as_str()), "{name}");
    }
}

/// A revoked holding's late write leaves a row the owner guard alone would
/// let it change (queued, owned by the revoked holding) untouched: the
/// holding guard stops it.
#[tokio::test]
async fn a_revoked_holdings_late_write_leaves_a_queued_row_alone() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, _b) = two_holders(&store).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Queued, None, None)
            .await
            .unwrap();
        store
            .set_holding_pdf_status(&a, AcquireStatus::Queued, None)
            .await
            .unwrap();
        let title_a = title_of(&store, &a).await;
        revoke(&store, &a).await;
        assert!(store
            .write_title_acquire_status(&title_a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .is_err());
        store
            .write_pdf_status(&edition, &a, AcquireStatus::Acquired, Some("A/a.pdf"))
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Queued, "{name}");
        assert_eq!(row.storage_key, None, "{name}");
        assert_eq!(row.holding_id, a, "{name}");
        assert_eq!(row.pdf_status, AcquireStatus::Queued, "{name}");
        assert_eq!(row.pdf_storage_key, None, "{name}");
        assert_eq!(row.pdf_holding_id.as_deref(), Some(a.as_str()), "{name}");
    }
}

/// An acquire repeated with nothing in between announces nothing new; one
/// after a reset of the edition (through any holding) announces again.
/// The check is part of the outbox insert (#1407), on every profile.
#[tokio::test]
async fn a_repeated_acquire_is_announced_once_and_again_after_a_reset() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (_edition, a, b) = two_holders(&store).await;
        let acquire = |holding: String| {
            let store = store.clone();
            async move {
                store
                    .set_holding_acquire_status(
                        &holding,
                        AcquireStatus::Acquired,
                        Some("A/a.m4b"),
                        None,
                    )
                    .await
                    .unwrap();
            }
        };
        acquire(a.clone()).await;
        assert_eq!(acquired_events(&store, &a).await, 1, "{name}");
        acquire(a.clone()).await;
        assert_eq!(acquired_events(&store, &a).await, 1, "a repeat ({name})");
        // Another account's holding of the edition announces its own acquire.
        acquire(b.clone()).await;
        assert_eq!(acquired_events(&store, &b).await, 1, "{name}");
        // A reset through B counts for A's next acquire too.
        store
            .set_holding_acquire_status(&b, AcquireStatus::Queued, None, None)
            .await
            .unwrap();
        acquire(a.clone()).await;
        assert_eq!(
            acquired_events(&store, &a).await,
            2,
            "after a reset ({name})"
        );
        acquire(a.clone()).await;
        assert_eq!(acquired_events(&store, &a).await, 2, "{name}");
    }
}

/// A release decides in its batch: a stored copy recorded after the
/// releaser read the copies keeps the edition acquired, and a release
/// with no stored copy left (other than the losing destination's) writes
/// not acquired (#1240).
#[tokio::test]
async fn a_release_keeps_an_edition_a_copy_was_stored_for_since() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (edition, a, _b) = two_holders(&store).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        let title_a = title_of(&store, &a).await;
        // The releaser has seen no stored copy; an acquire stores one now.
        store
            .set_copy_stored(&edition, "local", &crate::CopyLabel::default(), "A/a.m4b")
            .await
            .unwrap();
        assert!(
            !store.release_unstored_title(&title_a, None).await.unwrap(),
            "{name}"
        );
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired, "{name}");
        let read_copy = || async {
            crate::entities::edition_copies::Entity::find_by_id((
                edition.clone(),
                "local".to_owned(),
                String::new(),
                String::new(),
                String::new(),
            ))
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
        };
        // A losing copy read before an acquire stored it again, within the
        // same second, still counts as stored.
        let first = read_copy().await;
        store
            .set_copy_stored(&edition, "local", &crate::CopyLabel::default(), "A/a.m4b")
            .await
            .unwrap();
        let second = read_copy().await;
        assert_ne!(first.write_id, second.write_id, "{name}");
        let stale = crate::LosingCopy {
            destination: "local".into(),
            write_id: first.write_id,
        };
        assert!(
            !store
                .release_unstored_title(&title_a, Some(stale))
                .await
                .unwrap(),
            "{name}"
        );
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired, "{name}");
        // The losing destination's own copy, as it was read, does not count.
        let read = crate::LosingCopy {
            destination: "local".into(),
            write_id: second.write_id,
        };
        assert!(
            store
                .release_unstored_title(&title_a, Some(read))
                .await
                .unwrap(),
            "{name}"
        );
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::NotAcquired, "{name}");
        // A release of an edition that is no longer acquired writes nothing.
        assert!(
            !store.release_unstored_title(&title_a, None).await.unwrap(),
            "{name}"
        );
    }
}

/// PostgreSQL `READ COMMITTED`: holding A's write waits on the edition row
/// while holding B is created and acquires the edition in one
/// transaction. A's write then runs after B committed and sees B's
/// holding, so it keeps B's acquired state (#1305). Before the row lock,
/// A's guarded update re-checked the row but read whether B exists from a
/// snapshot taken before B's holding was created, and replaced B's state.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_write_waiting_on_the_edition_sees_an_owner_created_meanwhile() {
    use sea_orm::TransactionTrait as _;
    use sea_orm::{ActiveModelTrait as _, ConnectionTrait as _, IntoActiveModel as _};
    let store = crate::store::tests::postgres_test_store().await;
    let (edition, a, b) = two_holders(&store).await;
    store
        .set_holding_acquire_status(&a, AcquireStatus::Downloading, None, None)
        .await
        .unwrap();
    // B's holding goes away for now; B's transaction creates it again.
    let b_row = holdings::Entity::find_by_id(b.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    revoke(&store, &b).await;
    #[allow(clippy::disallowed_methods)]
    let txn_b = store.db().begin().await.unwrap();
    txn_b
        .execute_unprepared(&format!(
            "SELECT 1 FROM edition_acquisitions WHERE edition_id = '{edition}' FOR UPDATE"
        ))
        .await
        .unwrap();
    // A's write starts while B holds the row.
    let title_a = title_of(&store, &a).await;
    let writer = {
        let store = store.clone();
        bookclerk_config::task::spawn(async move {
            store
                .write_title_acquire_status(&title_a, AcquireStatus::Error, None, Some("late"))
                .await
        })
    };
    // Wait until A's batch waits on a lock.
    wait_for_a_lock_waiter(&txn_b).await;
    // B's holding is created and acquires the edition, then commits.
    b_row
        .into_active_model()
        .reset_all()
        .insert(&txn_b)
        .await
        .unwrap();
    txn_b
        .execute_unprepared(&format!(
            "UPDATE edition_acquisitions SET status = 'acquired', storage_key = 'B/b.m4b', \
             holding_id = '{b}' WHERE edition_id = '{edition}'"
        ))
        .await
        .unwrap();
    txn_b.commit().await.unwrap();
    writer.await.unwrap().unwrap();
    let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
    assert_eq!(row.status, AcquireStatus::Acquired);
    assert_eq!(row.holding_id, b);
    assert_eq!(row.storage_key.as_deref(), Some("B/b.m4b"));
}

/// Waits (up to 30 s) until another session of this test's database waits
/// on a lock, as seen from `holder`, the transaction holding it.
///
/// # Panics
///
/// Panics when none does within the time, or a read fails.
#[cfg(test)]
pub(crate) async fn wait_for_a_lock_waiter(holder: &sea_orm::DatabaseTransaction) {
    use sea_orm::{ConnectionTrait as _, Statement};
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        // A transaction keeps its first view of `pg_stat_activity` until
        // the view is cleared.
        holder
            .execute_unprepared("SELECT pg_stat_clear_snapshot()")
            .await
            .unwrap();
        let waiting: i64 = holder
            .query_one_raw(Statement::from_string(
                holder.get_database_backend(),
                "SELECT count(*)::bigint AS waiting FROM pg_stat_activity \
                 WHERE datname = current_database() AND pid <> pg_backend_pid() \
                 AND wait_event_type = 'Lock'",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "waiting")
            .unwrap();
        if waiting >= 1 {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no session waited on the lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// PostgreSQL `READ COMMITTED`: a repeated acquire of holding A waits on
/// the edition row while another writer resets the edition. A's batch then
/// sees the reset and announces the acquire again (#1407). Before the
/// check moved into the insert, A read "nothing reset since my last
/// acquire" before its batch, reused that event's key, and the acquire
/// after the reset was swallowed as a duplicate.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_an_acquire_waiting_on_a_reset_announces_again() {
    use sea_orm::{ConnectionTrait as _, TransactionTrait as _};
    let store = crate::store::tests::postgres_test_store().await;
    let (edition, a, _b) = two_holders(&store).await;
    store
        .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
        .await
        .unwrap();
    assert_eq!(acquired_events(&store, &a).await, 1);
    #[allow(clippy::disallowed_methods)]
    let resetter = store.db().begin().await.unwrap();
    resetter
        .execute_unprepared(&format!(
            "SELECT 1 FROM edition_acquisitions WHERE edition_id = '{edition}' FOR UPDATE"
        ))
        .await
        .unwrap();
    let writer = {
        let (store, a) = (store.clone(), a.clone());
        bookclerk_config::task::spawn(async move {
            store
                .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
                .await
        })
    };
    wait_for_a_lock_waiter(&resetter).await;
    // The reset: the edition queued again, announced as a change that
    // starts the edition's next announce round.
    let changed = format!("{}:{edition}:reset", crate::BOOK_QUEUED);
    resetter
        .execute_unprepared(&format!(
            "UPDATE edition_acquisitions SET status = 'queued', announce_round = 'reset-evt' \
               WHERE edition_id = '{edition}'; \
             INSERT INTO domain_events (id, event_type, schema_version, occurred_at, account_id, \
               source, correlation_id, causation_id, dedup_key, payload, ordering_key, \
               dispatch_state, created_at, wake_pending) \
             VALUES ('reset-evt', '{kind}', 1, '9999-01-01T00:00:00Z', 'b-acct', 'audible', '', '', \
               '{changed}', '{{}}', '', 'pending', '9999-01-01T00:00:00Z', 1)",
            kind = crate::BOOK_QUEUED,
        ))
        .await
        .unwrap();
    resetter.commit().await.unwrap();
    writer.await.unwrap().unwrap();
    assert_eq!(
        acquired_events(&store, &a).await,
        2,
        "the acquire after the reset is announced"
    );
    // An immediate repeat of that acquire announces nothing more.
    store
        .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
        .await
        .unwrap();
    assert_eq!(acquired_events(&store, &a).await, 2, "a repeat");
}

/// Commits `status` for holding `holding` with the event `event` that was
/// prepared earlier, as a writer whose batch reached the lock late does.
async fn commit_prepared(
    store: &LibraryStore,
    edition: &str,
    holding: &str,
    status: AcquireStatus,
    event: crate::models::PublishDomainEventSpec,
) {
    use crate::AtomicTxnBackend as _;
    let holding = crate::TitleHolding {
        edition_id: edition.to_owned(),
        holding_id: holding.to_owned(),
    };
    let key = (status == AcquireStatus::Acquired).then_some("A/a.m4b");
    assert!(crate::InProcessSqliteAtomic::on(store.db().clone())
        .set_acquire_status(
            &holding,
            status,
            key,
            None,
            event,
            crate::AcquireWriteGuard::Plain,
        )
        .await
        .unwrap());
}

/// The event of `status` for holding `holding_id`, prepared now and
/// committed later.
async fn prepare(
    store: &LibraryStore,
    edition: &str,
    holding_id: &str,
    status: AcquireStatus,
) -> crate::models::PublishDomainEventSpec {
    let title = title_of(store, holding_id).await;
    let key = (status == AcquireStatus::Acquired).then_some("A/a.m4b");
    super::acquire_status_event(
        super::AcquireEventTitle::of_title(&title),
        edition,
        status,
        key,
        None,
    )
    .unwrap()
}

/// Whether an acquire repeats an announced one follows the order the
/// batches commit in, not the order their events were prepared in (#1407):
/// a reset prepared before an acquire but committed after it still lets
/// the next acquire publish, and an acquire prepared before a reset but
/// committed after it is announced once, with no extra announcement on
/// its retry.
#[tokio::test]
async fn announcements_follow_commit_order_not_preparation_order() {
    // Committed through the in-process runner directly, as the delayed
    // event test does, so on the plain store.
    {
        let name = "sqlite";
        let store = sqlite::store().await;
        let (edition, a, _b) = two_holders(&store).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        assert_eq!(acquired_events(&store, &a).await, 1, "{name}");
        // A reset prepared first, a repeated acquire prepared after it; the
        // acquire commits first (a repeat), then the reset.
        let reset = prepare(&store, &edition, &a, AcquireStatus::Queued).await;
        let repeat = prepare(&store, &edition, &a, AcquireStatus::Acquired).await;
        commit_prepared(&store, &edition, &a, AcquireStatus::Acquired, repeat).await;
        assert_eq!(acquired_events(&store, &a).await, 1, "a repeat ({name})");
        commit_prepared(&store, &edition, &a, AcquireStatus::Queued, reset).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        assert_eq!(
            acquired_events(&store, &a).await,
            2,
            "the acquire after the late reset ({name})"
        );
        // An acquire prepared before a reset but committed after it is the
        // round's one announcement; its retry adds none.
        let late = prepare(&store, &edition, &a, AcquireStatus::Acquired).await;
        store
            .set_holding_acquire_status(&a, AcquireStatus::Queued, None, None)
            .await
            .unwrap();
        commit_prepared(&store, &edition, &a, AcquireStatus::Acquired, late).await;
        assert_eq!(acquired_events(&store, &a).await, 3, "{name}");
        store
            .set_holding_acquire_status(&a, AcquireStatus::Acquired, Some("A/a.m4b"), None)
            .await
            .unwrap();
        assert_eq!(acquired_events(&store, &a).await, 3, "a retry ({name})");
    }
}

/// An acquire state event published with a delay keeps it: the named
/// operation stores the event's delivery time instead of making it
/// deliverable at once (#821).
#[tokio::test]
async fn a_delayed_acquire_event_keeps_its_delivery_time() {
    use crate::AtomicTxnBackend as _;
    let store = sqlite::store().await;
    let (edition, a, _b) = two_holders(&store).await;
    let title = title_of(&store, &a).await;
    // Both the change event and the announcement keep their delay.
    for status in [AcquireStatus::Queued, AcquireStatus::Acquired] {
        let key = (status == AcquireStatus::Acquired).then_some("A/a.m4b");
        let mut event = super::acquire_status_event(
            super::AcquireEventTitle::of_title(&title),
            &edition,
            status,
            key,
            None,
        )
        .unwrap();
        event.delay_seconds = 3600;
        let id = event.id.clone();
        let before = chrono::Utc::now();
        let holding = crate::TitleHolding {
            edition_id: edition.clone(),
            holding_id: a.clone(),
        };
        assert!(crate::InProcessSqliteAtomic::on(store.db().clone())
            .set_acquire_status(
                &holding,
                status,
                key,
                None,
                event,
                crate::AcquireWriteGuard::Plain,
            )
            .await
            .unwrap());
        let row = domain_events::Entity::find_by_id(id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let due = chrono::DateTime::parse_from_rfc3339(&row.deliver_after).unwrap();
        assert!(
            due > before + chrono::Duration::minutes(59),
            "{status:?}: {}",
            row.deliver_after
        );
    }
}
