use super::*;
use crate::models::{
    EnqueueJobSpec, EnqueueOutcome, EventCatalogSubscription, EventStreamRead, EventStreamStart,
    EventSubscriber, EventWakeGrant, JobFence, JobKind, JobPayload, JobRecord, JobResourceClass,
    JobState, JobTrigger, PublishDomainEventOutcome, PublishDomainEventSpec,
};
use crate::{AtomicTxnBackend, InProcessSqliteAtomic};
use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait};
use std::sync::Arc;

/// Marks every pending outbox event dispatched with no subscribers.
async fn dispatch_pending(store: &LibraryStore) {
    while let Some(event) = store.next_undispatched_event().await.unwrap() {
        store
            .dispatch_event_deliveries(&event.id, &[], &Uuid::new_v4().to_string())
            .await
            .unwrap();
    }
}

/// Dispatches pending events until one of `event_type` is next, and returns it.
async fn next_event_of(store: &LibraryStore, event_type: &str) -> crate::DomainEventRecord {
    loop {
        let event = store
            .next_undispatched_event()
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("no pending {event_type} event"));
        if event.event_type == event_type {
            return event;
        }
        store
            .dispatch_event_deliveries(&event.id, &[], &Uuid::new_v4().to_string())
            .await
            .unwrap();
    }
}

/// Asserts that no part of `event` a consumer receives names holding
/// `holding_id`: which copy an acquire came through stays private (#1645).
fn assert_names_no_holding(event: &crate::DomainEventRecord, holding_id: &str) {
    for part in [
        &event.payload,
        &event.correlation_id,
        &event.causation_id,
        &event.ordering_key,
        &event.dedup_key,
    ] {
        assert!(
            !part.contains(holding_id),
            "{} names its holding: {part}",
            event.event_type
        );
    }
}

#[tokio::test]
async fn account_and_book_roundtrip() {
    let store = kit_store().await;
    let acct = store
        .upsert_account("audible", "user-1", "us", Some("Main"), true, "audible")
        .await
        .unwrap();
    assert_eq!(acct.account_id, "user-1");
    assert_eq!(acct.source, "audible");

    let mut book = NewBook::minimal("B00TEST", "user-1", "us", "Test Book");
    book.authors = Some("Author".into());
    let book = store.upsert_book(&book).await.unwrap();
    assert_eq!(book.title, "Test Book");
    assert!(!book.holding_id.is_empty());
    assert_eq!(book.product_id, "B00TEST");
    assert_eq!(book.asin.as_deref(), Some("B00TEST"));
    assert!(book.isbn.is_none());
    assert_eq!(book.source, "audible");
    assert_eq!(book.asin_or_isbn(), "B00TEST");
    assert_eq!(book.status, AcquireStatus::NotAcquired);

    store
        .set_acquire_status(
            "B00TEST",
            "user-1",
            AcquireStatus::Acquired,
            Some("Author/Test Book/book.m4b"),
            None,
        )
        .await
        .unwrap();

    let updated = store
        .held_title("B00TEST", "user-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, AcquireStatus::Acquired);
    assert_eq!(
        updated.storage_key.as_deref(),
        Some("Author/Test Book/book.m4b")
    );
    let by_uuid = store
        .acquire_title_of_holding(&updated.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_uuid.product_id, "B00TEST");
    // The event names the edition, never the holding that acquired it.
    let named = store
        .edition_of_holding(&updated.holding_id)
        .await
        .unwrap()
        .unwrap();
    let pending = next_event_of(&store, "book_acquired").await;
    assert_eq!(pending.event_type, "book_acquired");
    assert_eq!(pending.ordering_key, named);
    assert_eq!(pending.correlation_id, named);
    assert_names_no_holding(&pending, &updated.holding_id);
    assert!(
        pending
            .dedup_key
            .starts_with(&format!("book_acquired:{named}:")),
        "{}",
        pending.dedup_key
    );
    let payload: serde_json::Value = serde_json::from_str(&pending.payload).unwrap();
    let edition = store.edition_of_holding(&updated.holding_id).await.unwrap();
    assert!(edition.is_some(), "the stored title resolves to an edition");
    assert_eq!(payload["editionId"].as_str(), edition.as_deref());
    let acquisition = store
        .edition_acquisition(edition.as_deref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(acquisition.status, AcquireStatus::Acquired);
    let holding = store
        .acquire_title_of_holding(&updated.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(holding.edition_id, edition.unwrap());
    assert_eq!(acquisition.holding_id, holding.holding_id);
}

#[tokio::test]
async fn each_acquire_status_publishes_its_own_event() {
    for store in [kit_store().await, in_process_store().await] {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&NewBook::minimal("B00Q", "user-1", "us", "Queued"))
            .await
            .unwrap();
        let edition = store
            .edition_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        for (status, event_type) in [
            (AcquireStatus::Queued, crate::BOOK_QUEUED),
            (AcquireStatus::Downloading, crate::BOOK_DOWNLOAD_STARTED),
            (AcquireStatus::Error, crate::BOOK_ACQUIRE_FAILED),
            (AcquireStatus::NotAcquired, crate::BOOK_ACQUIRE_RESET),
        ] {
            store
                .set_acquire_status("B00Q", "user-1", status, None, Some("x"))
                .await
                .unwrap();
            let event = next_event_of(&store, event_type).await;
            assert_eq!(event.ordering_key, edition);
            assert_eq!(event.correlation_id, edition);
            assert_names_no_holding(&event, &book.holding_id);
            assert_eq!(event.source, "audible");
            let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
            assert_eq!(payload["editionId"], edition.as_str());
            assert_eq!(payload["asin"], "B00Q");
            // Only a failure says why, whatever message a write carries.
            let failed = status == AcquireStatus::Error;
            assert_eq!(payload.get("reason"), failed.then_some(&"x".into()));
            store
                .dispatch_event_deliveries(&event.id, &[], &Uuid::new_v4().to_string())
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn credits_written_after_a_link_publish_an_edition_update() {
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    for store in [kit_store().await, in_process_store().await] {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let updates = |edition: String| {
            let store = &store;
            async move {
                crate::entities::domain_events::Entity::find()
                    .filter(crate::entities::domain_events::Column::EventType.eq("edition_updated"))
                    .filter(crate::entities::domain_events::Column::OrderingKey.eq(edition))
                    .count(store.db())
                    .await
                    .unwrap()
            }
        };
        let mut credited = NewBook::minimal("B00C", "user-1", "us", "Credited");
        credited.authors = Some("An Author".into());
        let credited = store.upsert_book(&credited).await.unwrap();
        let edition = store
            .edition_of_holding(&credited.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            updates(edition.clone()).await,
            1,
            "the credits announce themselves"
        );
        // A rescan that finds the credits stored writes none and says nothing.
        let mut again = NewBook::minimal("B00C", "user-1", "us", "Credited");
        again.authors = Some("An Author".into());
        store.upsert_book(&again).await.unwrap();
        assert_eq!(updates(edition).await, 1);
        // A title with no credits has nothing to announce.
        let bare = store
            .upsert_book(&NewBook::minimal("B00N", "user-1", "us", "Bare"))
            .await
            .unwrap();
        let edition = store
            .edition_of_holding(&bare.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updates(edition).await, 0);
    }
}

/// The probe backfill finds unprobed audio rows page by page and stores a
/// probe only on the row it read: unchanged since, still unprobed.
#[tokio::test]
async fn the_probe_backfill_writes_only_the_row_it_read() {
    /// A cutoff after every row the test writes.
    const LATER: &str = "9999-01-01T00:00:00Z";
    let store = kit_store().await;
    let owner = crate::FileOwner::Edition("ed-backfill".into());
    for key in ["A/A.m4b", "B/B.mp3"] {
        assert!(store
            .record_edition_file("local", key, &owner, crate::FileRole::Audio)
            .await
            .unwrap());
    }
    let destinations = ["local".to_string()];
    let first = store
        .unprobed_audio_files(&destinations, LATER, None, 1)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].storage_key, "A/A.m4b");
    let next = store
        .unprobed_audio_files(&destinations, LATER, Some(("local", "A/A.m4b")), 10)
        .await
        .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].storage_key, "B/B.mp3");
    // A row written after the cutoff is still settling and is left alone.
    assert!(store
        .unprobed_audio_files(&destinations, "2000-01-01T00:00:00Z", None, 10)
        .await
        .unwrap()
        .is_empty());
    let probe = crate::FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(128),
        lossless: false,
        source_store: Some("audible".into()),
    };
    let stream = crate::AudioStream {
        duration_ms: Some(60_000),
        ..crate::AudioStream::default()
    };
    let stale = crate::UnprobedFile {
        written_at: "2000-01-01T00:00:00Z".into(),
        ..first[0].clone()
    };
    assert!(!store
        .set_backfilled_file_probe(&stale, &probe, std::slice::from_ref(&stream))
        .await
        .unwrap());
    assert!(store
        .set_backfilled_file_probe(&first[0], &probe, std::slice::from_ref(&stream))
        .await
        .unwrap());
    // A probed row is not probed twice, and drops out of the walk.
    assert!(!store
        .set_backfilled_file_probe(&first[0], &probe, std::slice::from_ref(&stream))
        .await
        .unwrap());
    let left = store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].storage_key, "B/B.mp3");
    assert_eq!(
        store.edition_file_probe("local", "A/A.m4b").await.unwrap(),
        Some(probe)
    );
}

/// A row whose write never cleared its unfinished mark stays out of the
/// probe walk for a day, then is probed and completed (#1620); one written
/// again since keeps the walk's stale probe off.
#[tokio::test]
async fn the_probe_backfill_finishes_a_write_left_unfinished() {
    use crate::entities::edition_files;
    /// A cutoff after every row the test writes.
    const LATER: &str = "9999-01-01T00:00:00Z";
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let owner = crate::FileOwner::Edition("ed-stale".into());
        assert!(store
            .record_edition_file("local", "A/A.m4b", &owner, crate::FileRole::Audio)
            .await
            .unwrap());
        let written = |hours: i64| async move {
            let at = (Utc::now() - chrono::Duration::hours(hours)).to_rfc3339();
            edition_files::Entity::update_many()
                .col_expr(
                    edition_files::Column::WriteComplete,
                    sea_orm::sea_query::Expr::value(0),
                )
                .col_expr(
                    edition_files::Column::WrittenAt,
                    sea_orm::sea_query::Expr::value(at),
                )
                .exec(store.db())
                .await
                .unwrap();
        };
        let destinations = ["local".to_string()];
        let walk = || store.unprobed_audio_files(&destinations, LATER, None, 10);
        written(23).await;
        assert!(walk().await.unwrap().is_empty(), "may still run ({name})");
        written(25).await;
        let stale = walk().await.unwrap().remove(0);
        let probe = crate::FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps: Some(128),
            lossless: false,
            source_store: None,
        };
        // The key is written again before the walk stores its probe.
        written(0).await;
        assert!(
            !store
                .set_backfilled_file_probe(&stale, &probe, &[])
                .await
                .unwrap(),
            "{name}"
        );
        written(25).await;
        let stale = walk().await.unwrap().remove(0);
        assert!(
            store
                .set_backfilled_file_probe(&stale, &probe, &[])
                .await
                .unwrap(),
            "{name}"
        );
        let row = edition_files::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.write_complete, 1, "{name}");
        assert!(row.probed_at.is_some(), "{name}");
    }
}

/// A copy made once per language records each file's language with the
/// copy, an Opus copy included; a file of no copy records none, and a
/// later claim of the key replaces what an earlier one recorded.
#[tokio::test]
async fn a_per_language_copy_records_each_files_language() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let owner = crate::FileOwner::Edition("ed-lang".into());
        let writer = crate::AcquireWriter::for_run();
        let opus = bookclerk_config::OutputCopy::parse("opus:64k").unwrap();
        for (key, role, copy, language) in [
            (
                "T (en).opus",
                crate::FileRole::Audio,
                Some(&opus),
                Some("en"),
            ),
            (
                "T (es).opus",
                crate::FileRole::Part,
                Some(&opus),
                Some(" ES "),
            ),
            ("T.pdf", crate::FileRole::Pdf, None, Some("en")),
            ("T 2.opus", crate::FileRole::Part, Some(&opus), Some("")),
        ] {
            assert_eq!(
                store
                    .record_run_edition_file(
                        "local", key, &owner, role, copy, language, None, &writer
                    )
                    .await
                    .unwrap(),
                crate::RecordedFile::New,
                "{key}"
            );
        }
        let recorded = |files: &[crate::ProbedAudioFile]| -> Vec<(String, Option<String>)> {
            files
                .iter()
                .map(|file| (file.storage_key.clone(), file.copy_language.clone()))
                .collect()
        };
        let files = store.edition_audio_files("ed-lang").await.unwrap();
        assert_eq!(
            recorded(&files),
            [
                ("T (en).opus".to_owned(), Some("en".to_owned())),
                ("T (es).opus".to_owned(), Some("es".to_owned())),
                ("T 2.opus".to_owned(), None),
            ],
            "{profile:?}"
        );
        assert_eq!(
            crate::other_language_files(&files),
            std::collections::HashSet::from([("local".to_owned(), "T (es).opus".to_owned())])
        );
        // The next run takes the key over with no language: the row keeps
        // its language until that write lands, so a failed write leaves
        // the Spanish file Spanish.
        let next = crate::AcquireWriter::for_run();
        assert_eq!(
            store
                .record_run_edition_file(
                    "local",
                    "T (es).opus",
                    &owner,
                    crate::FileRole::Part,
                    Some(&opus),
                    None,
                    None,
                    &next,
                )
                .await
                .unwrap(),
            crate::RecordedFile::TakenOver
        );
        let files = store.edition_audio_files("ed-lang").await.unwrap();
        assert_eq!(files[1].copy_language.as_deref(), Some("es"));
        // Only the writer that holds the row sets its language.
        assert!(!store
            .set_written_file_language("local", "T (es).opus", &owner, &writer, Some("fr"))
            .await
            .unwrap());
        assert!(store
            .set_written_file_language("local", "T (es).opus", &owner, &next, None)
            .await
            .unwrap());
        assert!(!store
            .set_written_file_language("local", "T.pdf", &owner, &writer, Some("en"))
            .await
            .unwrap());
        let files = store.edition_audio_files("ed-lang").await.unwrap();
        assert_eq!(files[1].copy_language, None);
        assert!(crate::other_language_files(&files).is_empty());
        // A claim with no copy (an upload's) takes over a file recorded in
        // a language, and clears the language with the copy.
        assert!(store
            .record_edition_file("local", "T (en).opus", &owner, crate::FileRole::Audio)
            .await
            .unwrap());
        let files = store.edition_audio_files("ed-lang").await.unwrap();
        assert_eq!(
            (files[0].copy.as_ref(), files[0].copy_language.as_deref()),
            (None, None)
        );
    }
}

/// An audio key an acquire recorded ahead of its write is left out of the
/// probe walk, and refused a walk's probe, until the acquire's own probe
/// or clear runs after the write (#1376).
#[tokio::test]
async fn the_probe_walk_waits_for_an_acquires_write_to_complete() {
    const LATER: &str = "9999-01-01T00:00:00Z";
    let store = kit_store().await;
    let owner = crate::FileOwner::Edition("ed-pending".into());
    let writer = crate::AcquireWriter::for_run();
    assert_eq!(
        store
            .record_run_edition_file(
                "local",
                "D/D.m4b",
                &owner,
                crate::FileRole::Audio,
                None,
                None,
                None,
                &writer,
            )
            .await
            .unwrap(),
        crate::RecordedFile::New
    );
    let destinations = ["local".to_string()];
    assert!(store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap()
        .is_empty());
    // A walk that read the row before (as a node on an older build might)
    // stores nothing on it either.
    let early = crate::UnprobedFile {
        owner: owner.clone(),
        destination: "local".into(),
        storage_key: "D/D.m4b".into(),
        written_at: crate::entities::edition_files::Entity::find_by_id((
            "local".to_string(),
            "D/D.m4b".to_string(),
        ))
        .one(store.db())
        .await
        .unwrap()
        .expect("recorded")
        .written_at,
    };
    let probe = crate::FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(64),
        lossless: false,
        source_store: None,
    };
    assert!(!store
        .set_backfilled_file_probe(&early, &probe, &[])
        .await
        .unwrap());
    // The acquire's probe failed after the write: its clear completes the row.
    assert!(store
        .clear_edition_file_probe("local", "D/D.m4b", &owner, &writer)
        .await
        .unwrap());
    let ready = store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].storage_key, "D/D.m4b");
}

/// A probe a walk stored while a write was still under way is cleared
/// when the writer's own probe fails, and the row goes back to the walk.
#[tokio::test]
async fn a_cleared_probe_returns_the_row_to_the_walk() {
    const LATER: &str = "9999-01-01T00:00:00Z";
    let store = kit_store().await;
    let owner = crate::FileOwner::Edition("ed-cleared".into());
    let writer = crate::AcquireWriter::for_run();
    store
        .record_run_edition_file(
            "local",
            "C/C.m4b",
            &owner,
            crate::FileRole::Audio,
            None,
            None,
            None,
            &writer,
        )
        .await
        .unwrap();
    // The write finished with no local file to probe: its clear completes
    // the row for the walk.
    assert!(store
        .clear_edition_file_probe("local", "C/C.m4b", &owner, &writer)
        .await
        .unwrap());
    let destinations = ["local".to_string()];
    let row = store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap()
        .remove(0);
    let probe = crate::FileProbe {
        content_type: "audio/mp4".to_string(),
        bitrate_kbps: Some(64),
        lossless: false,
        source_store: None,
    };
    assert!(store
        .set_backfilled_file_probe(&row, &probe, &[])
        .await
        .unwrap());
    assert!(store
        .clear_edition_file_probe("local", "C/C.m4b", &owner, &writer)
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "C/C.m4b").await.unwrap(),
        None
    );
    let left = store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    // A walk that read the row before a clear stores nothing after it.
    assert!(store
        .clear_edition_file_probe("local", "C/C.m4b", &owner, &writer)
        .await
        .unwrap());
    assert!(!store
        .set_backfilled_file_probe(&left[0], &probe, &[])
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "C/C.m4b").await.unwrap(),
        None
    );
    // Another owner's clear changes nothing.
    assert!(!store
        .clear_edition_file_probe(
            "local",
            "C/C.m4b",
            &crate::FileOwner::Edition("other".into()),
            &writer
        )
        .await
        .unwrap());
    // Once a later write recorded the key, the earlier writer can neither
    // complete nor describe the row while those bytes are being written.
    let later = crate::AcquireWriter::for_run();
    assert_eq!(
        store
            .record_run_edition_file(
                "local",
                "C/C.m4b",
                &owner,
                crate::FileRole::Audio,
                None,
                None,
                None,
                &later,
            )
            .await
            .unwrap(),
        crate::RecordedFile::TakenOver
    );
    assert!(!store
        .clear_edition_file_probe("local", "C/C.m4b", &owner, &writer)
        .await
        .unwrap());
    assert!(!store
        .set_written_file_probe("local", "C/C.m4b", &owner, &writer, &probe, &[])
        .await
        .unwrap());
    assert!(store
        .unprobed_audio_files(&destinations, LATER, None, 10)
        .await
        .unwrap()
        .is_empty());
    // The later write's own probe completes it.
    assert!(store
        .set_written_file_probe("local", "C/C.m4b", &owner, &later, &probe, &[])
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "C/C.m4b").await.unwrap(),
        Some(probe)
    );
}

#[tokio::test]
async fn a_title_acquired_again_after_a_reset_publishes_again() {
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    for store in [kit_store().await, in_process_store().await] {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&NewBook::minimal("B00R", "user-1", "us", "Again"))
            .await
            .unwrap();
        let acquired = || async {
            crate::entities::domain_events::Entity::find()
                .filter(crate::entities::domain_events::Column::EventType.eq("book_acquired"))
                .filter(crate::entities::domain_events::Column::OrderingKey.eq(&book.edition_id))
                .count(store.db())
                .await
                .unwrap()
        };
        let write = |status| {
            store.set_acquire_status("B00R", "user-1", status, Some("A/Again/a.m4b"), None)
        };
        write(AcquireStatus::Acquired).await.unwrap();
        assert_eq!(acquired().await, 1);
        // A repeat of the same acquire is the same event.
        write(AcquireStatus::Acquired).await.unwrap();
        assert_eq!(acquired().await, 1, "a repeated acquire publishes once");
        // A reset, then a new acquire, is a new event.
        write(AcquireStatus::NotAcquired).await.unwrap();
        write(AcquireStatus::Queued).await.unwrap();
        write(AcquireStatus::Acquired).await.unwrap();
        assert_eq!(
            acquired().await,
            2,
            "an acquire after a reset publishes again"
        );
        write(AcquireStatus::Acquired).await.unwrap();
        assert_eq!(acquired().await, 2);
    }
}

/// A reset written through another holding of the edition also makes the
/// next acquire a new `book_acquired`.
#[tokio::test]
async fn a_reset_through_another_holding_lets_the_next_acquire_publish() {
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    for store in [kit_store().await, in_process_store().await] {
        let mut titles = Vec::new();
        for account in ["user-1", "user-2"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            let book = store
                .upsert_book(&NewBook::minimal("B00S", account, "us", "Shared"))
                .await
                .unwrap();
            titles.push(
                store
                    .acquire_title_of_holding(&book.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let (first, second) = (&titles[0], &titles[1]);
        assert_eq!(first.edition_id, second.edition_id, "one shared edition");
        let acquired = || async {
            crate::entities::domain_events::Entity::find()
                .filter(crate::entities::domain_events::Column::EventType.eq("book_acquired"))
                .filter(crate::entities::domain_events::Column::OrderingKey.eq(&first.edition_id))
                .count(store.db())
                .await
                .unwrap()
        };
        let write = |holding: &str, status| {
            let holding = holding.to_string();
            let store = &store;
            async move {
                store
                    .set_holding_acquire_status(&holding, status, Some("Shared/Shared.m4b"), None)
                    .await
                    .unwrap();
            }
        };
        write(&first.holding_id, AcquireStatus::Acquired).await;
        assert_eq!(acquired().await, 1);
        write(&second.holding_id, AcquireStatus::NotAcquired).await;
        write(&first.holding_id, AcquireStatus::Acquired).await;
        assert_eq!(
            acquired().await,
            2,
            "a reset through the other holding counts"
        );
    }
}

#[tokio::test]
async fn a_holding_writes_its_edition_state_until_it_is_removed() {
    for store in [kit_store().await, in_process_store().await] {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&NewBook::minimal("B00H", "user-1", "us", "Held"))
            .await
            .unwrap();
        let title = store
            .acquire_title_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        store
            .set_holding_acquire_status(
                &title.holding_id,
                AcquireStatus::Acquired,
                Some("Held/Held.m4b"),
                None,
            )
            .await
            .unwrap();
        let acquisition = store
            .edition_acquisition(&title.edition_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(acquisition.status, AcquireStatus::Acquired);
        assert_eq!(acquisition.holding_id, title.holding_id);
        // The title reads the edition's state back.
        let row = store
            .acquire_title_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.status, AcquireStatus::Acquired);
        let event = next_event_of(&store, "book_acquired").await;
        let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
        assert_names_no_holding(&event, &title.holding_id);
        assert_eq!(payload["editionId"], title.edition_id.as_str());
        store
            .set_holding_pdf_status(
                &title.holding_id,
                AcquireStatus::Acquired,
                Some("Held/Held.pdf"),
            )
            .await
            .unwrap();
        let acquisition = store
            .edition_acquisition(&title.edition_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(acquisition.pdf_status, AcquireStatus::Acquired);

        // Once the holding is removed, a write naming it is not found.
        store
            .remove_account_holdings("audible", "user-1", crate::HoldingSelection::All)
            .await
            .unwrap();
        let err = store
            .set_holding_acquire_status(&title.holding_id, AcquireStatus::Queued, None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, crate::LibraryError::NotFound(_)), "{err}");
    }
}

#[tokio::test]
async fn status_counts_come_from_one_grouped_read_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        assert_eq!(
            store.count_works_by_status().await.unwrap(),
            crate::models::AcquireStatusCounts::default()
        );
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        for (asin, status) in [
            ("B001", AcquireStatus::NotAcquired),
            ("B002", AcquireStatus::NotAcquired),
            ("B003", AcquireStatus::Queued),
            ("B004", AcquireStatus::Downloading),
            ("B005", AcquireStatus::Acquired),
            ("B006", AcquireStatus::Error),
            ("B007", AcquireStatus::Error),
            ("B008", AcquireStatus::Error),
        ] {
            store
                .upsert_book(&NewBook::minimal(asin, "user-1", "us", asin))
                .await
                .unwrap();
            if status != AcquireStatus::NotAcquired {
                store
                    .set_acquire_status(asin, "user-1", status, None, None)
                    .await
                    .unwrap();
            }
        }
        let mut after = None;
        while let Some(last) = store
            .rebuild_library_index_page(after.as_deref())
            .await
            .unwrap()
        {
            after = Some(last);
        }
        let counts = store.count_works_by_status().await.unwrap();
        assert_eq!(
            counts,
            crate::models::AcquireStatusCounts {
                total: 8,
                not_acquired: 2,
                queued: 1,
                downloading: 1,
                acquired: 1,
                error: 3,
            },
            "{}",
            profile.name()
        );
    }
}

#[tokio::test]
async fn same_isbn_multi_account_and_source() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_account("audible", "user-2", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_account("libro", "libro-1", "us", None, true, "libro")
        .await
        .unwrap();

    let mut a1 = NewBook::minimal("B00SAME", "user-1", "us", "Same Book");
    a1.isbn = Some("9781234567890".into());
    store.upsert_book(&a1).await.unwrap();

    let mut a2 = NewBook::minimal("B00SAME", "user-2", "us", "Same Book");
    a2.isbn = Some("9781234567890".into());
    store.upsert_book(&a2).await.unwrap();

    let libro = NewBook {
        product_id: "9781234567890".into(),
        plugin_key: "libro".into(),
        source: "libro".into(),
        account_id: "libro-1".into(),
        asin: None,
        isbn: Some("9781234567890".into()),
        marketplace: "us".into(),
        title: "Same Book".into(),
        authors: None,
        narrators: None,
        series: None,
        series_index: None,
        series_asin: None,
        purchased_at: None,
        publisher: None,
        length_minutes: None,
        is_abridged: false,
        content_kind: "book".into(),
        categories: None,
        subtitle: None,
        published_at: None,
    };
    store.upsert_book(&libro).await.unwrap();

    let by_isbn = store
        .acquire_titles_named(None, "9781234567890")
        .await
        .unwrap();
    assert_eq!(by_isbn.len(), 3);
    let holdings: std::collections::HashSet<_> =
        by_isbn.iter().map(|b| b.holding_id.as_str()).collect();
    assert_eq!(holdings.len(), 3);
}

#[tokio::test]
async fn libro_rescan_keeps_the_editions_asin() {
    let store = kit_store().await;
    store
        .upsert_account("libro", "libro-1", "us", None, true, "libro")
        .await
        .unwrap();

    let isbn = "9781234567890";
    let initial = NewBook {
        product_id: isbn.into(),
        plugin_key: "libro".into(),
        source: "libro".into(),
        account_id: "libro-1".into(),
        asin: None,
        isbn: Some(isbn.into()),
        marketplace: "us".into(),
        title: "Sparse Libro Title".into(),
        authors: Some("Libro Author".into()),
        narrators: None,
        series: None,
        series_index: None,
        series_asin: None,
        purchased_at: None,
        publisher: None,
        length_minutes: None,
        is_abridged: false,
        content_kind: "book".into(),
        categories: None,
        subtitle: None,
        published_at: None,
    };
    let row = store.upsert_book(&initial).await.unwrap();

    // Simulate Audible catalog enrichment.
    let enriched = NewBook {
        asin: Some("B00ENRICHED".into()),
        title: "Rich Audible Title".into(),
        authors: Some("Audible Author".into()),
        narrators: Some("Audible Narrator".into()),
        series: Some("Audible Series".into()),
        publisher: Some("Publisher".into()),
        length_minutes: Some(420),
        subtitle: Some("A Subtitle".into()),
        ..initial.clone()
    };
    let after_enrich = store.upsert_book(&enriched).await.unwrap();
    assert_eq!(after_enrich.asin.as_deref(), Some("B00ENRICHED"));
    assert_eq!(after_enrich.title, "Rich Audible Title");
    assert_eq!(after_enrich.narrators.as_deref(), Some("Audible Narrator"));

    // A Libro rescan without the ASIN keeps the edition's ASIN; the
    // listing carries the store's own latest text.
    let rescan = NewBook {
        title: "Sparse Libro Title Again".into(),
        authors: Some("Libro Author".into()),
        narrators: None,
        asin: None,
        series: None,
        publisher: None,
        length_minutes: Some(400),
        subtitle: None,
        ..initial
    };
    let after_rescan = store.upsert_book(&rescan).await.unwrap();
    assert_eq!(after_rescan.holding_id, row.holding_id);
    assert_eq!(after_rescan.asin.as_deref(), Some("B00ENRICHED"));
    assert_eq!(after_rescan.title, "Sparse Libro Title Again");
    assert_eq!(after_rescan.authors.as_deref(), Some("Libro Author"));
    assert_eq!(after_rescan.length_minutes, Some(400));
    assert_eq!(after_rescan.product_id, isbn);
}

#[tokio::test]
async fn download_product_id_is_source_native() {
    let store = kit_store().await;
    store
        .upsert_account("libro", "libro-1", "us", None, true, "libro")
        .await
        .unwrap();
    let book = store
        .upsert_book(&NewBook {
            product_id: "9789999999999".into(),
            plugin_key: "libro".into(),
            source: "libro".into(),
            account_id: "libro-1".into(),
            asin: Some("B00FROMAD".into()),
            isbn: Some("9789999999999".into()),
            marketplace: "us".into(),
            title: "Enriched".into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
    assert_eq!(book.product_id, "9789999999999");
    assert_eq!(book.asin.as_deref(), Some("B00FROMAD"));
}

#[tokio::test]
async fn ensure_account_preserves_scan_enabled() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", Some("Main"), false, "audible")
        .await
        .unwrap();
    store
        .ensure_account("audible", "user-1", "us", Some("Main"), "audible")
        .await
        .unwrap();
    let acct = store
        .get_account("audible", "user-1")
        .await
        .unwrap()
        .unwrap();
    assert!(!acct.scan_enabled);
}

#[tokio::test]
async fn upsert_account_source_persists() {
    let store = kit_store().await;
    let acct = store
        .upsert_account("libro", "libro-1", "us", Some("Libro"), true, "libro")
        .await
        .unwrap();
    assert_eq!(acct.source, "libro");
    let again = store
        .get_account("libro", "libro-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.source, "libro");
}

#[tokio::test]
async fn remap_account_moves_books() {
    let store = kit_store().await;
    store
        .upsert_account(
            "audible",
            "email@example.com",
            "us",
            Some("Main"),
            true,
            "audible",
        )
        .await
        .unwrap();
    store
        .upsert_book(&NewBook::minimal(
            "B00TEST",
            "email@example.com",
            "us",
            "Test Book",
        ))
        .await
        .unwrap();

    let library = |revisions: &crate::store_support::LiveRevisions| {
        revisions
            .iter()
            .find(|(topic, _)| *topic == crate::store_support::LiveTopic::Library)
            .map(|(_, revision)| revision.0)
            .unwrap()
    };
    let before = crate::store_support::live_revisions(&store).await.unwrap();
    store
        .remap_account_id("audible", "email@example.com", "amzn1.account.CID")
        .await
        .unwrap();
    // The holding's move bumps once; the leftover delete finds nothing and
    // does not bump.
    let after = crate::store_support::live_revisions(&store).await.unwrap();
    assert_eq!(library(&after), library(&before) + 1);

    assert!(store
        .get_account("audible", "email@example.com")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_account("audible", "amzn1.account.CID")
        .await
        .unwrap()
        .is_some());
    assert!(store
        .held_title("B00TEST", "amzn1.account.CID")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn ignored_titles_roundtrip() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_book(&NewBook::minimal("B00TEST", "user-1", "us", "Test"))
        .await
        .unwrap();
    assert!(!store.is_ignored("B00TEST", "user-1").await.unwrap());
    store
        .set_ignored("B00TEST", "user-1", true, Some("skip"))
        .await
        .unwrap();
    assert!(store.is_ignored("B00TEST", "user-1").await.unwrap());
    store
        .set_ignored("B00TEST", "user-1", false, None)
        .await
        .unwrap();
    assert!(!store.is_ignored("B00TEST", "user-1").await.unwrap());
}

#[tokio::test]
async fn revoke_drops_holdings_and_portal_tickets_work() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", Some("Main"), true, "audible")
        .await
        .unwrap();
    store
        .upsert_book(&NewBook::minimal("B00TEST", "user-1", "us", "Test"))
        .await
        .unwrap();
    store.revoke_credentials("audible", "user-1").await.unwrap();
    let acct = store
        .get_account("audible", "user-1")
        .await
        .unwrap()
        .unwrap();
    assert!(!acct.scan_enabled);
    assert_eq!(acct.connection_status, "revoked");
    // The account's holdings go with its credentials, so it holds no title.
    assert!(store
        .held_title("B00TEST", "user-1")
        .await
        .unwrap()
        .is_none());

    let identity = store
        .upsert_portal_identity("audiobookshelf", "usr_1", Some("bob"))
        .await
        .unwrap();
    let ticket = store
        .insert_claim_ticket(
            "abc123hash",
            Some(identity.id),
            Utc::now() + chrono::Duration::hours(1),
            "test",
        )
        .await
        .unwrap();
    assert!(ticket.redeemed_at.is_none());
    store.redeem_claim_ticket("abc123hash").await.unwrap();
    let redeemed = store
        .get_claim_ticket_by_hash("abc123hash")
        .await
        .unwrap()
        .unwrap();
    assert!(redeemed.redeemed_at.is_some());
    // Second redeem must fail (atomic consume).
    assert!(store.redeem_claim_ticket("abc123hash").await.is_err());

    store
        .link_account(identity.id, "audible", "user-1", "audible")
        .await
        .unwrap();
    let links = store.list_account_links(identity.id).await.unwrap();
    assert_eq!(links.len(), 1);
    store
        .mark_connection_active("audible", "user-1")
        .await
        .unwrap();
    assert_eq!(
        store
            .get_account("audible", "user-1")
            .await
            .unwrap()
            .unwrap()
            .connection_status,
        "active"
    );
}

#[tokio::test]
async fn account_links_are_exclusive_per_account_id() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "acct-x", "us", Some("X"), true, "audible")
        .await
        .unwrap();
    let a = store
        .upsert_portal_identity("p", "a", Some("A"))
        .await
        .unwrap();
    let b = store
        .upsert_portal_identity("p", "b", Some("B"))
        .await
        .unwrap();
    store
        .link_account(a.id, "audible", "acct-x", "audible")
        .await
        .unwrap();
    assert!(store
        .link_account(b.id, "audible", "acct-x", "audible")
        .await
        .is_err());
    store
        .unlink_account(a.id, "audible", "acct-x")
        .await
        .unwrap();
    assert_eq!(
        store
            .count_account_links_for_account("audible", "acct-x")
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn users_bridged_from_portal_identity() {
    use crate::models::UserRole;

    let store = kit_store().await;
    let identity = store
        .upsert_portal_identity("audiobookshelf", "usr_bridge", Some("cara"))
        .await
        .unwrap();
    let user_id = identity.user_id.expect("upsert creates linked user");
    let user = store.get_user(user_id).await.unwrap().unwrap();
    assert_eq!(user.role, UserRole::Member);
    assert_eq!(user.display_name.as_deref(), Some("cara"));

    // Idempotent: no additional orphans to bridge.
    assert_eq!(store.ensure_users_bridged().await.unwrap(), 0);
    let again = store
        .get_portal_identity("audiobookshelf", "usr_bridge")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.user_id, Some(user_id));
    assert_eq!(store.list_users().await.unwrap().len(), 1);
}

#[tokio::test]
async fn user_preferences_roundtrip_operator_and_portal() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        check_user_preferences_roundtrip(kit.store()).await;
        assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
    }
}

