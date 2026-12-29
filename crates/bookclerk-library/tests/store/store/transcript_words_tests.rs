//! The stored words of transcripts, under every database profile and on
//! PostgreSQL (the `postgres_` tests).

use super::*;
use crate::entities::{domain_events, edition_transcript_words as words};
use crate::store::tests::postgres_test_store;
use crate::store::transcripts::{NewCopyTranscript, NewFileTranscript};
use crate::test_support::{sqlite::memory, Profile};
use bookclerk_transcript::plan::Mode;
use bookclerk_transcript::words::SpokenWords;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

/// Adds a book called `title` with one audio file and returns its edition.
async fn edition(store: &LibraryStore, title: &str) -> String {
    store
        .upsert_account("libro", "acct", "us", None, true, "libro")
        .await
        .unwrap();
    let mut book = crate::NewBook::minimal(format!("id-{title}"), "acct", "us", title);
    book.source = "libro".into();
    book.plugin_key = "libro".into();
    let book = store.upsert_book(&book).await.unwrap();
    let edition = store
        .edition_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    let owner = crate::FileOwner::Edition(edition.clone());
    assert!(store
        .record_edition_file("local", &key(title), &owner, crate::FileRole::Audio)
        .await
        .unwrap());
    edition
}

/// Storage key of the audio of `title`.
fn key(title: &str) -> String {
    format!("{title}/{title}.m4b")
}

/// Stores a transcript of the one audio file of `edition` (called
/// `title`) and returns its write id.
async fn transcribe(store: &LibraryStore, edition: &str, title: &str) -> String {
    let (storage_key, written_at) = store
        .edition_audio_stamps(edition, "local")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(store
        .store_copy_transcript(&NewCopyTranscript {
            edition_id: edition,
            mode: Mode::Sample,
            readable: true,
            model: "@transcriber/parakeet-tdt-v3",
            revision: "sha256:0a1b",
            files: &[NewFileTranscript {
                destination: "local".into(),
                storage_key,
                written_at,
                transcript_key: format!("{}.transcript.jsonl", key(title)),
                offset_ms: 0,
                duration_ms: 60_000,
                covered_ms: 30_000,
                words: 75,
            }],
        })
        .await
        .unwrap());
    store.edition_transcript(edition).await.unwrap()[0]
        .write_id
        .clone()
}

/// The words of `text`.
fn said(text: &str) -> SpokenWords {
    let mut words = SpokenWords::default();
    words.add_text(text);
    words
}

/// The editions on `local` whose transcript has no words stored.
async fn uncounted(store: &LibraryStore) -> Vec<String> {
    store
        .transcripts_without_words(&["local".to_string()], None, 100)
        .await
        .unwrap()
}

/// The stored words of `edition`.
async fn stored(store: &LibraryStore, edition: &str) -> Option<SpokenWords> {
    store
        .transcript_words(&[edition.to_owned()])
        .await
        .unwrap()
        .remove(edition)
}

/// How many `edition_updated` events say the transcript of `edition`
/// changed.
async fn announced(store: &LibraryStore, edition: &str) -> usize {
    domain_events::Entity::find()
        .filter(domain_events::Column::EventType.eq("edition_updated"))
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .filter(|event| {
            let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
            payload["editionId"] == edition
                && payload["fields"] == serde_json::json!(["transcript"])
        })
        .count()
}

