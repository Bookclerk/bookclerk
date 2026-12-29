//! What is said in the stored recordings, as plugins read it through
//! `env.LIBRARY`, under every database profile.

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{PluginErrorCode, RecordingVector, MAX_FINGERPRINT_FILES};
use bookclerk_transcript::passages::VECTOR_FORMAT;
use bookclerk_transcript::plan::Mode;
use sea_orm::{ActiveModelTrait as _, ActiveValue::Set, EntityTrait as _};

use super::plugin_fingerprints_tests::{digest, library, many_files, Recorded};
use crate::entities::edition_files;
use crate::test_support::Profile;
use crate::{
    FileRole, LibraryStore, NewCopyTranscript, NewFileTranscript, NewVector, VectorSpace,
    VECTOR_KIND_TRANSCRIPT,
};

/// The space the tests' vectors are in, at `revision`.
fn space(revision: &str) -> VectorSpace {
    VectorSpace {
        model: "@embedder/tiny".into(),
        revision: revision.into(),
        packs: "en".into(),
    }
}

/// The bytes of a vector that says `n`.
fn vector(n: u8) -> Vec<u8> {
    [f32::from(n), 1.0]
        .iter()
        .flat_map(|number| number.to_le_bytes())
        .collect()
}

/// The `written_at` of the file at `key` on `local`.
async fn written_at(store: &LibraryStore, key: &str) -> String {
    edition_files::Entity::find_by_id(("local".to_owned(), key.to_owned()))
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .written_at
}

/// Stores a transcript of the files at `keys`, a minute each and half of it
/// listened to, and returns its write id.
async fn hear(store: &LibraryStore, edition: &str, mode: Mode, keys: &[&str]) -> String {
    let mut files = Vec::new();
    let mut offset_ms = 0;
    for key in keys {
        files.push(NewFileTranscript {
            destination: "local".into(),
            storage_key: (*key).into(),
            written_at: written_at(store, key).await,
            transcript_key: format!("{key}.transcript.jsonl"),
            offset_ms,
            duration_ms: 60_000,
            covered_ms: 30_000,
            words: 75,
        });
        offset_ms += 60_000;
    }
    let transcript = NewCopyTranscript {
        edition_id: edition,
        mode,
        readable: true,
        model: "@transcriber/tiny",
        revision: "t1",
        files: &files,
    };
    assert!(store.store_copy_transcript(&transcript).await.unwrap());
    store.edition_transcript(edition).await.unwrap()[0]
        .write_id
        .clone()
}

/// Stores the vector that says `n` for the transcript `write` of `edition`.
async fn embed(store: &LibraryStore, edition: &str, write: &str, revision: &str, n: u8) {
    let row = NewVector {
        target_id: edition,
        vector: &vector(n),
        text_hash: write,
    };
    store
        .put_vectors(VECTOR_KIND_TRANSCRIPT, &space(revision), 2, &[row])
        .await
        .unwrap();
}

/// Every vector listed, read `limit` at a time.
async fn listed(store: &LibraryStore, limit: u32) -> Vec<RecordingVector> {
    let mut vectors = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..40 {
        let page = CheckedPage {
            cursor: cursor.as_deref(),
            limit,
        };
        let page = store.plugin_vectors(page).await.unwrap();
        assert!(page.vectors.len() <= usize::try_from(limit).unwrap());
        vectors.extend(page.vectors);
        cursor = page.cursor;
        if cursor.is_none() {
            return vectors;
        }
    }
    panic!("the walk does not end");
}

/// A file of a copy bought at `audible`, `order`th to play.
fn part(key: &str, order: i64, print: usize) -> Recorded<'_> {
    Recorded {
        role: FileRole::Part,
        order: Some(order),
        copy: Some(("mp3", "original")),
        store: Some("audible"),
        ..Recorded::whole(key, print)
    }
}

#[tokio::test]
async fn a_recording_is_named_by_what_its_files_sound_like() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        // The order they play in is not the order of their names.
        part("A/z.mp3", 1, 7).of(&store, edition).await;
        part("A/a.mp3", 2, 8).of(&store, edition).await;
        let write = hear(&store, edition, Mode::Sample, &["A/z.mp3", "A/a.mp3"]).await;
        assert!(listed(&store, 10).await.is_empty(), "no vector yet");
        embed(&store, edition, &write, "r1", 3).await;
        assert_eq!(
            listed(&store, 10).await,
            [RecordingVector {
                edition_id: edition.clone(),
                store: Some("audible".into()),
                files: vec![digest(7), digest(8)],
                model: "@embedder/tiny".into(),
                revision: "r1".into(),
                format: VECTOR_FORMAT,
                sampled: true,
                covered_ms: 60_000,
                vector: vector(3),
            }],
            "{profile:?}"
        );
        // Heard again in full, it has no vector until it is embedded again.
        let write = hear(&store, edition, Mode::Full, &["A/z.mp3", "A/a.mp3"]).await;
        assert!(listed(&store, 10).await.is_empty(), "{profile:?}");
        embed(&store, edition, &write, "r1", 4).await;
        let [again] = <[_; 1]>::try_from(listed(&store, 10).await).unwrap();
        assert!(!again.sampled);
        assert_eq!(again.vector, vector(4));
    }
}