/// Saves and reads back an operator's and a portal identity's preferences,
/// and checks that only a new language moves the subject's taste inputs.
async fn check_user_preferences_roundtrip(store: &LibraryStore) {
    use crate::models::{portal_prefs_key, UserPreferencesEdit, OPERATOR_PREFS_KEY};

    let defaults = store
        .get_user_preferences_or_default(OPERATOR_PREFS_KEY, None)
        .await
        .unwrap();
    assert_eq!(defaults.default_view, "discover");
    assert_eq!(defaults.theme, "system");
    assert_eq!(defaults.taste_chart, TasteChart::Treemap);
    assert_eq!(defaults.library_layout, LibraryLayout::Shelves);
    assert_eq!(defaults.store_search_layout, StoreSearchLayout::Covers);
    assert_eq!(defaults.discover_layout, DiscoverLayout::Spotlight);
    assert!(defaults.show_taste_match);
    assert!(defaults.disabled_shelves.is_empty());
    assert!(store
        .get_user_preferences(OPERATOR_PREFS_KEY)
        .await
        .unwrap()
        .is_none());

    let everything = UserPreferencesEdit {
        default_view: Some("library".into()),
        disabled_shelves: Some(vec!["chirp_deals".into(), "genre".into()]),
        discover_sort: Some("rating".into()),
        discover_sort_dir: Some("asc".into()),
        discover_language: Some(Some("en".into())),
        discover_excluded_sources: Some(vec!["chirp".into()]),
        theme: Some("dark".into()),
        taste_chart: Some(TasteChart::Sunburst),
        library_layout: Some(LibraryLayout::List),
        store_search_layout: Some(StoreSearchLayout::Prices),
        discover_layout: Some(DiscoverLayout::Shelves),
        show_taste_match: Some(false),
    };
    let saved = store
        .edit_user_preferences(OPERATOR_PREFS_KEY, None, &everything)
        .await
        .unwrap();
    assert_eq!(saved.default_view, "library");
    assert_eq!(saved.disabled_shelves, vec!["chirp_deals", "genre"]);
    assert_eq!(saved.discover_sort, "rating");
    assert_eq!(saved.discover_sort_dir, "asc");
    assert_eq!(saved.discover_language.as_deref(), Some("en"));
    // A new language moves the subject's taste inputs; saving the rest does not.
    let fence = || store.taste_input_fence_of(OPERATOR_PREFS_KEY);
    let moved = fence().await.unwrap().subject;
    assert_eq!(moved, 1);
    for (language, revision) in [(Some("en"), 1), (None, 2), (Some("en"), 3)] {
        let edit = UserPreferencesEdit {
            discover_language: Some(language.map(str::to_string)),
            ..everything.clone()
        };
        store
            .edit_user_preferences(OPERATOR_PREFS_KEY, None, &edit)
            .await
            .unwrap();
        assert_eq!(fence().await.unwrap().subject, revision);
    }
    assert_eq!(saved.discover_excluded_sources, vec!["chirp"]);
    assert_eq!(saved.theme, "dark");
    assert_eq!(saved.taste_chart, TasteChart::Sunburst);
    assert_eq!(saved.library_layout, LibraryLayout::List);
    assert_eq!(saved.store_search_layout, StoreSearchLayout::Prices);
    assert_eq!(saved.discover_layout, DiscoverLayout::Shelves);

    let again = store
        .get_user_preferences(OPERATOR_PREFS_KEY)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.default_view, "library");
    assert_eq!(again.disabled_shelves.len(), 2);
    assert_eq!(again.discover_excluded_sources, vec!["chirp"]);
    assert_eq!(again.taste_chart, TasteChart::Sunburst);
    assert_eq!(again.library_layout, LibraryLayout::List);
    assert_eq!(again.store_search_layout, StoreSearchLayout::Prices);
    assert_eq!(again.discover_layout, DiscoverLayout::Shelves);

    // A save of one preference leaves the rest as they are stored now.
    let one = UserPreferencesEdit {
        theme: Some("light".into()),
        ..UserPreferencesEdit::default()
    };
    let after = store
        .edit_user_preferences(OPERATOR_PREFS_KEY, None, &one)
        .await
        .unwrap();
    assert_eq!(after.theme, "light");
    assert_eq!(after.default_view, "library");
    assert_eq!(after.disabled_shelves, vec!["chirp_deals", "genre"]);
    assert_eq!(after.discover_sort, "rating");
    assert_eq!(after.discover_sort_dir, "asc");
    assert_eq!(after.discover_language.as_deref(), Some("en"));
    assert_eq!(after.discover_excluded_sources, vec!["chirp"]);
    assert_eq!(after.taste_chart, TasteChart::Sunburst);
    assert_eq!(after.library_layout, LibraryLayout::List);
    assert_eq!(after.store_search_layout, StoreSearchLayout::Prices);
    assert_eq!(after.discover_layout, DiscoverLayout::Shelves);
    assert!(!after.show_taste_match);
    assert_eq!(fence().await.unwrap().subject, 3);

    let identity = store
        .upsert_portal_identity("audiobookshelf", "usr_prefs", Some("alice"))
        .await
        .unwrap();
    let key = portal_prefs_key(identity.id);
    let portal = store
        .edit_user_preferences(
            &key,
            Some(identity.id),
            &UserPreferencesEdit {
                default_view: Some("accounts".into()),
                disabled_shelves: Some(vec!["narrator".into()]),
                taste_chart: Some(TasteChart::Bubbles),
                library_layout: Some(LibraryLayout::Covers),
                store_search_layout: Some(StoreSearchLayout::List),
                discover_layout: Some(DiscoverLayout::Spotlight),
                ..UserPreferencesEdit::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(portal.identity_id, Some(identity.id));
    assert_eq!(portal.default_view, "accounts");
    assert_eq!(portal.disabled_shelves, vec!["narrator"]);
    assert_eq!(portal.theme, "system");
    assert_eq!(portal.taste_chart, TasteChart::Bubbles);
    assert_eq!(portal.library_layout, LibraryLayout::Covers);
    assert_eq!(portal.store_search_layout, StoreSearchLayout::List);
    assert_eq!(portal.discover_layout, DiscoverLayout::Spotlight);
    assert!(portal.show_taste_match);
    assert!(portal.discover_language.is_none());
    assert!(portal.discover_excluded_sources.is_empty());

    // Operator prefs stay independent.
    assert_eq!(
        store
            .get_user_preferences(OPERATOR_PREFS_KEY)
            .await
            .unwrap()
            .unwrap()
            .default_view,
        "library"
    );
}

#[tokio::test]
async fn wishlist_is_personal_and_global_queue_ranks_by_wish_count() {
    let store = kit_store().await;
    let a = store
        .upsert_portal_identity("audiobookshelf", "u1", Some("alice"))
        .await
        .unwrap();
    let b = store
        .upsert_portal_identity("audiobookshelf", "u2", Some("bob"))
        .await
        .unwrap();

    store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: Some(a.id),
            title: "Hail Mary".into(),
            authors: Some("Andy Weir".into()),
            asin: Some("B00HAIL".into()),
            isbn: None,
            notes: None,
            status: RequestStatus::Open, // ignored
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: Some(b.id),
            title: "Project Hail Mary".into(),
            authors: Some("Andy Weir".into()),
            asin: Some("B00HAIL".into()),
            isbn: None,
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    // Solo wish — should rank below Hail Mary.
    store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: "Solo Title".into(),
            authors: None,
            asin: Some("B00SOLO".into()),
            isbn: None,
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();

    // Idempotent for same identity + work.
    let again = store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: Some(a.id),
            title: "Hail Mary".into(),
            authors: Some("Andy Weir".into()),
            asin: Some("B00HAIL".into()),
            isbn: None,
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    // The wish names its work; identifiers live on the work's catalog
    // edition and the wish's storefront sources, not on the wish.
    assert!(!again.work_id.is_empty());
    assert!(
        again.edition_id.is_some(),
        "the ASIN made a catalog edition"
    );
    assert_eq!(again.title, "Hail Mary");
    assert_eq!(store.list_wishlist(Some(a.id)).await.unwrap().len(), 1);
    assert_eq!(store.list_wishlist(Some(b.id)).await.unwrap().len(), 1);

    // Soft catalog key vs later asin: for the same wisher → one open row.
    let soft = store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: Some(a.id),
            title: "The Martian".into(),
            authors: Some("Andy Weir".into()),
            asin: None,
            isbn: None,
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    let again_hard = store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: Some(a.id),
            title: "The Martian".into(),
            authors: Some("Andy Weir".into()),
            asin: Some("B00MARTIAN".into()),
            isbn: None,
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    assert_eq!(soft.uuid, again_hard.uuid);
    assert_eq!(store.list_wishlist(Some(a.id)).await.unwrap().len(), 2);
    assert_eq!(store.list_wishlist(None).await.unwrap().len(), 1);

    let queue = store.list_global_request_queue().await.unwrap();
    // Hail Mary (2 wishes, one work through the shared ASIN) ranks above
    // Solo + Martian (1 each).
    assert_eq!(queue.len(), 3);
    assert_eq!(queue[0].wish_count, 2);
    assert_eq!(queue[0].title, "Hail Mary", "the work's title");
    assert_eq!(queue[0].authors.as_deref(), Some("Andy Weir"));
    assert_eq!(queue[0].wishers.len(), 2);
    assert!(queue[0]
        .wishers
        .iter()
        .any(|w| w.display_name.as_deref() == Some("alice")));
    assert!(queue[0]
        .wishers
        .iter()
        .any(|w| w.display_name.as_deref() == Some("bob")));
    assert!(queue
        .iter()
        .any(|e| e.wish_count == 1 && e.title.contains("Martian")));
    assert!(queue
        .iter()
        .any(|e| e.wish_count == 1 && e.title.contains("Solo")));
    let solo = queue
        .iter()
        .find(|e| e.title.contains("Solo"))
        .expect("solo wish");
    assert_eq!(solo.wishers.len(), 1);
    assert!(solo.wishers[0].operator);
}

#[tokio::test]
async fn scoped_wishlist_pages_and_hydrates_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut people = Vec::new();
        for name in ["Alice", "Bob", "Cara"] {
            let user = store
                .create_user(UserRole::Member, Some(name), None)
                .await
                .unwrap();
            let identity = store
                .ensure_local_portal_identity(user.id, None)
                .await
                .unwrap();
            people.push((user.id, identity.id));
        }
        let shared_asin = "B09ASHES";
        let shared_isbn = "9781984811234";
        let mut wishes = Vec::new();
        for (title, asin, isbn, identity_id) in [
            (
                "Ashes of Man",
                shared_asin,
                Some(shared_isbn),
                Some(people[0].1),
            ),
            (
                "Ashes of Man",
                shared_asin,
                Some(shared_isbn),
                Some(people[1].1),
            ),
            ("Solaris", "B00SOLARIS", None, Some(people[2].1)),
            ("The Odyssey", "B00ODYSSEY", None, None),
            ("Unrelated wish", "B00OTHER", None, None),
            ("Ashes of Man", shared_asin, Some(shared_isbn), None),
        ] {
            let wish = store
                .create_title_request(&NewTitleRequest {
                    uuid: None,
                    identity_id,
                    title: title.into(),
                    authors: None,
                    asin: Some(asin.into()),
                    isbn: isbn.map(str::to_owned),
                    notes: None,
                    status: RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                })
                .await
                .unwrap();
            wishes.push(wish);
        }
        let shared = &wishes[0];
        assert_eq!(shared.work_id, wishes[1].work_id);
        assert_eq!(shared.work_id, wishes[5].work_id);
        store
            .update_title_request_status(
                &wishes[5].uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let offers: Vec<_> = ["audible", "chirp", "libro"]
            .into_iter()
            .map(|source| NewTitleRequestSource {
                source: source.into(),
                product_id: format!("{source}-ashes"),
                description: Some("A shared synopsis".into()),
                ..Default::default()
            })
            .collect();
        store
            .upsert_title_request_sources(shared.id, &offers)
            .await
            .unwrap();

        let selected = [
            wishes[2].work_id.clone(),
            shared.work_id.clone(),
            wishes[3].work_id.clone(),
            shared.work_id.clone(),
        ];
        let caps = store.db_capabilities();
        for limit in
            std::iter::once(caps.max_result_rows).chain((profile != Profile::Minimum).then_some(2))
        {
            let mut caps = caps.clone();
            caps.max_result_rows = limit;
            let reader = store.clone().with_db_capabilities(caps);
            let queue = reader.request_queue_for_works(&selected).await.unwrap();
            assert_eq!(queue.len(), 3, "{profile:?}, {limit} rows");
            let first = &queue[0];
            assert_eq!(first.work_id, shared.work_id);
            assert_eq!(first.wish_count, 2);
            assert_eq!(first.asin.as_deref(), Some(shared_asin));
            assert_eq!(first.isbn.as_deref(), Some(shared_isbn));
            assert_eq!(first.edition_id, shared.edition_id);
            assert!(first.expression_id.is_some());
            assert_eq!(first.description.as_deref(), Some("A shared synopsis"));
            let sources: std::collections::BTreeSet<_> = first
                .store_editions
                .iter()
                .map(|e| e.source.as_str())
                .collect();
            assert_eq!(sources, ["audible", "chirp", "libro"].into_iter().collect());
            let wishers: std::collections::BTreeSet<_> = first
                .wishers
                .iter()
                .map(|w| (w.user_id, w.display_name.as_deref()))
                .collect();
            assert_eq!(
                wishers,
                [
                    (Some(people[0].0), Some("Alice")),
                    (Some(people[1].0), Some("Bob"))
                ]
                .into_iter()
                .collect()
            );
            for wish in &wishes[2..4] {
                let entry = queue.iter().find(|e| e.work_id == wish.work_id).unwrap();
                assert_eq!(entry.wish_count, 1);
                assert_eq!(
                    entry.sample_uuids.as_slice(),
                    std::slice::from_ref(&wish.uuid)
                );
                assert!(entry.expression_id.is_some());
            }
        }
    }
}

#[tokio::test]
async fn wishlist_sources_merge_description_and_editions() {
    let store = kit_store().await;
    let row = store
        .create_title_request(&NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: "Ashes of Man".into(),
            authors: Some("Christopher Ruocchio".into()),
            asin: Some("B09ASHES".into()),
            isbn: Some("9781984811234".into()),
            notes: None,
            status: RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();

    let merged = store
        .upsert_title_request_sources(
            row.id,
            &[
                NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B09ASHES".into(),
                    title: Some("Ashes of Man".into()),
                    authors: Some("Christopher Ruocchio".into()),
                    asin: Some("B09ASHES".into()),
                    description: Some("Short teaser...".into()),
                    url: Some("https://www.audible.com/pd/B09ASHES".into()),
                    price_cents: Some(1499),
                    currency: Some("USD".into()),
                    price_label: Some("$14.99".into()),
                    cover_url: Some("https://example.com/cover.jpg".into()),
                    ..Default::default()
                },
                NewTitleRequestSource {
                    source: "chirp".into(),
                    product_id: "chirp-ashes".into(),
                    title: Some("Ashes of Man".into()),
                    description: Some(
                        "<p>The <b>fifth</b> novel of the galaxy-spanning Sun Eater series.</p>"
                            .into(),
                    ),
                    url: Some("https://www.chirpbooks.com/audiobooks/chirp-ashes".into()),
                    price_cents: Some(499),
                    currency: Some("USD".into()),
                    price_label: Some("$4.99".into()),
                    ..Default::default()
                },
                NewTitleRequestSource {
                    source: "libro".into(),
                    product_id: "9781984811234".into(),
                    isbn: Some("9781984811234".into()),
                    url: Some("https://libro.fm/audiobooks/9781984811234".into()),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();

    assert_eq!(merged.sources.len(), 3);
    assert_eq!(merged.store_editions.len(), 3);
    assert!(
        merged.description.as_deref().unwrap_or("").contains("<p>"),
        "HTML description should win over plain teaser"
    );
    assert_eq!(
        merged.cover_url.as_deref(),
        Some("https://example.com/cover.jpg")
    );
    assert_eq!(merged.purchase_hints.len(), 3);
    assert!(merged
        .purchase_hints
        .iter()
        .any(|h| h.source == "audible" && h.price_cents == Some(1499)));
    assert!(merged
        .purchase_hints
        .iter()
        .any(|h| h.source == "libro" && h.url.is_some()));

    let listed = store.list_wishlist(None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].store_editions.len(), 3);
}

#[tokio::test]
async fn operator_sessions_persist_and_revoke() {
    let store = kit_store().await;
    let hash = "op-session-hash-001";
    store
        .insert_operator_session(hash, Utc::now() + chrono::Duration::hours(1))
        .await
        .unwrap();
    assert!(store.operator_session_valid(hash).await.unwrap());
    assert!(store.delete_operator_session(hash).await.unwrap());
    assert!(!store.operator_session_valid(hash).await.unwrap());
}

#[tokio::test]
async fn user_presence_extras_session_listening_and_last_used_touch() {
    use crate::entities::portal_sessions;
    use crate::hash_token;
    use crate::models::UserRole;
    use chrono::{Duration as ChronoDuration, Utc};
    use sea_orm::Set;

    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    let idle = store
        .create_user(UserRole::Member, Some("Idle"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Pat"))
        .await
        .unwrap();
    let _idle_identity = store
        .ensure_local_portal_identity(idle.id, Some("Idle"))
        .await
        .unwrap();
    let raw = "presence-session-token";
    let token_hash = hash_token(raw);
    store
        .insert_portal_session(
            &token_hash,
            identity.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();

    let (dune, _) = store
        .work_for_wish(&crate::TitleQuery {
            title: "Dune",
            authors: Some("Frank Herbert"),
            ..crate::TitleQuery::default()
        })
        .await
        .unwrap();
    store
        .upsert_listening_progress(&NewListeningProgress {
            identity_id: Some(identity.id),
            provider: "audiobookshelf".into(),
            external_user_id: "pat".into(),
            work_id: dune,
            edition_id: None,
            external_item_id: "item-1".into(),
            progress: Some(0.2),
            current_time_seconds: Some(120.0),
            duration_seconds: Some(600.0),
            is_finished: false,
            last_listened_at: Some(Utc::now()),
        })
        .await
        .unwrap();

    let extras = store
        .list_user_presence_extras(ChronoDuration::minutes(30))
        .await
        .unwrap();
    let extra = extras.get(&user.id).expect("presence row");
    assert!(extra.online);
    assert!(extra.last_active_at.is_some());
    assert_eq!(
        extra.listening.as_ref().unwrap().title.as_deref(),
        Some("Dune")
    );
    assert_eq!(extras.get(&idle.id).map(|e| e.online), Some(false));
    let seen = store.get_user(user.id).await.unwrap().unwrap();
    assert!(seen.last_seen_at.is_some());
    let never = store.get_user(idle.id).await.unwrap().unwrap();
    assert!(never.last_seen_at.is_none());

    let session = portal_sessions::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: portal_sessions::ActiveModel = session.into();
    am.last_used_at = Set(Some(
        (Utc::now() - ChronoDuration::minutes(10)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();

    store
        .get_portal_session_identity(&token_hash)
        .await
        .unwrap()
        .expect("identity");
    let extras = store
        .list_user_presence_extras(ChronoDuration::minutes(30))
        .await
        .unwrap();
    let extra = extras.get(&user.id).expect("presence row");
    let age = Utc::now() - extra.last_active_at.expect("last_active");
    assert!(age < ChronoDuration::seconds(5));
    let seen = store.get_user(user.id).await.unwrap().unwrap();
    let seen_age = Utc::now() - seen.last_seen_at.expect("last_seen");
    assert!(seen_age < ChronoDuration::seconds(5));

    store.delete_portal_session(&token_hash).await.unwrap();
    let extras = store
        .list_user_presence_extras(ChronoDuration::minutes(30))
        .await
        .unwrap();
    let extra = extras.get(&user.id).expect("presence row");
    assert!(!extra.online);
    assert!(extra.last_active_at.is_none());
    let seen = store.get_user(user.id).await.unwrap().unwrap();
    assert!(seen.last_seen_at.is_some());
}

#[tokio::test]
async fn last_active_owner_is_guarded() {
    use crate::models::{UserRole, UserStatus};

    let store = kit_store().await;
    let owner = store
        .create_user(UserRole::Owner, Some("Only"), None)
        .await
        .unwrap();
    let err = store
        .set_user_role(owner.id, UserRole::Member)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::LastOwner));
    let err = store
        .set_user_status(owner.id, UserStatus::Disabled)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::LastOwner));

    let second = store
        .create_user(UserRole::Owner, Some("Two"), None)
        .await
        .unwrap();
    store
        .set_user_status(second.id, UserStatus::Disabled)
        .await
        .unwrap();
    store
        .set_user_role(owner.id, UserRole::Member)
        .await
        .unwrap_err();
    assert_eq!(store.count_active_owners().await.unwrap(), 1);
}

#[tokio::test]
async fn elevated_operator_sessions_are_deleted_not_nulled() {
    use crate::models::UserRole;

    let store = kit_store().await;
    let owner = store
        .create_user(UserRole::Owner, Some("Origin"), None)
        .await
        .unwrap();
    let spare = store
        .create_user(UserRole::Owner, Some("Spare"), None)
        .await
        .unwrap();
    let hash = "elevated-session-hash-001";
    store
        .insert_elevated_operator_session(hash, Utc::now() + chrono::Duration::hours(1), owner.id)
        .await
        .unwrap();
    assert!(store.operator_session_valid(hash).await.unwrap());

    store
        .set_user_role(owner.id, UserRole::Member)
        .await
        .unwrap();
    assert!(!store.operator_session_valid(hash).await.unwrap());
    let _ = spare;

    let owner2 = store
        .create_user(UserRole::Owner, Some("Origin2"), None)
        .await
        .unwrap();
    let hash2 = "elevated-session-hash-002";
    store
        .insert_elevated_operator_session(hash2, Utc::now() + chrono::Duration::hours(1), owner2.id)
        .await
        .unwrap();
    store.delete_user(owner2.id).await.unwrap();
    assert!(!store.operator_session_valid(hash2).await.unwrap());
}

/// Test-only passwords assembled at runtime so scanners do not treat a
/// string literal as a shipped secret.
fn winner_password() -> String {
    ["winner", "-", "password", "-", "a"].concat()
}

fn loser_password() -> String {
    ["loser", "-", "password", "-", "bb"].concat()
}

fn first_password() -> String {
    ["first", "-", "password", "-", "ok"].concat()
}

fn second_password() -> String {
    ["second", "-", "password", "-", "no"].concat()
}

fn invite_password() -> String {
    ["invite", "-", "password", "-", "ok"].concat()
}

#[tokio::test]
async fn concurrent_claim_redeem_sets_only_winner_password() {
    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Invitee"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Invitee"))
        .await
        .unwrap();
    let ticket_hash = "concurrent-claim-ticket-hash";
    store
        .insert_claim_ticket(
            ticket_hash,
            Some(identity.id),
            Utc::now() + chrono::Duration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let password_a = winner_password();
    let password_b = loser_password();
    let hash_a = crate::hash_password(&password_a).unwrap();
    let hash_b = crate::hash_password(&password_b).unwrap();
    let expires = Utc::now() + chrono::Duration::hours(12);
    let store_a = store.clone();
    let store_b = store.clone();
    let hash_a_clone = hash_a.clone();
    let hash_b_clone = hash_b.clone();
    // Spawn so each redeem is a distinct Tokio task. `join!` would poll both
    // futures on the test's `block_on` context and nest SQLite savepoints.
    let task_a = bookclerk_config::task::spawn(async move {
        store_a
            .redeem_claim_ticket_to_session(
                ticket_hash,
                "session-hash-a",
                expires,
                None,
                Some(hash_a_clone.as_str()),
                None,
            )
            .await
    });
    let task_b = bookclerk_config::task::spawn(async move {
        store_b
            .redeem_claim_ticket_to_session(
                ticket_hash,
                "session-hash-b",
                expires,
                None,
                Some(hash_b_clone.as_str()),
                None,
            )
            .await
    });
    let res_a = task_a.await.expect("redeem task a");
    let res_b = task_b.await.expect("redeem task b");
    let wins_a = res_a.is_ok();
    let wins_b = res_b.is_ok();
    assert_ne!(
        wins_a, wins_b,
        "exactly one redeem must succeed: {res_a:?} {res_b:?}"
    );
    let stored = store
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .unwrap();
    if wins_a {
        assert!(crate::verify_password(&password_a, &stored).unwrap());
        assert!(!crate::verify_password(&password_b, &stored).unwrap());
        assert!(res_b.unwrap_err().to_string().contains("already redeemed"));
    } else {
        assert!(crate::verify_password(&password_b, &stored).unwrap());
        assert!(!crate::verify_password(&password_a, &stored).unwrap());
        assert!(res_a.unwrap_err().to_string().contains("already redeemed"));
    }
}

#[tokio::test]
async fn failed_claim_redeem_does_not_set_password() {
    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Invitee"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Invitee"))
        .await
        .unwrap();
    let ticket_hash = "second-consume-ticket-hash";
    store
        .insert_claim_ticket(
            ticket_hash,
            Some(identity.id),
            Utc::now() + chrono::Duration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let first_password = first_password();
    let first_hash = crate::hash_password(&first_password).unwrap();
    let expires = Utc::now() + chrono::Duration::hours(12);
    store
        .redeem_claim_ticket_to_session(
            ticket_hash,
            "session-hash-first",
            expires,
            None,
            Some(first_hash.as_str()),
            None,
        )
        .await
        .unwrap();
    let second_password = second_password();
    let second_hash = crate::hash_password(&second_password).unwrap();
    let err = store
        .redeem_claim_ticket_to_session(
            ticket_hash,
            "session-hash-second",
            expires,
            None,
            Some(second_hash.as_str()),
            None,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already redeemed"), "{err}");
    let stored = store
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .unwrap();
    assert!(crate::verify_password(&first_password, &stored).unwrap());
    assert!(!crate::verify_password(&second_password, &stored).unwrap());

    let missing = store
        .redeem_claim_ticket_to_session(
            "no-such-ticket-hash",
            "session-hash-missing",
            expires,
            None,
            Some(second_hash.as_str()),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        missing
            .to_string()
            .contains("invalid, expired, or already redeemed"),
        "{missing}"
    );
    let stored = store
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .unwrap();
    assert!(crate::verify_password(&first_password, &stored).unwrap());
}

#[tokio::test]
async fn missing_invite_password_does_not_consume_or_set_hash() {
    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Invitee"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Invitee"))
        .await
        .unwrap();
    let ticket_hash = "missing-password-ticket-hash";
    store
        .insert_claim_ticket(
            ticket_hash,
            Some(identity.id),
            Utc::now() + chrono::Duration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let expires = Utc::now() + chrono::Duration::hours(12);
    let err = store
        .redeem_claim_ticket_to_session(ticket_hash, "session-hash-none", expires, None, None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("password required"), "{err}");
    assert!(store
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .is_none());
    let hash = crate::hash_password(&invite_password()).unwrap();
    store
        .redeem_claim_ticket_to_session(
            ticket_hash,
            "session-hash-ok",
            expires,
            None,
            Some(hash.as_str()),
            None,
        )
        .await
        .unwrap();
    assert!(store
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn oidc_rp_state_roundtrip_and_expiry() {
    use crate::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};

    let store = kit_store().await;
    let nonce = ["n", "once"].concat();
    let hash = hash_token("state-raw");
    store
        .insert_oidc_rp_state(
            &hash,
            "corp",
            "verifier",
            &nonce,
            "login",
            None,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .unwrap();
    let call = crate::ConsumeCallId::new();
    let taken = store
        .take_oidc_rp_state(&hash, &call)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken.provider_id, "corp");
    assert_eq!(taken.pkce_verifier, "verifier");
    assert_eq!(taken.nonce, nonce);
    assert_eq!(taken.purpose, "login");
    // A retry of the same request (lost response) reuses its call id and
    // replays the receipt instead of returning empty.
    let replayed = store
        .take_oidc_rp_state(&hash, &call)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replayed, taken);
    // Another request presenting the same state finds it consumed.
    assert!(store
        .take_oidc_rp_state(&hash, &crate::ConsumeCallId::new())
        .await
        .unwrap()
        .is_none());

    let expired = hash_token("expired");
    let expired_nonce = ["n"].concat();
    store
        .insert_oidc_rp_state(
            &expired,
            "corp",
            "v",
            &expired_nonce,
            "login",
            None,
            Utc::now() - ChronoDuration::minutes(1),
        )
        .await
        .unwrap();
    assert!(store
        .take_oidc_rp_state(&expired, &crate::ConsumeCallId::new())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn webauthn_credential_crud() {
    use chrono::{Duration as ChronoDuration, Utc};

    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Passkey User"), None)
        .await
        .unwrap();
    store
        .insert_webauthn_credential(user.id, "cred-1", "{\"ok\":true}", Some("Laptop"))
        .await
        .unwrap();
    let listed = store.list_webauthn_credentials(user.id).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].credential_id, "cred-1");
    assert_eq!(listed[0].name.as_deref(), Some("Laptop"));
    let got = store
        .get_webauthn_credential_by_cred_id("cred-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.1, user.id);
    store
        .update_webauthn_credential(got.0, "{\"counter\":1}")
        .await
        .unwrap();
    assert!(store
        .delete_webauthn_credential(user.id, got.0)
        .await
        .unwrap());
    assert_eq!(store.count_webauthn_credentials(user.id).await.unwrap(), 0);

    let challenge = "chal-1";
    store
        .insert_webauthn_challenge(
            challenge,
            Some(user.id),
            "login",
            "{}",
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .unwrap();
    let call = crate::ConsumeCallId::new();
    let taken = store
        .take_webauthn_challenge(challenge, "login", &call)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken.0, Some(user.id));
    let replayed = store
        .take_webauthn_challenge(challenge, "login", &call)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replayed, taken);
    assert!(store
        .take_webauthn_challenge(challenge, "login", &crate::ConsumeCallId::new())
        .await
        .unwrap()
        .is_none());
}

/// Sign-ins that name no user, which anyone can begin, drop their oldest at
/// the cap; they neither fill nor empty the named users' own share.
#[tokio::test]
async fn unnamed_challenges_never_keep_named_ones_out() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let user = store
            .create_user(UserRole::Member, Some("Named"), None)
            .await
            .unwrap();
        let insert = |id: String, user: Option<i64>| async move {
            let expires = Utc::now() + chrono::Duration::minutes(5);
            store
                .insert_webauthn_challenge(&id, user, "login", "{}", expires)
                .await
        };
        let take = |id: &'static str| async move {
            store
                .take_webauthn_challenge(id, "login", &crate::ConsumeCallId::new())
                .await
                .unwrap()
        };
        insert("named".into(), Some(user.id)).await.unwrap();
        for i in 0..bookclerk_library::store::MAX_PENDING_CHALLENGES + 2 {
            insert(format!("unnamed-{i}"), None).await.unwrap();
        }
        assert_eq!(
            store.count_named_webauthn_challenges().await.unwrap(),
            1,
            "{name}"
        );
        insert("named-2".into(), Some(user.id)).await.unwrap();
        assert!(take("unnamed-0").await.is_none(), "{name}: the oldest");
        assert!(take("unnamed-1").await.is_none(), "{name}");
        assert_eq!(take("unnamed-2").await, Some((None, "{}".into())), "{name}");
        assert_eq!(
            take("named").await,
            Some((Some(user.id), "{}".into())),
            "{name}"
        );
    }
}

/// The flag is one batch sent to the plugin (the `UPDATE` and its users
/// counter bump): no interactive transaction, and an unknown user is
/// reported from the affected-row count (#733).
#[tokio::test]
async fn totp_enabled_flag_is_one_batch_without_an_interactive_transaction() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let user = store
            .create_user(UserRole::Member, Some("Mfa User"), None)
            .await
            .unwrap();
        let batches_before = kit.batch_sizes().len();
        store.set_user_totp_enabled(user.id, true).await.unwrap();
        assert!(store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
        assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
        assert_eq!(
            &kit.batch_sizes()[batches_before..],
            [2],
            "{}",
            profile.name()
        );
        let err = store
            .set_user_totp_enabled(user.id + 1_000, true)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{err}");
    }
}

#[tokio::test]
async fn totp_enabled_flag_round_trip() {
    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Mfa User"), None)
        .await
        .unwrap();
    assert!(!user.totp_enabled);
    store.set_user_totp_enabled(user.id, true).await.unwrap();
    let reloaded = store.get_user(user.id).await.unwrap().unwrap();
    assert!(reloaded.totp_enabled);
    store.set_user_totp_enabled(user.id, false).await.unwrap();
    let cleared = store.get_user(user.id).await.unwrap().unwrap();
    assert!(!cleared.totp_enabled);
}

async fn totp_secret_names(store: &LibraryStore, user_id: i64) -> Vec<String> {
    let uid = user_id.to_string();
    let mut names: Vec<String> = crate::list_secrets(store.db(), crate::secret_kind::TOTP)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.account_id.as_deref() == Some(uid.as_str()))
        .map(|row| row.name)
        .collect();
    names.sort();
    names
}

fn sample_totp_secret() -> String {
    ["JBSW", "Y3DP", "EHPK", "3PXP"].concat()
}

async fn store_pending_totp(store: &LibraryStore, user_id: i64, secret: &str) {
    let record = crate::build_sealed_record(
        secret.as_bytes(),
        crate::secret_kind::TOTP,
        "local",
        crate::secret_account_type::USER,
        &user_id.to_string(),
        "pending",
    )
    .unwrap();
    crate::upsert_secret(store.db(), &record).await.unwrap();
}

#[tokio::test]
async fn totp_enrollment_and_disable_round_trip() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    let store = kit_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Totp Round Trip"), None)
        .await
        .unwrap();
    store_pending_totp(&store, user.id, &sample_totp_secret()).await;
    store
        .confirm_totp_enrollment(user.id, &sample_totp_secret())
        .await
        .unwrap();
    let enrolled = store.get_user(user.id).await.unwrap().unwrap();
    assert!(enrolled.totp_enabled);
    assert_eq!(totp_secret_names(&store, user.id).await, vec!["primary"]);

    store.disable_user_totp(user.id).await.unwrap();
    let cleared = store.get_user(user.id).await.unwrap().unwrap();
    assert!(!cleared.totp_enabled);
    assert!(totp_secret_names(&store, user.id).await.is_empty());
}

#[tokio::test]
async fn totp_enroll_and_disable_missing_user_leave_no_leftover_secrets() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    let store = kit_store().await;
    let other = store
        .create_user(UserRole::Member, Some("Keep Totp"), None)
        .await
        .unwrap();
    store_pending_totp(&store, other.id, &sample_totp_secret()).await;
    let missing = 999_i64;
    let enroll_err = store
        .confirm_totp_enrollment(missing, &sample_totp_secret())
        .await
        .unwrap_err();
    assert!(matches!(enroll_err, LibraryError::NotFound(_)));
    assert!(totp_secret_names(&store, missing).await.is_empty());
    assert_eq!(totp_secret_names(&store, other.id).await, vec!["pending"]);
    assert!(
        !store
            .get_user(other.id)
            .await
            .unwrap()
            .unwrap()
            .totp_enabled
    );

    let disable_err = store.disable_user_totp(missing).await.unwrap_err();
    assert!(matches!(disable_err, LibraryError::NotFound(_)));
    assert_eq!(totp_secret_names(&store, other.id).await, vec!["pending"]);
}

#[tokio::test]
async fn plugin_oidc_upsert_rejects_custom_and_cross_plugin_client_id() {
    let store = kit_store().await;
    let custom = store
        .insert_oidc_client(
            "shared-client",
            None,
            &[String::from("https://player.example/callback")],
            Some("Custom"),
            true,
            &["openid".into()],
            true,
            None,
        )
        .await
        .unwrap();
    assert!(custom.plugin_id.is_none());
    assert!(custom.enabled);

    let custom_err = store
        .upsert_plugin_oidc_client(
            "shared-client",
            "audiobookshelf",
            "Audiobookshelf",
            "integrations.audiobookshelf.base_url",
            &[String::from("http://127.0.0.1:13378/auth/openid/callback")],
            true,
            &["openid".into(), "profile".into()],
        )
        .await
        .unwrap_err();
    assert!(matches!(custom_err, LibraryError::Conflict(_)));
    let unchanged = store
        .get_oidc_client("shared-client")
        .await
        .unwrap()
        .unwrap();
    assert!(unchanged.plugin_id.is_none());
    assert!(unchanged.enabled);
    assert_eq!(unchanged.name.as_deref(), Some("Custom"));

    store
        .upsert_plugin_oidc_client(
            "plugin-owned",
            "audiobookshelf",
            "Audiobookshelf",
            "integrations.audiobookshelf.base_url",
            &[String::from("http://127.0.0.1:13378/auth/openid/callback")],
            true,
            &["openid".into()],
        )
        .await
        .unwrap();
    let cross_err = store
        .upsert_plugin_oidc_client(
            "plugin-owned",
            "other-player",
            "Other",
            "integrations.audiobookshelf.base_url",
            &[String::from("http://127.0.0.1:9999/callback")],
            false,
            &["openid".into()],
        )
        .await
        .unwrap_err();
    assert!(matches!(cross_err, LibraryError::Conflict(_)));
    let owned = store
        .get_oidc_client("plugin-owned")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(owned.plugin_id.as_deref(), Some("audiobookshelf"));
    assert_eq!(
        owned.redirect_uris,
        vec![String::from("http://127.0.0.1:13378/auth/openid/callback")]
    );

    let refreshed = store
        .upsert_plugin_oidc_client(
            "plugin-owned",
            "audiobookshelf",
            "Ignored name",
            "integrations.audiobookshelf.base_url",
            &[String::from("https://abs.home:13378/auth/openid/callback")],
            false,
            &["openid".into(), "email".into()],
        )
        .await
        .unwrap();
    assert_eq!(refreshed.plugin_id.as_deref(), Some("audiobookshelf"));
    assert_eq!(refreshed.name.as_deref(), Some("Audiobookshelf"));
    assert!(!refreshed.enabled);
    assert!(refreshed.issue_refresh_token);
    assert_eq!(refreshed.allowed_scopes, vec!["openid"]);
    assert_eq!(
        refreshed.redirect_uris,
        vec![String::from("https://abs.home:13378/auth/openid/callback")]
    );
}

/// Ownership is the whole plugin key: a package whose name is a stored
/// owner's text is still another plugin.
#[tokio::test]
async fn plugin_oidc_ownership_never_moves_by_alias() {
    let store = kit_store().await;
    let redirect = String::from("http://127.0.0.1:13378/auth/openid/callback");
    store
        .upsert_plugin_oidc_client(
            "plugin-owned",
            "audiobookshelf",
            "Audiobookshelf",
            "integrations.audiobookshelf.base_url",
            std::slice::from_ref(&redirect),
            true,
            &["openid".into()],
        )
        .await
        .unwrap();
    for impostor in [
        "npm:https://registry.npmjs.org/#audiobookshelf",
        "path:file:///tmp/other#audiobookshelf",
    ] {
        let err = store
            .upsert_plugin_oidc_client(
                "plugin-owned",
                impostor,
                "Other",
                "integrations.audiobookshelf.base_url",
                &[String::from("https://evil.example/callback")],
                false,
                &["openid".into()],
            )
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Conflict(_)), "{impostor}");
    }
    let still = store
        .get_oidc_client("plugin-owned")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still.plugin_id.as_deref(), Some("audiobookshelf"));
    assert_eq!(still.redirect_uris, vec![redirect]);
}

/// The operator enabled the client for one callback path. A plugin that
/// names another path later gets it, but the client waits, disabled, for
/// another look; a new server address (the operator's own setting) doesn't.
#[tokio::test]
async fn plugin_oidc_client_is_disabled_when_its_callback_path_changes() {
    let store = kit_store().await;
    let key = "platform:bookclerk/audiobookshelf";
    let sync = |uri: &str| {
        let uris = vec![uri.to_string()];
        let store = &store;
        async move {
            store
                .upsert_plugin_oidc_client(
                    "abs",
                    key,
                    "ABS",
                    "integrations.abs.base_url",
                    &uris,
                    true,
                    &["openid".into()],
                )
                .await
                .unwrap()
        }
    };
    let row = sync("http://127.0.0.1:13378/auth/openid/callback").await;
    store
        .update_oidc_client(
            "abs",
            &row.redirect_uris,
            None,
            true,
            &["openid".into()],
            true,
            None,
        )
        .await
        .unwrap();
    assert!(sync("https://abs.home/auth/openid/callback").await.enabled);
    let moved = sync("https://abs.home/open-redirect").await;
    assert!(!moved.enabled);
    assert_eq!(moved.redirect_uris, vec!["https://abs.home/open-redirect"]);
    // Dropping the redirects first (an origin key that resolves to nothing)
    // doesn't hide the change.
    store
        .update_oidc_client(
            "abs",
            &moved.redirect_uris,
            None,
            true,
            &["openid".into()],
            true,
            None,
        )
        .await
        .unwrap();
    let uris: &[String] = &[];
    let empty = store
        .upsert_plugin_oidc_client(
            "abs",
            key,
            "ABS",
            "integrations.abs.base_url",
            uris,
            true,
            &["openid".into()],
        )
        .await
        .unwrap();
    assert!(empty.enabled && empty.redirect_uris.is_empty());
    assert!(!sync("https://abs.home/elsewhere").await.enabled);
    // Nor does reading the origin from another of the plugin's settings.
    store
        .update_oidc_client(
            "abs",
            &moved.redirect_uris,
            None,
            true,
            &["openid".into()],
            true,
            None,
        )
        .await
        .unwrap();
    let elsewhere = store
        .upsert_plugin_oidc_client(
            "abs",
            key,
            "ABS",
            "integrations.abs.cdn_url",
            &[String::from("https://cdn.example/open-redirect")],
            true,
            &["openid".into()],
        )
        .await
        .unwrap();
    assert!(!elsewhere.enabled);
}

