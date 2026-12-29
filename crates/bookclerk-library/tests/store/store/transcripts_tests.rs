//! Stored transcripts, under every database profile and on PostgreSQL
//! (the `postgres_` tests, which CI runs against a disposable database).

use super::*;
use crate::store::tests::postgres_test_store;
use crate::test_support::{sqlite::memory, Profile};
use bookclerk_transcript::plan::Mode;
use sea_orm::{ActiveModelTrait, EntityTrait, Set};

/// A cutoff after every row a test writes.
const LATER: &str = "9999-01-01T00:00:00Z";

/// The model the tests store transcripts under.
const MODEL: &str = "@transcriber/parakeet-tdt-v3";

/// Adds a book called `title` and returns its edition.
async fn edition(store: &LibraryStore, title: &str) -> String {
    store
        .upsert_account("libro", "acct", "us", None, true, "libro")
        .await
        .unwrap();
    let mut book = crate::NewBook::minimal(format!("id-{title}"), "acct", "us", title);
    book.source = "libro".into();
    book.plugin_key = "libro".into();
    book.authors = Some("Jane Austen".into());
    book.narrators = Some("Rosamund Pike".into());
    book.series = Some("The Austen Collection".into());
    let book = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// Records a probed audio file of `edition` at `key` on `local` and
/// returns its `written_at`.
async fn probed_file(store: &LibraryStore, edition: &str, key: &str) -> String {
    let owner = crate::FileOwner::Edition(edition.to_owned());
    assert!(store
        .record_edition_file("local", key, &owner, crate::FileRole::Audio)
        .await
        .unwrap());
    let unprobed = store
        .unprobed_audio_files(&["local".to_string()], LATER, None, 100)
        .await
        .unwrap()
        .into_iter()
        .find(|file| file.storage_key == key)
        .unwrap();
    let probe = crate::FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(64),
        lossless: false,
        source_store: None,
    };
    assert!(store
        .set_backfilled_file_probe(&unprobed, &probe, &[])
        .await
        .unwrap());
    unprobed.written_at
}

/// What the job would store for the audio at `key`.
fn heard(key: &str, written_at: &str, offset_ms: u64) -> NewFileTranscript {
    NewFileTranscript {
        destination: "local".into(),
        storage_key: key.into(),
        written_at: written_at.into(),
        transcript_key: format!("{key}.transcript.jsonl"),
        offset_ms,
        duration_ms: 60_000,
        covered_ms: 30_000,
        words: 75,
    }
}

/// A transcript of `files` in `mode`.
fn of<'a>(edition: &'a str, mode: Mode, files: &'a [NewFileTranscript]) -> NewCopyTranscript<'a> {
    NewCopyTranscript {
        edition_id: edition,
        mode,
        readable: true,
        model: MODEL,
        revision: "sha256:0a1b",
        files,
    }
}