#[tokio::test]
async fn a_recording_is_listed_only_with_prints_of_what_was_heard() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        part("A/1.mp3", 1, 7).of(&store, edition).await;
        Recorded {
            print: None,
            ..part("A/2.mp3", 2, 0)
        }
        .of(&store, edition)
        .await;
        let write = hear(&store, edition, Mode::Full, &["A/1.mp3", "A/2.mp3"]).await;
        embed(&store, edition, &write, "r1", 1).await;
        assert!(listed(&store, 10).await.is_empty(), "a file has no print");

        // Heard alone the first file is a recording of its own, until other
        // bytes are written there.
        let write = hear(&store, edition, Mode::Full, &["A/1.mp3"]).await;
        embed(&store, edition, &write, "r1", 1).await;
        assert_eq!(listed(&store, 10).await.len(), 1, "{profile:?}");
        let row = edition_files::Entity::find_by_id(("local".to_owned(), "A/1.mp3".to_owned()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut row: edition_files::ActiveModel = row.into();
        row.written_at = Set("2031-02-01T00:00:00+00:00".to_owned());
        row.update(store.db()).await.unwrap();
        assert!(listed(&store, 10).await.is_empty(), "{profile:?}");
    }
}

#[tokio::test]
async fn a_recording_that_lost_a_file_is_not_listed_as_what_is_left() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 1).await;
        let edition = &editions[0];
        part("A/1.mp3", 1, 7).of(&store, edition).await;
        part("A/2.mp3", 2, 8).of(&store, edition).await;
        let write = hear(&store, edition, Mode::Full, &["A/1.mp3", "A/2.mp3"]).await;
        embed(&store, edition, &write, "r1", 1).await;
        assert_eq!(listed(&store, 10).await.len(), 1, "{profile:?}");

        edition_files::Entity::delete_by_id(("local".to_owned(), "A/2.mp3".to_owned()))
            .exec(store.db())
            .await
            .unwrap();
        let left = store.edition_transcript(edition).await.unwrap();
        assert_eq!(left.len(), 1, "the other file's text stays, {profile:?}");
        assert!(listed(&store, 10).await.is_empty(), "{profile:?}");
    }
}

#[tokio::test]
async fn an_upload_or_a_copy_from_two_stores_names_no_store() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 2).await;
        // No library copy: its store is only what a probe guessed.
        Recorded {
            copy: None,
            ..part("A/1.mp3", 1, 1)
        }
        .of(&store, &editions[0])
        .await;
        part("B/1.mp3", 1, 2).of(&store, &editions[1]).await;
        Recorded {
            store: Some("libro"),
            ..part("B/2.mp3", 2, 3)
        }
        .of(&store, &editions[1])
        .await;
        for (edition, keys) in editions
            .iter()
            .zip([&["A/1.mp3"][..], &["B/1.mp3", "B/2.mp3"]])
        {
            let write = hear(&store, edition, Mode::Full, keys).await;
            embed(&store, edition, &write, "r1", 1).await;
        }
        let stores: Vec<_> = listed(&store, 10)
            .await
            .into_iter()
            .map(|entry| entry.store)
            .collect();
        assert_eq!(stores, [None, None], "{profile:?}");
    }
}

#[tokio::test]
async fn a_walk_reads_every_vector_once() {
    for profile in Profile::ALL {
        let (store, editions) = library(profile, 5).await;
        let keys = ["0.m4b", "1.m4b", "2.m4b", "3.m4b", "4.m4b"];
        for (n, (edition, key)) in editions.iter().zip(keys).enumerate() {
            let print = Recorded {
                print: (n != 1).then_some(n),
                ..Recorded::whole(key, n)
            };
            print.of(&store, edition).await;
            let write = hear(&store, edition, Mode::Sample, &[key]).await;
            embed(&store, edition, &write, "r1", 1).await;
            embed(&store, edition, &write, "r2", 2).await;
        }
        let all: Vec<(String, String)> = [0, 2, 3, 4]
            .into_iter()
            .flat_map(|n| ["r1", "r2"].map(|revision| (editions[n].clone(), revision.to_owned())))
            .collect();
        for limit in [1, 3, 32] {
            let read: Vec<(String, String)> = listed(&store, limit)
                .await
                .into_iter()
                .map(|entry| (entry.edition_id, entry.revision))
                .collect();
            assert_eq!(read, all, "{limit} at a time under {profile:?}");
        }
        let page = CheckedPage {
            cursor: Some("bm9uZQ"),
            limit: 1,
        };
        let refused = store.plugin_vectors(page).await.unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::InvalidCursor);
    }
}

#[tokio::test]
async fn a_page_ends_before_it_names_too_many_files() {
    let (store, editions) = library(Profile::FirstParty, 3).await;
    let most = usize::try_from(MAX_FINGERPRINT_FILES).unwrap();
    // The first book is in more files than a copy may have, and the other
    // two do not fit one page together.
    for (edition, files) in editions.iter().zip([most + 1, most / 2 + 1, most / 2]) {
        let keys = many_files(&store, edition, files).await;
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let write = hear(&store, edition, Mode::Sample, &keys).await;
        embed(&store, edition, &write, "r1", 1).await;
    }
    let first = CheckedPage {
        cursor: None,
        limit: 32,
    };
    let first = store.plugin_vectors(first).await.unwrap();
    let second = CheckedPage {
        cursor: first.cursor.as_deref(),
        limit: 32,
    };
    let second = store.plugin_vectors(second).await.unwrap();
    let files = [&first, &second].map(|page| {
        let files: Vec<usize> = page.vectors.iter().map(|entry| entry.files.len()).collect();
        files
    });
    assert_eq!(files, [vec![most / 2 + 1], vec![most / 2]]);
    assert_eq!(second.cursor, None);
}