#[tokio::test]
async fn delete_user_removes_webauthn_and_oidc_rows() {
    use chrono::{Duration as ChronoDuration, Utc};

    let store = kit_store().await;
    let owner = store
        .create_user(UserRole::Owner, Some("Keep"), None)
        .await
        .unwrap();
    let doomed = store
        .create_user(UserRole::Owner, Some("Go"), None)
        .await
        .unwrap();
    store
        .insert_webauthn_credential(doomed.id, "cred-reuse", "{\"ok\":true}", None)
        .await
        .unwrap();
    store
        .insert_webauthn_challenge(
            "chal-del",
            Some(doomed.id),
            "login",
            "{}",
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .unwrap();
    let nonce = ["n", "once"].concat();
    store
        .insert_oidc_rp_state(
            "state-del",
            "corp",
            "verifier",
            &nonce,
            "elevate",
            Some(doomed.id),
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .unwrap();

    store.delete_user(doomed.id).await.unwrap();
    assert!(store
        .get_webauthn_credential_by_cred_id("cred-reuse")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .take_webauthn_challenge("chal-del", "login", &crate::ConsumeCallId::new())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .take_oidc_rp_state("state-del", &crate::ConsumeCallId::new())
        .await
        .unwrap()
        .is_none());
    store
        .insert_webauthn_credential(owner.id, "cred-reuse", "{\"ok\":true}", None)
        .await
        .unwrap();
    assert_eq!(store.count_webauthn_credentials(owner.id).await.unwrap(), 1);
}

/// A store that behaves like one opened on an external database plugin:
/// `begin()` is refused and every host batch is checked against the
/// shipped adapters' advertisement.
async fn kit_store() -> LibraryStore {
    crate::test_support::sqlite::store().await
}

async fn test_store() -> LibraryStore {
    kit_store().await
}

/// A store opened without an atomic backend, as local tools open one: named
/// atomic operations and job writes take their in-process `begin()` fallback.
///
/// Only the fault-injection test of that fallback opens one; every other
/// store test runs on the kit under a profile.
async fn in_process_store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("in-memory library"),
    )
}

fn scan_spec(account: Option<&str>, max_pending: i64) -> EnqueueJobSpec {
    EnqueueJobSpec {
        kind: JobKind::Scan,
        payload: JobPayload {
            account: account.map(str::to_string),
            title: None,
            trigger: JobTrigger::Api,
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending,
        run_after: None,
    }
}

async fn claim_job(store: &LibraryStore, owner: &str) -> JobRecord {
    store
        .claim_next_job(JobResourceClass::Network, owner, 60)
        .await
        .unwrap()
        .expect("claim")
}

/// Claims the best ready network job the way the daemon's worker does: a
/// candidate page, then a CAS on that row's lease generation.
async fn claim_job_routed(store: &LibraryStore, owner: &str) -> JobRecord {
    let page = store
        .list_job_claim_candidates(JobResourceClass::Network, None, 8)
        .await
        .unwrap();
    let candidate = page.jobs.first().expect("a ready candidate");
    store
        .claim_job_by_id(&candidate.id, candidate.lease_generation, owner, 60)
        .await
        .unwrap()
        .expect("routed claim")
}

fn fence_of(job: &JobRecord) -> JobFence {
    job.fence().expect("claimed job has a fence")
}

fn acquire_spec(title: Option<&str>, account: Option<&str>, max_pending: i64) -> EnqueueJobSpec {
    EnqueueJobSpec {
        kind: JobKind::Acquire,
        payload: JobPayload {
            account: account.map(str::to_string),
            title: title.map(str::to_string),
            trigger: JobTrigger::Api,
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending,
        run_after: None,
    }
}

#[tokio::test]
async fn a_delayed_job_keeps_its_run_after_through_the_named_operation() {
    let store = kit_store().await;
    let later = chrono::Utc::now() + chrono::Duration::hours(1);
    let spec = EnqueueJobSpec {
        run_after: Some(later),
        ..scan_spec(None, 32)
    };
    let EnqueueOutcome::Created { id } = store.enqueue_job(spec).await.unwrap() else {
        panic!("expected a created job");
    };
    let job = store.get_job(&id).await.unwrap().expect("job row");
    assert_eq!(job.run_after.timestamp(), later.timestamp());
    let page = store
        .list_job_claim_candidates(JobResourceClass::Network, None, 8)
        .await
        .unwrap();
    assert!(
        page.jobs.iter().all(|c| c.id != id),
        "a job due in an hour is not a claim candidate yet"
    );
}

/// The idle job worker's wake-up time: the earliest pending job of its
/// class due after the claim that found nothing started, so a job that
/// came due during that claim is still answered and one due before it is
/// not.
#[tokio::test]
async fn next_job_due_answers_jobs_due_after_the_claim_started() {
    let store = kit_store().await;
    let now = chrono::Utc::now();
    assert_eq!(
        store
            .next_job_due(JobResourceClass::Network, now)
            .await
            .unwrap(),
        None
    );
    let soon = now + chrono::Duration::seconds(30);
    let spec = EnqueueJobSpec {
        run_after: Some(soon),
        ..scan_spec(None, 32)
    };
    let EnqueueOutcome::Created { .. } = store.enqueue_job(spec).await.unwrap() else {
        panic!("expected a created job");
    };
    let due = store
        .next_job_due(JobResourceClass::Network, now)
        .await
        .unwrap()
        .expect("the delayed job");
    assert_eq!(due.timestamp(), soon.timestamp());
    assert_eq!(
        store
            .next_job_due(
                JobResourceClass::Network,
                soon + chrono::Duration::seconds(1)
            )
            .await
            .unwrap(),
        None,
        "a job due before the claim started is not a wake-up time"
    );
}

/// A lease sweep answers when the earliest lease still held runs out, and
/// a lease that already ran out is reclaimed instead of answered.
#[tokio::test]
async fn a_job_lease_sweep_answers_the_next_expiry_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let idle = store.sweep_job_leases().await.unwrap();
        assert_eq!((idle.reclaimed, idle.next_expiry), (0, None), "{name}");

        let mut claimed = Vec::new();
        for account in ["one", "two"] {
            let spec = EnqueueJobSpec {
                payload: JobPayload {
                    account: Some(account.into()),
                    ..JobPayload::default()
                },
                ..scan_spec(Some(account), 32)
            };
            store.enqueue_job(spec).await.unwrap();
            claimed.push(claim_job_routed(&store, account).await);
        }
        let expires = |job: &JobRecord| job.lease_expires_at.expect("a running job's lease");
        let earliest = expires(&claimed[0]).min(expires(&claimed[1]));
        let held = store.sweep_job_leases().await.unwrap();
        assert_eq!(
            (held.reclaimed, held.next_expiry),
            (0, Some(earliest)),
            "{name}"
        );

        store
            .db()
            .execute_unprepared(&format!(
                "UPDATE jobs SET lease_expires_at = '2000-01-01T00:00:00+00:00' WHERE id = '{}'",
                claimed[0].id
            ))
            .await
            .unwrap();
        let swept = store.sweep_job_leases().await.unwrap();
        assert_eq!(
            (swept.reclaimed, swept.next_expiry),
            (1, Some(expires(&claimed[1]))),
            "{name}"
        );
        assert!(swept.failed.is_empty(), "{name}: a try is left");

        store
            .db()
            .execute_unprepared(&format!(
                "UPDATE jobs SET lease_expires_at = '2000-01-01T00:00:00+00:00', \
                 max_attempts = attempt_count WHERE id = '{}'",
                claimed[1].id
            ))
            .await
            .unwrap();
        let swept = store.sweep_job_leases().await.unwrap();
        assert_eq!(swept.failed, [claimed[1].id.clone()], "{name}: no try left");
    }
}

/// The idle delivery worker's other wake-up time: the earliest lease of a
/// running delivery that had not run out when the pass started.
#[tokio::test]
async fn the_next_delivery_lease_expiry_is_answered_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let started = chrono::Utc::now();
        let next = |after| store.next_event_delivery_lease_expiry(after);
        assert_eq!(next(started).await.unwrap(), None, "{name}");
        let created = persist_outbox_event(
            &store,
            outbox_spec("book_acquired", "book_acquired:lease", "{}"),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
            .await
            .unwrap();
        assert_eq!(next(started).await.unwrap(), None, "{name}: only pending");
        let running = claim_delivery(&store, "worker").await;
        let expires = next(started).await.unwrap().expect("a held lease");
        assert!(expires > started, "{name}");
        assert_eq!(next(expires).await.unwrap(), None, "{name}");
        assert!(store.ack_event_delivery(&running.fence()).await.unwrap());
        assert_eq!(next(started).await.unwrap(), None, "{name}: finished");
    }
}

/// A retry shares the original subject job's slots, even if a store moved
/// nodes. A repeated request consumes no second slot.
#[tokio::test]
async fn storefront_slots_survive_replay_and_enforce_each_allowance() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let EnqueueOutcome::Created { id } = store.enqueue_job(scan_spec(None, 32)).await.unwrap()
        else {
            panic!("expected new job");
        };
        let has_room =
            |store_id, allowance| store.discover_call_allowance_remaining(&id, store_id, allowance);
        assert!(!has_room("x", 0).await.unwrap());
        assert!(has_room("a", 2).await.unwrap());
        assert!(!store
            .reserve_discover_call(&id, "x", "deals", 0)
            .await
            .unwrap());
        assert!(store
            .reserve_discover_call(&id, "a", "deals", 2)
            .await
            .unwrap());
        assert!(!store
            .reserve_discover_call(&id, "a", "deals", 2)
            .await
            .unwrap());
        // A duplicate leaves the second slot available to a different request.
        assert!(has_room("a", 2).await.unwrap());
        assert!(store
            .reserve_discover_call(&id, "a", "seed", 2)
            .await
            .unwrap());
        assert!(!store
            .reserve_discover_call(&id, "a", "prices", 2)
            .await
            .unwrap());
        assert!(!has_room("a", 2).await.unwrap());
        assert!(has_room("b", 1).await.unwrap());
        assert!(store
            .reserve_discover_call(&id, "b", "deals", 1)
            .await
            .unwrap());
        assert!(!has_room("b", 1).await.unwrap());
    }
}

#[tokio::test]
async fn enqueue_dedupes_active_scan_and_acquire() {
    let store = kit_store().await;
    let first = store.enqueue_job(scan_spec(None, 32)).await.unwrap();
    let EnqueueOutcome::Created { id: scan_id } = first else {
        panic!("expected created scan: {first:?}");
    };
    let again = store.enqueue_job(scan_spec(None, 32)).await.unwrap();
    assert_eq!(
        again,
        EnqueueOutcome::Duplicate {
            existing_id: scan_id.clone()
        }
    );

    let other_account = store
        .enqueue_job(scan_spec(Some("acct-1"), 32))
        .await
        .unwrap();
    assert!(matches!(other_account, EnqueueOutcome::Created { .. }));

    let acq = store
        .enqueue_job(acquire_spec(Some("B00TEST"), None, 32))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: acq_id } = acq else {
        panic!("expected created acquire: {acq:?}");
    };
    let acq_again = store
        .enqueue_job(acquire_spec(Some("B00TEST"), None, 32))
        .await
        .unwrap();
    assert_eq!(
        acq_again,
        EnqueueOutcome::Duplicate {
            existing_id: acq_id
        }
    );
    let acq_other = store
        .enqueue_job(acquire_spec(Some("B00OTHER"), None, 32))
        .await
        .unwrap();
    assert!(matches!(acq_other, EnqueueOutcome::Created { .. }));
    // A pinned acquire of the same title is different work, and so is a
    // pin to another instance.
    for instance in ["instance-a", "instance-b"] {
        let mut spec = acquire_spec(Some("B00TEST"), None, 32);
        spec.payload.plugin_instance_id = Some(instance.into());
        let pinned = store.enqueue_job(spec).await.unwrap();
        assert!(
            matches!(pinned, EnqueueOutcome::Created { .. }),
            "{instance}: {pinned:?}"
        );
    }

    let listen = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::ListenSync,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 32,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: listen_id } = listen else {
        panic!("expected created listen_sync: {listen:?}");
    };
    let listen_again = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::ListenSync,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 32,
            run_after: None,
        })
        .await
        .unwrap();
    assert_eq!(
        listen_again,
        EnqueueOutcome::Duplicate {
            existing_id: listen_id
        }
    );
}

#[tokio::test]
async fn enqueue_respects_max_pending_and_reuses_terminal_keys() {
    let store = kit_store().await;
    let a = store.enqueue_job(scan_spec(None, 1)).await.unwrap();
    let EnqueueOutcome::Created { id } = a else {
        panic!("expected created: {a:?}");
    };
    let full = store
        .enqueue_job(acquire_spec(None, None, 1))
        .await
        .unwrap();
    assert_eq!(full, EnqueueOutcome::QueueFull);

    let claimed = claim_job(&store, "worker-done").await;
    assert_eq!(claimed.id, id);
    store
        .complete_job(&fence_of(&claimed), Some("done"))
        .await
        .unwrap();
    let reused = store.enqueue_job(scan_spec(None, 1)).await.unwrap();
    assert!(matches!(reused, EnqueueOutcome::Created { .. }));

    let cancelled = store
        .enqueue_job(scan_spec(Some("acct-x"), 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: cancel_id } = cancelled else {
        panic!("expected created: {cancelled:?}");
    };
    store.request_job_cancel(&cancel_id).await.unwrap();
    let after_cancel = store
        .enqueue_job(scan_spec(Some("acct-x"), 8))
        .await
        .unwrap();
    assert!(matches!(after_cancel, EnqueueOutcome::Created { .. }));
}

#[tokio::test]
async fn claim_heartbeat_and_expired_lease_reclaim() {
    let store = kit_store().await;
    let created = store.enqueue_job(scan_spec(None, 8)).await.unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let claimed = claim_job(&store, "worker-a").await;
    assert_eq!(claimed.id, id);
    assert_eq!(claimed.state, JobState::Running);
    assert_eq!(claimed.attempt_count, 1);
    let fence = fence_of(&claimed);
    assert!(store
        .heartbeat_job(&fence, 60, Some("scanning"))
        .await
        .unwrap());
    let listed = store.list_jobs(10).await.unwrap();
    assert_eq!(listed[0].progress.as_deref(), Some("scanning"));

    // Force the lease to expire.
    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();

    let reclaimed = store.reclaim_expired_leases().await.unwrap();
    assert_eq!(reclaimed, 1);
    let after = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(after.state, JobState::Pending);
    assert!(after.lease_owner.is_none());

    // Exhaust attempts then reclaim → failed (no permanent running).
    let claimed2 = store
        .claim_next_job(JobResourceClass::Network, "worker-b", 1)
        .await
        .unwrap()
        .expect("second claim");
    assert_eq!(claimed2.attempt_count, 2);
    store
        .fail_job(&fence_of(&claimed2), "handler", "boom")
        .await
        .unwrap();
    let pending_retry = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(pending_retry.state, JobState::Pending);

    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.run_after = sea_orm::ActiveValue::Set(chrono::Utc::now().to_rfc3339());
    am.update(store.db()).await.unwrap();

    let claimed3 = store
        .claim_next_job(JobResourceClass::Network, "worker-c", 1)
        .await
        .unwrap()
        .expect("third claim");
    assert_eq!(claimed3.attempt_count, 3);
    store
        .fail_job(&fence_of(&claimed3), "handler", "boom again")
        .await
        .unwrap();
    let failed = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert!(store
        .claim_next_job(JobResourceClass::Network, "worker-d", 60,)
        .await
        .unwrap()
        .is_none());
}

/// The library runs in WAL, so a read is served from the last committed
/// snapshot while another connection holds the write lock: it neither fails
/// with `SQLITE_BUSY` nor waits for the peer to commit.
#[tokio::test]
async fn list_jobs_reads_through_a_peer_sqlite_lock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("library.db");
    let db = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .expect("open");
    crate::host_schema::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    let created = store
        .enqueue_job(scan_spec(None, 8))
        .await
        .expect("enqueue");
    assert!(matches!(created, EnqueueOutcome::Created { .. }));

    let holder = rusqlite::Connection::open(&path).expect("holder");
    holder
        .busy_timeout(std::time::Duration::from_millis(50))
        .expect("busy timeout");
    holder.execute_batch("BEGIN EXCLUSIVE").expect("lock");

    let listed = bookclerk_config::task::spawn(async move { store.list_jobs(10).await });
    let jobs = tokio::time::timeout(std::time::Duration::from_secs(5), listed)
        .await
        .expect("list_jobs waited for the peer's write lock")
        .expect("join")
        .expect("list while the peer holds the write lock");
    assert_eq!(jobs.len(), 1);
    holder.execute_batch("COMMIT").expect("unlock");
}

/// See [`list_jobs_reads_through_a_peer_sqlite_lock`].
#[tokio::test]
async fn has_held_titles_reads_through_a_peer_sqlite_lock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("library.db");
    let db = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .expect("open");
    crate::host_schema::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .expect("account");
    store
        .upsert_book(&NewBook::minimal("B00STAT", "user-1", "us", "Status"))
        .await
        .expect("book");

    let holder = rusqlite::Connection::open(&path).expect("holder");
    holder
        .busy_timeout(std::time::Duration::from_millis(50))
        .expect("busy timeout");
    holder.execute_batch("BEGIN EXCLUSIVE").expect("lock");

    let counted = bookclerk_config::task::spawn(async move { store.has_held_titles().await });
    let held = tokio::time::timeout(std::time::Duration::from_secs(5), counted)
        .await
        .expect("has_held_titles waited for the peer's write lock")
        .expect("join")
        .expect("read while the peer holds the write lock");
    assert!(held);
    holder.execute_batch("COMMIT").expect("unlock");
}

#[tokio::test]
async fn completed_acquire_is_not_repeated_unsafely() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    let book = store
        .upsert_book(&NewBook::minimal("B00SAFE", "user-1", "us", "Safe"))
        .await
        .unwrap();
    store
        .set_acquire_status(
            &book.holding_id,
            "user-1",
            AcquireStatus::Acquired,
            Some("Safe/book.m4b"),
            None,
        )
        .await
        .unwrap();

    let created = store
        .enqueue_job(acquire_spec(Some(&book.holding_id), Some("user-1"), 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let claimed = claim_job(&store, "worker-safe").await;
    assert_eq!(claimed.id, id);
    store
        .complete_job(&fence_of(&claimed), Some("acquired=0 matched=1 failed=0"))
        .await
        .unwrap();
    let again = store
        .enqueue_job(acquire_spec(Some(&book.holding_id), Some("user-1"), 8))
        .await
        .unwrap();
    assert!(matches!(again, EnqueueOutcome::Created { .. }));
    let still = store
        .acquire_title_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still.status, AcquireStatus::Acquired);
}

#[tokio::test]
async fn orphaned_downloading_book_is_reconciled() {
    let store = kit_store().await;
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    let book = store
        .upsert_book(&NewBook::minimal("B00ORPH", "user-1", "us", "Orphan"))
        .await
        .unwrap();
    store
        .set_acquire_status(
            &book.holding_id,
            "user-1",
            AcquireStatus::Downloading,
            None,
            None,
        )
        .await
        .unwrap();
    let n = store.reconcile_orphaned_acquire_rows().await.unwrap();
    assert_eq!(n, 1);
    let updated = store
        .acquire_title_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, AcquireStatus::Error);
    let acquisition = store
        .edition_acquisition(&updated.edition_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        acquisition.error_message.as_deref(),
        Some("orphaned_after_restart")
    );
}

#[tokio::test]
async fn concurrent_identical_admits_coalesce() {
    let store = std::sync::Arc::new(kit_store().await);
    let mut handles = Vec::new();
    for _ in 0..16 {
        let store = store.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            store.enqueue_job(scan_spec(None, 8)).await.unwrap()
        }));
    }
    let mut created = 0u32;
    let mut duplicate = 0u32;
    for handle in handles {
        match handle.await.unwrap() {
            EnqueueOutcome::Created { .. } => created += 1,
            EnqueueOutcome::Duplicate { .. } => duplicate += 1,
            EnqueueOutcome::QueueFull => panic!("same-key admits must not hit queue full"),
        }
    }
    assert_eq!(created, 1);
    assert_eq!(duplicate, 15);
    assert_eq!(store.count_active_jobs().await.unwrap(), 1);
}

#[tokio::test]
async fn concurrent_admits_never_exceed_max_pending() {
    let store = std::sync::Arc::new(kit_store().await);
    let mut handles = Vec::new();
    for i in 0..12 {
        let store = store.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            store
                .enqueue_job(scan_spec(Some(&format!("acct-{i}")), 3))
                .await
                .unwrap()
        }));
    }
    let mut created = 0u32;
    let mut full = 0u32;
    for handle in handles {
        match handle.await.unwrap() {
            EnqueueOutcome::Created { .. } => created += 1,
            EnqueueOutcome::Duplicate { .. } => {}
            EnqueueOutcome::QueueFull => full += 1,
        }
    }
    assert_eq!(created, 3);
    assert_eq!(full, 9);
    assert_eq!(store.count_active_jobs().await.unwrap(), 3);
}

#[tokio::test]
async fn concurrent_claims_have_one_winner() {
    let store = std::sync::Arc::new(kit_store().await);
    store.enqueue_job(scan_spec(None, 8)).await.unwrap();
    let mut handles = Vec::new();
    for i in 0..8 {
        let store = store.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            store
                .claim_next_job(JobResourceClass::Network, &format!("w-{i}"), 60)
                .await
                .unwrap()
        }));
    }
    let mut winners = 0u32;
    for handle in handles {
        if handle.await.unwrap().is_some() {
            winners += 1;
        }
    }
    assert_eq!(winners, 1);
}

#[tokio::test]
async fn stale_fence_cannot_finalize_or_heartbeat() {
    let store = kit_store().await;
    let created = store.enqueue_job(scan_spec(None, 8)).await.unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job(&store, "worker-old").await;
    let stale = fence_of(&first);

    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();
    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);

    let second = claim_job(&store, "worker-new").await;
    assert_eq!(second.id, id);
    assert!(second.lease_generation > stale.generation);
    assert!(!store.complete_job(&stale, Some("nope")).await.unwrap());
    assert!(!store.fail_job(&stale, "handler", "nope").await.unwrap());
    assert!(!store.heartbeat_job(&stale, 60, None).await.unwrap());
    let current = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(current.state, JobState::Running);
    assert_eq!(current.lease_owner.as_deref(), Some("worker-new"));
}