/// The editions on `local` with no transcript.
async fn untranscribed(store: &LibraryStore) -> Vec<String> {
    store
        .untranscribed_editions(&["local".to_string()], LATER, None, 100)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_transcript_names_every_file_of_its_copy() {
    for profile in Profile::ALL {
        a_transcript_names_every_file_of_its_copy_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_transcript_names_every_file_of_its_copy() {
    a_transcript_names_every_file_of_its_copy_on(postgres_test_store().await, "postgres").await;
}

/// Stores, reads, replaces and forgets a transcript on `store`. `on` names the database in a failure.
async fn a_transcript_names_every_file_of_its_copy_on(store: LibraryStore, on: &str) {
    let first = edition(&store, "Emma").await;
    let second = edition(&store, "Persuasion").await;
    // More files than one write batch carries.
    let mut files = Vec::new();
    for part in 0..20_u64 {
        let key = format!("Emma/part {part:02}.m4b");
        let written_at = probed_file(&store, &first, &key).await;
        files.push(heard(&key, &written_at, part * 60_000));
    }
    probed_file(&store, &second, "Persuasion/Persuasion.m4b").await;
    let mut both = [first.clone(), second.clone()];
    both.sort();
    assert_eq!(untranscribed(&store).await, both);
    // A page, and the page after it.
    let page = store
        .untranscribed_editions(&["local".to_string()], LATER, None, 1)
        .await
        .unwrap();
    assert_eq!(page, both[..1]);
    let next = store
        .untranscribed_editions(&["local".to_string()], LATER, Some(&page[0]), 1)
        .await
        .unwrap();
    assert_eq!(next, both[1..]);
    // Nothing on a destination the caller cannot read, nor of audio
    // still settling.
    assert!(store
        .untranscribed_editions(&[], LATER, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .untranscribed_editions(&["s3".to_string()], LATER, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .untranscribed_editions(&["local".to_string()], "2000-01-01T00:00:00Z", None, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store.edition_transcript(&first).await.unwrap().is_empty());

    assert!(store
        .store_copy_transcript(&of(&first, Mode::Sample, &files))
        .await
        .unwrap());
    assert_eq!(untranscribed(&store).await, std::slice::from_ref(&second));
    let read = store.edition_transcript(&first).await.unwrap();
    assert_eq!(read.len(), 20, "{on}");
    assert!(read
        .windows(2)
        .all(|pair| pair[0].offset_ms < pair[1].offset_ms));
    let one = &read[3];
    assert_eq!(one.storage_key, "Emma/part 03.m4b");
    assert_eq!(
        one.transcript_key.as_deref(),
        Some("Emma/part 03.m4b.transcript.jsonl")
    );
    assert_eq!(one.mode, Mode::Sample);
    assert!(one.readable);
    assert_eq!(one.model, MODEL);
    assert_eq!(one.revision, "sha256:0a1b");
    assert_eq!(
        (one.offset_ms, one.duration_ms, one.covered_ms, one.words),
        (180_000, 60_000, 30_000, 75)
    );

    // A second transcript replaces the first, also with fewer files.
    let whole = [NewFileTranscript {
        transcript_key: String::new(),
        covered_ms: 60_000,
        words: 0,
        ..files[0].clone()
    }];
    assert!(store
        .store_copy_transcript(&of(&first, Mode::Full, &whole))
        .await
        .unwrap());
    let read = store.edition_transcript(&first).await.unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].mode, Mode::Full);
    assert_eq!(read[0].transcript_key, None);

    // A job that could not finish writing the files forgets the rows.
    store.forget_copy_transcript(&first).await.unwrap();
    assert!(store.edition_transcript(&first).await.unwrap().is_empty());
    assert_eq!(untranscribed(&store).await, both);
    assert!(store
        .store_copy_transcript(&of(&first, Mode::Full, &whole))
        .await
        .unwrap());

    // The rows leave with their audio file.
    crate::entities::edition_files::Entity::delete_by_id((
        "local".to_owned(),
        "Emma/part 00.m4b".to_owned(),
    ))
    .exec(store.db())
    .await
    .unwrap();
    assert!(store.edition_transcript(&first).await.unwrap().is_empty());
    assert_eq!(untranscribed(&store).await, both);
}

#[tokio::test]
async fn two_writers_leave_one_transcript() {
    for profile in Profile::ALL {
        two_writers_leave_one_transcript_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_two_writers_leave_one_transcript() {
    two_writers_leave_one_transcript_on(postgres_test_store().await, "postgres").await;
}

/// Publishes two writes of one edition at once on `store`. `on` names the database in a failure.
async fn two_writers_leave_one_transcript_on(store: LibraryStore, on: &str) {
    let emma = edition(&store, "Emma").await;
    let first_at = probed_file(&store, &emma, "Emma/Emma.m4b").await;
    let second_at = probed_file(&store, &emma, "Emma/part 2.m4b").await;
    let first = [heard("Emma/Emma.m4b", &first_at, 0)];
    let second = [heard("Emma/part 2.m4b", &second_at, 0)];

    // Two nodes describe two copies at once: whichever publishes
    // last is the transcript, and nothing of the other stays.
    for _ in 0..8 {
        let (sampled, whole) = (
            of(&emma, Mode::Sample, &first),
            of(&emma, Mode::Full, &second),
        );
        let (one, other) = tokio::join!(
            store.store_copy_transcript(&sampled),
            store.store_copy_transcript(&whole),
        );
        assert!(one.unwrap() || other.unwrap(), "{on}");
        let read = store.edition_transcript(&emma).await.unwrap();
        assert_eq!(read.len(), 1, "{on}");
    }
}

#[tokio::test]
async fn a_copy_that_changed_keeps_no_transcript() {
    for profile in Profile::ALL {
        a_copy_that_changed_keeps_no_transcript_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_copy_that_changed_keeps_no_transcript() {
    a_copy_that_changed_keeps_no_transcript_on(postgres_test_store().await, "postgres").await;
}

/// Refuses the transcript of a copy that changed on `store`. `on` names the database in a failure.
async fn a_copy_that_changed_keeps_no_transcript_on(store: LibraryStore, on: &str) {
    let emma = edition(&store, "Emma").await;
    let other = edition(&store, "Persuasion").await;
    let written_at = probed_file(&store, &emma, "Emma/Emma.m4b").await;
    let second_at = probed_file(&store, &emma, "Emma/part 2.m4b").await;
    let files = [
        heard("Emma/Emma.m4b", &written_at, 0),
        heard("Emma/part 2.m4b", &second_at, 60_000),
    ];

    // One file was written again since the job read it.
    let row = crate::entities::edition_files::Entity::find_by_id((
        "local".to_owned(),
        "Emma/part 2.m4b".to_owned(),
    ))
    .one(store.db())
    .await
    .unwrap()
    .unwrap();
    let mut row: crate::entities::edition_files::ActiveModel = row.into();
    row.written_at = Set("2031-01-01T00:00:00+00:00".to_owned());
    row.update(store.db()).await.unwrap();
    assert!(!store
        .store_copy_transcript(&of(&emma, Mode::Sample, &files))
        .await
        .unwrap());
    assert!(store.edition_transcript(&emma).await.unwrap().is_empty());
    assert_eq!(
        untranscribed(&store).await,
        std::slice::from_ref(&emma),
        "{on}"
    );

    // Audio of another edition is not this one's to describe.
    assert!(!store
        .store_copy_transcript(&of(&other, Mode::Sample, &files[..1]))
        .await
        .unwrap());
    assert!(store.edition_transcript(&other).await.unwrap().is_empty());

    // An unreadable copy is remembered, so the walk passes it by.
    let unreadable = NewCopyTranscript {
        readable: false,
        model: "",
        revision: "",
        ..of(&emma, Mode::Sample, &files[..1])
    };
    assert!(store.store_copy_transcript(&unreadable).await.unwrap());
    let read = store.edition_transcript(&emma).await.unwrap();
    assert_eq!(read.len(), 1);
    assert!(!read[0].readable);
    assert!(untranscribed(&store).await.is_empty());

    // Written again, the copy may be readable now: the walk tries it.
    let row = crate::entities::edition_files::Entity::find_by_id((
        "local".to_owned(),
        "Emma/Emma.m4b".to_owned(),
    ))
    .one(store.db())
    .await
    .unwrap()
    .unwrap();
    let mut row: crate::entities::edition_files::ActiveModel = row.into();
    row.written_at = Set("2031-02-01T00:00:00+00:00".to_owned());
    row.update(store.db()).await.unwrap();
    assert_eq!(
        untranscribed(&store).await,
        std::slice::from_ref(&emma),
        "{on}"
    );
}

#[tokio::test]
async fn an_unreadable_copy_is_tried_again_when_any_file_changes() {
    for profile in Profile::ALL {
        an_unreadable_copy_is_tried_again_when_any_file_changes_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_an_unreadable_copy_is_tried_again_when_any_file_changes() {
    an_unreadable_copy_is_tried_again_when_any_file_changes_on(
        postgres_test_store().await,
        "postgres",
    )
    .await;
}

/// Lists an unreadable copy again once one of its files changed on `store`. `on` names the database in a failure.
async fn an_unreadable_copy_is_tried_again_when_any_file_changes_on(store: LibraryStore, on: &str) {
    let emma = edition(&store, "Emma").await;
    let first_at = probed_file(&store, &emma, "Emma/Emma.m4b").await;
    let second_at = probed_file(&store, &emma, "Emma/part 2.m4b").await;
    let files = [
        heard("Emma/Emma.m4b", &first_at, 0),
        heard("Emma/part 2.m4b", &second_at, 60_000),
    ];
    let unreadable = NewCopyTranscript {
        readable: false,
        model: "",
        revision: "",
        ..of(&emma, Mode::Sample, &files)
    };
    assert!(store.store_copy_transcript(&unreadable).await.unwrap());
    assert!(untranscribed(&store).await.is_empty(), "{on}");

    // "Could not be read" was said of the whole copy: one file of
    // it written again is reason to listen again, though the row of
    // the other still matches its file.
    let row = crate::entities::edition_files::Entity::find_by_id((
        "local".to_owned(),
        "Emma/part 2.m4b".to_owned(),
    ))
    .one(store.db())
    .await
    .unwrap()
    .unwrap();
    let mut row: crate::entities::edition_files::ActiveModel = row.into();
    row.written_at = Set("2031-02-01T00:00:00+00:00".to_owned());
    row.update(store.db()).await.unwrap();
    assert_eq!(
        untranscribed(&store).await,
        std::slice::from_ref(&emma),
        "{on}"
    );
}

#[tokio::test]
async fn a_full_transcript_is_wanted_until_one_is_stored() {
    for profile in Profile::ALL {
        a_full_transcript_is_wanted_until_one_is_stored_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_full_transcript_is_wanted_until_one_is_stored() {
    a_full_transcript_is_wanted_until_one_is_stored_on(postgres_test_store().await, "postgres")
        .await;
}

/// Follows a request for a full transcript on `store`. `on` names the database in a failure.
async fn a_full_transcript_is_wanted_until_one_is_stored_on(store: LibraryStore, on: &str) {
    let emma = edition(&store, "Emma").await;
    let written_at = probed_file(&store, &emma, "Emma/Emma.m4b").await;
    let files = [heard("Emma/Emma.m4b", &written_at, 0)];
    let here = ["local".to_string()];
    assert_eq!(
        store.edition_audio_stamps(&emma, "local").await.unwrap(),
        [("Emma/Emma.m4b".to_string(), written_at.clone())]
    );
    assert!(store
        .edition_audio_stamps(&emma, "s3")
        .await
        .unwrap()
        .is_empty());
    assert!(!store
        .request_full_transcript("no-such-edition")
        .await
        .unwrap());
    assert!(!store.full_transcript_requested(&emma).await.unwrap());
    assert!(store
        .full_transcripts_wanted(&here, None, 10)
        .await
        .unwrap()
        .is_empty());
    // Asking twice is asking once.
    assert!(store.request_full_transcript(&emma).await.unwrap());
    assert!(store.request_full_transcript(&emma).await.unwrap());
    assert!(store.full_transcript_requested(&emma).await.unwrap());
    assert_eq!(
        store
            .full_transcripts_wanted(&here, None, 10)
            .await
            .unwrap(),
        std::slice::from_ref(&emma),
        "{on}"
    );
    assert!(store
        .full_transcripts_wanted(&here, Some(&emma), 10)
        .await
        .unwrap()
        .is_empty());
    // Nothing is wanted of a node that holds none of its audio.
    assert!(store
        .full_transcripts_wanted(&[], None, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .full_transcripts_wanted(&["s3".to_string()], None, 10)
        .await
        .unwrap()
        .is_empty());
    // A sample does not answer it; a full transcript does.
    assert!(store
        .store_copy_transcript(&of(&emma, Mode::Sample, &files))
        .await
        .unwrap());
    assert_eq!(
        store
            .full_transcripts_wanted(&here, None, 10)
            .await
            .unwrap(),
        std::slice::from_ref(&emma)
    );
    assert!(store
        .store_copy_transcript(&of(&emma, Mode::Full, &files))
        .await
        .unwrap());
    assert!(store
        .full_transcripts_wanted(&here, None, 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_transcript_wants_vectors_until_its_write_has_them() {
    for profile in Profile::ALL {
        a_transcript_wants_vectors_until_its_write_has_them_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_transcript_wants_vectors_until_its_write_has_them() {
    a_transcript_wants_vectors_until_its_write_has_them_on(
        postgres_test_store().await,
        "PostgreSQL",
    )
    .await;
}

/// The editions on `local` whose transcript has no vectors in `space`.
async fn unembedded(store: &LibraryStore, space: &crate::VectorSpace) -> Vec<String> {
    store
        .transcripts_without_vectors(&["local".to_string()], space, None, 100)
        .await
        .unwrap()
}

/// Stores the book vector and one window vector of `edition`'s
/// transcript in `space`, stamped with the transcript's write.
async fn embed(store: &LibraryStore, space: &crate::VectorSpace, edition: &str) -> String {
    let write_id = store.edition_transcript(edition).await.unwrap()[0]
        .write_id
        .clone();
    let section = crate::section_target(edition, &write_id, 0);
    let vector = 1.0_f32.to_le_bytes();
    for (kind, target_id) in [
        (crate::VECTOR_KIND_SECTION, section.as_str()),
        (crate::VECTOR_KIND_TRANSCRIPT, edition),
    ] {
        store
            .put_vectors(
                kind,
                space,
                1,
                &[crate::NewVector {
                    target_id,
                    vector: &vector,
                    text_hash: &write_id,
                }],
            )
            .await
            .unwrap();
    }
    write_id
}

async fn a_transcript_wants_vectors_until_its_write_has_them_on(store: LibraryStore, on: &str) {
    let space = crate::VectorSpace {
        model: "@embedder/bekko".into(),
        revision: "r1".into(),
        packs: "en".into(),
    };
    let next = crate::VectorSpace {
        revision: "r2".into(),
        ..space.clone()
    };
    let mut editions = Vec::new();
    for title in ["Emma", "Persuasion", "Sanditon", "Lady Susan"] {
        let edition = edition(&store, title).await;
        let key = format!("{title}.m4b");
        let written_at = probed_file(&store, &edition, &key).await;
        editions.push((edition, key, written_at));
    }
    editions.sort();
    let [(emma, emma_key, emma_at), (persuasion, persuasion_key, persuasion_at), (silent, silent_key, silent_at), (unreadable, unreadable_key, unreadable_at)] =
        editions.as_slice()
    else {
        panic!("four editions");
    };
    // Nothing is wanted of an edition with no transcript, one in which
    // nothing was said, or one that could not be decoded.
    assert!(unembedded(&store, &space).await.is_empty(), "{on}");
    let mut nothing_said = heard(silent_key, silent_at, 0);
    nothing_said.words = 0;
    nothing_said.transcript_key = String::new();
    assert!(store
        .store_copy_transcript(&of(silent, Mode::Sample, &[nothing_said]))
        .await
        .unwrap());
    let mut undecoded = of(unreadable, Mode::Sample, &[]);
    let rows = [NewFileTranscript {
        words: 0,
        covered_ms: 0,
        transcript_key: String::new(),
        ..heard(unreadable_key, unreadable_at, 0)
    }];
    undecoded.readable = false;
    undecoded.files = &rows;
    assert!(
        store.store_copy_transcript(&undecoded).await.unwrap(),
        "{on}"
    );
    assert!(unembedded(&store, &space).await.is_empty(), "{on}");

    for (edition, key, written_at) in [
        (emma, emma_key, emma_at),
        (persuasion, persuasion_key, persuasion_at),
    ] {
        assert!(store
            .store_copy_transcript(&of(edition, Mode::Sample, &[heard(key, written_at, 0)]))
            .await
            .unwrap());
    }
    assert_eq!(
        unembedded(&store, &space).await,
        vec![emma.clone(), persuasion.clone()],
        "{on}"
    );
    // The list is read in pages, and only for destinations the caller
    // can read.
    assert_eq!(
        store
            .transcripts_without_vectors(&["local".to_string()], &space, Some(emma), 1)
            .await
            .unwrap(),
        vec![persuasion.clone()],
        "{on}"
    );
    assert!(
        store
            .transcripts_without_vectors(&["other".to_string()], &space, None, 100)
            .await
            .unwrap()
            .is_empty(),
        "{on}"
    );
    assert!(
        store
            .transcripts_without_vectors(&[], &space, None, 100)
            .await
            .unwrap()
            .is_empty(),
        "{on}"
    );

    // Vectors of the transcript's write settle it, in their space only.
    let first_write = embed(&store, &space, emma).await;
    assert_eq!(
        unembedded(&store, &space).await,
        vec![persuasion.clone()],
        "{on}"
    );
    assert_eq!(
        unembedded(&store, &next).await,
        vec![emma.clone(), persuasion.clone()],
        "{on}"
    );
    assert_eq!(
        store.prune_orphan_transcript_vectors().await.unwrap(),
        0,
        "{on}"
    );

    // A transcript made again wants vectors again, and the earlier
    // write's vectors go; another kind's vector with the same stamp
    // stays.
    store
        .put_vectors(
            crate::VECTOR_KIND_TEXT,
            &space,
            1,
            &[crate::NewVector {
                target_id: "text",
                vector: &1.0_f32.to_le_bytes(),
                text_hash: &first_write,
            }],
        )
        .await
        .unwrap();
    assert!(store
        .store_copy_transcript(&of(emma, Mode::Full, &[heard(emma_key, emma_at, 0)]))
        .await
        .unwrap());
    assert_eq!(
        unembedded(&store, &space).await,
        vec![emma.clone(), persuasion.clone()],
        "{on}"
    );
    assert_eq!(
        store.prune_orphan_transcript_vectors().await.unwrap(),
        2,
        "{on}"
    );
    let second_write = embed(&store, &space, emma).await;
    assert_ne!(first_write, second_write, "{on}");
    assert_eq!(
        store.prune_orphan_transcript_vectors().await.unwrap(),
        0,
        "{on}"
    );
    let section = crate::section_target(emma, &second_write, 0);
    assert_eq!(section, format!("{emma}:{second_write}:0"), "{on}");
    let kept = store
        .vector_text_hashes(crate::VECTOR_KIND_SECTION, &space, &[section])
        .await
        .unwrap();
    assert_eq!(
        kept.values().collect::<Vec<_>>(),
        vec![&second_write],
        "{on}"
    );
    assert_eq!(
        store
            .vector_text_hashes(crate::VECTOR_KIND_TEXT, &space, &["text".to_string()])
            .await
            .unwrap()
            .len(),
        1,
        "{on}"
    );

    // A search reads the vectors of standing transcripts, each under its
    // work.
    let work = store.work_of_edition(emma).await.unwrap().unwrap();
    let said = store.transcript_vectors_in(&space).await.unwrap();
    assert_eq!(said.len(), 1, "{on}");
    assert_eq!(said[0].0, work, "{on}");
    let (count, stored) = store.transcript_vector_coverage(&space).await.unwrap();
    assert_eq!(count, 1, "{on}");
    assert_eq!(
        store.transcript_vector_coverage(&next).await.unwrap(),
        (0, stored),
        "{on}"
    );
    // A vector that takes the place of another is told by its own count,
    // since the clock of the node that wrote it may be behind.
    embed(&store, &space, emma).await;
    assert_eq!(
        store.transcript_vector_coverage(&space).await.unwrap(),
        (1, stored + 1),
        "{on}"
    );

    // A forgotten transcript leaves vectors of no transcript.
    store.forget_copy_transcript(emma).await.unwrap();
    assert!(
        store
            .transcript_vectors_in(&space)
            .await
            .unwrap()
            .is_empty(),
        "{on}"
    );
    assert_eq!(
        store.transcript_vector_coverage(&space).await.unwrap(),
        (0, stored + 1),
        "{on}"
    );
    assert_eq!(
        unembedded(&store, &space).await,
        vec![persuasion.clone()],
        "{on}"
    );
    assert_eq!(
        store.prune_orphan_transcript_vectors().await.unwrap(),
        2,
        "{on}"
    );
}

#[tokio::test]
async fn the_names_a_reading_says_are_read_in_order() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let emma = edition(&store, "Emma").await;
        let names = store.edition_spoken_names(&emma).await.unwrap();
        assert_eq!(names[0], "Emma", "{profile:?}");
        for name in ["The Austen Collection", "Jane Austen", "Rosamund Pike"] {
            assert!(names.iter().any(|read| read == name), "{name} in {names:?}");
        }
        assert!(store
            .edition_spoken_names("no-such-edition")
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn an_edition_is_by_the_authors_of_its_work() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let emma = edition(&store, "Emma").await;
        assert_eq!(
            store.edition_authors(&emma).await.unwrap(),
            vec!["Jane Austen".to_owned()],
            "{profile:?}: the narrator is not an author"
        );
        assert!(store
            .edition_authors("no-such-edition")
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn malformed_transcripts_are_refused() {
    let store = memory(Profile::FirstParty).await.into_store();
    let emma = edition(&store, "Emma").await;
    let written_at = probed_file(&store, &emma, "Emma/Emma.m4b").await;
    let file = heard("Emma/Emma.m4b", &written_at, 0);
    let good = [file.clone()];
    let long_model = "m".repeat(193);
    let covered_past_the_end = [NewFileTranscript {
        covered_ms: 60_001,
        ..file.clone()
    }];
    let too_long = [NewFileTranscript {
        duration_ms: u64::MAX,
        ..file.clone()
    }];
    let many = vec![file.clone(); MAX_TRANSCRIPT_FILES + 1];
    let bad = [
        of("", Mode::Sample, &good),
        of(&emma, Mode::Sample, &[]),
        of(&emma, Mode::Sample, &many),
        of(&emma, Mode::Sample, &covered_past_the_end),
        of(&emma, Mode::Sample, &too_long),
        NewCopyTranscript {
            model: &long_model,
            ..of(&emma, Mode::Sample, &good)
        },
        NewCopyTranscript {
            revision: "two\nlines",
            ..of(&emma, Mode::Sample, &good)
        },
    ];
    for transcript in bad {
        assert!(matches!(
            store.store_copy_transcript(&transcript).await,
            Err(LibraryError::Invalid(_))
        ));
    }
    assert!(store.edition_transcript(&emma).await.unwrap().is_empty());
}