#[tokio::test]
async fn the_words_follow_their_transcript() {
    for profile in Profile::ALL {
        the_words_follow_their_transcript_on(
            memory(profile).await.into_store(),
            &format!("{profile:?}"),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_the_words_follow_their_transcript() {
    the_words_follow_their_transcript_on(postgres_test_store().await, "postgres").await;
}

/// Stores, reads, replaces and removes words on `store`. `on` names the
/// database in a failure.
#[allow(clippy::too_many_lines)]
async fn the_words_follow_their_transcript_on(store: LibraryStore, on: &str) {
    let emma = &edition(&store, "Emma").await;
    let persuasion = &edition(&store, "Persuasion").await;
    assert!(uncounted(&store).await.is_empty(), "{on}");
    let first = transcribe(&store, emma, "Emma").await;
    transcribe(&store, persuasion, "Persuasion").await;
    let mut both = vec![emma.clone(), persuasion.clone()];
    both.sort();
    assert_eq!(uncounted(&store).await, both, "{on}");
    assert_eq!(
        store
            .transcripts_without_words(&["local".to_string()], Some(&both[0]), 1)
            .await
            .unwrap(),
        both[1..],
        "{on}"
    );
    for elsewhere in [vec![], vec!["other".to_string()]] {
        assert!(store
            .transcripts_without_words(&elsewhere, None, 100)
            .await
            .unwrap()
            .is_empty());
    }

    // More words than one batch of segments carries.
    let mut long = SpokenWords::default();
    for n in 0..25_000 {
        long.add_text(&format!("{n:05}{} handsome", "x".repeat(n % 9)));
    }
    assert!(long.to_segments().len() > 5);
    assert!(
        store
            .store_transcript_words(emma, &first, &long)
            .await
            .unwrap(),
        "{on}"
    );
    assert_eq!(stored(&store, emma).await.as_ref(), Some(&long), "{on}");
    assert_eq!(stored(&store, persuasion).await, None, "{on}");
    assert_eq!(uncounted(&store).await, vec![persuasion.clone()], "{on}");
    assert_eq!(announced(&store, emma).await, 1, "{on}");
    // The first page of segments of a transcript that leaves before the
    // next one is read.
    let ids = [emma.clone()];
    let mut read = store.word_segments(&ids).await.unwrap();
    read.truncate(1);
    assert_eq!(
        store.whole_words(&ids, read.clone()).await.unwrap().len(),
        1
    );
    assert_eq!(store.prune_orphan_transcript_words().await.unwrap(), 0);

    // Words that lack their first segment, or that nobody wrote, are not
    // read.
    let row = |seq| words::Entity::find_by_id((emma.clone(), first.clone(), seq));
    let whole = row(0).one(store.db()).await.unwrap().unwrap();
    words::Entity::delete_by_id((emma.clone(), first.clone(), 0))
        .exec(store.db())
        .await
        .unwrap();
    assert_eq!(stored(&store, emma).await, None, "{on}");
    let broken = words::Model {
        data: vec![9, 9],
        ..whole
    };
    words::Entity::insert(words::ActiveModel::from(broken))
        .exec_without_returning(store.db())
        .await
        .unwrap();
    assert_eq!(stored(&store, emma).await, None, "{on}");

    // A transcript made again: the words of the one before are not read,
    // not even those a reader had begun with, and cannot be stored any more.
    let second = transcribe(&store, emma, "Emma").await;
    assert!(
        store.whole_words(&ids, read).await.unwrap().is_empty(),
        "{on}"
    );
    assert_eq!(stored(&store, emma).await, None, "{on}");
    assert_eq!(uncounted(&store).await, both, "{on}");
    assert!(!store
        .store_transcript_words(emma, &first, &said("too late"))
        .await
        .unwrap());
    assert!(store
        .store_transcript_words(emma, &second, &said("handsome clever and rich"))
        .await
        .unwrap());
    assert_eq!(
        stored(&store, emma).await,
        Some(said("handsome clever and rich")),
        "{on}"
    );
    // The earlier words went with that write.
    assert_eq!(
        words::Entity::find().all(store.db()).await.unwrap().len(),
        1,
        "{on}"
    );
    assert_eq!(announced(&store, emma).await, 2, "{on}");

    // A transcript in which no word was said is not asked for again.
    let write = store.edition_transcript(persuasion).await.unwrap()[0]
        .write_id
        .clone();
    assert!(store
        .store_transcript_words(persuasion, &write, &SpokenWords::default())
        .await
        .unwrap());
    assert!(uncounted(&store).await.is_empty(), "{on}");

    // The words of a transcript that is gone go too, and it is said so.
    store.forget_copy_transcript(emma).await.unwrap();
    assert_eq!(stored(&store, emma).await, None, "{on}");
    assert_eq!(store.prune_orphan_transcript_words().await.unwrap(), 1);
    assert_eq!(store.prune_orphan_transcript_words().await.unwrap(), 0);
    assert_eq!(announced(&store, emma).await, 3, "{on}");
    assert_eq!(announced(&store, persuasion).await, 1, "{on}");
}

#[tokio::test]
async fn a_work_holds_the_words_of_its_editions() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let emma = edition(&store, "Emma").await;
    let work = store.work_of_edition(&emma).await.unwrap().unwrap();
    let spoken = || async {
        store
            .work_search_document(&work)
            .await
            .unwrap()
            .1
            .unwrap()
            .spoken
    };
    assert!(spoken().await.is_empty());
    let write = transcribe(&store, &emma, "Emma").await;
    let words = said("Emma Woodhouse, handsome, clever, and rich");
    assert!(store
        .store_transcript_words(&emma, &write, &words)
        .await
        .unwrap());
    assert_eq!(spoken().await, words);
}