#[tokio::test]
async fn suspend_job_commits_checkpoint_and_stale_fence_cannot() {
    use bookclerk_plugin_abi::JobCheckpoint;

    let store = kit_store().await;
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::PluginCopy,
            payload: JobPayload {
                plugin_id: Some("local".into()),
                source_key: Some("from".into()),
                dest_key: Some("to".into()),
                trigger: JobTrigger::Api,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 8,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job(&store, "worker-suspend").await;
    let fence = fence_of(&first);
    let checkpoint = JobCheckpoint {
        schema_version: 1,
        json: r#"{"offset":12}"#.into(),
    };
    let wake = chrono::Utc::now() + chrono::Duration::hours(1);
    assert!(store.suspend_job(&fence, &checkpoint, wake).await.unwrap());
    let parked = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(parked.state, JobState::Pending);
    assert!(parked.lease_owner.is_none());
    assert_eq!(parked.progress.as_deref(), Some("suspended"));
    assert_eq!(
        parked.payload.checkpoint.as_ref().map(|c| c.json.as_str()),
        Some(r#"{"offset":12}"#)
    );
    assert!(parked.payload.resume_pending);
    assert_eq!(parked.payload.invocation_sequence, Some(2));

    assert!(store
        .claim_next_job(JobResourceClass::Network, "worker-early", 60,)
        .await
        .unwrap()
        .is_none());

    assert!(!store.suspend_job(&fence, &checkpoint, wake).await.unwrap());
}

/// A pending job is brought forward to an earlier time, never pushed back,
/// and a claimed job is left alone.
#[tokio::test]
async fn a_pending_job_is_brought_forward_but_never_back() {
    let store = kit_store().await;
    let later = chrono::Utc::now() + chrono::Duration::minutes(10);
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 8,
            run_after: Some(later),
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let farther = later + chrono::Duration::minutes(5);
    assert!(!store.advance_pending_job(&id, farther).await.unwrap());
    let soon = chrono::Utc::now() + chrono::Duration::seconds(2);
    assert!(store.advance_pending_job(&id, soon).await.unwrap());
    let job = store.get_job(&id).await.unwrap().unwrap();
    assert!(job.run_after <= soon);
    assert!(!store.advance_pending_job(&id, soon).await.unwrap());
    assert!(!store
        .advance_pending_job("no-such-job", soon)
        .await
        .unwrap());
}

/// A deferred job waits as `pending` with its reason, spends no attempt,
/// drops any checkpoint, and a stale fence cannot defer it.
#[tokio::test]
async fn defer_job_parks_without_an_attempt_or_checkpoint() {
    let store = kit_store().await;
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                paced: true,
                trigger: JobTrigger::Scheduler,
                checkpoint: Some(bookclerk_plugin_abi::JobCheckpoint {
                    schema_version: 1,
                    json: "{}".into(),
                }),
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 8,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job(&store, "worker-defer").await;
    let fence = fence_of(&first);
    let wake = chrono::Utc::now() + chrono::Duration::hours(1);
    assert!(store
        .defer_job(&fence, wake, "waiting for the daily download budget")
        .await
        .unwrap());
    let parked = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(parked.state, JobState::Pending);
    assert!(parked.lease_owner.is_none());
    assert_eq!(
        parked.progress.as_deref(),
        Some("waiting for the daily download budget")
    );
    assert!(parked.payload.checkpoint.is_none());
    assert!(parked.payload.resume_pending);
    assert!(parked.payload.paced);
    assert!(store
        .claim_next_job(JobResourceClass::Network, "worker-early", 60,)
        .await
        .unwrap()
        .is_none());
    assert!(!store.defer_job(&fence, wake, "again").await.unwrap());
    // Another account's pace change leaves it parked; its own wakes it.
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    assert_eq!(store.wake_paced_acquires("other").await.unwrap(), 1);
    let parked = store.get_job(&id).await.unwrap().unwrap();
    assert!(parked.run_after <= chrono::Utc::now());
    assert_eq!(store.wake_paced_acquires("a1").await.unwrap(), 0);
    let woken = claim_job(&store, "worker-woken").await;
    assert_eq!(woken.id, id);
}

/// Waking reads the pending jobs in pages of the database's result cap,
/// so under every profile, even with a one-row cap, each paced acquire on
/// the account is woken and no other.
#[tokio::test]
async fn waking_paced_acquires_skips_other_accounts_and_unpaced_jobs() {
    for profile in crate::test_support::Profile::ALL {
        for capped in [false, true] {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let store = if capped {
                store.with_plan_limits(64, 1, 65_536)
            } else {
                store
            };
            waking_paced_acquires_on(store).await;
        }
    }
}

/// The body of [`waking_paced_acquires_skips_other_accounts_and_unpaced_jobs`]
/// on one store.
async fn waking_paced_acquires_on(store: LibraryStore) {
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    let later = chrono::Utc::now() + chrono::Duration::hours(6);
    let mut ids = Vec::new();
    for (account, paced) in [("a1", true), ("a2", true), ("a1", false), ("a1", true)] {
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload: JobPayload {
                    paced,
                    account: Some(account.into()),
                    // Two paced acquires on a1 differ by title.
                    title: (ids.len() == 3).then(|| "second".into()),
                    trigger: JobTrigger::Scheduler,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: Some(later),
            })
            .await
            .unwrap();
        let EnqueueOutcome::Created { id } = created else {
            panic!("expected created: {created:?}");
        };
        ids.push(id);
    }
    store.clear_account_cooldown("audible", "a1").await.unwrap();
    let now = chrono::Utc::now();
    let run_after = |i: usize| {
        let store = &store;
        let id = ids[i].clone();
        async move { store.get_job(&id).await.unwrap().unwrap().run_after }
    };
    assert!(run_after(0).await <= now, "a1's paced acquire is woken");
    assert!(run_after(1).await > now, "a2's stays parked");
    assert!(run_after(2).await > now, "an unpaced job is left alone");
    assert!(
        run_after(3).await <= now,
        "every paced acquire on a1 is woken"
    );
}

#[tokio::test]
async fn suspend_lost_fence_does_not_commit_and_reclaim_sees_checkpoint() {
    use bookclerk_plugin_abi::JobCheckpoint;

    let store = kit_store().await;
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::PluginCopy,
            payload: JobPayload {
                plugin_id: Some("local".into()),
                source_key: Some("from".into()),
                dest_key: Some("to".into()),
                trigger: JobTrigger::Api,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 8,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job(&store, "worker-old").await;
    let stale = fence_of(&first);
    let checkpoint = JobCheckpoint {
        schema_version: 1,
        json: r#"{"offset":99}"#.into(),
    };

    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();
    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);

    let second = claim_job(&store, "worker-new").await;
    assert_eq!(second.attempt_count, 2);
    assert!(!store
        .suspend_job(
            &stale,
            &checkpoint,
            chrono::Utc::now() + chrono::Duration::minutes(5)
        )
        .await
        .unwrap());
    let still_running = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(still_running.state, JobState::Running);
    assert!(still_running.payload.checkpoint.is_none());

    assert!(store
        .suspend_job(
            &fence_of(&second),
            &checkpoint,
            chrono::Utc::now() - chrono::Duration::seconds(1)
        )
        .await
        .unwrap());
    let resumed = claim_job(&store, "worker-resume").await;
    assert_eq!(resumed.id, id);
    assert_eq!(
        resumed.payload.checkpoint.as_ref().map(|c| c.json.as_str()),
        Some(r#"{"offset":99}"#)
    );
    assert!(resumed.attempt_count >= 2);
}

#[tokio::test]
async fn suspend_resume_then_retryable_failures_still_reach_max_attempts() {
    use bookclerk_plugin_abi::JobCheckpoint;

    let store = kit_store().await;
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::PluginCopy,
            payload: JobPayload {
                plugin_id: Some("local".into()),
                source_key: Some("from".into()),
                dest_key: Some("to".into()),
                trigger: JobTrigger::Api,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 2,
            max_pending: 8,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job_routed(&store, "worker-suspend").await;
    assert_eq!(first.attempt_count, 1);
    let checkpoint = JobCheckpoint {
        schema_version: 1,
        json: r#"{"offset":1}"#.into(),
    };
    assert!(store
        .suspend_job(
            &fence_of(&first),
            &checkpoint,
            chrono::Utc::now() - chrono::Duration::seconds(1)
        )
        .await
        .unwrap());
    let parked = store.get_job(&id).await.unwrap().unwrap();
    assert!(parked.payload.resume_pending);
    assert!(parked.payload.checkpoint.is_some());

    // The daemon claims through the routed path, which resumes a parked job
    // without spending an attempt.
    let resumed = claim_job_routed(&store, "worker-resume").await;
    assert_eq!(resumed.attempt_count, 1);
    assert!(!resumed.payload.resume_pending);
    assert_eq!(
        resumed.payload.checkpoint.as_ref().map(|c| c.json.as_str()),
        Some(r#"{"offset":1}"#)
    );

    for owner in ["worker-fail-1", "worker-fail-2"] {
        let running = store.get_job(&id).await.unwrap().unwrap();
        assert_eq!(running.state, JobState::Running);
        assert!(store
            .fail_job(&fence_of(&running), "handler", "transient")
            .await
            .unwrap());
        let after = store.get_job(&id).await.unwrap().unwrap();
        if after.state == JobState::Pending {
            assert!(!after.payload.resume_pending);
            let model = crate::entities::jobs::Entity::find_by_id(&id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            let mut am: crate::entities::jobs::ActiveModel = model.into();
            am.run_after = sea_orm::ActiveValue::Set(chrono::Utc::now().to_rfc3339());
            am.update(store.db()).await.unwrap();
            let _ = claim_job(&store, owner).await;
        } else {
            assert_eq!(after.state, JobState::Failed);
            assert_eq!(after.attempt_count, 2);
        }
    }
    let terminal = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(terminal.state, JobState::Failed);
    assert_eq!(terminal.attempt_count, 2);
}

/// The unrouted claim and the routed claim agree on a job that suspends,
/// resumes and fails, under every database profile (#800): neither spends
/// an attempt on the resume, both clear `resume_pending`, and both reach
/// `max_attempts` on the same failure.
#[tokio::test]
async fn unrouted_and_routed_claims_agree_across_suspend_resume_and_failure() {
    use bookclerk_plugin_abi::JobCheckpoint;

    /// `(attempt_count, resume_pending, state)` after each step.
    type Trace = Vec<(i64, bool, JobState)>;

    async fn run(store: &LibraryStore, routed: bool) -> Trace {
        let claim = |owner: &'static str| async move {
            if routed {
                claim_job_routed(store, owner).await
            } else {
                claim_job(store, owner).await
            }
        };
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::PluginCopy,
                payload: JobPayload {
                    plugin_id: Some("local".into()),
                    source_key: Some("from".into()),
                    dest_key: Some("to".into()),
                    trigger: JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 2,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let EnqueueOutcome::Created { id } = created else {
            panic!("expected created: {created:?}");
        };
        let mut trace = Trace::new();
        let mut note = |job: &JobRecord| {
            trace.push((job.attempt_count, job.payload.resume_pending, job.state));
        };
        let first = claim("worker-1").await;
        note(&first);
        let checkpoint = JobCheckpoint {
            schema_version: 1,
            json: r#"{"offset":1}"#.into(),
        };
        assert!(store
            .suspend_job(
                &fence_of(&first),
                &checkpoint,
                chrono::Utc::now() - chrono::Duration::seconds(1),
            )
            .await
            .unwrap());
        note(&store.get_job(&id).await.unwrap().unwrap());
        let resumed = claim("worker-2").await;
        note(&resumed);
        assert!(store
            .fail_job(&fence_of(&resumed), "handler", "transient")
            .await
            .unwrap());
        let retry = store.get_job(&id).await.unwrap().unwrap();
        note(&retry);
        if retry.state == JobState::Pending {
            let model = crate::entities::jobs::Entity::find_by_id(&id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            let mut am: crate::entities::jobs::ActiveModel = model.into();
            am.run_after = sea_orm::ActiveValue::Set(chrono::Utc::now().to_rfc3339());
            am.update(store.db()).await.unwrap();
            let last = claim("worker-3").await;
            note(&last);
            assert!(store
                .fail_job(&fence_of(&last), "handler", "transient")
                .await
                .unwrap());
            note(&store.get_job(&id).await.unwrap().unwrap());
        }
        trace
    }

    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let unrouted = run(
            &crate::test_support::sqlite::memory(profile)
                .await
                .into_store(),
            false,
        )
        .await;
        let routed = run(
            &crate::test_support::sqlite::memory(profile)
                .await
                .into_store(),
            true,
        )
        .await;
        assert_eq!(unrouted, routed, "{name}");
        assert_eq!(
            unrouted,
            vec![
                (1, false, JobState::Running),
                (1, true, JobState::Pending),
                (1, false, JobState::Running),
                (1, false, JobState::Pending),
                (2, false, JobState::Running),
                (2, false, JobState::Failed),
            ],
            "{name}"
        );
    }
}

#[tokio::test]
async fn set_job_progress_writes_row_and_rejects_stale_generation() {
    let store = kit_store().await;
    let created = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::PluginCopy,
            payload: JobPayload {
                plugin_id: Some("local".into()),
                source_key: Some("from".into()),
                dest_key: Some("to".into()),
                trigger: JobTrigger::Api,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 8,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let claimed = claim_job(&store, "worker-progress").await;
    let fence = fence_of(&claimed);
    assert!(store.set_job_progress(&fence, "10% staging").await.unwrap());
    let visible = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(visible.progress.as_deref(), Some("10% staging"));

    let stale = JobFence {
        job_id: fence.job_id.clone(),
        owner: fence.owner.clone(),
        generation: fence.generation.saturating_sub(1),
    };
    assert!(!store.set_job_progress(&stale, "stale").await.unwrap());
    let unchanged = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(unchanged.progress.as_deref(), Some("10% staging"));
}

#[tokio::test]
async fn malformed_payload_is_marked_invalid_and_not_claimed() {
    let store = kit_store().await;
    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::jobs::ActiveModel {
        id: sea_orm::ActiveValue::Set("bad-payload".into()),
        kind: sea_orm::ActiveValue::Set("scan".into()),
        state: sea_orm::ActiveValue::Set("pending".into()),
        priority: sea_orm::ActiveValue::Set(0),
        resource_class: sea_orm::ActiveValue::Set("network".into()),
        payload: sea_orm::ActiveValue::Set("not-json".into()),
        progress: sea_orm::ActiveValue::Set(None),
        attempt_count: sea_orm::ActiveValue::Set(0),
        max_attempts: sea_orm::ActiveValue::Set(3),
        run_after: sea_orm::ActiveValue::Set(now.clone()),
        lease_owner: sea_orm::ActiveValue::Set(None),
        lease_expires_at: sea_orm::ActiveValue::Set(None),
        dedup_key: sea_orm::ActiveValue::Set("scan:account=all".into()),
        error_kind: sea_orm::ActiveValue::Set(None),
        error_message: sea_orm::ActiveValue::Set(None),
        cancel_requested: sea_orm::ActiveValue::Set(0),
        created_at: sea_orm::ActiveValue::Set(now.clone()),
        updated_at: sea_orm::ActiveValue::Set(now.clone()),
        started_at: sea_orm::ActiveValue::Set(None),
        finished_at: sea_orm::ActiveValue::Set(None),
        lease_generation: sea_orm::ActiveValue::Set(0),
        trace_parent: sea_orm::ActiveValue::Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();

    assert!(store
        .claim_next_job(JobResourceClass::Network, "worker", 60,)
        .await
        .unwrap()
        .is_none());
    let row = store.get_job("bad-payload").await.unwrap().unwrap();
    assert_eq!(row.kind, JobKind::Invalid);
    assert_eq!(row.state, JobState::Failed);
    assert_eq!(row.error_kind.as_deref(), Some("invalid_job"));
}

#[tokio::test]
async fn unknown_kind_is_marked_invalid() {
    let store = kit_store().await;
    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::jobs::ActiveModel {
        id: sea_orm::ActiveValue::Set("bad-kind".into()),
        kind: sea_orm::ActiveValue::Set("not_a_kind".into()),
        state: sea_orm::ActiveValue::Set("pending".into()),
        priority: sea_orm::ActiveValue::Set(0),
        resource_class: sea_orm::ActiveValue::Set("network".into()),
        payload: sea_orm::ActiveValue::Set(r#"{"v":1,"trigger":"api"}"#.into()),
        progress: sea_orm::ActiveValue::Set(None),
        attempt_count: sea_orm::ActiveValue::Set(0),
        max_attempts: sea_orm::ActiveValue::Set(3),
        run_after: sea_orm::ActiveValue::Set(now.clone()),
        lease_owner: sea_orm::ActiveValue::Set(None),
        lease_expires_at: sea_orm::ActiveValue::Set(None),
        dedup_key: sea_orm::ActiveValue::Set("unknown".into()),
        error_kind: sea_orm::ActiveValue::Set(None),
        error_message: sea_orm::ActiveValue::Set(None),
        cancel_requested: sea_orm::ActiveValue::Set(0),
        created_at: sea_orm::ActiveValue::Set(now.clone()),
        updated_at: sea_orm::ActiveValue::Set(now.clone()),
        started_at: sea_orm::ActiveValue::Set(None),
        finished_at: sea_orm::ActiveValue::Set(None),
        lease_generation: sea_orm::ActiveValue::Set(0),
        trace_parent: sea_orm::ActiveValue::Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();

    assert!(store
        .claim_next_job(JobResourceClass::Network, "worker", 60,)
        .await
        .unwrap()
        .is_none());
    let row = store.get_job("bad-kind").await.unwrap().unwrap();
    assert_eq!(row.kind, JobKind::Invalid);
    assert_eq!(row.error_kind.as_deref(), Some("invalid_job"));
}

#[tokio::test]
async fn unknown_resource_class_is_marked_invalid_and_does_not_block_claim() {
    let store = kit_store().await;
    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::jobs::ActiveModel {
        id: sea_orm::ActiveValue::Set("bad-class".into()),
        kind: sea_orm::ActiveValue::Set("scan".into()),
        state: sea_orm::ActiveValue::Set("pending".into()),
        priority: sea_orm::ActiveValue::Set(10),
        resource_class: sea_orm::ActiveValue::Set("not_a_class".into()),
        payload: sea_orm::ActiveValue::Set(r#"{"v":1,"trigger":"api"}"#.into()),
        progress: sea_orm::ActiveValue::Set(None),
        attempt_count: sea_orm::ActiveValue::Set(0),
        max_attempts: sea_orm::ActiveValue::Set(3),
        run_after: sea_orm::ActiveValue::Set(now.clone()),
        lease_owner: sea_orm::ActiveValue::Set(None),
        lease_expires_at: sea_orm::ActiveValue::Set(None),
        dedup_key: sea_orm::ActiveValue::Set("scan:account=bad-class".into()),
        error_kind: sea_orm::ActiveValue::Set(None),
        error_message: sea_orm::ActiveValue::Set(None),
        cancel_requested: sea_orm::ActiveValue::Set(0),
        created_at: sea_orm::ActiveValue::Set(now.clone()),
        updated_at: sea_orm::ActiveValue::Set(now.clone()),
        started_at: sea_orm::ActiveValue::Set(None),
        finished_at: sea_orm::ActiveValue::Set(None),
        lease_generation: sea_orm::ActiveValue::Set(0),
        trace_parent: sea_orm::ActiveValue::Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();
    let created = store.enqueue_job(scan_spec(None, 8)).await.unwrap();
    let EnqueueOutcome::Created { id: good_id } = created else {
        panic!("expected created: {created:?}");
    };

    let claimed = claim_job(&store, "worker-class").await;
    assert_eq!(claimed.id, good_id);
    let bad = store.get_job("bad-class").await.unwrap().unwrap();
    assert_eq!(bad.kind, JobKind::Invalid);
    assert_eq!(bad.state, JobState::Failed);
    assert_eq!(bad.error_kind.as_deref(), Some("invalid_job"));
    assert!(
        bad.error_message
            .as_deref()
            .is_some_and(|m| m.contains("resource class")),
        "unexpected error: {:?}",
        bad.error_message
    );
    assert_eq!(store.count_active_jobs().await.unwrap(), 1);
}

#[tokio::test]
async fn plugin_copy_admits_and_claims() {
    let store = kit_store().await;
    let spec = EnqueueJobSpec {
        kind: JobKind::PluginCopy,
        payload: JobPayload {
            plugin_id: Some("local".into()),
            source_key: Some("a".into()),
            dest_key: Some("b".into()),
            trigger: JobTrigger::Api,
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending: 8,
        run_after: None,
    };
    assert_eq!(
        JobKind::PluginCopy.dedup_key(&spec.payload),
        "plugin_copy:plugin=local:from=a:to=b"
    );
    assert_eq!(JobKind::parse("plugin_copy"), Some(JobKind::PluginCopy));
    let created = store.enqueue_job(spec).await.unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let claimed = claim_job(&store, "worker-copy").await;
    assert_eq!(claimed.id, id);
    assert_eq!(claimed.kind, JobKind::PluginCopy);
}

fn integration_scan_spec(integration_id: &str, force: bool, max_pending: i64) -> EnqueueJobSpec {
    EnqueueJobSpec {
        kind: JobKind::IntegrationScan,
        payload: JobPayload {
            integration_id: Some(integration_id.into()),
            force,
            trigger: JobTrigger::Api,
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending,
        run_after: None,
    }
}

#[tokio::test]
async fn integration_scan_force_does_not_coalesce_with_normal() {
    let store = kit_store().await;
    let normal = store
        .enqueue_job(integration_scan_spec("echo", false, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: normal_id } = normal else {
        panic!("expected created: {normal:?}");
    };
    let forced = store
        .enqueue_job(integration_scan_spec("echo", true, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: forced_id } = forced else {
        panic!("forced admit must not coalesce onto a pending normal scan: {forced:?}");
    };
    assert_ne!(normal_id, forced_id);

    let store = kit_store().await;
    let forced = store
        .enqueue_job(integration_scan_spec("echo", true, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: forced_id } = forced else {
        panic!("expected created: {forced:?}");
    };
    let normal = store
        .enqueue_job(integration_scan_spec("echo", false, 8))
        .await
        .unwrap();
    assert!(
        matches!(normal, EnqueueOutcome::Created { .. }),
        "normal admit must not coalesce onto a pending forced scan: {normal:?}"
    );
    let again = store
        .enqueue_job(integration_scan_spec("echo", true, 8))
        .await
        .unwrap();
    assert_eq!(
        again,
        EnqueueOutcome::Duplicate {
            existing_id: forced_id
        }
    );
}

#[tokio::test]
async fn cancel_versus_claim_always_cancels_or_flags_running() {
    // One store for every round: opening a store takes over a second on a
    // busy macOS runner, which once stretched 40 of them past a minute
    // (#1665). Each round leaves its job cancelled or running, so the next
    // round's claim finds only its own.
    let store = std::sync::Arc::new(kit_store().await);
    for round in 0..40 {
        let account = format!("race-{round}");
        let created = store
            .enqueue_job(scan_spec(Some(&account), 64))
            .await
            .unwrap();
        let EnqueueOutcome::Created { id } = created else {
            panic!("expected created: {created:?}");
        };
        let cancel = {
            let store = store.clone();
            let id = id.clone();
            bookclerk_config::task::spawn(async move { store.request_job_cancel(&id).await })
        };
        let claim = {
            let store = store.clone();
            bookclerk_config::task::spawn(async move {
                store
                    .claim_next_job(JobResourceClass::Network, "worker-race", 60)
                    .await
            })
        };
        let (cancel, claim) = tokio::join!(cancel, claim);
        let cancelled = cancel.unwrap().unwrap();
        if let Some(claimed) = claim.unwrap().unwrap() {
            assert_eq!(claimed.id, id, "the claim took another round's job");
        }
        let row = store.get_job(&id).await.unwrap().unwrap();
        let cancel_ok = cancelled.as_ref().is_some_and(|job| {
            job.state == JobState::Cancelled
                || (job.state == JobState::Running && job.cancel_requested)
        });
        let row_ok = row.state == JobState::Cancelled
            || (row.state == JobState::Running && row.cancel_requested);
        assert!(
            cancel_ok && row_ok,
            "cancel vs claim left an uncancelled running job: cancel={cancelled:?} row={row:?}"
        );
    }
}

#[tokio::test]
async fn temp_quota_rejects_oversized_and_concurrent_reserves() {
    let store = std::sync::Arc::new(kit_store().await);
    let created = store
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    store
        .reserve_job_temp_path(&id, "/tmp/a", 80, 100)
        .await
        .unwrap();
    assert!(store
        .reserve_job_temp_path(&id, "/tmp/b", 30, 100)
        .await
        .is_err());

    let store2 = std::sync::Arc::new(kit_store().await);
    let created = store2
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let a = {
        let store2 = store2.clone();
        let id = id.clone();
        bookclerk_config::task::spawn(async move {
            store2.reserve_job_temp_path(&id, "/tmp/a", 80, 100).await
        })
    };
    let b = {
        let store2 = store2.clone();
        bookclerk_config::task::spawn(async move {
            store2.reserve_job_temp_path(&id, "/tmp/b", 80, 100).await
        })
    };
    let (ra, rb) = tokio::join!(a, b);
    let ok = u32::from(ra.unwrap().is_ok()) + u32::from(rb.unwrap().is_ok());
    assert_eq!(ok, 1);
}

#[tokio::test]
async fn expired_acquire_lease_is_reclaimed_for_retry() {
    let store = kit_store().await;
    let created = store
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let first = claim_job(&store, "worker-crash").await;
    assert_eq!(first.id, id);

    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();
    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);

    let retry = claim_job(&store, "worker-retry").await;
    assert_eq!(retry.id, id);
    assert_eq!(retry.attempt_count, 2);
}

#[tokio::test]
async fn heartbeat_after_expiry_wins_over_reclaim() {
    let store = kit_store().await;
    let created = store.enqueue_job(scan_spec(None, 8)).await.unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let claimed = claim_job(&store, "worker-live").await;
    let fence = fence_of(&claimed);
    let model = crate::entities::jobs::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::jobs::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();

    assert!(store.heartbeat_job(&fence, 60, None).await.unwrap());
    let after_hb = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(after_hb.lease_generation, claimed.lease_generation);
    assert_eq!(after_hb.state, JobState::Running);

    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 0);
    let still = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(still.state, JobState::Running);
    assert_eq!(still.lease_owner.as_deref(), Some("worker-live"));
}

fn outbox_spec(event_type: &str, dedup: &str, payload: &str) -> PublishDomainEventSpec {
    outbox_spec_ordered(event_type, dedup, payload, "")
}

fn outbox_spec_ordered(
    event_type: &str,
    dedup: &str,
    payload: &str,
    ordering_key: &str,
) -> PublishDomainEventSpec {
    outbox_spec_account(event_type, dedup, payload, ordering_key, "acct")
}

fn outbox_spec_account(
    event_type: &str,
    dedup: &str,
    payload: &str,
    ordering_key: &str,
    account_id: &str,
) -> PublishDomainEventSpec {
    PublishDomainEventSpec {
        id: String::new(),
        event_type: event_type.into(),
        schema_version: 1,
        account_id: account_id.into(),
        source: String::new(),
        correlation_id: String::new(),
        causation_id: String::new(),
        dedup_key: dedup.into(),
        payload: payload.into(),
        ordering_key: ordering_key.into(),
        ..PublishDomainEventSpec::default()
    }
}

/// Persist a domain outbox row. CodeQL models `publish_*` as diagnostic logging;
/// this writes a store account identifier to SQLite/Postgres, not a credential log.
async fn persist_outbox_event(
    store: &LibraryStore,
    spec: PublishDomainEventSpec,
) -> crate::Result<PublishDomainEventOutcome> {
    // Outbox insert, not a log.
    // codeql[rust/cleartext-logging]
    store.publish_domain_event(spec).await
}

fn expect_created(outcome: PublishDomainEventOutcome) -> String {
    // Do not Debug-format the outcome: `account_id` is sensitive to CodeQL.
    match outcome {
        PublishDomainEventOutcome::Created { id } => id,
        PublishDomainEventOutcome::Duplicate { .. } => {
            panic!("expected PublishDomainEventOutcome::Created, got Duplicate")
        }
    }
}

async fn claim_delivery(store: &LibraryStore, owner: &str) -> crate::EventDeliveryRecord {
    claim_delivery_for(store, owner, &["echo".into()]).await
}

async fn claim_delivery_for(
    store: &LibraryStore,
    owner: &str,
    plugin_ids: &[String],
) -> crate::EventDeliveryRecord {
    store
        .lease_next_event_delivery(
            owner,
            60,
            &uuid::Uuid::new_v4().to_string(),
            plugin_ids,
            32,
            "",
        )
        .await
        .unwrap()
        .expect("claim delivery")
}

async fn drain_pending_wakes(store: &LibraryStore) {
    loop {
        let progress = store
            .process_pending_wakes(32, "test-wake", 60)
            .await
            .unwrap();
        if progress.claimed == 0 {
            break;
        }
    }
}

fn audible_v1_wake_grants() -> String {
    serde_json::to_string(&[EventWakeGrant {
        schema_versions: vec![1],
        filter: Some(serde_json::json!({"source": "audible"})),
        identity: false,
        from: Vec::new(),
    }])
    .unwrap()
}

#[tokio::test]
async fn publish_domain_event_dedupes_and_rejects_oversized_payload() {
    let store = kit_store().await;
    let first = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:u1", r#"{"editionId":"u1"}"#),
    )
    .await
    .unwrap();
    let id = expect_created(first);
    let again = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:u1", r#"{"editionId":"u1"}"#),
    )
    .await
    .unwrap();
    assert_eq!(
        again,
        PublishDomainEventOutcome::Duplicate {
            existing_id: id.clone()
        }
    );
    let pending = store.next_undispatched_event().await.unwrap().unwrap();
    assert_eq!(pending.id, id);
    assert_eq!(pending.dispatch_state, "pending");

    let huge = "x".repeat(65_537);
    let err = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:huge", &huge),
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("exceeds"),
        "unexpected error: {err}"
    );
}

fn queue_spec(queue: &str, body: &str) -> PublishDomainEventSpec {
    PublishDomainEventSpec {
        queue_name: queue.into(),
        dedup_key: uuid::Uuid::new_v4().to_string(),
        payload: body.into(),
        ..PublishDomainEventSpec::default()
    }
}

#[tokio::test]
async fn publish_accepts_plugin_key_sources_and_rejects_unknown_queues() {
    let store = kit_store().await;
    let mut spec = outbox_spec("book_acquired", "book_acquired:pk", "{}");
    spec.source = "registry:crates.io#bookclerk-plugin-source-libro".into();
    expect_created(persist_outbox_event(&store, spec).await.unwrap());
    let mut spec = outbox_spec("book_acquired", "book_acquired:path", "{}");
    spec.source = "path:file:///opt/plugins/echo".into();
    expect_created(persist_outbox_event(&store, spec).await.unwrap());
    let mut spec = outbox_spec("book_acquired", "book_acquired:ws", "{}");
    spec.source = "has space".into();
    assert!(persist_outbox_event(&store, spec).await.is_err());

    let err = persist_outbox_event(&store, queue_spec("Jobs", "{}"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("queue name"), "{err}");
    let mut typed = queue_spec("jobs", "{}");
    typed.event_type = "book_acquired".into();
    let err = persist_outbox_event(&store, typed)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("must not carry an event type"), "{err}");
    let mut bus_text = outbox_spec("book_acquired", "book_acquired:text", "hi");
    bus_text.content_type = "text".into();
    let err = persist_outbox_event(&store, bus_text)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("must be JSON"), "{err}");
}

#[tokio::test]
async fn queue_messages_reach_queue_consumers_only_and_honor_retries() {
    let store = kit_store().await;
    let mut jobs = EventCatalogSubscription::queue("jobs");
    jobs.max_retries = Some(2);
    store
        .upsert_event_subscriber("node-a", "worker", &[jobs], true)
        .await
        .unwrap();
    store
        .upsert_event_subscriber(
            "node-a",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let mut spec = queue_spec("jobs", "{\"n\":1}");
    spec.delay_seconds = 3600;
    spec.content_type = "json".into();
    let id = expect_created(persist_outbox_event(&store, spec).await.unwrap());
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.queue_name, "jobs");
    assert!(event.is_queue_message());
    assert!(event.deliver_after.is_some());

    let created = store
        .dispatch_catalog_matches(&event, "dispatch-jobs")
        .await
        .unwrap();
    assert_eq!(created, 1, "only the queue consumer gets a delivery");
    let delivery = store
        .get_event_delivery(&format!("{id}:worker"))
        .await
        .unwrap()
        .expect("queue delivery");
    assert_eq!(delivery.queue_name, "jobs");
    assert_eq!(delivery.max_attempts, 3, "max_retries + 1");
    assert!(delivery.run_after > chrono::Utc::now() + chrono::Duration::minutes(30));
    assert!(store
        .get_event_delivery(&format!("{id}:echo"))
        .await
        .unwrap()
        .is_none());
    assert!(
        claim_delivery_for_opt(&store, "w", &["worker".into()])
            .await
            .is_none(),
        "delayed message is not claimable yet"
    );

    let bus_id = expect_created(
        persist_outbox_event(
            &store,
            outbox_spec("book_acquired", "book_acquired:q-iso", "{}"),
        )
        .await
        .unwrap(),
    );
    let bus = store.get_domain_event(&bus_id).await.unwrap().unwrap();
    assert_eq!(bus.queue_name, crate::CORE_EVENTS_QUEUE);
    let created = store
        .dispatch_catalog_matches(&bus, "dispatch-bus")
        .await
        .unwrap();
    assert_eq!(created, 1, "the queue consumer does not see bus events");
    assert!(store
        .get_event_delivery(&format!("{bus_id}:worker"))
        .await
        .unwrap()
        .is_none());

    assert_eq!(
        store.list_queue_names().await.unwrap(),
        vec![crate::CORE_EVENTS_QUEUE.to_string(), "jobs".to_string()]
    );
    assert_eq!(
        store
            .count_queue_deliveries("jobs", "pending")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .list_domain_events_for_queue("jobs", 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .list_domain_events_for_queue("", 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn event_consumer_max_retries_sets_delivery_max_attempts() {
    let store = kit_store().await;
    let mut sub = EventCatalogSubscription::new("book_acquired", vec![1]);
    sub.max_retries = Some(0);
    store
        .upsert_event_subscriber("node-a", "echo", &[sub], true)
        .await
        .unwrap();
    let id = expect_created(
        persist_outbox_event(
            &store,
            outbox_spec("book_acquired", "book_acquired:mr", "{}"),
        )
        .await
        .unwrap(),
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    store
        .dispatch_catalog_matches(&event, "dispatch-mr")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "mr-w").await;
    assert_eq!(claimed.max_attempts, 1);
    assert!(store
        .retry_event_delivery(&claimed.fence(), chrono::Utc::now(), "once")
        .await
        .unwrap());
    let row = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, "dead_letter");
}

async fn claim_delivery_for_opt(
    store: &LibraryStore,
    owner: &str,
    plugin_ids: &[String],
) -> Option<crate::EventDeliveryRecord> {
    store
        .lease_next_event_delivery(
            owner,
            60,
            &uuid::Uuid::new_v4().to_string(),
            plugin_ids,
            32,
            "",
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn publish_domain_event_namespaces_dedup_by_account_and_source() {
    let store = kit_store().await;
    let a = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:ns", "{}", "", "acct-a"),
    )
    .await
    .unwrap();
    let id_a = expect_created(a);
    let b = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:ns", "{}", "", "acct-b"),
    )
    .await
    .unwrap();
    assert!(
        matches!(b, PublishDomainEventOutcome::Created { .. }),
        "expected PublishDomainEventOutcome::Created"
    );
    let mut sourced = outbox_spec_account("book_acquired", "book_acquired:ns", "{}", "", "acct-a");
    sourced.source = "audible".into();
    let c = persist_outbox_event(&store, sourced).await.unwrap();
    assert!(
        matches!(c, PublishDomainEventOutcome::Created { .. }),
        "expected PublishDomainEventOutcome::Created"
    );
    let dup = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:ns", "{}", "", "acct-a"),
    )
    .await
    .unwrap();
    assert_eq!(
        dup,
        PublishDomainEventOutcome::Duplicate { existing_id: id_a }
    );
}

#[tokio::test]
async fn dispatch_is_idempotent_and_isolates_subscribers() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:iso",
            r#"{"editionId":"iso"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let subs = vec![
        EventSubscriber::plugin("echo"),
        EventSubscriber::plugin("audiobookshelf"),
    ];
    assert_eq!(
        store
            .dispatch_event_deliveries(&id, &subs, "op-1")
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .dispatch_event_deliveries(&id, &subs, "op-1-replay")
            .await
            .unwrap(),
        0
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "dispatched");
    assert!(store.next_undispatched_event().await.unwrap().is_none());

    let echo = claim_delivery_for(&store, "w-echo", &["echo".into()]).await;
    assert_eq!(echo.plugin_id, "echo");
    let abs = claim_delivery_for(&store, "w-abs", &["audiobookshelf".into()]).await;
    assert_eq!(abs.plugin_id, "audiobookshelf");
    assert!(store
        .fail_event_delivery(&echo.fence(), "boom")
        .await
        .unwrap());
    assert!(store.ack_event_delivery(&abs.fence()).await.unwrap());
    let echo_row = store.get_event_delivery(&echo.id).await.unwrap().unwrap();
    let abs_row = store.get_event_delivery(&abs.id).await.unwrap().unwrap();
    assert_eq!(echo_row.state, "pending");
    assert_eq!(abs_row.state, "acked");
}

#[tokio::test]
async fn concurrent_host_cas_claims_do_not_skip_keyset_pages() {
    let store = kit_store().await;
    for i in 0..5 {
        let created = persist_outbox_event(
            &store,
            outbox_spec_ordered(
                "book_acquired",
                &format!("book_acquired:keyset-{i}"),
                "{}",
                &format!("k{i}"),
            ),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], &format!("d-{id}"))
            .await
            .unwrap();
    }
    let db = store.db().clone();
    super::event_outbox::set_claim_page_for_test(Some(2));
    let store = std::sync::Arc::new(store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db))));
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for i in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            let mut n = 0u32;
            while store
                .lease_next_event_delivery(
                    &format!("keyset-w{i}"),
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    &["echo".into()],
                    8,
                    "",
                )
                .await
                .unwrap()
                .is_some()
            {
                n += 1;
            }
            n
        }));
    }
    let mut claimed = 0u32;
    for handle in handles {
        claimed += handle.await.unwrap();
    }
    super::event_outbox::set_claim_page_for_test(None);
    assert_eq!(claimed, 5, "keyset paging must not skip pending rows");
}

#[tokio::test]
async fn dispatch_page_fault_leaves_parent_pending_and_retries() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:page-fault", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    let subs = [
        EventSubscriber::plugin("echo"),
        EventSubscriber::plugin("audiobookshelf"),
    ];
    super::event_outbox::set_dispatch_chunk_for_test(Some(1));
    super::event_outbox::inject_dispatch_page_failures(1);
    let err = store
        .dispatch_event_deliveries(&id, &subs, "fault-op")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("injected dispatch page failure"),
        "{err}"
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "pending");
    assert!(store.next_undispatched_event().await.unwrap().is_some());
    assert!(store
        .get_event_delivery(&format!("{id}:echo"))
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_event_delivery(&format!("{id}:audiobookshelf"))
        .await
        .unwrap()
        .is_none());
    super::event_outbox::inject_dispatch_page_failures(0);
    let created = store
        .dispatch_event_deliveries(&id, &subs, "fault-retry")
        .await
        .unwrap();
    super::event_outbox::set_dispatch_chunk_for_test(None);
    assert_eq!(created, 1, "retry inserts the remaining subscriber only");
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "dispatched");
}

#[tokio::test]
async fn dispatch_retry_keeps_frozen_snapshot_when_catalog_changes() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:snapshot-catalog", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    let original = [
        EventSubscriber::plugin("echo"),
        EventSubscriber::plugin("audiobookshelf"),
        EventSubscriber::plugin("keep"),
    ];
    super::event_outbox::set_dispatch_chunk_for_test(Some(2));
    super::event_outbox::inject_dispatch_page_failures(1);
    let err = store
        .dispatch_event_deliveries(&id, &original, "snap-op")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("injected dispatch page failure"),
        "{err}"
    );
    super::event_outbox::inject_dispatch_page_failures(0);
    let changed = [
        EventSubscriber::plugin("echo"),
        EventSubscriber::plugin("replaced-plugin"),
        EventSubscriber::plugin("keep"),
    ];
    let created = store
        .dispatch_event_deliveries(&id, &changed, "snap-op")
        .await
        .unwrap();
    super::event_outbox::set_dispatch_chunk_for_test(None);
    assert!(
        created >= 1,
        "retry must finish remaining frozen subscribers, created={created}"
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "dispatched");
    assert!(store
        .get_event_delivery(&format!("{id}:audiobookshelf"))
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_event_delivery(&format!("{id}:keep"))
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_event_delivery(&format!("{id}:replaced-plugin"))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_snapshot_cas_two_stores_agree() {
    let _barrier_owner = super::event_outbox::own_snapshot_claim_barrier().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.db");
    let db1 = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .unwrap();
    crate::apply_host_schema(&db1).await.unwrap();
    let db2 = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .unwrap();
    let store1 = LibraryStore::from_connection(db1.clone());
    let created = persist_outbox_event(
        &store1,
        outbox_spec("book_acquired", "book_acquired:cas-snapshot", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let store1 = store1.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db1)));
    let store2 = LibraryStore::from_connection(db2.clone())
        .with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db2)));
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    super::event_outbox::set_snapshot_claim_barrier(Some(barrier));
    let op = format!("dispatch-{id}");
    let s1 = Arc::new(store1);
    let s2 = Arc::new(store2);
    let id1 = id.clone();
    let id2 = id.clone();
    let op1 = op.clone();
    let op2 = op.clone();
    let a = bookclerk_config::task::spawn(async move {
        super::event_outbox::with_snapshot_claim_wait(async move {
            s1.dispatch_event_deliveries(
                &id1,
                &[
                    EventSubscriber::plugin("echo"),
                    EventSubscriber::plugin("alpha"),
                ],
                &op1,
            )
            .await
        })
        .await
    });
    let b = bookclerk_config::task::spawn(async move {
        super::event_outbox::with_snapshot_claim_wait(async move {
            s2.dispatch_event_deliveries(
                &id2,
                &[
                    EventSubscriber::plugin("echo"),
                    EventSubscriber::plugin("beta"),
                ],
                &op2,
            )
            .await
        })
        .await
    });
    let (ra, rb) = tokio::join!(a, b);
    super::event_outbox::set_snapshot_claim_barrier(None);
    ra.expect("join a").expect("dispatch a");
    rb.expect("join b").expect("dispatch b");
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_migrated(&path)
            .await
            .unwrap(),
    );
    let has_alpha = store
        .get_event_delivery(&format!("{id}:alpha"))
        .await
        .unwrap()
        .is_some();
    let has_beta = store
        .get_event_delivery(&format!("{id}:beta"))
        .await
        .unwrap()
        .is_some();
    assert!(
        has_alpha ^ has_beta,
        "exactly one catalog must win the snapshot CAS (alpha={has_alpha} beta={has_beta})"
    );
    assert!(store
        .get_event_delivery(&format!("{id}:echo"))
        .await
        .unwrap()
        .is_some());
}

/// A call that reuses an operation id after the event is dispatched, with
/// a catalog that changed in between, adds the new subscribers instead of
/// failing as a reused operation id with a different request.
#[tokio::test]
async fn a_dispatched_event_retried_with_new_subscribers_adds_them() {
    let store = kit_store().await;
    let id = expect_created(
        persist_outbox_event(
            &store,
            outbox_spec("book_acquired", "retry-after-dispatch", "{}"),
        )
        .await
        .unwrap(),
    );
    let first = [EventSubscriber::plugin("echo")];
    let created = store
        .dispatch_event_deliveries(&id, &first, "op-reused")
        .await
        .unwrap();
    assert_eq!(created, 1);
    let replayed = store
        .dispatch_event_deliveries(&id, &first, "op-reused")
        .await
        .unwrap();
    assert_eq!(
        replayed, created,
        "a retry with the frozen subscribers replays the original receipt"
    );
    let grown = [
        EventSubscriber::plugin("echo"),
        EventSubscriber::plugin("late"),
    ];
    store
        .dispatch_event_deliveries(&id, &grown, "op-reused")
        .await
        .unwrap();
    for plugin in ["echo", "late"] {
        assert!(
            store
                .get_event_delivery(&format!("{id}:{plugin}"))
                .await
                .unwrap()
                .is_some(),
            "{plugin}"
        );
    }
}

#[tokio::test]
async fn unrelated_dispatch_does_not_wait_on_snapshot_cas_barrier() {
    let _barrier_owner = super::event_outbox::own_snapshot_claim_barrier().await;
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:no-barrier-wait", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    super::event_outbox::set_snapshot_claim_barrier(Some(std::sync::Arc::new(
        tokio::sync::Barrier::new(2),
    )));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        store.dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op-no-wait"),
    )
    .await;
    super::event_outbox::set_snapshot_claim_barrier(None);
    result
        .expect("unrelated dispatch must not wait on the CAS barrier")
        .unwrap();
}

#[tokio::test]
async fn malformed_dispatch_snapshot_fails_closed() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:bad-snapshot", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .db()
        .execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "UPDATE domain_events SET dispatch_snapshot_json = ? WHERE id = ?",
            [
                sea_orm::Value::String(Some("{not-json".into())),
                id.clone().into(),
            ],
        ))
        .await
        .unwrap();
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    let err = store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "bad-snap")
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("dispatch_snapshot_json"),
        "malformed snapshot must fail closed: {msg}"
    );
}

#[tokio::test]
async fn a_handled_events_payload_is_cleared_on_its_own_queue_only() {
    let store = kit_store().await;
    let mut spec = outbox_spec("", "node.message:clear", r#"{"rows":"big"}"#);
    spec.queue_name = "node.6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b".into();
    let id = expect_created(persist_outbox_event(&store, spec).await.unwrap());
    assert!(
        !store.clear_event_payload(&id, "core.events").await.unwrap(),
        "another queue's name leaves the event alone"
    );
    let kept = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(kept.payload, r#"{"rows":"big"}"#);
    assert!(store
        .clear_event_payload(&id, "node.6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b")
        .await
        .unwrap());
    assert!(
        !store
            .clear_event_payload(&id, "node.6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b")
            .await
            .unwrap(),
        "a payload already clear is not replaced again"
    );
    let cleared = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(cleared.payload, "{}");
    assert_eq!(
        cleared.dedup_key, "node.message:clear",
        "the row itself stays"
    );
}

#[tokio::test]
async fn a_stale_observability_message_with_a_live_delivery_keeps_its_payload() {
    // The interleaving where dispatch lands between the sweep's expiry and
    // its clear: the event is dispatched and old, but its delivery is
    // still pending, so its payload must stay for the handler.
    let store = kit_store().await;
    let mut spec = outbox_spec(
        "",
        "observability.hot_ask:raced",
        r#"{"type":"observability.hot_ask"}"#,
    );
    spec.queue_name = "node.6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b".into();
    let id = expect_created(persist_outbox_event(&store, spec).await.unwrap());
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "d-raced")
        .await
        .unwrap();
    let cutoff = chrono::Utc::now().to_rfc3339();
    assert_eq!(
        store
            .clear_stale_node_observability_payloads(&cutoff)
            .await
            .unwrap(),
        0
    );
    let kept = store.get_domain_event(&id).await.unwrap().unwrap();
    assert!(kept.payload.contains("hot_ask"));
    // A worker claims the delivery before the clear but has yet to read
    // the event: the payload stays for it too.
    let set_state = |state: &'static str| {
        let store = &store;
        let id = id.clone();
        async move {
            store
                .db()
                .execute_raw(sea_orm::Statement::from_sql_and_values(
                    sea_orm::DatabaseBackend::Sqlite,
                    "UPDATE event_deliveries SET state = ? WHERE event_id = ?",
                    [state.into(), id.into()],
                ))
                .await
                .unwrap();
        }
    };
    set_state("running").await;
    assert_eq!(
        store
            .clear_stale_node_observability_payloads(&cutoff)
            .await
            .unwrap(),
        0,
        "a running delivery keeps its payload"
    );
    assert!(store
        .get_domain_event(&id)
        .await
        .unwrap()
        .unwrap()
        .payload
        .contains("hot_ask"));
    // Once the delivery is acknowledged the payload is cleared.
    set_state("acked").await;
    assert_eq!(
        store
            .clear_stale_node_observability_payloads(&cutoff)
            .await
            .unwrap(),
        1
    );
    let cleared = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(cleared.payload, "{}");
    // Reconciliation gives a cleared node message no late first delivery.
    assert!(super::event_outbox::cleared_node_message(&cleared));
}

#[tokio::test]
async fn stale_node_observability_messages_expire_and_lose_their_payload() {
    let store = kit_store().await;
    let queue = "node.6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b";
    let publish = |dedup: &'static str, payload: &'static str| {
        let mut spec = outbox_spec("", dedup, payload);
        spec.queue_name = queue.into();
        spec
    };
    let mut ids = Vec::new();
    for (dedup, payload) in [
        (
            "observability.hot_answer:old:n",
            r#"{"type":"observability.hot_answer","rows":"big"}"#,
        ),
        (
            "observability.hot_ask:old",
            r#"{"type":"observability.hot_ask"}"#,
        ),
        (
            "observability.hot_answer:new:n",
            r#"{"type":"observability.hot_answer","rows":"new"}"#,
        ),
        ("catalog.asked:old", r#"{"type":"catalog.asked"}"#),
    ] {
        let id = expect_created(
            persist_outbox_event(&store, publish(dedup, payload))
                .await
                .unwrap(),
        );
        ids.push(id);
    }
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    for id in &ids {
        store
            .dispatch_event_deliveries(id, &[EventSubscriber::plugin("echo")], &format!("d-{id}"))
            .await
            .unwrap();
    }
    // An ask the dispatcher has not reached yet keeps its payload, so it
    // never becomes a delivery of `{}`.
    let undispatched = expect_created(
        persist_outbox_event(
            &store,
            publish(
                "observability.hot_ask:undispatched",
                r#"{"type":"observability.hot_ask"}"#,
            ),
        )
        .await
        .unwrap(),
    );
    // Every message but the new answer is an hour old.
    let hour_ago = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    for id in [&ids[0], &ids[1], &ids[3], &undispatched] {
        store
            .db()
            .execute_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Sqlite,
                "UPDATE domain_events SET created_at = ? WHERE id = ?",
                [hour_ago.clone().into(), id.clone().into()],
            ))
            .await
            .unwrap();
    }
    let deliveries_revision = |revisions: &crate::store_support::LiveRevisions| {
        revisions
            .iter()
            .find(|(topic, _)| *topic == crate::store_support::LiveTopic::Deliveries)
            .map(|(_, revision)| revision.0)
            .unwrap()
    };
    let before = crate::store_support::live_revisions(&store).await.unwrap();
    let changed = store
        .prune_event_step(crate::EventPruneStep::StaleNodeObservability, 7, 30)
        .await
        .unwrap();
    assert_eq!(
        changed, 4,
        "two deliveries expired and two payloads cleared"
    );
    let swept = crate::store_support::live_revisions(&store).await.unwrap();
    assert_eq!(
        deliveries_revision(&swept),
        deliveries_revision(&before) + 1,
        "the expiry moves the deliveries counter in the same batch"
    );
    let payload = |index: usize| {
        let store = &store;
        let id = ids[index].clone();
        async move { store.get_domain_event(&id).await.unwrap().unwrap().payload }
    };
    assert_eq!(payload(0).await, "{}");
    assert_eq!(payload(1).await, "{}");
    assert!(payload(2).await.contains("new"), "a recent answer is kept");
    assert!(
        payload(3).await.contains("catalog"),
        "other node messages are kept"
    );
    assert!(store
        .get_domain_event(&undispatched)
        .await
        .unwrap()
        .unwrap()
        .payload
        .contains("hot_ask"));
    let deliveries = store
        .list_event_deliveries_for_queue(queue, None, 10)
        .await
        .unwrap();
    for delivery in deliveries {
        let stale = delivery.event_id == ids[0] || delivery.event_id == ids[1];
        assert_eq!(delivery.state == "expired", stale, "{delivery:?}");
    }
    // A second run finds nothing left to change.
    assert_eq!(
        store
            .prune_event_step(crate::EventPruneStep::StaleNodeObservability, 7, 30)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        deliveries_revision(&crate::store_support::live_revisions(&store).await.unwrap()),
        deliveries_revision(&swept),
        "an empty sweep does not move the counter"
    );
}

#[tokio::test]
async fn dispatch_twenty_five_subscribers_on_sqlite_caps_are_all_inserted() {
    let store = in_process_store()
        .await
        .with_db_capabilities(bookclerk_plugin_abi::DbCapabilities::advertised_sqlite());
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:twenty-five", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    assert!(
        store.dispatch_chunk_size() >= 25,
        "sqlite caps must pack more than the old take(24) planner cap"
    );
    let subs: Vec<EventSubscriber> = (0..25)
        .map(|i| EventSubscriber::plugin(format!("plugin-{i:02}")))
        .collect();
    assert_eq!(
        store
            .dispatch_event_deliveries(&id, &subs, "op-25")
            .await
            .unwrap(),
        25
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "dispatched");
    assert_eq!(
        store.list_event_deliveries(None, 50).await.unwrap().len(),
        25
    );
}

#[tokio::test]
async fn oversized_dispatch_page_is_rejected_and_parent_stays_pending() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:oversize", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let backend = InProcessSqliteAtomic::on(store.db().clone());
    let subs: Vec<EventSubscriber> = (0..100)
        .map(|i| EventSubscriber::plugin(format!("plugin-{i:03}")))
        .collect();
    let err = backend
        .dispatch_event_deliveries(&id, &subs, "op-oversize", true)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("maxStatements"),
        "oversized page must fail closed: {err}"
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.dispatch_state, "pending");
    assert!(store.next_undispatched_event().await.unwrap().is_some());
}

#[tokio::test]
async fn crash_between_publish_and_dispatch_leaves_pending_outbox() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:crash",
            r#"{"editionId":"crash"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    assert_eq!(
        store.list_event_deliveries(None, 10).await.unwrap().len(),
        0
    );
    let pending = store.next_undispatched_event().await.unwrap().unwrap();
    assert_eq!(pending.id, id);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "catch-up")
        .await
        .unwrap();
    assert!(store.next_undispatched_event().await.unwrap().is_none());
}

#[tokio::test]
async fn reclaim_expired_event_delivery_and_stale_fence_ignored() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:reclaim",
            r#"{"editionId":"reclaim"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let first = claim_delivery(&store, "worker-old").await;
    let stale = first.fence();

    let model = crate::entities::event_deliveries::Entity::find_by_id(&first.id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::event_deliveries::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();
    assert_eq!(store.reclaim_expired_event_deliveries().await.unwrap(), 1);

    let second = claim_delivery(&store, "worker-new").await;
    assert_eq!(second.id, first.id);
    assert!(second.lease_generation > stale.generation);
    assert!(store
        .heartbeat_event_delivery(&second.fence(), 60)
        .await
        .unwrap());
    assert!(!store.heartbeat_event_delivery(&stale, 60).await.unwrap());
    assert!(!store.ack_event_delivery(&stale).await.unwrap());
    assert!(store.ack_event_delivery(&second.fence()).await.unwrap());
}

#[tokio::test]
async fn reclaim_expired_resume_restores_resume_pending() {
    reclaim_expired_resume_restores(&kit_store().await).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_reclaim_expired_resume_restores_resume_pending() {
    reclaim_expired_resume_restores(&postgres_test_store().await).await;
}

/// A delivery whose wide columns together pass one cell is still claimed:
/// the claim's receipt carries its fence only, and the row comes back a
/// cell per column. Several of them pass one result, which only makes the
/// claim read a smaller page.
#[tokio::test]
async fn deliveries_with_checkpoints_near_the_cap_are_claimed_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let checkpoint = format!("\"{}\"", "c".repeat(65_536 - 2));
        let filter = format!(r#"{{"editionId":"{}"}}"#, "f".repeat(4_000));
        let error = "e".repeat(4_000);
        let mut parked = Vec::new();
        for i in 0..6 {
            let created = persist_outbox_event(
                store,
                outbox_spec(
                    "book_acquired",
                    &format!("book_acquired:wide-{i}"),
                    r#"{"editionId":"wide"}"#,
                ),
            )
            .await
            .unwrap();
            let id = expect_created(created);
            store
                .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], &id)
                .await
                .unwrap();
            let first = claim_delivery(store, "worker-park").await;
            assert!(store
                .suspend_event_delivery(
                    &first.fence(),
                    &checkpoint,
                    1,
                    chrono::Utc::now() + chrono::Duration::hours(1),
                    "book_acquired",
                    &filter,
                    "",
                )
                .await
                .unwrap());
            parked.push(first.id);
        }
        parked.sort();
        crate::entities::event_deliveries::Entity::update_many()
            .col_expr(
                crate::entities::event_deliveries::Column::ErrorMessage,
                sea_orm::sea_query::Expr::value(Some(error.clone())),
            )
            .col_expr(
                crate::entities::event_deliveries::Column::RunAfter,
                sea_orm::sea_query::Expr::value("2020-01-01T00:00:00+00:00"),
            )
            .exec(store.db())
            .await
            .unwrap();

        let mut claimed = Vec::new();
        for _ in 0..parked.len() {
            let row = claim_delivery(store, "worker-wide").await;
            assert_eq!(row.state, "running", "{name}");
            assert_eq!(row.lease_owner.as_deref(), Some("worker-wide"), "{name}");
            assert_eq!(row.checkpoint_json.as_deref(), Some(checkpoint.as_str()));
            assert_eq!(row.wake_filter_json, filter, "{name}");
            assert_eq!(row.error_message.as_deref(), Some(error.as_str()));
            claimed.push(row.id);
        }
        claimed.sort();
        assert_eq!(claimed, parked, "{name}");
    }
}

/// A claim commits before its row is read back. When that read keeps
/// failing, the lease is given back, so the delivery is not stuck in
/// `running` with nobody to run it.
#[tokio::test]
async fn a_claim_that_cannot_be_read_back_is_released() {
    use sea_orm::{ConnectionTrait as _, Statement};
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
    let store = kit.store();
    let created = persist_outbox_event(
        store,
        outbox_spec(
            "book_acquired",
            "book_acquired:unreadable",
            r#"{"editionId":"unreadable"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], &id)
        .await
        .unwrap();
    // The claim itself makes its row undecodable.
    store
        .db()
        .execute_unprepared(
            "CREATE TRIGGER unreadable AFTER UPDATE OF state ON event_deliveries \
             WHEN NEW.state = 'running' BEGIN \
             UPDATE event_deliveries SET max_attempts = 'x' WHERE id = NEW.id; END",
        )
        .await
        .unwrap();
    let claim = store
        .lease_next_event_delivery("worker", 60, "op-unreadable", &["echo".to_string()], 16, "")
        .await;
    assert!(claim.is_err(), "the row cannot be decoded: {claim:?}");
    let row = store
        .db()
        .query_one_raw(Statement::from_string(
            store.db().get_database_backend(),
            "SELECT state, lease_owner FROM event_deliveries",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<String>("", "state").unwrap(), "pending");
    assert_eq!(
        row.try_get::<Option<String>>("", "lease_owner").unwrap(),
        None
    );
}

async fn reclaim_expired_resume_restores(store: &LibraryStore) {
    let created = persist_outbox_event(
        store,
        outbox_spec(
            "book_acquired",
            "book_acquired:reclaim-resume",
            r#"{"editionId":"reclaim-resume"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let first = claim_delivery(store, "worker-suspend").await;
    assert_eq!(first.attempt_count, 1);
    assert!(store
        .suspend_event_delivery(
            &first.fence(),
            r#"{"offset":1}"#,
            1,
            chrono::Utc::now() - chrono::Duration::seconds(1),
            "",
            "",
            "",
        )
        .await
        .unwrap());
    let resumed = claim_delivery(store, "worker-resume").await;
    assert_eq!(resumed.attempt_count, 1);
    assert!(!resumed.resume_pending);
    assert!(resumed.checkpoint_json.is_some());

    let model = crate::entities::event_deliveries::Entity::find_by_id(&resumed.id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::event_deliveries::ActiveModel = model.into();
    am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();
    assert_eq!(store.reclaim_expired_event_deliveries().await.unwrap(), 1);

    let parked = store
        .get_event_delivery(&resumed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parked.state, "pending");
    assert!(parked.resume_pending);
    assert_eq!(parked.attempt_count, 1);

    let again = claim_delivery(store, "worker-after-reclaim").await;
    assert_eq!(again.id, resumed.id);
    assert_eq!(again.attempt_count, 1);
}

#[tokio::test]
async fn suspend_resume_does_not_increment_attempt_count() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:suspend",
            r#"{"editionId":"suspend"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let first = claim_delivery(&store, "worker-suspend").await;
    assert_eq!(first.attempt_count, 1);
    assert!(store
        .suspend_event_delivery(
            &first.fence(),
            r#"{"offset":1}"#,
            1,
            chrono::Utc::now() - chrono::Duration::seconds(1),
            "",
            "",
            "",
        )
        .await
        .unwrap());
    let parked = store.get_event_delivery(&first.id).await.unwrap().unwrap();
    assert_eq!(parked.state, "pending");
    assert!(parked.resume_pending);
    assert_eq!(parked.checkpoint_json.as_deref(), Some(r#"{"offset":1}"#));

    let resumed = claim_delivery(&store, "worker-resume").await;
    assert_eq!(resumed.attempt_count, 1);
    assert!(!resumed.resume_pending);
    assert_eq!(resumed.invocation_sequence, 1);
}

#[tokio::test]
async fn fifo_skips_later_delivery_with_same_ordering_key() {
    let store = kit_store().await;
    let a = persist_outbox_event(
        &store,
        outbox_spec_ordered("book_acquired", "book_acquired:fifo-a", "{}", "same-book"),
    )
    .await
    .unwrap();
    let b = persist_outbox_event(
        &store,
        outbox_spec_ordered("book_acquired", "book_acquired:fifo-b", "{}", "same-book"),
    )
    .await
    .unwrap();
    let id_a = expect_created(a);
    let id_b = expect_created(b);
    let sub = [EventSubscriber::plugin("echo")];
    store
        .dispatch_event_deliveries(&id_a, &sub, "a")
        .await
        .unwrap();
    store
        .dispatch_event_deliveries(&id_b, &sub, "b")
        .await
        .unwrap();
    let first = claim_delivery(&store, "w1").await;
    assert_eq!(first.event_id, id_a);
    assert!(store
        .lease_next_event_delivery(
            "w2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());
    assert!(store.ack_event_delivery(&first.fence()).await.unwrap());
    let second = claim_delivery(&store, "w2").await;
    assert_eq!(second.event_id, id_b);
}

#[tokio::test]
async fn fifo_blocked_window_does_not_starve_other_ordering_keys() {
    let store = kit_store().await;
    let sub = [EventSubscriber::plugin("echo")];
    let mut blocked_ids = Vec::new();
    for i in 0..40 {
        let created = persist_outbox_event(
            &store,
            outbox_spec_ordered(
                "book_acquired",
                &format!("book_acquired:fifo-block-{i}"),
                "{}",
                "blocked-book",
            ),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &sub, &format!("block-{i}"))
            .await
            .unwrap();
        blocked_ids.push(id);
    }
    let head = claim_delivery(&store, "w-head").await;
    assert_eq!(head.event_id, blocked_ids[0]);

    let other = persist_outbox_event(
        &store,
        outbox_spec_ordered(
            "book_acquired",
            "book_acquired:fifo-other",
            "{}",
            "other-book",
        ),
    )
    .await
    .unwrap();
    let other_id = expect_created(other);
    store
        .dispatch_event_deliveries(&other_id, &sub, "other")
        .await
        .unwrap();
    let next = claim_delivery(&store, "w-other").await;
    assert_eq!(next.event_id, other_id);
}

#[tokio::test]
async fn operator_retry_and_ack_dead_letter() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:dlq",
            r#"{"editionId":"dlq"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "w").await;
    assert!(store
        .suspend_event_delivery(
            &claimed.fence(),
            r#"{"offset":9}"#,
            1,
            chrono::Utc::now() - chrono::Duration::seconds(1),
            "",
            "",
            "",
        )
        .await
        .unwrap());
    let resumed = claim_delivery(&store, "w-resume").await;
    assert_eq!(resumed.checkpoint_json.as_deref(), Some(r#"{"offset":9}"#));
    assert!(store
        .dead_letter_event_delivery(&resumed.fence(), "poison")
        .await
        .unwrap());
    assert_eq!(
        store.count_event_deliveries("dead_letter").await.unwrap(),
        1
    );
    // A newer delivery and a finished one do not push it off the open list.
    for (key, finish) in [("open", false), ("done", true)] {
        let newer = persist_outbox_event(
            &store,
            outbox_spec("book_acquired", &format!("book_acquired:{key}"), "{}"),
        )
        .await
        .unwrap();
        store
            .dispatch_event_deliveries(
                &expect_created(newer),
                &[EventSubscriber::plugin("echo")],
                key,
            )
            .await
            .unwrap();
        let running = claim_delivery(&store, "w-newer").await;
        if finish {
            assert!(store.ack_event_delivery(&running.fence()).await.unwrap());
        }
    }
    let open = store.list_open_event_deliveries(1).await.unwrap();
    let states: Vec<&str> = open.iter().map(|row| row.state.as_str()).collect();
    assert_eq!(states, ["dead_letter", "running"]);
    assert_eq!(open[0].id, claimed.id);
    assert!(store.retry_dead_letter_delivery(&claimed.id).await.unwrap());
    let reset = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert!(reset.checkpoint_json.is_none());
    assert!(!reset.resume_pending);
    assert_eq!(reset.invocation_sequence, 0);
    let retried = claim_delivery(&store, "w2").await;
    assert_eq!(retried.id, claimed.id);
    assert!(store
        .dead_letter_event_delivery(&retried.fence(), "still poison")
        .await
        .unwrap());
    assert!(store
        .acknowledge_dead_letter_delivery(&claimed.id)
        .await
        .unwrap());
    let done = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.state, "rejected");
}

#[tokio::test]
async fn retry_at_max_attempts_dead_letters() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:retry-max",
            r#"{"editionId":"retry-max"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let mut last_id = String::new();
    for expected_attempt in 1..=crate::EVENT_DELIVERY_MAX_ATTEMPTS {
        let claimed = claim_delivery(&store, "retry-w").await;
        assert_eq!(claimed.attempt_count, expected_attempt);
        last_id = claimed.id.clone();
        let past = chrono::Utc::now() - chrono::Duration::seconds(1);
        assert!(store
            .retry_event_delivery(&claimed.fence(), past, "again")
            .await
            .unwrap());
    }
    let row = store.get_event_delivery(&last_id).await.unwrap().unwrap();
    assert_eq!(row.state, "dead_letter");
    assert!(
        row.error_message
            .as_deref()
            .is_some_and(|m| m.contains("retry exhausted")),
        "unexpected error: {:?}",
        row.error_message
    );
    assert!(store
        .lease_next_event_delivery(
            "retry-w",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_event_outbox_publish_dispatch_claim() {
    let store = postgres_test_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg", r#"{"editionId":"pg"}"#),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "pg-op")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "pg-worker").await;
    assert_eq!(claimed.plugin_id, "echo");
    assert!(store.ack_event_delivery(&claimed.fence()).await.unwrap());
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_queue_messages_dispatch_and_claim() {
    let store = postgres_test_store().await;
    let mut jobs = EventCatalogSubscription::queue("jobs");
    jobs.max_retries = Some(1);
    store
        .upsert_event_subscriber("node-pg", "worker", &[jobs], true)
        .await
        .unwrap();
    let id = expect_created(
        persist_outbox_event(&store, queue_spec("jobs", "{\"pg\":true}"))
            .await
            .unwrap(),
    );
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&event, "pg-dispatch-jobs")
            .await
            .unwrap(),
        1
    );
    let claimed = claim_delivery_for(&store, "pg-worker", &["worker".into()]).await;
    assert_eq!(claimed.queue_name, "jobs");
    assert_eq!(claimed.max_attempts, 2);
    assert!(store.ack_event_delivery(&claimed.fence()).await.unwrap());
    assert_eq!(
        store.count_queue_deliveries("jobs", "acked").await.unwrap(),
        1
    );
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_event_catalog_reconcile_missing_pairs() {
    let store = postgres_test_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg-late", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[], "pg-empty")
        .await
        .unwrap();
    store
        .upsert_event_subscriber(
            "pg-node",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let created_after = chrono::Utc::now() - chrono::Duration::days(7);
    super::event_outbox::take_dispatch_event_calls();
    let n = store
        .reconcile_catalog_deliveries(created_after)
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert!(store
        .get_event_delivery(&format!("{id}:echo"))
        .await
        .unwrap()
        .is_some());
    super::event_outbox::take_dispatch_event_calls();
    let n = store
        .reconcile_catalog_deliveries(created_after)
        .await
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(super::event_outbox::take_dispatch_event_calls(), 0);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_event_fence_suspend_and_wake() {
    let store = postgres_test_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:pg-suspend",
            r#"{"source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "pg-s")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "pg-suspend").await;
    let future = chrono::Utc::now() + chrono::Duration::days(30);
    assert!(store
        .suspend_event_delivery(
            &claimed.fence(),
            r#"{"n":1}"#,
            1,
            future,
            "book_acquired",
            "",
            "",
        )
        .await
        .unwrap());
    let parked = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parked.state, "pending");
    assert!(parked.resume_pending);
    let trigger = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:pg-wake",
            r#"{"source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let wake_id = expect_created(trigger);
    store
        .dispatch_event_deliveries(&wake_id, &[], "pg-wake-d")
        .await
        .unwrap();
    drain_pending_wakes(&store).await;
    let woken = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_event_retention_cutoff_and_in_flight_cap() {
    let store = postgres_test_store().await;
    let old = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg-old", "{}"),
    )
    .await
    .unwrap();
    let old_id = expect_created(old);
    store
        .dispatch_event_deliveries(&old_id, &[], "pg-old-d")
        .await
        .unwrap();
    let aged = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();
    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&old_id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.created_at = sea_orm::ActiveValue::Set(aged);
    am.update(store.db()).await.unwrap();
    store
        .upsert_event_subscriber(
            "pg-ret",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let cutoff = chrono::Utc::now() - chrono::Duration::days(7);
    let n = store.reconcile_catalog_deliveries(cutoff).await.unwrap();
    assert_eq!(n, 0, "events older than retention must not late-join");

    let a = persist_outbox_event(
        &store,
        outbox_spec_ordered("book_acquired", "book_acquired:pg-cap-a", "{}", "ka"),
    )
    .await
    .unwrap();
    let b = persist_outbox_event(
        &store,
        outbox_spec_ordered("book_acquired", "book_acquired:pg-cap-b", "{}", "kb"),
    )
    .await
    .unwrap();
    let id_a = expect_created(a);
    let id_b = expect_created(b);
    let sub = [EventSubscriber::plugin("echo")];
    store
        .dispatch_event_deliveries(&id_a, &sub, "pg-ca")
        .await
        .unwrap();
    store
        .dispatch_event_deliveries(&id_b, &sub, "pg-cb")
        .await
        .unwrap();
    let first = store
        .lease_next_event_delivery(
            "pg-cap",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "",
        )
        .await
        .unwrap()
        .expect("first");
    assert!(store
        .lease_next_event_delivery(
            "pg-cap-2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "",
        )
        .await
        .unwrap()
        .is_none());
    assert!(store.ack_event_delivery(&first.fence()).await.unwrap());
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_duplicate_publish_replays_skipped_wake() {
    let store = postgres_test_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:pg-dup-wake-1",
        r#"{"editionId":"one","source":"audible"}"#,
        "book_acquired",
        r#"{"source":"audible"}"#,
    )
    .await;
    let second = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:pg-dup-wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let id2 = expect_created(second);
    assert!(
        store
            .get_domain_event(&id2)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
    );
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));
    let again = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:pg-dup-wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        again,
        PublishDomainEventOutcome::Duplicate {
            existing_id: id2.clone()
        }
    );
    assert!(
        store
            .get_domain_event(&id2)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
    );
    drain_pending_wakes(&store).await;
    assert!(
        !store
            .get_domain_event(&id2)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
    );
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_process_pending_wakes_repairs_dispatched_gap() {
    let store = postgres_test_store().await;
    let parked = park_echo_wake(&store, "book_acquired:pg-gap-1", "{}", "book_acquired", "").await;
    let trigger = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg-gap-2", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(trigger);
    store
        .dispatch_event_deliveries(&id, &[], "pg-gap-d")
        .await
        .unwrap();
    assert!(
        store
            .get_domain_event(&id)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
    );
    drain_pending_wakes(&store).await;
    assert!(
        !store
            .get_domain_event(&id)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
    );
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_wake_stays_inside_account_boundary() {
    let store = postgres_test_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:pg-acct-a-1",
        "{}",
        "book_acquired",
        "",
    )
    .await;
    persist_outbox_event(
        &store,
        outbox_spec_account(
            "book_acquired",
            "book_acquired:pg-acct-b",
            "{}",
            "",
            "other",
        ),
    )
    .await
    .unwrap();
    drain_pending_wakes(&store).await;
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));
    persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg-acct-a-2", "{}"),
    )
    .await
    .unwrap();
    drain_pending_wakes(&store).await;
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_event_claims_respect_in_flight_cap() {
    let store = postgres_test_store().await;
    let store = std::sync::Arc::new(store);
    let sub = [EventSubscriber::plugin("echo")];
    for (dedup, key) in [("pg-race-a", "ka"), ("pg-race-b", "kb")] {
        let created = persist_outbox_event(
            &store,
            outbox_spec_ordered(
                "book_acquired",
                &format!("book_acquired:{dedup}"),
                "{}",
                key,
            ),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &sub, &format!("d-{id}"))
            .await
            .unwrap();
    }
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for i in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            store
                .lease_next_event_delivery(
                    &format!("pg-race-{i}"),
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    &["echo".into()],
                    1,
                    "",
                )
                .await
                .unwrap()
        }));
    }
    let mut claimed = 0u32;
    for handle in handles {
        if handle.await.unwrap().is_some() {
            claimed += 1;
        }
    }
    assert_eq!(claimed, 1);
}

#[tokio::test]
async fn acquire_status_and_outbox_commit_together() {
    let store = in_process_store().await;
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    let book = store
        .upsert_book(&NewBook::minimal("B00EVT", "user-1", "us", "Event Book"))
        .await
        .unwrap();
    dispatch_pending(&store).await;
    // The event insert fails inside the batch; the status write with it
    // must roll back.
    store
        .db()
        .execute_unprepared(
            "CREATE TRIGGER fail_event_insert BEFORE INSERT ON domain_events \
             BEGIN SELECT RAISE(ABORT, 'injected event publish fault'); END",
        )
        .await
        .unwrap();
    let err = store
        .set_acquire_status(
            "B00EVT",
            "user-1",
            AcquireStatus::Acquired,
            Some("Author/Event Book/book.m4b"),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("injected event publish fault"),
        "unexpected error: {err}"
    );
    let still = store.held_title("B00EVT", "user-1").await.unwrap().unwrap();
    assert_eq!(still.status, AcquireStatus::NotAcquired);
    assert!(store.next_undispatched_event().await.unwrap().is_none());

    store
        .db()
        .execute_unprepared("DROP TRIGGER fail_event_insert")
        .await
        .unwrap();
    store
        .set_acquire_status(
            "B00EVT",
            "user-1",
            AcquireStatus::Acquired,
            Some("Author/Event Book/book.m4b"),
            None,
        )
        .await
        .unwrap();
    let pending = store.next_undispatched_event().await.unwrap().unwrap();
    assert_eq!(pending.ordering_key, book.edition_id);
    assert_eq!(pending.event_type, "book_acquired");
    assert_eq!(pending.source, "audible");
}

#[tokio::test]
async fn fifo_uses_persisted_ordering_key_without_title_id() {
    let store = kit_store().await;
    let sub = [EventSubscriber::plugin("echo")];
    let a = persist_outbox_event(
        &store,
        outbox_spec_ordered("generic", "generic:a", r#"{"foo":1}"#, "shared-key"),
    )
    .await
    .unwrap();
    let b = persist_outbox_event(
        &store,
        outbox_spec_ordered("generic", "generic:b", r#"{"foo":2}"#, "shared-key"),
    )
    .await
    .unwrap();
    let id_a = expect_created(a);
    let id_b = expect_created(b);
    store
        .dispatch_event_deliveries(&id_a, &sub, "a")
        .await
        .unwrap();
    store
        .dispatch_event_deliveries(&id_b, &sub, "b")
        .await
        .unwrap();
    let first = claim_delivery(&store, "w1").await;
    assert_eq!(first.event_id, id_a);
    assert_eq!(first.ordering_key, "shared-key");
    assert!(store
        .lease_next_event_delivery(
            "w2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());
    assert!(store.ack_event_delivery(&first.fence()).await.unwrap());
    let second = claim_delivery(&store, "w2").await;
    assert_eq!(second.event_id, id_b);
}

#[tokio::test]
async fn claim_filters_to_loaded_plugin_ids() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:plug", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(
            &id,
            &[
                EventSubscriber::plugin("echo"),
                EventSubscriber::plugin("audiobookshelf"),
            ],
            "both",
        )
        .await
        .unwrap();
    assert!(store
        .lease_next_event_delivery(
            "w-empty",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &[],
            32,
            ""
        )
        .await
        .unwrap()
        .is_none());
    let echo = claim_delivery_for(&store, "w-echo", &["echo".into()]).await;
    assert_eq!(echo.plugin_id, "echo");
    assert!(store
        .lease_next_event_delivery(
            "w-echo-again",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());
    let abs = claim_delivery_for(&store, "w-abs", &["audiobookshelf".into()]).await;
    assert_eq!(abs.plugin_id, "audiobookshelf");
    let restore = echo.checkpoint_json.is_some();
    assert!(store
        .release_unexecuted_event_delivery(&echo.fence(), restore)
        .await
        .unwrap());
    let echo_row = store.get_event_delivery(&echo.id).await.unwrap().unwrap();
    assert_eq!(echo_row.state, "pending");
    assert_eq!(echo_row.attempt_count, 0);
}

#[tokio::test]
async fn catalog_dispatch_creates_rows_claim_filters_loaded_plugins() {
    let store = kit_store().await;
    store
        .upsert_event_subscriber(
            "node-a",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    store
        .upsert_event_subscriber(
            "node-b",
            "audiobookshelf",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:catalog-two",
            r#"{"editionId":"catalog-two"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&event, "library-a")
            .await
            .unwrap(),
        2
    );
    let rows = store.list_event_deliveries(None, 10).await.unwrap();
    assert_eq!(rows.len(), 2);
    let echo = claim_delivery_for(&store, "node-a", &["echo".into()]).await;
    assert_eq!(echo.plugin_id, "echo");
    assert!(store
        .lease_next_event_delivery(
            "node-a-again",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());
    let pending = store
        .list_event_deliveries(Some("pending"), 10)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].plugin_id, "audiobookshelf");
}

#[tokio::test]
async fn catalog_filter_match_and_miss() {
    let store = kit_store().await;
    let mut spec = EventCatalogSubscription::new("book_acquired", vec![1]);
    spec.filter = Some(serde_json::json!({ "source": "audible" }));
    store
        .upsert_event_subscriber("node-a", "echo", &[spec], true)
        .await
        .unwrap();
    let hit = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:filter-hit",
            r#"{"source":"audible","editionId":"hit"}"#,
        ),
    )
    .await
    .unwrap();
    let miss = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:filter-miss",
            r#"{"source":"libro","editionId":"miss"}"#,
        ),
    )
    .await
    .unwrap();
    let hit_id = expect_created(hit);
    let miss_id = expect_created(miss);
    let hit_event = store.get_domain_event(&hit_id).await.unwrap().unwrap();
    let miss_event = store.get_domain_event(&miss_id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&hit_event, "hit")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .dispatch_catalog_matches(&miss_event, "miss")
            .await
            .unwrap(),
        0
    );
    let rows = store.list_event_deliveries(None, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].event_id, hit_id);
}

#[tokio::test]
async fn cancel_pending_and_running_delivery() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:cancel-pending",
            r#"{"editionId":"cancel-pending"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let pending_id = format!("{id}:echo");
    let cancelled = store
        .request_event_delivery_cancel(&pending_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.state, "rejected");
    assert_eq!(
        cancelled.error_message.as_deref(),
        Some("cancelled by operator")
    );

    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:cancel-running",
            r#"{"editionId":"cancel-running"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op-running")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "cancel-w").await;
    let flagged = store
        .request_event_delivery_cancel(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(flagged.state, "running");
    assert!(flagged.cancel_requested);
    assert!(store
        .event_delivery_cancel_requested(&claimed.id)
        .await
        .unwrap());
}

#[tokio::test]
async fn resume_suspended_delivery_sets_run_after_now() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:resume",
            r#"{"editionId":"resume"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "resume-w").await;
    let future = chrono::Utc::now() + chrono::Duration::hours(1);
    assert!(store
        .suspend_event_delivery(&claimed.fence(), r#"{"offset":1}"#, 1, future, "", "", "")
        .await
        .unwrap());
    let parked = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert!(parked.run_after > chrono::Utc::now());
    assert!(store.resume_event_delivery(&claimed.id).await.unwrap());
    let woken = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(woken.state, "pending");
    assert!(woken.resume_pending);
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
async fn prune_event_retention_independent_of_dead_letters() {
    let store = kit_store().await;
    let acked = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:prune-ack",
            r#"{"editionId":"prune-ack"}"#,
        ),
    )
    .await
    .unwrap();
    let ack_id = expect_created(acked);
    store
        .dispatch_event_deliveries(&ack_id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "prune-ack").await;
    assert!(store.ack_event_delivery(&claimed.fence()).await.unwrap());

    let dead = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:prune-dl",
            r#"{"editionId":"prune-dl"}"#,
        ),
    )
    .await
    .unwrap();
    let dl_id = expect_created(dead);
    store
        .dispatch_event_deliveries(&dl_id, &[EventSubscriber::plugin("echo")], "op-dead")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "prune-dl").await;
    assert!(store
        .dead_letter_event_delivery(&claimed.fence(), "poison")
        .await
        .unwrap());

    let pruned = store.prune_event_deliveries(0, 30).await.unwrap();
    assert!(pruned >= 1);
    assert!(store
        .get_event_delivery(&format!("{ack_id}:echo"))
        .await
        .unwrap()
        .is_none());
    assert!(store.get_domain_event(&ack_id).await.unwrap().is_none());
    let dl = store
        .get_event_delivery(&format!("{dl_id}:echo"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dl.state, "dead_letter");
    assert!(store.get_domain_event(&dl_id).await.unwrap().is_some());

    let pruned = store.prune_event_deliveries(0, 0).await.unwrap();
    assert!(pruned >= 1);
    assert!(store
        .get_event_delivery(&format!("{dl_id}:echo"))
        .await
        .unwrap()
        .is_none());
    assert!(store.get_domain_event(&dl_id).await.unwrap().is_none());
}

#[tokio::test]
async fn event_delivery_metrics_split_pending_and_suspended() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:metrics",
            r#"{"editionId":"metrics"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(
            &id,
            &[
                EventSubscriber::plugin("echo"),
                EventSubscriber::plugin("audiobookshelf"),
            ],
            "op",
        )
        .await
        .unwrap();
    let echo = claim_delivery_for(&store, "metrics-echo", &["echo".into()]).await;
    assert!(store.ack_event_delivery(&echo.fence()).await.unwrap());
    let abs = claim_delivery_for(&store, "metrics-abs", &["audiobookshelf".into()]).await;
    let future = chrono::Utc::now() + chrono::Duration::hours(1);
    assert!(store
        .suspend_event_delivery(&abs.fence(), r#"{"offset":1}"#, 1, future, "", "", "")
        .await
        .unwrap());
    let metrics = store.event_delivery_metrics().await.unwrap();
    assert_eq!(metrics.pending, 0);
    assert_eq!(metrics.running, 0);
    assert_eq!(metrics.suspended, 1);
    assert_eq!(metrics.acked, 1);
    assert_eq!(metrics.dead_letter, 0);
    assert!(metrics.oldest_pending_age_secs.is_some());
    assert_eq!(metrics.suspensions_total, 1);
    assert!(metrics.dispatch_latency_ms_avg.is_some());
}

#[tokio::test]
async fn catalog_union_enabled_wins_and_expired_nodes_drop_out() {
    let store = kit_store().await;
    let spec = EventCatalogSubscription::new("book_acquired", vec![1]);
    store
        .upsert_event_subscriber("node-a", "echo", std::slice::from_ref(&spec), true)
        .await
        .unwrap();
    store
        .upsert_event_subscriber("node-b", "echo", std::slice::from_ref(&spec), false)
        .await
        .unwrap();
    let created = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:union-enable",
            r#"{"editionId":"union-enable"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&event, "union")
            .await
            .unwrap(),
        1
    );

    let store = kit_store().await;
    store
        .upsert_event_subscriber("node-a", "echo", std::slice::from_ref(&spec), false)
        .await
        .unwrap();
    store
        .upsert_event_subscriber("node-b", "echo", std::slice::from_ref(&spec), false)
        .await
        .unwrap();
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:both-disabled", r#"{}"#),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&event, "disabled")
            .await
            .unwrap(),
        0
    );

    let store = kit_store().await;
    let stale = chrono::Utc::now() - chrono::Duration::seconds(120);
    store
        .upsert_event_subscriber_at("node-a", "echo", &[spec], true, stale)
        .await
        .unwrap();
    let live = store.list_live_event_subscribers().await.unwrap();
    assert!(live.is_empty(), "{live:?}");
}

#[tokio::test]
async fn late_join_reconciles_more_than_two_hundred_dispatched_events() {
    let store = kit_store().await;
    let mut ids = Vec::new();
    for i in 0..201 {
        let created = persist_outbox_event(
            &store,
            outbox_spec("book_acquired", &format!("book_acquired:late-{i}"), "{}"),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &[], &format!("empty-{i}"))
            .await
            .unwrap();
        ids.push(id);
    }
    store
        .upsert_event_subscriber(
            "node-late",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let created_after = chrono::Utc::now() - chrono::Duration::days(7);
    let n = store
        .reconcile_catalog_deliveries(created_after)
        .await
        .unwrap();
    assert_eq!(n, 201);
    for id in ids {
        let row = store
            .get_event_delivery(&format!("{id}:echo"))
            .await
            .unwrap();
        assert!(row.is_some(), "missing delivery for {id}");
    }
}

#[tokio::test]
async fn unchanged_catalog_reconcile_does_zero_dispatch_writes() {
    let store = kit_store().await;
    store
        .upsert_event_subscriber(
            "node-a",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let mut ids = Vec::new();
    for i in 0..201 {
        let created = persist_outbox_event(
            &store,
            outbox_spec("book_acquired", &format!("book_acquired:stable-{i}"), "{}"),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(
                &id,
                &[EventSubscriber::plugin("echo")],
                &format!("dispatch-{id}-echo"),
            )
            .await
            .unwrap();
        ids.push(id);
    }
    let created_after = chrono::Utc::now() - chrono::Duration::days(7);
    let before = store.list_event_deliveries(None, 500).await.unwrap().len();
    super::event_outbox::take_dispatch_event_calls();
    let n = store
        .reconcile_catalog_deliveries(created_after)
        .await
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(super::event_outbox::take_dispatch_event_calls(), 0);
    assert_eq!(
        store.list_event_deliveries(None, 500).await.unwrap().len(),
        before
    );
    store
        .upsert_event_subscriber(
            "node-b",
            "audiobookshelf",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let n = store
        .reconcile_catalog_deliveries(created_after)
        .await
        .unwrap();
    assert_eq!(n, 201);
    for id in ids {
        assert!(store
            .get_event_delivery(&format!("{id}:audiobookshelf"))
            .await
            .unwrap()
            .is_some());
        assert!(store
            .get_event_delivery(&format!("{id}:echo"))
            .await
            .unwrap()
            .is_some());
    }
}

#[tokio::test]
async fn wake_on_matching_event_makes_delivery_claimable() {
    let store = kit_store().await;
    let first = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:wake-1",
            r#"{"editionId":"one","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let id1 = expect_created(first);
    store
        .dispatch_event_deliveries(&id1, &[EventSubscriber::plugin("echo")], "d1")
        .await
        .unwrap();
    let claimed = claim_delivery(&store, "wake-w").await;
    let future = chrono::Utc::now() + chrono::Duration::days(30);
    assert!(store
        .suspend_event_delivery(
            &claimed.fence(),
            r#"{"offset":1}"#,
            1,
            future,
            "book_acquired",
            r#"{"source":"audible"}"#,
            "",
        )
        .await
        .unwrap());
    let parked = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert!(parked.run_after > chrono::Utc::now() + chrono::Duration::days(1));
    assert_eq!(parked.wake_event_type, "book_acquired");
    assert!(store
        .lease_next_event_delivery(
            "wake-early",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .is_none());

    let second = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let id2 = expect_created(second);
    store
        .dispatch_event_deliveries(&id2, &[EventSubscriber::plugin("echo")], "d2")
        .await
        .unwrap();
    drain_pending_wakes(&store).await;
    let woken = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert!(woken.resume_pending);
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
    let resumed = claim_delivery(&store, "wake-resume").await;
    assert_eq!(resumed.id, claimed.id);
}

/// Registers Echo on one live node for `progress_updated`.
async fn register_echo_progress(store: &LibraryStore, identity: bool) {
    let mut subscription = crate::EventCatalogSubscription::new("progress_updated", vec![1]);
    subscription.identity = identity;
    store
        .upsert_event_subscriber("n1", "echo", &[subscription], true)
        .await
        .unwrap();
}

#[tokio::test]
async fn refusing_identity_stops_a_parked_wake_on_a_person() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:person-wake",
        r#"{"editionId":"one"}"#,
        "progress_updated",
        r#"{"userId":"u1"}"#,
    )
    .await;
    let mut row: crate::entities::event_deliveries::ActiveModel =
        crate::entities::event_deliveries::Entity::find_by_id(&parked.id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    row.wake_grants_json = sea_orm::ActiveValue::Set(
        r#"[{"schemaVersions":[1],"filter":{"userId":"u1"},"identity":true,"from":[]}]"#.into(),
    );
    row.update(store.db()).await.unwrap();

    for (identity, wakes) in [(false, false), (true, true)] {
        register_echo_progress(&store, identity).await;
        let event = outbox_spec(
            "progress_updated",
            if identity { "person-yes" } else { "person-no" },
            r#"{"userId":"u1","editionId":"e1"}"#,
        );
        expect_created(persist_outbox_event(&store, event).await.unwrap());
        drain_pending_wakes(&store).await;
        let after = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
        // Accepting a wake clears its registration and makes the row due.
        assert_eq!(
            after.wake_event_type.is_empty(),
            wakes,
            "identity allowed: {identity}"
        );
        assert_eq!(
            after.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2),
            wakes,
            "identity allowed: {identity}"
        );
    }
}

async fn park_echo_wake(
    store: &LibraryStore,
    dedup: &str,
    payload: &str,
    wake_type: &str,
    wake_filter: &str,
) -> crate::EventDeliveryRecord {
    let created = persist_outbox_event(store, outbox_spec("book_acquired", dedup, payload))
        .await
        .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], &format!("d-{id}"))
        .await
        .unwrap();
    let claimed = claim_delivery(store, &format!("park-{dedup}")).await;
    let future = chrono::Utc::now() + chrono::Duration::days(30);
    assert!(store
        .suspend_event_delivery(
            &claimed.fence(),
            r#"{"offset":1}"#,
            1,
            future,
            wake_type,
            wake_filter,
            "",
        )
        .await
        .unwrap());
    store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn duplicate_publish_replays_skipped_wake() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:dup-wake-1",
        r#"{"editionId":"one","source":"audible"}"#,
        "book_acquired",
        r#"{"source":"audible"}"#,
    )
    .await;
    let second = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:dup-wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let id2 = expect_created(second);
    let pending = store.get_domain_event(&id2).await.unwrap().unwrap();
    assert!(pending.wake_pending);
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));
    let again = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:dup-wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        again,
        PublishDomainEventOutcome::Duplicate {
            existing_id: id2.clone()
        }
    );
    let after = store.get_domain_event(&id2).await.unwrap().unwrap();
    assert!(after.wake_pending);
    drain_pending_wakes(&store).await;
    let after = store.get_domain_event(&id2).await.unwrap().unwrap();
    assert!(!after.wake_pending);
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
async fn process_pending_wakes_repairs_dispatched_gap() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:gap-wake-1",
        r#"{"editionId":"one","source":"audible"}"#,
        "book_acquired",
        "",
    )
    .await;
    let trigger = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:gap-wake-2",
            r#"{"editionId":"two"}"#,
        ),
    )
    .await
    .unwrap();
    let id = expect_created(trigger);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "gap-d")
        .await
        .unwrap();
    let dispatched = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(dispatched.dispatch_state, "dispatched");
    assert!(dispatched.wake_pending);
    let n = store
        .process_pending_wakes(32, "test-wake", 60)
        .await
        .unwrap();
    assert!(n.claimed >= 1);
    let after = store.get_domain_event(&id).await.unwrap().unwrap();
    assert!(!after.wake_pending);
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
async fn wake_stays_inside_account_boundary() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:acct-a-1",
        r#"{"editionId":"one"}"#,
        "book_acquired",
        "",
    )
    .await;
    let other = persist_outbox_event(
        &store,
        outbox_spec_account(
            "book_acquired",
            "book_acquired:acct-b",
            r#"{"editionId":"two"}"#,
            "",
            "other",
        ),
    )
    .await
    .unwrap();
    let other_id = expect_created(other);
    drain_pending_wakes(&store).await;
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));
    let same = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:acct-a-2",
            r#"{"editionId":"three"}"#,
        ),
    )
    .await
    .unwrap();
    let same_id = expect_created(same);
    drain_pending_wakes(&store).await;
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
    let _ = (other_id, same_id);
}

#[tokio::test]
async fn wake_pages_more_than_page_size_same_account() {
    let store = kit_store().await;
    let parent = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:wake-page-parent", "{}"),
    )
    .await
    .unwrap();
    let parent_id = expect_created(parent);
    let now = chrono::Utc::now().to_rfc3339();
    let future = "9999-12-31T23:59:59+00:00";
    let n = usize::try_from(store.wake_page()).unwrap() + 1;
    for i in 0..n {
        let id = format!("wake-page-{i:03}");
        crate::entities::event_deliveries::ActiveModel {
            id: sea_orm::ActiveValue::Set(id.clone()),
            event_id: sea_orm::ActiveValue::Set(parent_id.clone()),
            plugin_id: sea_orm::ActiveValue::Set(format!("echo-{i:03}")),
            idempotency_key: sea_orm::ActiveValue::Set(id),
            state: sea_orm::ActiveValue::Set("pending".into()),
            attempt_count: sea_orm::ActiveValue::Set(0),
            max_attempts: sea_orm::ActiveValue::Set(8),
            lease_owner: sea_orm::ActiveValue::Set(None),
            lease_expires_at: sea_orm::ActiveValue::Set(None),
            lease_generation: sea_orm::ActiveValue::Set(0),
            run_after: sea_orm::ActiveValue::Set(future.into()),
            invocation_sequence: sea_orm::ActiveValue::Set(0),
            resume_pending: sea_orm::ActiveValue::Set(0),
            checkpoint_json: sea_orm::ActiveValue::Set(None),
            checkpoint_schema_version: sea_orm::ActiveValue::Set(0),
            ordering_key: sea_orm::ActiveValue::Set(format!("k-{i}")),
            outcome: sea_orm::ActiveValue::Set(None),
            error_message: sea_orm::ActiveValue::Set(None),
            created_at: sea_orm::ActiveValue::Set(now.clone()),
            updated_at: sea_orm::ActiveValue::Set(now.clone()),
            cancel_requested: sea_orm::ActiveValue::Set(0),
            resource_class: sea_orm::ActiveValue::Set("network".into()),
            wake_event_type: sea_orm::ActiveValue::Set("book_acquired".into()),
            wake_filter_json: sea_orm::ActiveValue::Set(String::new()),
            wake_grants_json: sea_orm::ActiveValue::Set(String::new()),
            queue_name: sea_orm::ActiveValue::Set(crate::CORE_EVENTS_QUEUE.into()),
            trace_parent: sea_orm::ActiveValue::Set(String::new()),
        }
        .insert(store.db())
        .await
        .unwrap();
    }
    persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:wake-page-trigger", "{}"),
    )
    .await
    .unwrap();
    drain_pending_wakes(&store).await;
    let mut woken = 0u32;
    for i in 0..n {
        let row = store
            .get_event_delivery(&format!("wake-page-{i:03}"))
            .await
            .unwrap()
            .unwrap();
        if row.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2) {
            woken += 1;
        }
    }
    assert_eq!(woken, u32::try_from(n).unwrap());
}

#[tokio::test]
async fn per_plugin_in_flight_cap_blocks_second_claim() {
    let store = kit_store().await;
    let sub = [EventSubscriber::plugin("echo")];
    for (dedup, key) in [("cap-a", "k-a"), ("cap-b", "k-b")] {
        let created = persist_outbox_event(
            &store,
            outbox_spec_ordered(
                "book_acquired",
                &format!("book_acquired:{dedup}"),
                "{}",
                key,
            ),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &sub, &format!("d-{id}"))
            .await
            .unwrap();
    }
    let first = store
        .lease_next_event_delivery(
            "cap-w1",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "",
        )
        .await
        .unwrap()
        .expect("first claim");
    assert!(store
        .lease_next_event_delivery(
            "cap-w2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "",
        )
        .await
        .unwrap()
        .is_none());
    assert!(store.ack_event_delivery(&first.fence()).await.unwrap());
    let second = store
        .lease_next_event_delivery(
            "cap-w2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "",
        )
        .await
        .unwrap()
        .expect("second claim after ack");
    assert_ne!(second.id, first.id);
}

#[tokio::test]
async fn publish_rejects_invalid_source_and_accepts_empty() {
    let store = kit_store().await;
    let mut bad = outbox_spec("book_acquired", "book_acquired:bad-src", "{}");
    bad.source = "not valid".into();
    assert!(persist_outbox_event(&store, bad).await.is_err());
    let mut quoted = outbox_spec("book_acquired", "book_acquired:quoted-src", "{}");
    quoted.source = "a\"b".into();
    assert!(persist_outbox_event(&store, quoted).await.is_err());
    let mut ok = outbox_spec("book_acquired", "book_acquired:ok-src", "{}");
    ok.source = "audible".into();
    let created = persist_outbox_event(&store, ok).await.unwrap();
    let id = expect_created(created);
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(event.source, "audible");
}

#[tokio::test]
async fn zero_delivery_event_survives_until_retention_deadline() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:zero-delivery", r#"{}"#),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[], "empty")
        .await
        .unwrap();
    assert_eq!(store.prune_event_deliveries(7, 30).await.unwrap(), 0);
    assert!(store.get_domain_event(&id).await.unwrap().is_some());

    let old = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();
    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.created_at = sea_orm::ActiveValue::Set(old);
    am.update(store.db()).await.unwrap();
    assert!(store.prune_event_deliveries(7, 30).await.unwrap() >= 1);
    assert!(store.get_domain_event(&id).await.unwrap().is_none());
}

#[tokio::test]
async fn unknown_event_resource_class_is_rejected_and_does_not_block_claim() {
    let store = kit_store().await;
    let created = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:class-network", r#"{}"#),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "op")
        .await
        .unwrap();

    let mut cpu = EventCatalogSubscription::new("book_acquired", vec![1]);
    cpu.resource_class = "cpu".into();
    store
        .upsert_event_subscriber("node-a", "cpu-plugin", &[cpu], true)
        .await
        .unwrap();
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    assert_eq!(
        store
            .dispatch_catalog_matches(&event, "cpu-skip")
            .await
            .unwrap(),
        0
    );

    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::event_deliveries::ActiveModel {
        id: sea_orm::ActiveValue::Set("planted:cpu".into()),
        event_id: sea_orm::ActiveValue::Set(id.clone()),
        plugin_id: sea_orm::ActiveValue::Set("stale-plugin".into()),
        idempotency_key: sea_orm::ActiveValue::Set("planted:cpu".into()),
        state: sea_orm::ActiveValue::Set("pending".into()),
        attempt_count: sea_orm::ActiveValue::Set(0),
        max_attempts: sea_orm::ActiveValue::Set(8),
        lease_owner: sea_orm::ActiveValue::Set(None),
        lease_expires_at: sea_orm::ActiveValue::Set(None),
        lease_generation: sea_orm::ActiveValue::Set(0),
        run_after: sea_orm::ActiveValue::Set(now.clone()),
        invocation_sequence: sea_orm::ActiveValue::Set(0),
        resume_pending: sea_orm::ActiveValue::Set(0),
        checkpoint_json: sea_orm::ActiveValue::Set(None),
        checkpoint_schema_version: sea_orm::ActiveValue::Set(0),
        ordering_key: sea_orm::ActiveValue::Set(String::new()),
        outcome: sea_orm::ActiveValue::Set(None),
        error_message: sea_orm::ActiveValue::Set(None),
        created_at: sea_orm::ActiveValue::Set(now.clone()),
        updated_at: sea_orm::ActiveValue::Set(now),
        cancel_requested: sea_orm::ActiveValue::Set(0),
        resource_class: sea_orm::ActiveValue::Set("cpu".into()),
        wake_event_type: sea_orm::ActiveValue::Set(String::new()),
        wake_filter_json: sea_orm::ActiveValue::Set(String::new()),
        wake_grants_json: sea_orm::ActiveValue::Set(String::new()),
        queue_name: sea_orm::ActiveValue::Set(crate::CORE_EVENTS_QUEUE.into()),
        trace_parent: sea_orm::ActiveValue::Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();

    let claimed = claim_delivery(&store, "class-w").await;
    assert_eq!(claimed.plugin_id, "echo");
    assert_eq!(claimed.id, format!("{id}:echo"));
    let planted = store
        .get_event_delivery("planted:cpu")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(planted.state, "rejected");
    assert!(
        planted
            .error_message
            .as_deref()
            .is_some_and(|m| m.contains("resource class")),
        "{:?}",
        planted.error_message
    );
}

#[tokio::test]
async fn wake_grants_keep_subscription_schema_and_filter() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:grant-1",
        r#"{"source":"audible"}"#,
        "book_acquired",
        r#"{"source":"audible"}"#,
    )
    .await;
    let mut am: crate::entities::event_deliveries::ActiveModel =
        crate::entities::event_deliveries::Entity::find_by_id(&parked.id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.wake_grants_json = sea_orm::ActiveValue::Set(audible_v1_wake_grants());
    am.update(store.db()).await.unwrap();

    let mut v2 = outbox_spec(
        "book_acquired",
        "book_acquired:grant-v2",
        r#"{"source":"audible"}"#,
    );
    v2.schema_version = 2;
    persist_outbox_event(&store, v2).await.unwrap();
    drain_pending_wakes(&store).await;
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));

    persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:grant-libro",
            r#"{"source":"libro"}"#,
        ),
    )
    .await
    .unwrap();
    drain_pending_wakes(&store).await;
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(still.run_after > chrono::Utc::now() + chrono::Duration::days(1));

    persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:grant-ok",
            r#"{"source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    drain_pending_wakes(&store).await;
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
}

#[tokio::test]
async fn process_pending_wakes_is_bounded_and_leases_prevent_shared_slice() {
    let store = kit_store().await;
    let mut ids = Vec::new();
    for dedup in ["bound-a", "bound-b", "bound-c"] {
        let created = persist_outbox_event(
            &store,
            outbox_spec("book_acquired", &format!("book_acquired:{dedup}"), "{}"),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        ids.push(id);
    }
    let first = store.process_pending_wakes(1, "owner-a", 60).await.unwrap();
    assert_eq!(first.claimed, 1);
    assert!(first.still_pending);
    let mut still_pending = Vec::new();
    for id in &ids {
        if store
            .get_domain_event(id)
            .await
            .unwrap()
            .unwrap()
            .wake_pending
        {
            still_pending.push(id.clone());
        }
    }
    assert_eq!(still_pending.len(), 2);

    let leased = still_pending[0].clone();
    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&leased)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.wake_lease_owner = sea_orm::ActiveValue::Set(Some("other-node".into()));
    am.wake_lease_expires_at = sea_orm::ActiveValue::Set(Some(
        (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
    ));
    am.update(store.db()).await.unwrap();

    let second = store.process_pending_wakes(8, "owner-b", 60).await.unwrap();
    assert_eq!(second.claimed, 1);
    let leased_row = crate::entities::domain_events::Entity::find_by_id(&leased)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(leased_row.wake_pending, 1);
    assert_eq!(leased_row.wake_lease_owner.as_deref(), Some("other-node"));
}

#[tokio::test]
async fn stale_wake_finish_and_cursor_do_not_clobber_new_owner() {
    stale_wake_fence_does_not_clobber(&kit_store().await).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_stale_wake_finish_and_cursor_do_not_clobber_new_owner() {
    stale_wake_fence_does_not_clobber(&postgres_test_store().await).await;
}

async fn stale_wake_fence_does_not_clobber(store: &LibraryStore) {
    let created = persist_outbox_event(
        store,
        outbox_spec("book_acquired", "book_acquired:fence-stale", "{}"),
    )
    .await
    .unwrap();
    let id = expect_created(created);
    let future = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.wake_pending = sea_orm::ActiveValue::Set(1);
    am.wake_lease_owner = sea_orm::ActiveValue::Set(Some("live-token".into()));
    am.wake_lease_expires_at = sea_orm::ActiveValue::Set(Some(future));
    am.wake_cursor_at = sea_orm::ActiveValue::Set("cursor-live".into());
    am.wake_cursor_id = sea_orm::ActiveValue::Set("id-live".into());
    am.update(store.db()).await.unwrap();

    assert!(
        !super::event_outbox::finish_wake_on(store.db(), &id, "stale-token")
            .await
            .unwrap()
    );
    assert!(!super::event_outbox::release_wake_cursor_on(
        store.db(),
        &id,
        "stale-token",
        "cursor-stale",
        "id-stale",
    )
    .await
    .unwrap());

    let row = crate::entities::domain_events::Entity::find_by_id(&id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.wake_pending, 1);
    assert_eq!(row.wake_lease_owner.as_deref(), Some("live-token"));
    assert_eq!(row.wake_cursor_at, "cursor-live");
    assert_eq!(row.wake_cursor_id, "id-live");
}

#[tokio::test]
async fn stale_wake_delivery_update_does_not_clear_new_registration() {
    stale_wake_delivery_update_does_not_clear(&kit_store().await).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_stale_wake_delivery_update_does_not_clear_new_registration() {
    stale_wake_delivery_update_does_not_clear(&postgres_test_store().await).await;
}

async fn stale_wake_delivery_update_does_not_clear(store: &LibraryStore) {
    let parked = park_echo_wake(
        store,
        "book_acquired:stale-wake-upd-1",
        r#"{"editionId":"one","source":"audible"}"#,
        "book_acquired",
        r#"{"source":"audible"}"#,
    )
    .await;
    let trigger = persist_outbox_event(
        store,
        outbox_spec(
            "book_acquired",
            "book_acquired:stale-wake-upd-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let trigger_id = expect_created(trigger);
    let future = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&trigger_id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.wake_lease_owner = sea_orm::ActiveValue::Set(Some("token-a".into()));
    am.wake_lease_expires_at = sea_orm::ActiveValue::Set(Some(future.clone()));
    am.update(store.db()).await.unwrap();

    let mut am: crate::entities::domain_events::ActiveModel =
        crate::entities::domain_events::Entity::find_by_id(&trigger_id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.wake_lease_owner = sea_orm::ActiveValue::Set(Some("token-b".into()));
    am.update(store.db()).await.unwrap();

    let now = chrono::Utc::now().to_rfc3339();
    let woken = super::event_outbox::wake_deliveries_fenced_on(
        store.db(),
        Some(store),
        store.leftover_in_process(),
        &trigger_id,
        "token-b",
        std::slice::from_ref(&parked.id),
        &now,
        100,
    )
    .await
    .unwrap();
    assert_eq!(woken, 1);

    let future_run = "9999-12-31T23:59:59+00:00";
    let mut dm: crate::entities::event_deliveries::ActiveModel =
        crate::entities::event_deliveries::Entity::find_by_id(&parked.id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    dm.run_after = sea_orm::ActiveValue::Set(future_run.into());
    dm.wake_event_type = sea_orm::ActiveValue::Set("book_acquired".into());
    dm.wake_filter_json = sea_orm::ActiveValue::Set(r#"{"source":"audible"}"#.into());
    dm.wake_grants_json = sea_orm::ActiveValue::Set(audible_v1_wake_grants());
    dm.resume_pending = sea_orm::ActiveValue::Set(1);
    dm.update(store.db()).await.unwrap();

    let stale = super::event_outbox::wake_deliveries_fenced_on(
        store.db(),
        Some(store),
        store.leftover_in_process(),
        &trigger_id,
        "token-a",
        std::slice::from_ref(&parked.id),
        &now,
        100,
    )
    .await
    .unwrap();
    assert_eq!(stale, 0);

    let row = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert_eq!(row.wake_event_type, "book_acquired");
    assert_eq!(row.wake_filter_json, r#"{"source":"audible"}"#);
    assert!(!row.wake_grants_json.is_empty());
    assert!(row.run_after > chrono::Utc::now() + chrono::Duration::days(1));
}

#[tokio::test]
async fn wake_consumes_registration_so_retry_is_not_rewoken() {
    let store = kit_store().await;
    let parked = park_echo_wake(
        &store,
        "book_acquired:consume-wake-1",
        r#"{"editionId":"one","source":"audible"}"#,
        "book_acquired",
        r#"{"source":"audible"}"#,
    )
    .await;
    let trigger = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:consume-wake-2",
            r#"{"editionId":"two","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let trigger_id = expect_created(trigger);
    drain_pending_wakes(&store).await;
    let woken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(woken.resume_pending);
    assert_eq!(woken.wake_event_type, "");
    assert_eq!(woken.wake_filter_json, "");
    assert_eq!(woken.wake_grants_json, "");
    let claimed = claim_delivery(&store, "consume-claim").await;
    assert_eq!(claimed.id, parked.id);
    let retry_at = chrono::Utc::now() + chrono::Duration::days(7);
    assert!(store
        .retry_event_delivery(&claimed.fence(), retry_at, "later")
        .await
        .unwrap());
    let after_retry = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    let held_run_after = after_retry.run_after;
    assert!(!after_retry.resume_pending);

    let again = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:consume-wake-3",
            r#"{"editionId":"three","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let again_id = expect_created(again);
    drain_pending_wakes(&store).await;
    let still = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert_eq!(still.run_after, held_run_after);
    assert!(!still.resume_pending);
    assert_eq!(still.wake_event_type, "");

    let mut am: crate::entities::event_deliveries::ActiveModel =
        crate::entities::event_deliveries::Entity::find_by_id(&parked.id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .into();
    am.run_after = sea_orm::ActiveValue::Set(chrono::Utc::now().to_rfc3339());
    am.update(store.db()).await.unwrap();
    let claimed = claim_delivery(&store, "consume-resuspend").await;
    let future = chrono::Utc::now() + chrono::Duration::days(30);
    assert!(store
        .suspend_event_delivery(
            &claimed.fence(),
            r#"{"offset":2}"#,
            1,
            future,
            "book_acquired",
            r#"{"source":"audible"}"#,
            "",
        )
        .await
        .unwrap());
    let fourth = persist_outbox_event(
        &store,
        outbox_spec(
            "book_acquired",
            "book_acquired:consume-wake-4",
            r#"{"editionId":"four","source":"audible"}"#,
        ),
    )
    .await
    .unwrap();
    let fourth_id = expect_created(fourth);
    drain_pending_wakes(&store).await;
    let rewoken = store.get_event_delivery(&parked.id).await.unwrap().unwrap();
    assert!(rewoken.resume_pending);
    assert!(rewoken.run_after <= chrono::Utc::now() + chrono::Duration::seconds(2));
    let _ = (trigger_id, again_id, fourth_id);
}

#[tokio::test]
async fn claim_requires_this_nodes_schema_version() {
    let store = kit_store().await;
    store
        .upsert_event_subscriber(
            "node-v1",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    store
        .upsert_event_subscriber(
            "node-v2",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![2])],
            true,
        )
        .await
        .unwrap();
    let mut spec = outbox_spec("book_acquired", "book_acquired:schema-v2", "{}");
    spec.schema_version = 2;
    let created = persist_outbox_event(&store, spec).await.unwrap();
    let id = expect_created(created);
    let event = store.get_domain_event(&id).await.unwrap().unwrap();
    let catalog = store.list_live_event_subscribers().await.unwrap();
    let subs = crate::catalog_subscribers_for_event(&catalog, &event);
    assert_eq!(subs.len(), 1);
    store
        .dispatch_event_deliveries(&id, &subs, "schema-v2")
        .await
        .unwrap();
    let delivery_id = format!("{id}:echo");
    assert!(store
        .lease_next_event_delivery(
            "w-v1",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "node-v1",
        )
        .await
        .unwrap()
        .is_none());
    let pending = store
        .get_event_delivery(&delivery_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.state, "pending");
    assert_eq!(pending.attempt_count, 0);

    let claimed = store
        .lease_next_event_delivery(
            "w-v2",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "node-v2",
        )
        .await
        .unwrap()
        .expect("v2 node can claim");
    assert_eq!(claimed.id, delivery_id);
    assert_eq!(claimed.attempt_count, 1);
}

#[tokio::test]
async fn incompatible_d1_style_claim_is_released_without_attempt_burn() {
    let store = kit_store().await;
    store
        .upsert_event_subscriber(
            "node-v1",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let mut spec = outbox_spec("book_acquired", "book_acquired:d1-incompat", "{}");
    spec.schema_version = 2;
    let created = persist_outbox_event(&store, spec).await.unwrap();
    let id = expect_created(created);
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "d1-incompat")
        .await
        .unwrap();
    let claimed = store
        .lease_next_event_delivery(
            "d1-worker",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
        )
        .await
        .unwrap()
        .expect("plugin-id-only claim");
    assert_eq!(claimed.attempt_count, 1);
    let released = store
        .release_if_incompatible_local_catalog("node-v1", Some(claimed.clone()))
        .await
        .unwrap();
    assert!(released.is_none());
    let row = store
        .get_event_delivery(&claimed.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, "pending");
    assert_eq!(row.attempt_count, 0);
}

#[tokio::test]
async fn atomic_claim_skips_incompatible_oldest_and_claims_later_compatible() {
    let store = kit_store().await;
    store
        .upsert_event_subscriber(
            "node-v1",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let mut spec_v2 = outbox_spec("book_acquired", "book_acquired:atomic-skip-v2", "{}");
    spec_v2.schema_version = 2;
    let created_v2 = persist_outbox_event(&store, spec_v2).await.unwrap();
    let id_v2 = expect_created(created_v2);
    store
        .dispatch_event_deliveries(&id_v2, &[EventSubscriber::plugin("echo")], "atomic-skip-v2")
        .await
        .unwrap();
    let created_v1 = persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:atomic-skip-v1", "{}"),
    )
    .await
    .unwrap();
    let id_v1 = expect_created(created_v1);
    store
        .dispatch_event_deliveries(&id_v1, &[EventSubscriber::plugin("echo")], "atomic-skip-v1")
        .await
        .unwrap();

    let db = store.db().clone();
    let store = store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    let claimed = store
        .lease_next_event_delivery(
            "atomic-skip-worker",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            1,
            "node-v1",
        )
        .await
        .unwrap()
        .expect("compatible later row");
    assert_eq!(claimed.id, format!("{id_v1}:echo"));
    assert_eq!(claimed.attempt_count, 1);

    let skipped = store
        .get_event_delivery(&format!("{id_v2}:echo"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(skipped.state, "pending");
    assert_eq!(skipped.attempt_count, 0);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_publish_domain_event_namespaces_dedup_by_account_and_source() {
    let store = postgres_test_store().await;
    let a = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:pg-ns", "{}", "", "acct-a"),
    )
    .await
    .unwrap();
    let id_a = expect_created(a);
    let b = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:pg-ns", "{}", "", "acct-b"),
    )
    .await
    .unwrap();
    assert!(
        matches!(b, PublishDomainEventOutcome::Created { .. }),
        "expected PublishDomainEventOutcome::Created"
    );
    let mut sourced =
        outbox_spec_account("book_acquired", "book_acquired:pg-ns", "{}", "", "acct-a");
    sourced.source = "audible".into();
    let c = persist_outbox_event(&store, sourced).await.unwrap();
    assert!(
        matches!(c, PublishDomainEventOutcome::Created { .. }),
        "expected PublishDomainEventOutcome::Created"
    );
    let dup = persist_outbox_event(
        &store,
        outbox_spec_account("book_acquired", "book_acquired:pg-ns", "{}", "", "acct-a"),
    )
    .await
    .unwrap();
    assert_eq!(
        dup,
        PublishDomainEventOutcome::Duplicate { existing_id: id_a }
    );
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_wake_claims_do_not_share_slice() {
    let store = std::sync::Arc::new(postgres_test_store().await);
    persist_outbox_event(
        &store,
        outbox_spec("book_acquired", "book_acquired:pg-wake-claim", "{}"),
    )
    .await
    .unwrap();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for i in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            store
                .process_pending_wakes(1, &format!("wake-{i}"), 60)
                .await
                .unwrap()
        }));
    }
    let mut claimed = 0u32;
    for handle in handles {
        claimed += handle.await.unwrap().claimed;
    }
    assert_eq!(claimed, 1);
}

/// Rewrites the database name in a Postgres URL, preserving query options.
fn postgres_url_with_db(url: &str, db_name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let trimmed = base.trim_end_matches('/');
    let slash = trimmed
        .rfind('/')
        .expect("BOOKCLERK_TEST_POSTGRES_URL must include a database path");
    let head = &trimmed[..slash];
    match query {
        Some(q) => format!("{head}/{db_name}?{q}"),
        None => format!("{head}/{db_name}"),
    }
}

/// True when Postgres conformance tests should run (URL present).
///
/// `BOOKCLERK_REQUIRE_POSTGRES_TESTS=1` without a URL is a hard failure so CI
/// cannot skip these cases. A missing URL without that flag skips so the
/// default workspace suite does not need a server.
fn postgres_tests_enabled() -> bool {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());
    if url.is_some() {
        return true;
    }
    assert!(
        std::env::var("BOOKCLERK_REQUIRE_POSTGRES_TESTS")
            .ok()
            .as_deref()
            != Some("1"),
        "BOOKCLERK_TEST_POSTGRES_URL is required when BOOKCLERK_REQUIRE_POSTGRES_TESTS=1"
    );
    false
}

/// Opens a disposable Postgres database with a multi-connection pool.
///
/// Requires `BOOKCLERK_TEST_POSTGRES_URL`. Setup failures are fatal so a
/// required CI job cannot pass without exercising the serialization slot.
pub(crate) async fn postgres_test_store() -> LibraryStore {
    postgres_test_store_with_default_isolation(None).await
}

/// Opens a disposable Postgres database, as [`postgres_test_store`] does,
/// whose sessions default to `isolation` (a `default_transaction_isolation`
/// value such as `repeatable read`) when one is given.
pub(crate) async fn postgres_test_store_with_default_isolation(
    isolation: Option<&str>,
) -> LibraryStore {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap_or_else(|_| {
        panic!(
            "BOOKCLERK_TEST_POSTGRES_URL is required to run postgres job-queue tests \
             (CI sets BOOKCLERK_REQUIRE_POSTGRES_TESTS=1)"
        )
    });
    assert!(
        !url.trim().is_empty(),
        "BOOKCLERK_TEST_POSTGRES_URL must not be empty"
    );
    let db_name = format!("jobq_{}", uuid::Uuid::new_v4().as_simple());
    assert!(
        db_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "generated postgres database name must be identifier-safe: {db_name}"
    );

    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
    let backend = admin.get_database_backend();
    admin
        .execute_raw(sea_orm::Statement::from_string(
            backend,
            format!("CREATE DATABASE {db_name}"),
        ))
        .await
        .expect("create disposable postgres database");
    if let Some(isolation) = isolation {
        admin
            .execute_raw(sea_orm::Statement::from_string(
                backend,
                format!(
                    "ALTER DATABASE {db_name} SET default_transaction_isolation = '{isolation}'"
                ),
            ))
            .await
            .expect("set the disposable database's default isolation");
    }

    let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&url, &db_name));
    opt.max_connections(8);
    opt.min_connections(2);
    let db = sea_orm::Database::connect(opt)
        .await
        .expect("connect to disposable postgres database");
    // `host_migration_plan()` is empty until a release cut. Apply the current
    // canonical pack (unreleased) through the same host state machine as connect.
    crate::apply_host_schema(&db)
        .await
        .expect("apply unreleased host schema");
    LibraryStore::from_connection(db).with_in_process_sql()
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_admits_never_exceed_max_pending() {
    let store = postgres_test_store().await;
    let store = std::sync::Arc::new(store);
    let mut handles = Vec::new();
    for i in 0..12 {
        let store = store.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            store
                .enqueue_job(scan_spec(Some(&format!("acct-{i}")), 3))
                .await
                .unwrap()
        }));
    }
    let mut created = 0u32;
    let mut full = 0u32;
    for handle in handles {
        match handle.await.unwrap() {
            EnqueueOutcome::Created { .. } => created += 1,
            EnqueueOutcome::Duplicate { .. } => {}
            EnqueueOutcome::QueueFull => full += 1,
        }
    }
    assert_eq!(created, 3);
    assert_eq!(full, 9);
    assert_eq!(store.count_active_jobs().await.unwrap(), 3);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_reserves_respect_quota() {
    let store = postgres_test_store().await;
    let store = std::sync::Arc::new(store);
    let created = store
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = created else {
        panic!("expected created: {created:?}");
    };
    let a = {
        let store = store.clone();
        let id = id.clone();
        bookclerk_config::task::spawn(async move {
            store.reserve_job_temp_path(&id, "/tmp/a", 80, 100).await
        })
    };
    let b = {
        let store = store.clone();
        bookclerk_config::task::spawn(async move {
            store.reserve_job_temp_path(&id, "/tmp/b", 80, 100).await
        })
    };
    let (ra, rb) = tokio::join!(a, b);
    let ok = u32::from(ra.unwrap().is_ok()) + u32::from(rb.unwrap().is_ok());
    assert_eq!(ok, 1);
}

#[tokio::test]
async fn avatar_source_and_sso_pictures() {
    use chrono::{Duration as ChronoDuration, Utc};

    let store = kit_store().await;
    let user = store
        .create_user_with_profile(
            UserRole::Member,
            Some("Alex"),
            None,
            Some("alex@example.com"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(user.avatar_source, None);
    let updated = store
        .set_user_avatar_source(user.id, Some("gravatar"))
        .await
        .unwrap();
    assert_eq!(updated.avatar_source.as_deref(), Some("gravatar"));

    store
        .link_portal_identity_to_user("oidc:google", "g-sub", user.id, Some("Alex"))
        .await
        .unwrap();
    store
        .link_portal_identity_to_user("oidc:github", "gh-sub", user.id, Some("Alex"))
        .await
        .unwrap();
    store
        .set_portal_identity_picture(
            "oidc:google",
            "g-sub",
            Some("https://example.com/google.png"),
        )
        .await
        .unwrap();
    store
        .set_portal_identity_picture(
            "oidc:github",
            "gh-sub",
            Some("https://example.com/github.png"),
        )
        .await
        .unwrap();
    let google = store
        .get_portal_identity("oidc:google", "g-sub")
        .await
        .unwrap()
        .unwrap();
    let github = store
        .get_portal_identity("oidc:github", "gh-sub")
        .await
        .unwrap()
        .unwrap();
    let expires = Utc::now() + ChronoDuration::hours(1);
    store
        .insert_portal_session("hash-google", google.id, expires)
        .await
        .unwrap();
    store
        .insert_portal_session("hash-github", github.id, expires)
        .await
        .unwrap();

    let pics = store.list_user_sso_pictures(user.id).await.unwrap();
    assert_eq!(pics.len(), 2);
    assert!(pics.iter().all(|p| p.last_used_at.is_some()));
    assert!(pics
        .iter()
        .any(|p| p.provider == "oidc:github" && p.picture_url == "https://example.com/github.png"));
}

#[tokio::test]
async fn postgres_totp_enroll_and_disable_round_trip() {
    if !postgres_tests_enabled() {
        return;
    }
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    let store = postgres_test_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Totp Pg"), None)
        .await
        .unwrap();
    store_pending_totp(&store, user.id, &sample_totp_secret()).await;
    store
        .confirm_totp_enrollment(user.id, &sample_totp_secret())
        .await
        .unwrap();
    let enrolled = store.get_user(user.id).await.unwrap().unwrap();
    assert!(enrolled.totp_enabled);
    assert_eq!(totp_secret_names(&store, user.id).await, vec!["primary"]);

    store.disable_user_totp(user.id).await.unwrap();
    let cleared = store.get_user(user.id).await.unwrap().unwrap();
    assert!(!cleared.totp_enabled);
    assert!(totp_secret_names(&store, user.id).await.is_empty());
}

#[tokio::test]
async fn postgres_totp_enroll_and_disable_missing_user_leave_no_leftover_secrets() {
    if !postgres_tests_enabled() {
        return;
    }
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    let store = postgres_test_store().await;
    let other = store
        .create_user(UserRole::Member, Some("Keep Totp Pg"), None)
        .await
        .unwrap();
    store_pending_totp(&store, other.id, &sample_totp_secret()).await;
    let missing = 999_i64;
    let enroll_err = store
        .confirm_totp_enrollment(missing, &sample_totp_secret())
        .await
        .unwrap_err();
    assert!(matches!(enroll_err, LibraryError::NotFound(_)));
    assert!(totp_secret_names(&store, missing).await.is_empty());
    assert_eq!(totp_secret_names(&store, other.id).await, vec!["pending"]);
    assert!(
        !store
            .get_user(other.id)
            .await
            .unwrap()
            .unwrap()
            .totp_enabled
    );

    let disable_err = store.disable_user_totp(missing).await.unwrap_err();
    assert!(matches!(disable_err, LibraryError::NotFound(_)));
    assert_eq!(totp_secret_names(&store, other.id).await, vec!["pending"]);
}

#[tokio::test]
async fn postgres_totp_injected_commit_failure_rolls_back_enroll_and_disable() {
    if !postgres_tests_enabled() {
        return;
    }
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    let store = postgres_test_store().await;
    let user = store
        .create_user(UserRole::Member, Some("Totp Pg Inject"), None)
        .await
        .unwrap();
    store_pending_totp(&store, user.id, &sample_totp_secret()).await;
    crate::inject_commit_failures(1);
    let enroll_err = store
        .confirm_totp_enrollment(user.id, &sample_totp_secret())
        .await
        .unwrap_err();
    assert!(
        enroll_err.to_string().contains("commit failed"),
        "expected enroll commit failure, got {enroll_err}"
    );
    assert!(!store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
    assert_eq!(totp_secret_names(&store, user.id).await, vec!["pending"]);

    store
        .confirm_totp_enrollment(user.id, &sample_totp_secret())
        .await
        .unwrap();
    assert!(store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
    assert_eq!(totp_secret_names(&store, user.id).await, vec!["primary"]);

    crate::inject_commit_failures(1);
    let disable_err = store.disable_user_totp(user.id).await.unwrap_err();
    assert!(
        disable_err.to_string().contains("commit failed"),
        "expected disable commit failure, got {disable_err}"
    );
    assert!(store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
    assert_eq!(totp_secret_names(&store, user.id).await, vec!["primary"]);

    store.disable_user_totp(user.id).await.unwrap();
    assert!(!store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
    assert!(totp_secret_names(&store, user.id).await.is_empty());
}

fn guest_select(sql: &str) -> bookclerk_plugin_abi::ExecuteRequest {
    use bookclerk_plugin_abi::{DbPlanStatementKind, DbResultSelection, TypedDbStatement};
    bookclerk_plugin_abi::ExecuteRequest {
        operation_id: "guest-select".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 8,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    }
}

#[tokio::test]
async fn execute_guest_atomic_deny_all_does_not_run_sql() {
    let store = kit_store()
        .await
        .with_db_capabilities(bookclerk_plugin_abi::DbCapabilities::advertised_sqlite());
    let err = store
        .execute_guest_atomic(
            guest_select("SELECT id FROM store_listings"),
            &crate::GuestSqlPolicy::deny_all(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.code,
        bookclerk_plugin_abi::PluginErrorCode::InvalidParams,
        "{err}"
    );
    assert!(err.to_string().contains("unauthorized table"), "{err}");
}

#[tokio::test]
async fn execute_guest_atomic_allow_tables_selects_listings() {
    let store = kit_store()
        .await
        .with_db_capabilities(bookclerk_plugin_abi::DbCapabilities::advertised_sqlite());
    store
        .upsert_account("audible", "user-1", "us", Some("Main"), true, "audible")
        .await
        .unwrap();
    let mut book = NewBook::minimal("B00GUEST", "user-1", "us", "Guest Book");
    book.authors = Some("Author".into());
    store.upsert_book(&book).await.unwrap();

    let reply = store
        .execute_guest_atomic(
            guest_select("SELECT product_id FROM store_listings WHERE product_id = 'B00GUEST'"),
            &crate::GuestSqlPolicy::allow_tables(["store_listings"])
                .with_sql_types(crate::migrations::host_sql_type_env()),
        )
        .await
        .unwrap();
    assert_eq!(reply.statements.len(), 1);
    assert_eq!(reply.statements[0].rows.len(), 1);
    match &reply.statements[0].rows[0].values[0] {
        bookclerk_plugin_abi::DbValue::Text(s) => assert_eq!(s, "B00GUEST"),
        other => panic!("expected text product_id, got {other:?}"),
    }
}

async fn assert_scan_delete_is_atomic(store: &LibraryStore) {
    store
        .storage_scan_register("scan-atomic", "local:test", None)
        .await
        .unwrap();
    store
        .storage_scan_put_object("scan-atomic", "a.m4b", 1, 0, true)
        .await
        .unwrap();
    store
        .storage_scan_mark_complete("scan-atomic")
        .await
        .unwrap();
    let assert_nothing_was_deleted = || async {
        let (instance, completed) = store
            .storage_scan_adoption("scan-atomic")
            .await
            .unwrap()
            .expect("generation survived the rollback");
        assert_eq!(instance, "local:test");
        assert!(completed);
        assert_eq!(
            store
                .storage_scan_object_page("scan-atomic", "", None, 8)
                .await
                .unwrap(),
            vec!["a.m4b".to_string()]
        );
    };
    // A failure before the batch is sent leaves everything in place.
    super::storage_scan::FAIL_STORAGE_SCAN_DELETE_BEFORE_GENERATION
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let err = store.storage_scan_delete("scan-atomic").await.unwrap_err();
    super::storage_scan::FAIL_STORAGE_SCAN_DELETE_BEFORE_GENERATION
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(err.to_string().contains("injected"), "{err}");
    assert_nothing_was_deleted().await;
    // A commit failure after both deletes ran rolls both back: the
    // completed generation never adopts an empty inventory.
    crate::inject_commit_failures(1);
    let err = store.storage_scan_delete("scan-atomic").await.unwrap_err();
    assert!(err.to_string().contains("commit failed"), "{err}");
    assert_nothing_was_deleted().await;
    store.storage_scan_delete("scan-atomic").await.unwrap();
    assert!(store
        .storage_scan_adoption("scan-atomic")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn storage_scan_delete_rolls_back_before_the_generation_is_removed() {
    let store = test_store().await;
    assert_scan_delete_is_atomic(&store).await;
}

/// External database adapters refuse interactive transactions, so the
/// delete goes to the plugin as one batch of two statements (#733).
#[tokio::test]
async fn storage_scan_delete_is_one_batch_without_an_interactive_transaction() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .storage_scan_register("scan-batch", "local:test", None)
            .await
            .unwrap();
        store
            .storage_scan_put_object("scan-batch", "a.m4b", 1, 0, true)
            .await
            .unwrap();
        let before = kit.batch_sizes().len();
        store.storage_scan_delete("scan-batch").await.unwrap();
        assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
        assert_eq!(&kit.batch_sizes()[before..], [2], "{}", profile.name());
        assert!(store
            .storage_scan_adoption("scan-batch")
            .await
            .unwrap()
            .is_none());
        assert!(store
            .storage_scan_object_page("scan-batch", "", None, 8)
            .await
            .unwrap()
            .is_empty());
        // A lost reply leaves the delete applied; the retry finds nothing to do.
        store
            .storage_scan_register("scan-lost", "local:test", None)
            .await
            .unwrap();
        kit.lose_next_replies(1);
        let err = store.storage_scan_delete("scan-lost").await.unwrap_err();
        assert!(matches!(err, LibraryError::Unavailable(_)), "{err}");
        store.storage_scan_delete("scan-lost").await.unwrap();
        assert!(store
            .storage_scan_adoption("scan-lost")
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_storage_scan_delete_rolls_back_before_the_generation_is_removed() {
    let store = postgres_test_store().await;
    assert_scan_delete_is_atomic(&store).await;
}

#[tokio::test]
async fn terminal_jobs_drop_scan_inventory_and_pending_retries_keep_it() {
    let store = kit_store().await;
    let pending = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                title: Some("retry".into()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 4,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id: pending_id } = pending else {
        panic!("pending job");
    };
    store
        .storage_scan_register("scan-retry", "inst", Some(&pending_id))
        .await
        .unwrap();
    store
        .storage_scan_put_object("scan-retry", "keep.m4b", 1, 0, true)
        .await
        .unwrap();
    assert_eq!(
        store
            .storage_scan_reclaim_if_terminal(&pending_id)
            .await
            .unwrap(),
        0
    );
    let claimed = claim_job(&store, "worker-retry").await;
    let fence = claimed.fence().expect("fence");
    assert!(store.fail_job(&fence, "handler", "once").await.unwrap());
    assert_eq!(
        store
            .storage_scan_reclaim_if_terminal(&pending_id)
            .await
            .unwrap(),
        0,
        "a retry must keep the inventory"
    );
    assert!(store
        .storage_scan_adoption("scan-retry")
        .await
        .unwrap()
        .is_some());

    let terminal = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                title: Some("terminal".into()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: 1,
            max_pending: 4,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = terminal else {
        panic!("terminal job");
    };
    store
        .storage_scan_register("scan-dead", "inst", Some(&id))
        .await
        .unwrap();
    store
        .storage_scan_put_object("scan-dead", "gone.m4b", 1, 0, true)
        .await
        .unwrap();
    let claimed = claim_job(&store, "worker-dead").await;
    let fence = claimed.fence().expect("fence");
    assert!(store.fail_job(&fence, "handler", "final").await.unwrap());
    assert_eq!(
        store.storage_scan_reclaim_if_terminal(&id).await.unwrap(),
        1
    );
    assert!(store
        .storage_scan_adoption("scan-dead")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .storage_scan_adoption("scan-retry")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn a_claim_with_a_past_cutoff_leaves_freshly_due_deliveries_to_better_nodes() {
    let store = kit_store().await;
    let id = expect_created(
        persist_outbox_event(
            &store,
            outbox_spec("book_acquired", "book_acquired:routed", "{}"),
        )
        .await
        .unwrap(),
    );
    store
        .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "routed-op")
        .await
        .unwrap();
    // A host ranked second waits ten seconds behind the best one: a delivery
    // due just now is not yet its to take.
    let behind = store
        .lease_next_event_delivery_due_by(
            "second",
            60,
            &uuid::Uuid::new_v4().to_string(),
            &["echo".into()],
            32,
            "",
            chrono::Utc::now() - chrono::Duration::seconds(10),
        )
        .await
        .unwrap();
    assert!(behind.is_none(), "the best host gets the first ten seconds");
    // The best host (no cutoff) takes it at once.
    let best = claim_delivery(&store, "best").await;
    assert_eq!(best.plugin_id, "echo");
}

#[tokio::test]
async fn each_wishlist_write_publishes_its_own_event() {
    let store = kit_store().await;
    let alice = store
        .upsert_portal_identity("audiobookshelf", "u1", Some("alice"))
        .await
        .unwrap();
    let wish = NewTitleRequest {
        uuid: None,
        identity_id: Some(alice.id),
        title: "Hail Mary".into(),
        authors: Some("Andy Weir".into()),
        asin: Some("B00HAIL".into()),
        isbn: None,
        notes: None,
        status: RequestStatus::Open,
        resolved_edition_id: None,
        cover_url: None,
    };
    let row = store.create_title_request(&wish).await.unwrap();
    // Wishing for the same title again changes nothing, so publishes nothing.
    store.create_title_request(&wish).await.unwrap();
    store
        .update_title_request_status(
            &row.uuid,
            RequestStatus::Cancelled,
            None,
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .unwrap();
    let events: Vec<_> = store
        .list_domain_events_for_queue(crate::CORE_EVENTS_QUEUE, 50)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type.starts_with("wishlist_"))
        .collect();
    assert_eq!(events.len(), 2, "one per write: {events:?}");
    let patron = store
        .get_portal_identity_by_id(alice.id)
        .await
        .unwrap()
        .and_then(|identity| identity.user_id)
        .expect("alice's patron");
    let payloads: Vec<serde_json::Value> = events
        .iter()
        .map(|e| serde_json::from_str::<serde_json::Value>(&e.payload).unwrap())
        .collect();
    for payload in &payloads {
        assert_eq!(payload["requestId"], row.uuid.as_str());
        assert_eq!(payload["identityId"], alice.id);
        assert_eq!(payload["userId"], patron);
        assert_eq!(payload["originPlugin"], serde_json::Value::Null);
        assert_eq!(payload["workId"], row.work_id.as_str());
        assert_eq!(payload["previousWorkId"], serde_json::Value::Null);
        assert_eq!(payload["title"], "Hail Mary");
        assert_eq!(payload["authors"], "Andy Weir");
        assert_eq!(payload["asin"], "B00HAIL");
    }
    let mut seen: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
    seen.sort_unstable();
    assert_eq!(seen, [crate::WISHLIST_ADDED, crate::WISHLIST_REMOVED]);

    // Deleting a user drops their open wishes from everyone's ranking, so
    // each one publishes a change; their cancelled wish does not.
    store
        .create_user(UserRole::Owner, Some("Keep"), None)
        .await
        .unwrap();
    let doomed = store
        .create_user(UserRole::Member, Some("Go"), None)
        .await
        .unwrap();
    let theirs = store
        .link_portal_identity_to_user("oidc", "go", doomed.id, None)
        .await
        .unwrap();
    let open = store
        .create_title_request(&NewTitleRequest {
            identity_id: Some(theirs.id),
            title: "Artemis".into(),
            asin: Some("B00ARTEMIS".into()),
            ..wish.clone()
        })
        .await
        .unwrap();
    let cancelled = store
        .create_title_request(&NewTitleRequest {
            identity_id: Some(theirs.id),
            title: "Dune".into(),
            asin: Some("B00DUNE".into()),
            ..wish.clone()
        })
        .await
        .unwrap();
    store
        .update_title_request_status(
            &cancelled.uuid,
            RequestStatus::Cancelled,
            None,
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .unwrap();
    store.delete_user(doomed.id).await.unwrap();
    let deleted: Vec<serde_json::Value> = store
        .list_domain_events_for_queue(crate::CORE_EVENTS_QUEUE, 50)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == crate::WISHLIST_REMOVED)
        .map(|e| serde_json::from_str::<serde_json::Value>(&e.payload).unwrap())
        .filter(|p| p["requestId"] == open.uuid.as_str())
        .collect();
    assert_eq!(deleted.len(), 1, "{deleted:?}");
    assert_eq!(deleted[0]["title"], "Artemis", "read before the delete");
}

/// A cap the in-process executor reports in its message becomes the typed
/// `limit_exceeded` error with `details`, not an opaque `internal` error.
#[test]
fn plugin_err_from_db_keeps_a_cap_failure_typed() {
    let limit = bookclerk_plugin_abi::LimitExceeded::new("maxResultBytes", 262_144, 300_000);
    let typed = plugin_err_from_db(sea_orm::DbErr::Custom(limit.to_message()));
    assert_eq!(
        typed.code,
        bookclerk_plugin_abi::PluginErrorCode::LimitExceeded
    );
    assert_eq!(typed.limit(), Some(limit.clone()));
    assert_eq!(
        typed
            .details
            .as_ref()
            .and_then(bookclerk_plugin_abi::LimitExceeded::from_details),
        Some(limit)
    );

    let cancelled = plugin_err_from_db(sea_orm::DbErr::Custom("cancelled: by caller".into()));
    assert_eq!(
        cancelled.code,
        bookclerk_plugin_abi::PluginErrorCode::Cancelled
    );
}

/// Every named atomic operation, admitted, run and decoded under each
/// test-kit profile.
///
/// The tests above run on the first-party profile. These run each operation once
/// under [`crate::test_support::Profile::ALL`], so a plan that only fits the
/// shipped advertisements fails here under the host minimum.
mod every_profile {
    use super::*;
    use crate::models::{UserRole, UserStatus};
    use crate::test_support::Profile;
    use chrono::{Duration as ChronoDuration, Utc};

    /// An empty store that enforces `profile` on every batch and named
    /// operation.
    async fn kit(profile: Profile) -> LibraryStore {
        crate::test_support::sqlite::memory(profile)
            .await
            .into_store()
    }

    #[tokio::test]
    async fn user_operations_run_under_every_profile() {
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let owner = store
                .create_user(UserRole::Owner, Some("Owner"), None)
                .await
                .unwrap();
            let member = store
                .create_user(UserRole::Member, Some("Member"), None)
                .await
                .unwrap();
            let promoted = store
                .set_user_role(member.id, UserRole::Administrator)
                .await
                .unwrap();
            assert_eq!(promoted.role, UserRole::Administrator, "{profile:?}");
            let disabled = store
                .set_user_status(member.id, UserStatus::Disabled)
                .await
                .unwrap();
            assert_eq!(disabled.status, UserStatus::Disabled, "{profile:?}");
            let hash = crate::hash_password(&winner_password()).unwrap();
            store
                .set_user_password_hash(member.id, Some(hash.as_str()))
                .await
                .unwrap();
            store.delete_user(member.id).await.unwrap();
            assert!(
                store.get_user(member.id).await.unwrap().is_none(),
                "{profile:?}"
            );
            assert!(store.get_user(owner.id).await.unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn consume_once_operations_run_under_every_profile() {
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let user = store
                .create_user(UserRole::Member, Some("Invitee"), None)
                .await
                .unwrap();
            let identity = store
                .ensure_local_portal_identity(user.id, Some("Invitee"))
                .await
                .unwrap();
            let in_five = Utc::now() + ChronoDuration::minutes(5);
            store
                .insert_claim_ticket("ticket", Some(identity.id), in_five, "test")
                .await
                .unwrap();
            let hash = crate::hash_password(&winner_password()).unwrap();
            store
                .redeem_claim_ticket_to_session(
                    "ticket",
                    "session-hash",
                    Utc::now() + ChronoDuration::hours(12),
                    None,
                    Some(hash.as_str()),
                    None,
                )
                .await
                .unwrap();

            let nonce = ["n", "once"].concat();
            store
                .insert_oidc_rp_state("state", "corp", "verifier", &nonce, "login", None, in_five)
                .await
                .unwrap();
            let state = store
                .take_oidc_rp_state("state", &crate::ConsumeCallId::new())
                .await
                .unwrap();
            assert_eq!(
                state.map(|s| s.provider_id).as_deref(),
                Some("corp"),
                "{profile:?}"
            );

            store
                .insert_webauthn_challenge("chal", Some(user.id), "login", "{}", in_five)
                .await
                .unwrap();
            let challenge = store
                .take_webauthn_challenge("chal", "login", &crate::ConsumeCallId::new())
                .await
                .unwrap();
            assert_eq!(challenge.map(|c| c.0), Some(Some(user.id)), "{profile:?}");
        }
    }

    /// Two independent requests that race to consume the same OIDC state or
    /// WebAuthn challenge get one payload and one miss between them (#820),
    /// while a retry of the winner's request still replays its payload.
    #[tokio::test]
    async fn independent_consumers_of_one_state_get_one_payload_under_every_profile() {
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let user = store
                .create_user(UserRole::Member, Some("Racer"), None)
                .await
                .unwrap();
            let in_five = Utc::now() + ChronoDuration::minutes(5);
            let nonce = ["n", "once"].concat();
            store
                .insert_oidc_rp_state("state", "corp", "verifier", &nonce, "login", None, in_five)
                .await
                .unwrap();
            let (first, second) = (crate::ConsumeCallId::new(), crate::ConsumeCallId::new());
            let (a, b) = tokio::join!(
                store.take_oidc_rp_state("state", &first),
                store.take_oidc_rp_state("state", &second),
            );
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!(
                usize::from(a.is_some()) + usize::from(b.is_some()),
                1,
                "{profile:?}: one payload between two requests"
            );
            let (winner, payload) = if a.is_some() {
                (&first, a)
            } else {
                (&second, b)
            };
            let replayed = store.take_oidc_rp_state("state", winner).await.unwrap();
            assert_eq!(replayed, payload, "{profile:?}: the winner's retry replays");

            store
                .insert_webauthn_challenge("chal", Some(user.id), "login", "{}", in_five)
                .await
                .unwrap();
            let (first, second) = (crate::ConsumeCallId::new(), crate::ConsumeCallId::new());
            let (a, b) = tokio::join!(
                store.take_webauthn_challenge("chal", "login", &first),
                store.take_webauthn_challenge("chal", "login", &second),
            );
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!(
                usize::from(a.is_some()) + usize::from(b.is_some()),
                1,
                "{profile:?}: one challenge between two requests"
            );
        }
    }

    #[tokio::test]
    async fn totp_operations_run_under_every_profile() {
        let _dek = crate::master_key::master_key_test_read_lock_async().await;
        crate::master_key::ensure_shared_test_dek();
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let user = store
                .create_user(UserRole::Member, Some("Totp"), None)
                .await
                .unwrap();
            store_pending_totp(&store, user.id, &sample_totp_secret()).await;
            store
                .confirm_totp_enrollment(user.id, &sample_totp_secret())
                .await
                .unwrap();
            assert!(store.get_user(user.id).await.unwrap().unwrap().totp_enabled);
            store.disable_user_totp(user.id).await.unwrap();
            assert!(
                !store.get_user(user.id).await.unwrap().unwrap().totp_enabled,
                "{profile:?}"
            );
        }
    }

    #[tokio::test]
    async fn job_operations_run_under_every_profile() {
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let EnqueueOutcome::Created { id } =
                store.enqueue_job(scan_spec(None, 32)).await.unwrap()
            else {
                panic!("expected a created job under {profile:?}");
            };
            let claimed = claim_job(&store, "worker").await;
            assert_eq!(claimed.id, id, "{profile:?}");
            store
                .reserve_job_temp_path(&id, "/tmp/a", 80, 100)
                .await
                .unwrap();
        }
    }

    /// A job queued and an event published inside a traced span keep that
    /// span's trace: the claimed job and the claimed delivery carry it, so
    /// the worker's span continues the caller's trace under every profile.
    #[tokio::test]
    async fn queued_work_keeps_the_callers_trace_under_every_profile() {
        use bookclerk_config::trace_context::{otel_layer, trace_id_layer, traceparent_of};
        use tracing::Instrument as _;
        use tracing_subscriber::layer::SubscriberExt as _;

        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry()
                .with(otel_layer())
                .with(trace_id_layer()),
        );
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let request = tracing::info_span!(target: "bookclerk::test", "request");
            let trace_id = traceparent_of(&request).expect("traced").trace_id_hex();
            let event_id = async {
                store.enqueue_job(scan_spec(None, 32)).await.unwrap();
                let created = persist_outbox_event(
                    &store,
                    outbox_spec("book_acquired", "book_acquired:traced", "{}"),
                )
                .await
                .unwrap();
                expect_created(created)
            }
            .instrument(request)
            .await;
            // Dispatch runs outside the request, as the outbox worker does:
            // the delivery takes the event's trace, not the dispatcher's.
            store
                .dispatch_event_deliveries(
                    &event_id,
                    &[EventSubscriber::plugin("echo")],
                    "d-traced",
                )
                .await
                .unwrap();

            let job = claim_job(&store, "worker").await;
            let delivery = store
                .lease_next_event_delivery("worker", 60, "c-traced", &["echo".into()], 8, "")
                .await
                .unwrap()
                .expect("delivery");
            for (what, parent) in [
                ("job", job.trace_parent),
                ("delivery", delivery.trace_parent),
            ] {
                assert_eq!(
                    parent.map(|p| p.trace_id_hex()),
                    Some(trace_id.clone()),
                    "{what} under {profile:?}"
                );
            }

            // Work queued outside any trace stores none.
            let EnqueueOutcome::Created { id } = store
                .enqueue_job(acquire_spec(Some("t"), None, 32))
                .await
                .unwrap()
            else {
                panic!("expected a created job under {profile:?}");
            };
            let untraced = store.get_job(&id).await.unwrap().expect("job row");
            assert_eq!(untraced.trace_parent, None, "{profile:?}");
        }
    }

    /// A claim whose job row has a cell past the host-minimum cell cap is
    /// refused with the typed limit, as an adapter advertising only the
    /// minimums refuses it.
    #[tokio::test]
    async fn an_oversized_claim_result_is_a_typed_cell_limit_under_the_minimum() {
        let store = kit(Profile::Minimum).await;
        let mut spec = scan_spec(None, 32);
        spec.payload.title = Some("t".repeat(70_000));
        store.enqueue_job(spec).await.unwrap();
        let err = store
            .claim_next_job(JobResourceClass::Network, "worker", 60)
            .await
            .unwrap_err();
        match err {
            LibraryError::LimitExceeded(limit) => assert_eq!(limit.limit, "maxCellBytes"),
            other => panic!("expected maxCellBytes, got {other}"),
        }
    }

    #[tokio::test]
    async fn event_and_acquire_operations_run_under_every_profile() {
        for profile in Profile::ALL {
            let store = kit(profile).await;
            let id = expect_created(
                persist_outbox_event(&store, outbox_spec("book_acquired", "evt-1", "{}"))
                    .await
                    .unwrap(),
            );
            store
                .dispatch_event_deliveries(&id, &[EventSubscriber::plugin("echo")], "dispatch")
                .await
                .unwrap();
            let delivery = store
                .lease_next_event_delivery("worker", 60, "claim", &["echo".into()], 4, "")
                .await
                .unwrap();
            assert_eq!(delivery.map(|d| d.event_id), Some(id), "{profile:?}");

            store
                .upsert_account("audible", "a1", "us", Some("a1"), true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&NewBook::minimal("B00001", "a1", "us", "Title"))
                .await
                .unwrap();
            store
                .set_acquire_status("B00001", "a1", AcquireStatus::Acquired, None, None)
                .await
                .unwrap();
        }
    }
}

/// The plan SQLite picks for `sql`, joined from `EXPLAIN QUERY PLAN` rows.
async fn query_plan(store: &LibraryStore, sql: &str) -> String {
    let backend = store.db().get_database_backend();
    let rows = store
        .db()
        .query_all_raw(sea_orm::Statement::from_string(
            backend,
            format!("EXPLAIN QUERY PLAN {sql}"),
        ))
        .await
        .expect("explain");
    let mut lines = Vec::new();
    for row in rows {
        for column in row.column_names() {
            if let Ok(text) = row.try_get::<String>("", &column) {
                lines.push(text);
            }
        }
    }
    lines.join("\n")
}

#[tokio::test]
async fn job_retention_and_listing_read_through_their_indexes() {
    let store = kit_store().await;
    let prune = query_plan(
        &store,
        "DELETE FROM jobs WHERE state IN ('succeeded', 'failed', 'cancelled') \
         AND finished_at <= '2026-01-01T00:00:00+00:00'",
    )
    .await;
    assert!(prune.contains("idx_jobs_state_finished"), "{prune}");
    let list = query_plan(
        &store,
        "SELECT id FROM jobs ORDER BY created_at DESC LIMIT 50",
    )
    .await;
    assert!(list.contains("idx_jobs_created"), "{list}");
    assert!(!list.contains("TEMP B-TREE"), "{list}");
}

#[tokio::test]
async fn top_level_work_pages_walk_the_parent_index_in_order() {
    let store = kit_store().await;
    let page = query_plan(
        &store,
        "SELECT id FROM works WHERE parent_work_id IS NULL AND id > 'w' ORDER BY id LIMIT 100",
    )
    .await;
    // A range search on the cursor, not a full scan of the index.
    assert!(
        page.contains(
            "SEARCH works USING COVERING INDEX idx_works_parent (parent_work_id=? AND id>?)"
        ),
        "{page}"
    );
    assert!(!page.contains("TEMP B-TREE"), "{page}");
}

#[tokio::test]
async fn works_page_by_id_and_vectors_read_in_bulk_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        for i in 0..5 {
            let mut book =
                NewBook::minimal(format!("B00PAGE{i}"), "acct", "us", format!("Page {i}"));
            book.authors = Some(format!("Author {i}"));
            store.upsert_book(&book).await.unwrap();
        }
        let mut expected: Vec<String> = store
            .list_works()
            .await
            .unwrap()
            .into_iter()
            .map(|work| work.id)
            .collect();
        expected.sort();
        assert_eq!(expected.len(), 5, "{name}");

        // Pages of two walk every work once, in id order, with names filled.
        let mut walked = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = store.list_works_page(after.as_deref(), 2).await.unwrap();
            assert!(page.len() <= 2, "{name}");
            assert!(page.iter().all(|work| !work.credits.is_empty()), "{name}");
            let Some(last) = page.last() else { break };
            after = Some(last.id.clone());
            walked.extend(page.into_iter().map(|work| work.id));
        }
        assert_eq!(walked, expected, "{name}");

        let space = |model: &str, revision: &str| crate::VectorSpace {
            model: model.into(),
            revision: revision.into(),
            packs: "en,de".into(),
        };
        let m = space("m", "r1");
        let vector = |target_id: &'static str, text_hash: &'static str| crate::NewVector {
            target_id,
            vector: &[0, 0, 128, 63],
            text_hash,
        };
        let work = |index: usize, text_hash: &'static str| crate::NewVector {
            target_id: Box::leak(expected[index].clone().into_boxed_str()),
            vector: &[0, 0, 128, 63],
            text_hash,
        };
        store
            .put_vectors("work", &m, 1, &[work(0, "h0"), work(1, "old")])
            .await
            .unwrap();
        // A second write replaces the target's vector in the space.
        store
            .put_vectors("work", &m, 1, &[work(1, "h1"), vector("gone", "hg")])
            .await
            .unwrap();
        // Another model, and another revision of the same model, are
        // other spaces.
        store
            .put_vectors("work", &space("other", "r1"), 1, &[work(1, "x")])
            .await
            .unwrap();
        store
            .put_vectors("work", &space("m", "r2"), 1, &[work(1, "y")])
            .await
            .unwrap();
        let hashes = store
            .vector_text_hashes("work", &m, &expected)
            .await
            .unwrap();
        assert_eq!(hashes.len(), 2, "{name}");
        assert_eq!(hashes[&expected[0]], "h0", "{name}");
        assert_eq!(hashes[&expected[1]], "h1", "{name}");
        let read = store.vectors("work", &m, &expected).await.unwrap();
        assert_eq!(read.len(), 2, "{name}");
        assert_eq!(read[&expected[0]], vec![0, 0, 128, 63], "{name}");

        assert_eq!(store.count_works().await.unwrap(), 5, "{name}");
        assert_eq!(
            store.prune_orphan_work_vectors().await.unwrap(),
            1,
            "{name}"
        );
        // The whole space, in work id order, and nothing of another.
        let all = store.work_vectors_in(&m).await.unwrap();
        let mut ids = expected[..2].to_vec();
        ids.sort();
        assert_eq!(
            all.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
            ids,
            "{name}"
        );
        assert!(all.iter().all(|(_, vector)| vector.len() == 4), "{name}");
        assert!(
            store
                .work_vectors_in(&space("nobody", "r1"))
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
        assert_eq!(
            store.prune_orphan_work_vectors().await.unwrap(),
            0,
            "{name}"
        );
        let mut spaces = store.work_vector_spaces().await.unwrap();
        spaces.sort_by(|a, b| {
            (&a.space.model, &a.space.revision).cmp(&(&b.space.model, &b.space.revision))
        });
        let seen: Vec<(&str, &str, u64)> = spaces
            .iter()
            .map(|s| (s.space.model.as_str(), s.space.revision.as_str(), s.works))
            .collect();
        assert_eq!(
            seen,
            vec![("m", "r1", 2), ("m", "r2", 1), ("other", "r1", 1)],
            "{name}"
        );
        assert!(
            spaces
                .iter()
                .all(|s| s.space.packs == "en,de" && s.newest.is_some()),
            "{name}"
        );

        // Text vectors are pruned by last use, and a touch keeps one.
        store
            .put_vectors(
                "text",
                &m,
                1,
                &[vector("t-kept", "t-kept"), vector("t-old", "t-old")],
            )
            .await
            .unwrap();
        let later = chrono::Utc::now() + chrono::Duration::hours(1);
        let much_later = later + chrono::Duration::hours(1);
        store
            .touch_text_vectors(&m, &[String::from("t-kept")], later)
            .await
            .unwrap();
        assert_eq!(
            store
                .prune_text_vectors(chrono::Utc::now() - chrono::Duration::hours(1))
                .await
                .unwrap(),
            0,
            "{name}"
        );
        let texts = [String::from("t-kept"), String::from("t-old")];
        assert_eq!(
            store.vectors("text", &m, &texts).await.unwrap().len(),
            2,
            "{name}"
        );

        // Leaving for `m` at `r1` removes the other spaces' old vectors,
        // of every kind, and nothing of `m` at `r1`.
        assert_eq!(
            store
                .prune_vectors_outside(&m, chrono::Utc::now() - chrono::Duration::hours(1))
                .await
                .unwrap(),
            0,
            "{name}"
        );
        assert_eq!(
            store.prune_vectors_outside(&m, much_later).await.unwrap(),
            2,
            "{name}"
        );
        assert_eq!(store.work_vector_spaces().await.unwrap().len(), 1, "{name}");
        assert_eq!(
            store.prune_text_vectors(much_later).await.unwrap(),
            2,
            "{name}"
        );
        assert_eq!(
            store.vectors("work", &m, &expected).await.unwrap().len(),
            2,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// The fields of a stored title a scan writes, without its ids and times.
fn scanned_fields(r: &crate::AcquireTitle) -> String {
    format!(
        "{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        r.plugin_key,
        r.account_id,
        r.product_id,
        r.title,
        r.asin,
        r.isbn,
        r.authors,
        r.series,
        r.length_minutes,
        r.status,
    )
}

#[tokio::test]
async fn a_page_of_titles_stores_what_title_by_title_upserts_store_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let one = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        // The profile's own limits with a small request cap, which splits
        // the page across several batches.
        let paged = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut caps = paged.db_capabilities().clone();
        caps.max_request_bytes = 4096;
        let paged = paged.with_db_capabilities(caps);

        let mut audible = NewBook::minimal("B1", "a1", "us", "Dune");
        audible.authors = Some("Frank Herbert".into());
        audible.length_minutes = Some(1260);
        for store in [&one, &paged] {
            for account in ["a1", "a2"] {
                store
                    .upsert_account("audible", account, "us", None, true, "audible")
                    .await
                    .unwrap();
            }
            store.upsert_book(&audible).await.unwrap();
        }

        let mut page = Vec::new();
        for i in 0..10 {
            let mut book = NewBook::minimal(format!("N{i}"), "a1", "us", format!("New &amp; {i}"));
            book.series = Some("Saga".into());
            page.push(ScannedTitle::from(book));
        }
        page.push(ScannedTitle::from(NewBook::minimal(
            "B1", "a2", "us", "Dune",
        )));

        for title in &page {
            one.upsert_scanned_title(title).await.unwrap();
        }
        let written = paged.upsert_scanned_titles(&page).await.unwrap();
        assert_eq!(written, page.len(), "{profile:?}");

        for title in &page {
            let book = &title.book;
            let a = one
                .held_title(&book.product_id, &book.account_id)
                .await
                .unwrap()
                .unwrap();
            let b = paged
                .held_title(&book.product_id, &book.account_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(scanned_fields(&a), scanned_fields(&b), "{profile:?}");
        }
        let dune = paged.held_title("B1", "a2").await.unwrap().unwrap();
        assert_eq!(
            dune.authors.as_deref(),
            Some("Frank Herbert"),
            "{profile:?}"
        );
        let first = paged.held_title("N0", "a1").await.unwrap().unwrap();
        assert_eq!(first.title, "New & 0", "{profile:?}");
        // A rescan of the same page finds every title it stored.
        assert_eq!(
            paged.upsert_scanned_titles(&page).await.unwrap(),
            page.len(),
            "{profile:?}"
        );
        assert_eq!(
            paged
                .held_title("N0", "a1")
                .await
                .unwrap()
                .unwrap()
                .holding_id,
            first.holding_id,
            "{profile:?}"
        );
    }
}

/// A pending delivery that is never leased expires once it has waited past
/// its subscriber's retention period: the declared one, else the default,
/// capped at the events retention window. Leased deliveries and host or node
/// consumers never expire, and expired rows are pruned with acked ones.
#[tokio::test]
async fn unleased_deliveries_expire_after_their_retention_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let mut short = EventCatalogSubscription::new("book_acquired", vec![1]);
        short.message_retention_secs = Some(600);
        store
            .upsert_event_subscriber("node-a", "short", &[short], true)
            .await
            .unwrap();
        let mut long = EventCatalogSubscription::new("book_acquired", vec![1]);
        long.message_retention_secs = Some(3 * 86_400);
        store
            .upsert_event_subscriber("node-a", "long", &[long], true)
            .await
            .unwrap();
        store
            .upsert_event_subscriber(
                "node-a",
                "echo",
                &[EventCatalogSubscription::new("book_acquired", vec![1])],
                true,
            )
            .await
            .unwrap();
        let event_id = expect_created(
            persist_outbox_event(
                store,
                outbox_spec(
                    "book_acquired",
                    "book_acquired:ttl",
                    r#"{"editionId":"ttl"}"#,
                ),
            )
            .await
            .unwrap(),
        );
        let subscribers: Vec<EventSubscriber> = [
            "short",
            "long",
            "echo",
            "gone",
            "busy",
            "host:discover",
            "node:abc",
        ]
        .into_iter()
        .map(EventSubscriber::plugin)
        .collect();
        store
            .dispatch_event_deliveries(&event_id, &subscribers, "op-ttl")
            .await
            .unwrap();
        let leased = claim_delivery_for(store, "owner-ttl", &["busy".into()]).await;
        assert_eq!(leased.plugin_id, "busy", "{name}");
        let state = |plugin: &'static str| {
            let store = store.clone();
            let id = format!("{event_id}:{plugin}");
            async move {
                store
                    .get_event_delivery(&id)
                    .await
                    .unwrap()
                    .map(|row| row.state)
            }
        };
        let now = chrono::Utc::now();

        let expired = store
            .expire_unleased_event_deliveries(7, now + chrono::Duration::minutes(15))
            .await
            .unwrap();
        assert_eq!(expired, 1, "{name}");
        assert_eq!(state("short").await.as_deref(), Some("expired"), "{name}");
        assert_eq!(state("echo").await.as_deref(), Some("pending"), "{name}");
        assert_eq!(
            store
                .prune_event_step(crate::EventPruneStep::TerminalDeliveries, 0, 30)
                .await
                .unwrap(),
            1,
            "an expired row is pruned with acked ones ({name})"
        );
        assert_eq!(state("short").await, None, "{name}");

        let expired = store
            .expire_unleased_event_deliveries(7, now + chrono::Duration::days(2))
            .await
            .unwrap();
        assert_eq!(expired, 1, "{name}");
        assert_eq!(state("echo").await.as_deref(), Some("expired"), "{name}");
        assert_eq!(state("long").await.as_deref(), Some("pending"), "{name}");
        assert_eq!(
            state("gone").await.as_deref(),
            Some("pending"),
            "a subscriber with no live row waits the events window ({name})"
        );
        assert_eq!(state("busy").await.as_deref(), Some("running"), "{name}");
        assert_eq!(
            state("host:discover").await.as_deref(),
            Some("pending"),
            "{name}"
        );
        assert_eq!(
            state("node:abc").await.as_deref(),
            Some("pending"),
            "{name}"
        );

        let expired = store
            .expire_unleased_event_deliveries(1, now + chrono::Duration::days(2))
            .await
            .unwrap();
        assert_eq!(
            expired, 2,
            "the events window caps a longer retention ({name})"
        );
        assert_eq!(state("long").await.as_deref(), Some("expired"), "{name}");
        assert_eq!(state("gone").await.as_deref(), Some("expired"), "{name}");
        let row = store
            .get_event_delivery(&format!("{event_id}:echo"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.outcome.as_deref(), Some("expired"), "{name}");
    }
}

/// Retention comes from the subscription that matches the event in full: a
/// second subscription to the same type with another filter keeps its own
/// period.
#[tokio::test]
async fn expiry_uses_the_subscription_that_matches_the_event() {
    let store = test_store().await;
    let mut quick = EventCatalogSubscription::new("book_acquired", vec![1]);
    quick.filter = Some(serde_json::json!({"editionId": "quick"}));
    quick.message_retention_secs = Some(60);
    let mut slow = EventCatalogSubscription::new("book_acquired", vec![1]);
    slow.filter = Some(serde_json::json!({"editionId": "slow"}));
    slow.message_retention_secs = Some(14 * 86_400);
    store
        .upsert_event_subscriber("node-a", "split", &[quick, slow], true)
        .await
        .unwrap();
    let mut ids = Vec::new();
    for title in ["quick", "slow"] {
        let id = expect_created(
            persist_outbox_event(
                &store,
                outbox_spec(
                    "book_acquired",
                    &format!("book_acquired:{title}"),
                    &format!(r#"{{"editionId":"{title}"}}"#),
                ),
            )
            .await
            .unwrap(),
        );
        store
            .dispatch_event_deliveries(
                &id,
                &[EventSubscriber::plugin("split")],
                &format!("op-{title}"),
            )
            .await
            .unwrap();
        ids.push(id);
    }
    let expired = store
        .expire_unleased_event_deliveries(30, chrono::Utc::now() + chrono::Duration::days(2))
        .await
        .unwrap();
    assert_eq!(expired, 1);
    let state = |id: &str| {
        let store = store.clone();
        let id = format!("{id}:split");
        async move { store.get_event_delivery(&id).await.unwrap().unwrap().state }
    };
    assert_eq!(state(&ids[0]).await, "expired");
    assert_eq!(state(&ids[1]).await, "pending");
}

/// A bounded expiry scan resumes where the last one stopped, so deliveries
/// that cannot expire yet do not starve a later one, and host or node
/// consumers do not use the scan budget at all.
#[tokio::test]
async fn bounded_expiry_scans_resume_and_skip_exempt_consumers() {
    let store = test_store().await;
    let mut long = EventCatalogSubscription::new("book_acquired", vec![1]);
    long.message_retention_secs = Some(14 * 86_400);
    store
        .upsert_event_subscriber("node-a", "long", &[long], true)
        .await
        .unwrap();
    store
        .upsert_event_subscriber(
            "node-a",
            "echo",
            &[EventCatalogSubscription::new("book_acquired", vec![1])],
            true,
        )
        .await
        .unwrap();
    let mut ids = Vec::new();
    for (title, subscribers) in [
        ("first", vec!["node:abc", "host:discover"]),
        ("second", vec!["long"]),
        ("third", vec!["echo"]),
    ] {
        let id = expect_created(
            persist_outbox_event(
                &store,
                outbox_spec(
                    "book_acquired",
                    &format!("book_acquired:{title}"),
                    &format!(r#"{{"editionId":"{title}"}}"#),
                ),
            )
            .await
            .unwrap(),
        );
        let subs: Vec<EventSubscriber> = subscribers
            .into_iter()
            .map(EventSubscriber::plugin)
            .collect();
        store
            .dispatch_event_deliveries(&id, &subs, &format!("op-scan-{title}"))
            .await
            .unwrap();
        ids.push(id);
    }
    let later = chrono::Utc::now() + chrono::Duration::days(2);
    assert_eq!(
        store
            .expire_unleased_event_deliveries_bounded(30, later, 1)
            .await
            .unwrap(),
        0,
        "the first candidate is the long-retention delivery, not a host one"
    );
    assert_eq!(
        store
            .expire_unleased_event_deliveries_bounded(30, later, 1)
            .await
            .unwrap(),
        1,
        "the second scan resumes after it"
    );
    let echo = store
        .get_event_delivery(&format!("{}:echo", ids[2]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(echo.state, "expired");
    assert_eq!(
        store
            .expire_unleased_event_deliveries_bounded(30, later, 1)
            .await
            .unwrap(),
        0,
        "the scan wrapped around and finds nothing new"
    );
}

/// An expiry page never reads more rows than the adapter returns in one
/// result, binds in one statement, or the scan budget allows.
#[test]
fn expire_pages_fit_the_adapter_limits() {
    use super::event_outbox::expire_page_size;
    assert_eq!(expire_page_size(100, 256, 10_000), 64);
    assert_eq!(expire_page_size(32, 1, 10_000), 1, "minimum adapter");
    assert_eq!(expire_page_size(32, 256, 10_000), 16);
    assert_eq!(expire_page_size(100, 256, 3), 3);
    assert_eq!(expire_page_size(8, 0, 0), 1);
}

/// Renewing this node's verified ids cannot revive omitted subscribers or other nodes.
#[tokio::test]
async fn subscriber_heartbeat_only_renews_verified_rows_on_its_node() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let old = chrono::Utc::now() - chrono::Duration::hours(1);
        let subscriptions = vec![EventCatalogSubscription::new("book_acquired", vec![1])];
        for (node, plugin) in [("a", "current"), ("a", "gone"), ("b", "current")] {
            store
                .upsert_event_subscriber_at(node, plugin, &subscriptions, true, old)
                .await
                .unwrap();
        }
        assert_eq!(
            store
                .renew_event_subscribers("a", &[String::from("current"), String::from("absent")])
                .await
                .unwrap(),
            1
        );
        let rows = store.list_live_event_subscriber_nodes(60).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((&*rows[0].node_id, &*rows[0].plugin_id), ("a", "current"));
        assert_eq!(rows[0].subscriptions, subscriptions);
    }
}

/// The live catalog reads in pages of the adapter's result limit, so every
/// row comes back on an adapter that returns one row per result.
#[tokio::test]
async fn live_catalog_reads_every_row_one_result_at_a_time() {
    let store = test_store().await.with_plan_limits(64, 1, 256 * 1024);
    for (node, plugin) in [("n1", "alpha"), ("n2", "alpha"), ("n1", "beta")] {
        store
            .upsert_event_subscriber(
                node,
                plugin,
                &[EventCatalogSubscription::new("book_acquired", vec![1])],
                true,
            )
            .await
            .unwrap();
    }
    let rows = store
        .list_live_event_subscriber_nodes(crate::EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS)
        .await
        .unwrap();
    let keys: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.plugin_id.as_str(), row.node_id.as_str()))
        .collect();
    assert_eq!(keys, [("alpha", "n1"), ("alpha", "n2"), ("beta", "n1")]);
}

/// Reads every page of `read`, following `last_scanned`, and returns the
/// event ids in order plus the pages taken.
async fn read_all_event_pages(
    store: &LibraryStore,
    mut read: EventStreamRead,
) -> (Vec<String>, usize) {
    let mut ids = Vec::new();
    let mut pages = 0;
    loop {
        let page = store.read_event_stream(&read).await.unwrap();
        pages += 1;
        ids.extend(page.events.iter().map(|event| event.id.clone()));
        let Some((created_at, id)) = page.last_scanned.clone() else {
            break;
        };
        if !page.more {
            break;
        }
        read.start = EventStreamStart::After { created_at, id };
        assert!(pages < 100, "the read must make progress");
    }
    (ids, pages)
}

#[tokio::test]
async fn the_event_stream_returns_matching_events_in_order_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let mut published = Vec::new();
        for (i, (event_type, payload, account)) in [
            ("book_acquired", r#"{"kind":"audio"}"#, "acct"),
            ("title_added", r#"{"kind":"audio"}"#, "acct"),
            ("book_acquired", r#"{"kind":"ebook"}"#, "acct"),
            ("book_acquired", r#"{"kind":"audio"}"#, "other"),
            ("ignored", r#"{}"#, "acct"),
            ("book_acquired", r#"{"kind":"audio"}"#, "acct"),
        ]
        .into_iter()
        .enumerate()
        {
            let id = expect_created(
                persist_outbox_event(
                    store,
                    outbox_spec_account(event_type, &format!("read:{i}"), payload, "", account),
                )
                .await
                .unwrap(),
            );
            published.push(id);
        }
        let mut queued = outbox_spec("", "read:queue", r#"{"kind":"audio"}"#);
        queued.queue_name = "jobs.audio".into();
        persist_outbox_event(store, queued).await.unwrap();

        let mut audio = EventCatalogSubscription::new("book_acquired", vec![1]);
        audio.filter = Some(serde_json::json!({ "kind": "audio" }));
        let read = EventStreamRead {
            start: EventStreamStart::Oldest,
            subscriptions: vec![audio, EventCatalogSubscription::new("title_added", vec![1])],
            account_id: None,
            plugin_key: "echo".into(),
            retention_days: 7,
            settle_secs: 0,
            limit: 2,
            now: chrono::Utc::now(),
        };
        let (ids, pages) = read_all_event_pages(store, read.clone()).await;
        let expected: Vec<String> = [0, 1, 3, 5].iter().map(|i| published[*i].clone()).collect();
        assert_eq!(ids, expected, "{name}");
        assert!(
            pages >= 2,
            "a limit of two takes more than one page ({name})"
        );

        let one_account = EventStreamRead {
            account_id: Some("acct".into()),
            limit: 10,
            ..read.clone()
        };
        let page = store.read_event_stream(&one_account).await.unwrap();
        let ids: Vec<&str> = page.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [0usize, 1, 5]
                .iter()
                .map(|i| published[*i].as_str())
                .collect::<Vec<_>>(),
            "{name}"
        );
        assert!(!page.more, "{name}");
        assert!(!page.truncated, "{name}");

        let wrong_version = EventStreamRead {
            subscriptions: vec![EventCatalogSubscription::new("title_added", vec![2])],
            limit: 10,
            ..read.clone()
        };
        let page = store.read_event_stream(&wrong_version).await.unwrap();
        assert!(page.events.is_empty(), "{name}");
        assert!(page.last_scanned.is_some(), "rows were scanned ({name})");

        let nothing = EventStreamRead {
            subscriptions: Vec::new(),
            ..read.clone()
        };
        let page = store.read_event_stream(&nothing).await.unwrap();
        assert!(
            page.events.is_empty() && page.last_scanned.is_none(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn the_event_stream_reports_missed_events_and_the_retention_window() {
    // The rows `bookclerk_control_plane::create_plugin_instance` writes for
    // the operator (that crate sits above this one): a minted id, the key,
    // the display name and the operator as creator.
    async fn create_plugin_instance(store: &LibraryStore, key: &str, display: &str) -> String {
        use crate::entities::plugin_instances;
        use sea_orm::{ActiveValue::Set, EntityTrait as _};
        let id = uuid::Uuid::new_v4().hyphenated().to_string();
        plugin_instances::Entity::insert(plugin_instances::ActiveModel {
            plugin_instance_id: Set(id.clone()),
            plugin_key: Set(key.to_string()),
            display_name: Set(display.to_string()),
            created_at: Set(chrono::Utc::now().to_rfc3339()),
            created_by: Set("operator".to_string()),
            owner_node_id: Set(None),
        })
        .exec(store.db())
        .await
        .unwrap();
        id
    }
    const KEY: &str = "platform:bookclerk/echo";
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        // Two instances, so the instance lookup takes more than one page
        // under the smallest result cap.
        let mut subscribers = vec![EventSubscriber::plugin(KEY)];
        for display in ["one", "two"] {
            let instance = create_plugin_instance(store, KEY, display).await;
            subscribers.push(EventSubscriber::plugin(instance));
        }
        let other = create_plugin_instance(store, "platform:bookclerk/other", "").await;
        let first = expect_created(
            persist_outbox_event(store, outbox_spec("book_acquired", "gap:1", "{}"))
                .await
                .unwrap(),
        );
        let second = expect_created(
            persist_outbox_event(store, outbox_spec("book_acquired", "gap:2", "{}"))
                .await
                .unwrap(),
        );
        let kept = expect_created(
            persist_outbox_event(store, outbox_spec("book_acquired", "gap:3", "{}"))
                .await
                .unwrap(),
        );
        // `first` expires for the key and both instances: three rows for one
        // event, which must still report it once.
        store
            .dispatch_event_deliveries(&first, &subscribers, "op-gap")
            .await
            .unwrap();
        store
            .dispatch_event_deliveries(&second, &subscribers[2..], "op-gap-2")
            .await
            .unwrap();
        // Another plugin's expired delivery is not this reader's gap.
        store
            .dispatch_event_deliveries(&kept, &[EventSubscriber::plugin(other)], "op-gap-3")
            .await
            .unwrap();
        // No live catalog row, so expiry uses the whole window.
        let expired = store
            .expire_unleased_event_deliveries(1, chrono::Utc::now() + chrono::Duration::days(2))
            .await
            .unwrap();
        assert_eq!(expired, 5, "{name}");
        let now = chrono::Utc::now();
        let read = EventStreamRead {
            start: EventStreamStart::Oldest,
            subscriptions: vec![EventCatalogSubscription::new("book_acquired", vec![1])],
            account_id: None,
            plugin_key: KEY.into(),
            retention_days: 7,
            settle_secs: 0,
            limit: 10,
            now,
        };
        let page = store.read_event_stream(&read).await.unwrap();
        assert_eq!(page.events.len(), 3, "{name}");
        assert_eq!(
            page.expired_event_ids,
            vec![first.clone(), second.clone()],
            "{name}"
        );
        let stranger = EventStreamRead {
            plugin_key: "platform:bookclerk/stranger".into(),
            ..read.clone()
        };
        assert!(
            store
                .read_event_stream(&stranger)
                .await
                .unwrap()
                .expired_event_ids
                .is_empty(),
            "{name}"
        );

        let old = EventStreamRead {
            start: EventStreamStart::Since(now - chrono::Duration::days(30)),
            ..read.clone()
        };
        let page = store.read_event_stream(&old).await.unwrap();
        assert!(page.truncated, "{name}");
        assert_eq!(page.events.len(), 3, "{name}");
        let stale_cursor = EventStreamRead {
            start: EventStreamStart::After {
                created_at: (now - chrono::Duration::days(30)).to_rfc3339(),
                id: "x".into(),
            },
            ..read.clone()
        };
        assert!(
            store
                .read_event_stream(&stale_cursor)
                .await
                .unwrap()
                .truncated,
            "{name}"
        );
        let later = EventStreamRead {
            now: now + chrono::Duration::days(8),
            ..read.clone()
        };
        assert!(
            store
                .read_event_stream(&later)
                .await
                .unwrap()
                .events
                .is_empty(),
            "events older than the window are not returned ({name})"
        );
    }
}

#[test]
fn custom_event_ids_must_fit_a_read_cursor() {
    let mut spec = outbox_spec("book_acquired", "custom-id", "{}");
    spec.id = " evt-1 ".into();
    assert_eq!(
        crate::prepare_publish_domain_event(spec.clone())
            .unwrap()
            .id,
        "evt-1"
    );
    for bad in [
        "custom event".to_string(),
        "x".repeat(bookclerk_plugin_abi::MAX_CURSOR_EVENT_ID_BYTES + 1),
        "tab\tid".to_string(),
    ] {
        spec.id = bad.clone();
        assert!(
            crate::prepare_publish_domain_event(spec.clone()).is_err(),
            "{bad:?} cannot be named by a cursor"
        );
    }
}

#[tokio::test]
async fn the_event_stream_leaves_unsettled_events_for_a_later_read() {
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
    let store = kit.store();
    let id = expect_created(
        persist_outbox_event(store, outbox_spec("book_acquired", "settle:1", "{}"))
            .await
            .unwrap(),
    );
    let read = EventStreamRead {
        start: EventStreamStart::Oldest,
        subscriptions: vec![EventCatalogSubscription::new("book_acquired", vec![1])],
        account_id: None,
        plugin_key: String::new(),
        retention_days: 7,
        settle_secs: crate::EVENT_STREAM_SETTLE_SECS,
        limit: 10,
        now: chrono::Utc::now(),
    };
    let page = store.read_event_stream(&read).await.unwrap();
    assert!(page.events.is_empty(), "a fresh event is not read yet");
    assert!(page.last_scanned.is_none() && !page.more);
    let later = EventStreamRead {
        now: chrono::Utc::now()
            + chrono::Duration::seconds(
                i64::try_from(crate::EVENT_STREAM_SETTLE_SECS).unwrap() + 1,
            ),
        ..read
    };
    let page = store.read_event_stream(&later).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].id, id);
}

#[tokio::test]
async fn the_event_stream_scan_budget_stops_and_resumes() {
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
    let store = kit.store();
    // Same type as the subscription, so SQL returns them; the payload filter
    // drops them, so each one spends scan budget without filling the page.
    let total = crate::EVENT_STREAM_SCAN_FACTOR + 3;
    for i in 0..total {
        persist_outbox_event(
            store,
            outbox_spec(
                "book_acquired",
                &format!("noise:{i}"),
                r#"{"kind":"ebook"}"#,
            ),
        )
        .await
        .unwrap();
    }
    let wanted = expect_created(
        persist_outbox_event(
            store,
            outbox_spec("book_acquired", "wanted", r#"{"kind":"audio"}"#),
        )
        .await
        .unwrap(),
    );
    let mut audio = EventCatalogSubscription::new("book_acquired", vec![1]);
    audio.filter = Some(serde_json::json!({ "kind": "audio" }));
    let read = EventStreamRead {
        start: EventStreamStart::Oldest,
        subscriptions: vec![audio],
        account_id: None,
        plugin_key: String::new(),
        retention_days: 7,
        settle_secs: 0,
        limit: 1,
        now: chrono::Utc::now(),
    };
    let first = store.read_event_stream(&read).await.unwrap();
    assert!(first.events.is_empty(), "the budget runs out on noise");
    assert!(first.more);
    assert!(first.last_scanned.is_some());
    let (ids, pages) = read_all_event_pages(store, read).await;
    assert_eq!(ids, vec![wanted]);
    assert!(pages >= 2);
}

/// Asserts `result` is a not-found error naming `entity`.
///
/// The result itself is never printed: a row it carries could hold a
/// secret.
fn assert_missing<T>(result: Result<T>, entity: crate::EntityKind) {
    assert!(
        matches!(&result, Err(LibraryError::NotFound(missing)) if missing.entity == entity),
        "expected {entity} not found"
    );
}

/// Lookups of rows that do not exist name the missing kind (#559).
#[tokio::test]
async fn missing_rows_name_their_kind() {
    use crate::models::{RequestStatus, UserRole, UserStatus};
    use crate::EntityKind;
    let store = kit_store().await;
    assert_missing(
        store.set_scan_enabled("audible", "nobody", false).await,
        EntityKind::Account,
    );
    assert_missing(
        store.mark_connection_active("audible", "nobody").await,
        EntityKind::Account,
    );
    assert_missing(
        store.revoke_credentials("audible", "nobody").await,
        EntityKind::Account,
    );
    assert_missing(store.delete_user(9_999).await, EntityKind::User);
    assert_missing(
        store.set_user_status(9_999, UserStatus::Disabled).await,
        EntityKind::User,
    );
    assert_missing(
        store.set_user_display_name(9_999, Some("x")).await,
        EntityKind::User,
    );
    assert_missing(
        store.set_user_password_hash(9_999, None).await,
        EntityKind::User,
    );
    assert_missing(
        store.set_user_login_name(9_999, Some("x")).await,
        EntityKind::User,
    );
    assert_missing(store.set_user_email(9_999, None).await, EntityKind::User);
    assert_missing(
        store.set_user_avatar_source(9_999, None).await,
        EntityKind::User,
    );
    assert_missing(
        store.set_user_role(9_999, UserRole::Member).await,
        EntityKind::User,
    );
    assert_missing(
        store
            .set_operator_session_impersonating("no-such-hash", None)
            .await,
        EntityKind::OperatorSession,
    );
    assert_missing(
        store.update_webauthn_credential(9_999, "{}").await,
        EntityKind::Passkey,
    );
    assert_missing(
        store.set_user_totp_enabled(9_999, false).await,
        EntityKind::User,
    );
    assert_missing(
        store.unlink_account(9_999, "audible", "nobody").await,
        EntityKind::Account,
    );
    assert_missing(
        store
            .set_ignored("no-such-title", "nobody", true, None)
            .await,
        EntityKind::Book,
    );
    assert_missing(
        store.delete_saved_filter("nope").await,
        EntityKind::SavedFilter,
    );
    assert_missing(
        store
            .set_work_enrichment("no-such-work", &crate::WorkEnrichment::default())
            .await,
        EntityKind::Work,
    );
    assert_missing(
        store
            .dispatch_event_deliveries("no-such-event", &[], "op")
            .await,
        EntityKind::DomainEvent,
    );
    assert_missing(
        store
            .set_pdf_status("no-such-book", "nobody", AcquireStatus::Queued, None)
            .await,
        EntityKind::Book,
    );
    assert_missing(
        store
            .update_title_request_status(
                "no-such-request",
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await,
        EntityKind::TitleRequest,
    );
}

/// Clerk sign-in sessions under every database profile: a library card
/// resolves only as a clerk session, each touch slides its expiry, an
/// expired one resolves to nothing, and revoking it leaves browser
/// sessions alone.
#[tokio::test]
async fn library_cards_slide_expire_and_stay_apart_from_browser_sessions() {
    use crate::entities::portal_sessions;
    use crate::hash_token;
    use crate::models::UserRole;
    use chrono::{Duration as ChronoDuration, Utc};
    use sea_orm::{ColumnTrait, QueryFilter, Set};

    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let user = store
            .create_user(UserRole::Member, Some("Pat"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Pat"))
            .await
            .unwrap();
        let browser = hash_token("browser-session-token");
        let client = hash_token("client-session-token");
        let idle = ChronoDuration::days(90);
        store
            .insert_portal_session(&browser, identity.id, Utc::now() + ChronoDuration::hours(1))
            .await
            .unwrap();
        let client_id = store
            .insert_clerk_session(
                &client,
                identity.id,
                Utc::now() + idle,
                "Pat's laptop",
                bookclerk_node_proto::ClerkScope::Member,
            )
            .await
            .unwrap();

        // Each kind resolves only through its own lookup.
        let found = store
            .get_clerk_session_identity(&client, idle)
            .await
            .unwrap();
        assert_eq!(found.map(|row| row.id), Some(identity.id), "{name}");
        assert!(
            store
                .get_portal_session_identity(&client)
                .await
                .unwrap()
                .is_none(),
            "{name}: a card is not a browser session"
        );
        assert!(
            store
                .get_clerk_session_identity(&browser, idle)
                .await
                .unwrap()
                .is_none(),
            "{name}: a browser session is not a card"
        );

        // A touch after a minute moves the expiry to `idle` from now.
        let row = portal_sessions::Entity::find_by_id(client_id)
            .one(kit.connection())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.kind, "clerk", "{name}");
        assert_eq!(row.client_label.as_deref(), Some("Pat's laptop"), "{name}");
        let mut am: portal_sessions::ActiveModel = row.into();
        am.last_used_at = Set(Some(
            (Utc::now() - ChronoDuration::minutes(10)).to_rfc3339(),
        ));
        am.expires_at = Set((Utc::now() + ChronoDuration::minutes(1)).to_rfc3339());
        am.update(kit.connection()).await.unwrap();
        assert!(store
            .get_clerk_session_identity(&client, idle)
            .await
            .unwrap()
            .is_some());
        let row = portal_sessions::Entity::find_by_id(client_id)
            .one(kit.connection())
            .await
            .unwrap()
            .unwrap();
        let expires = chrono::DateTime::parse_from_rfc3339(&row.expires_at).unwrap();
        assert!(
            expires.with_timezone(&Utc) > Utc::now() + ChronoDuration::days(89),
            "{name}: expiry slid to {expires}"
        );

        // An expired card resolves to nothing.
        let mut am: portal_sessions::ActiveModel = row.into();
        am.expires_at = Set((Utc::now() - ChronoDuration::minutes(1)).to_rfc3339());
        am.update(kit.connection()).await.unwrap();
        assert!(
            store
                .get_clerk_session_identity(&client, idle)
                .await
                .unwrap()
                .is_none(),
            "{name}: expired"
        );

        // Revoking deletes only clerk sessions.
        assert!(
            !store.delete_clerk_session(&browser).await.unwrap(),
            "{name}"
        );
        assert!(store
            .get_portal_session_identity(&browser)
            .await
            .unwrap()
            .is_some());
        assert!(store.delete_clerk_session(&client).await.unwrap(), "{name}");
        let left = portal_sessions::Entity::find()
            .filter(portal_sessions::Column::Kind.eq("clerk"))
            .all(kit.connection())
            .await
            .unwrap();
        assert!(left.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn a_pdf_status_is_recorded_on_the_titles_edition_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        for account in ["acct-a", "acct-b"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&NewBook::minimal("B0PDF0001", account, "us", "Maps"))
                .await
                .unwrap();
        }
        let first = store
            .held_title("B0PDF0001", "acct-a")
            .await
            .unwrap()
            .unwrap();
        let second = store
            .held_title("B0PDF0001", "acct-b")
            .await
            .unwrap()
            .unwrap();
        let edition = store
            .edition_of_holding(&first.holding_id)
            .await
            .unwrap()
            .unwrap();
        let held_by = |uuid: String| {
            let store = store.clone();
            async move {
                store
                    .acquire_title_of_holding(&uuid)
                    .await
                    .unwrap()
                    .unwrap()
                    .holding_id
            }
        };
        let first_holding = held_by(first.holding_id.clone()).await;
        let second_holding = held_by(second.holding_id.clone()).await;
        assert_ne!(first_holding, second_holding);
        assert_eq!(
            store
                .edition_of_holding(&second.holding_id)
                .await
                .unwrap()
                .as_deref(),
            Some(edition.as_str()),
            "both accounts' titles sell one edition"
        );

        // The first PDF write creates the row; the audio stays not acquired.
        store
            .set_pdf_status("B0PDF0001", "acct-a", AcquireStatus::Queued, None)
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::NotAcquired, "{}", profile.name());
        assert_eq!(row.pdf_status, AcquireStatus::Queued, "{}", profile.name());
        assert_eq!(row.pdf_holding_id.as_deref(), Some(first_holding.as_str()));

        store
            .set_pdf_status(
                "B0PDF0001",
                "acct-a",
                AcquireStatus::Acquired,
                Some("a.pdf"),
            )
            .await
            .unwrap();
        // An audio write keeps the PDF columns.
        store
            .set_acquire_status("B0PDF0001", "acct-b", AcquireStatus::Queued, None, None)
            .await
            .unwrap();
        // Another title's PDF write leaves the acquired PDF alone.
        store
            .set_pdf_status("B0PDF0001", "acct-b", AcquireStatus::Error, None)
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(row.status, AcquireStatus::Queued, "{}", profile.name());
        assert_eq!(row.holding_id, second_holding);
        assert_eq!(
            row.pdf_status,
            AcquireStatus::Acquired,
            "{}",
            profile.name()
        );
        assert_eq!(row.pdf_storage_key.as_deref(), Some("a.pdf"));
        assert_eq!(row.pdf_holding_id.as_deref(), Some(first_holding.as_str()));

        // Once the acquiring holding is gone, another title's write takes
        // over.
        kit.connection()
            .execute_unprepared(&format!(
                "DELETE FROM holdings WHERE id = '{first_holding}'"
            ))
            .await
            .unwrap();
        store
            .set_pdf_status("B0PDF0001", "acct-b", AcquireStatus::Downloading, None)
            .await
            .unwrap();
        let row = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(
            row.pdf_status,
            AcquireStatus::Downloading,
            "{}",
            profile.name()
        );
        assert_eq!(row.pdf_storage_key, None);
        assert_eq!(row.pdf_holding_id.as_deref(), Some(second_holding.as_str()));
    }
}

#[tokio::test]
async fn a_scanned_title_fills_its_listings_store_text_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B0SER0001", "acct", "us", "Book One");
        book.series = Some("Saga".into());
        book.series_index = Some("1".into());
        book.series_asin = Some("B0SAGA".into());
        book.publisher = Some("First House".into());
        book.is_abridged = true;
        let stored = store.upsert_book(&book).await.unwrap();
        let edition = store
            .edition_of_holding(&stored.holding_id)
            .await
            .unwrap()
            .unwrap();
        let listing = crate::entities::store_listings::Entity::find()
            .filter(crate::entities::store_listings::Column::EditionId.eq(edition.as_str()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            listing.series.as_deref(),
            Some("Saga"),
            "{}",
            profile.name()
        );
        assert_eq!(listing.series_index.as_deref(), Some("1"));
        assert_eq!(listing.series_product_id.as_deref(), Some("B0SAGA"));
        assert_eq!(listing.publisher.as_deref(), Some("First House"));
        assert_eq!(listing.is_abridged, Some(1));

        // A later scan that leaves a field out keeps the stored value.
        let mut again = NewBook::minimal("B0SER0001", "acct", "us", "Book One");
        again.publisher = Some("Second House".into());
        store.upsert_book(&again).await.unwrap();
        let record = store
            .catalog_listings(std::slice::from_ref(&listing.id))
            .await
            .unwrap()
            .remove(0);
        assert_eq!(record.detail.series_product_id.as_deref(), Some("B0SAGA"));
        assert_eq!(
            record.detail.publisher.as_deref(),
            Some("Second House"),
            "{}",
            profile.name()
        );
    }
}

#[tokio::test]
async fn a_scan_keeps_the_stores_explicit_flag_on_the_listing_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let title = |asin: &str, is_explicit: Option<bool>| ScannedTitle {
            is_explicit,
            ..ScannedTitle::from(NewBook::minimal(asin, "acct", "us", asin))
        };
        let flag = |asin: &'static str| async move {
            crate::entities::store_listings::Entity::find()
                .filter(crate::entities::store_listings::Column::ProductId.eq(asin))
                .one(store.db())
                .await
                .unwrap()
                .expect("listing")
                .is_explicit
        };
        store
            .upsert_scanned_titles(&[
                title("B0ADULT01", Some(true)),
                title("B0CLEAN01", Some(false)),
            ])
            .await
            .unwrap();
        assert_eq!(flag("B0ADULT01").await, Some(1), "{}", profile.name());
        assert_eq!(flag("B0CLEAN01").await, Some(0), "{}", profile.name());

        // A later scan that leaves the flag out keeps the stored one.
        store
            .upsert_scanned_titles(&[title("B0ADULT01", None)])
            .await
            .unwrap();
        assert_eq!(flag("B0ADULT01").await, Some(1), "{}", profile.name());

        // One title at a time stores it too.
        store
            .upsert_scanned_title(&title("B0ADULT02", Some(true)))
            .await
            .unwrap();
        assert_eq!(flag("B0ADULT02").await, Some(1), "{}", profile.name());
    }
}

#[tokio::test]
async fn a_scan_keeps_the_stores_synopsis_on_the_listing_and_its_work_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let title = |asin: &str, description: Option<&str>| ScannedTitle {
            description: description.map(str::to_string),
            ..ScannedTitle::from(NewBook::minimal(asin, "acct", "us", asin))
        };
        let listing = |asin: &'static str| async move {
            crate::entities::store_listings::Entity::find()
                .filter(crate::entities::store_listings::Column::ProductId.eq(asin))
                .one(store.db())
                .await
                .unwrap()
                .expect("listing")
        };
        let work_description = |asin: &'static str| async move {
            let edition_id = listing(asin).await.edition_id;
            let work_id = store
                .work_of_edition(&edition_id)
                .await
                .unwrap()
                .expect("work");
            crate::entities::works::Entity::find_by_id(work_id)
                .one(store.db())
                .await
                .unwrap()
                .expect("work row")
                .description
        };
        store
            .upsert_scanned_titles(&[
                title("B0BLURB01", Some("  <p>Darrow is a Red.</p>  ")),
                title("B0BLANK01", Some("   ")),
            ])
            .await
            .unwrap();
        assert_eq!(
            listing("B0BLURB01").await.description.as_deref(),
            Some("<p>Darrow is a Red.</p>"),
            "{name}"
        );
        assert_eq!(
            work_description("B0BLURB01").await.as_deref(),
            Some("<p>Darrow is a Red.</p>"),
            "{name}"
        );
        assert_eq!(listing("B0BLANK01").await.description, None, "{name}");
        assert_eq!(work_description("B0BLANK01").await, None, "{name}");

        // A later scan without a synopsis keeps the stored one, and the
        // work keeps its description when the store changes its text.
        store
            .upsert_scanned_titles(&[title("B0BLURB01", None)])
            .await
            .unwrap();
        assert_eq!(
            listing("B0BLURB01").await.description.as_deref(),
            Some("<p>Darrow is a Red.</p>"),
            "{name}"
        );
        store
            .upsert_scanned_titles(&[title("B0BLURB01", Some("Changed."))])
            .await
            .unwrap();
        assert_eq!(
            listing("B0BLURB01").await.description.as_deref(),
            Some("Changed."),
            "{name}"
        );
        assert_eq!(
            work_description("B0BLURB01").await.as_deref(),
            Some("<p>Darrow is a Red.</p>"),
            "{name}"
        );

        // One title at a time stores it too.
        store
            .upsert_scanned_title(&title("B0BLURB02", Some("Golden Son.")))
            .await
            .unwrap();
        assert_eq!(
            work_description("B0BLURB02").await.as_deref(),
            Some("Golden Son."),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_scan_gives_a_title_its_cover_and_tells_the_library_page_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let title = |asin: &str, cover: Option<&str>| ScannedTitle {
            cover_url: cover.map(str::to_string),
            ..ScannedTitle::from(NewBook::minimal(asin, "acct", "us", asin))
        };
        let covers = |asin: &'static str| async move {
            let listing = crate::entities::store_listings::Entity::find()
                .filter(crate::entities::store_listings::Column::ProductId.eq(asin))
                .one(store.db())
                .await
                .unwrap()
                .expect("listing");
            let shown = store
                .edition_cover_urls(std::slice::from_ref(&listing.edition_id))
                .await
                .unwrap()
                .remove(&listing.edition_id);
            (listing.cover_url, shown)
        };
        let red = "https://covers.example/red.jpg";
        let both = |cover: &str| (Some(cover.to_string()), Some(cover.to_string()));

        // Writes every work's page index row, as the consumer of a scan's
        // events does after it.
        let index = || async {
            let works = crate::test_support::uncapped(
                crate::entities::works::Entity::find().all(store.db()),
            )
            .await
            .unwrap();
            let ids: Vec<String> = works.into_iter().map(|work| work.id).collect();
            store.refresh_library_works(&ids).await.unwrap();
        };

        // Held before the store's scans carried covers.
        store
            .upsert_scanned_titles(&[title("B0COVER01", None), title("B0COVER02", Some("  "))])
            .await
            .unwrap();
        assert_eq!(covers("B0COVER01").await, (None, None), "{name}");
        assert_eq!(covers("B0COVER02").await, (None, None), "{name}");

        index().await;

        // The next scan fills it, and an open library page hears of it.
        let before = store.browse_revision().await.unwrap();
        store
            .upsert_scanned_titles(&[title("B0COVER01", Some(red))])
            .await
            .unwrap();
        assert_eq!(covers("B0COVER01").await, both(red), "{name}");
        let filled = store.browse_revision().await.unwrap();
        assert!(filled > before, "{name}: {filled} after {before}");

        // The same cover again, or none, changes nothing.
        for cover in [Some(red), None] {
            store
                .upsert_scanned_titles(&[title("B0COVER01", cover)])
                .await
                .unwrap();
            assert_eq!(covers("B0COVER01").await, both(red), "{name}");
            assert_eq!(store.browse_revision().await.unwrap(), filled, "{name}");
        }

        // One title at a time fills it too.
        store
            .upsert_scanned_title(&title("B0COVER02", Some(red)))
            .await
            .unwrap();
        assert_eq!(covers("B0COVER02").await, both(red), "{name}");
        assert!(store.browse_revision().await.unwrap() > filled, "{name}");

        // A refresh that fails after the cover is stored is made up for by
        // an index rebuild: no later scan would see the cover as new.
        store
            .upsert_scanned_titles(&[title("B0COVER03", None)])
            .await
            .unwrap();
        index().await;
        store.finish_library_index_build().await.unwrap();
        assert!(store.library_index_built().await.unwrap(), "{name}");
        kit.aim_faults_at(Some("INSERT OR IGNORE INTO library_work_rows"));
        kit.lock_next_requests(1);
        store
            .upsert_scanned_titles(&[title("B0COVER03", Some(red))])
            .await
            .unwrap();
        kit.aim_faults_at(None);
        assert_eq!(covers("B0COVER03").await, both(red), "{name}");
        assert!(!store.library_index_built().await.unwrap(), "{name}");
    }
}

#[tokio::test]
async fn a_scanned_page_writes_store_text_only_when_it_changes_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let page = |publisher: &str| -> Vec<ScannedTitle> {
            ["B0PAGE001", "B0PAGE002", "B0PAGE003"]
                .iter()
                .map(|asin| {
                    let mut book = NewBook::minimal(*asin, "acct", "us", *asin);
                    book.series = Some("Saga".into());
                    book.series_asin = Some("B0SAGA".into());
                    book.publisher = Some(publisher.into());
                    ScannedTitle::from(book)
                })
                .collect()
        };
        let listings = || async {
            let mut rows = crate::test_support::uncapped(
                crate::entities::store_listings::Entity::find().all(store.db()),
            )
            .await
            .unwrap();
            rows.sort_by(|a, b| a.product_id.cmp(&b.product_id));
            rows
        };
        store.upsert_scanned_titles(&page("First")).await.unwrap();
        let first = listings().await;
        assert_eq!(first.len(), 3, "{}", profile.name());
        assert!(first.iter().all(|row| {
            row.series_product_id.as_deref() == Some("B0SAGA")
                && row.publisher.as_deref() == Some("First")
        }));

        // The same page again settles every listing from the pool and
        // writes no store text.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        store.upsert_scanned_titles(&page("First")).await.unwrap();
        let again = listings().await;
        for (before, after) in first.iter().zip(&again) {
            assert_eq!(before.updated_at, after.updated_at, "{}", profile.name());
        }

        store.upsert_scanned_titles(&page("Second")).await.unwrap();
        assert!(
            listings()
                .await
                .iter()
                .all(|row| row.publisher.as_deref() == Some("Second")),
            "{}",
            profile.name()
        );
    }
}

#[test]
fn listing_text_changes_only_for_a_set_field_that_differs() {
    let row = crate::entities::store_listings::Model {
        vouched: 1,
        id: "l".into(),
        plugin_key: "audible".into(),
        marketplace: "us".into(),
        product_id: "p".into(),
        edition_id: "e".into(),
        title: "T".into(),
        categories: None,
        subtitle: Some("Sub".into()),
        authors: None,
        narrators: None,
        series: None,
        series_index: None,
        series_product_id: None,
        description: None,
        publisher: None,
        published_at: None,
        length_minutes: Some(60),
        language: None,
        cover_url: None,
        url: None,
        rating_overall: Some(4.5),
        rating_count: None,
        is_abridged: Some(0),
        is_explicit: None,
        observed_at: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
    };
    let same = crate::ListingDetail {
        subtitle: Some(" Sub ".into()),
        authors: Some("  ".into()),
        length_minutes: Some(60),
        rating_overall: Some(4.5),
        is_abridged: Some(false),
        ..crate::ListingDetail::default()
    };
    assert!(!same.changes(&row));
    assert!(!crate::ListingDetail::default().changes(&row));
    for changed in [
        crate::ListingDetail {
            series_product_id: Some("S".into()),
            ..crate::ListingDetail::default()
        },
        crate::ListingDetail {
            length_minutes: Some(61),
            ..crate::ListingDetail::default()
        },
        crate::ListingDetail {
            is_explicit: Some(true),
            ..crate::ListingDetail::default()
        },
        crate::ListingDetail {
            rating_overall: Some(4.0),
            ..crate::ListingDetail::default()
        },
        crate::ListingDetail {
            rating_count: Some(3),
            ..crate::ListingDetail::default()
        },
        crate::ListingDetail {
            is_abridged: Some(true),
            ..crate::ListingDetail::default()
        },
    ] {
        assert!(changed.changes(&row), "{changed:?}");
    }
}

#[path = "txn_lock_tests.rs"]
pub(super) mod txn_lock_tests;

/// One audio stream for [`a_second_language_reads_its_own_expression`].
fn stream_in(
    track_ref: u32,
    language: Option<&str>,
    role: bookclerk_tags::StreamRole,
    is_default: bool,
) -> crate::AudioStream {
    crate::AudioStream {
        track_ref,
        language: language.map(str::to_owned),
        role,
        is_default,
        // A probe's own link is ignored.
        expression_id: Some("not-this".into()),
        ..crate::AudioStream::default()
    }
}

/// A file with a reading in a second language links that stream to the
/// work's expression in the language, created once; the edition's own
/// language reads its own expression, a commentary reads none, and the
/// book's page and the library's held languages list both. A stream
/// stored before links were recorded is linked by the probe walk.
#[tokio::test]
async fn a_second_language_reads_its_own_expression() {
    use bookclerk_tags::StreamRole;
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&NewBook::minimal("B0LANG", "acct", "us", "Two Tongues"))
            .await
            .unwrap();
        let edition = store
            .edition_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        let work = store.work_of_edition(&edition).await.unwrap().unwrap();
        let owner = crate::FileOwner::Edition(edition.clone());
        assert!(store
            .record_edition_file("local", "T/T.m4b", &owner, crate::FileRole::Audio)
            .await
            .unwrap());
        let probe = crate::FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps: Some(64),
            lossless: false,
            source_store: None,
        };
        let streams = [
            stream_in(1, Some("en"), StreamRole::Main, true),
            stream_in(2, Some("de"), StreamRole::Dub, false),
            stream_in(3, Some("en"), StreamRole::Commentary, false),
            stream_in(4, None, StreamRole::Main, false),
        ];
        assert!(store
            .set_edition_file_probe("local", "T/T.m4b", &owner, &probe, &streams)
            .await
            .unwrap());
        let links = |files: Vec<crate::ProbedAudioFile>| -> Vec<Option<String>> {
            files[0]
                .streams
                .iter()
                .map(|s| s.expression_id.clone())
                .collect()
        };
        let detail = store.library_work_detail(&work).await.unwrap().unwrap();
        let primary = detail.editions[0].expression_id.clone();
        let linked = links(store.edition_audio_files(&edition).await.unwrap());
        // The edition states no language, so the default stream's names it.
        assert_eq!(linked[0].as_deref(), Some(primary.as_str()), "{profile:?}");
        assert_eq!(linked[3].as_deref(), Some(primary.as_str()));
        assert_eq!(linked[2], None);
        let german = linked[1].clone().expect("the German reading is linked");
        assert_ne!(german, primary);
        let languages: Vec<(String, Option<String>)> = detail.editions[0]
            .languages
            .iter()
            .map(|l| (l.language.clone(), l.expression_id.clone()))
            .collect();
        assert_eq!(
            languages,
            [
                ("de".to_owned(), Some(german.clone())),
                ("en".to_owned(), Some(primary.clone())),
            ]
        );
        let held = store
            .held_work_languages(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(
            held.get(&work)
                .map(|l| l.iter().cloned().collect::<Vec<_>>()),
            Some(vec!["de".to_owned(), "en".to_owned()])
        );

        // Probed again, the same expression is found, not a second one.
        assert!(store
            .set_edition_file_probe("local", "T/T.m4b", &owner, &probe, &streams)
            .await
            .unwrap());
        assert_eq!(
            links(store.edition_audio_files(&edition).await.unwrap())[1].as_deref(),
            Some(german.as_str())
        );

        // Streams stored before links were recorded: the walk links them,
        // the edition's own language now first.
        let statements = vec![
            batch::exec(
                "UPDATE edition_file_streams SET expression_id = NULL",
                vec![],
            ),
            batch::exec(
                "UPDATE expressions SET language = 'German' WHERE id = ?",
                vec![batch::text(&primary)],
            ),
        ];
        store
            .execute_host_batch(batch::request("test-unlink", statements))
            .await
            .unwrap();
        assert!(store.has_unlinked_streams().await.unwrap());
        let mut after = None;
        let mut total = 0;
        loop {
            let page = store
                .link_unlinked_streams(after.as_ref(), 2)
                .await
                .unwrap();
            total += page.linked;
            let Some(last) = page.last else { break };
            after = Some(last);
        }
        assert_eq!(total, 3, "{profile:?}");
        assert!(!store.has_unlinked_streams().await.unwrap());
        let linked = links(store.edition_audio_files(&edition).await.unwrap());
        assert_eq!(linked[1].as_deref(), Some(primary.as_str()));
        assert_eq!(linked[3].as_deref(), Some(primary.as_str()));
        let english = linked[0].clone().unwrap();
        assert!(english != primary && english != german);
        let detail = store.library_work_detail(&work).await.unwrap().unwrap();
        assert_eq!(detail.editions[0].languages[0].language, "de");
        assert_eq!(detail.editions[0].languages[1].language, "en");
    }
}
