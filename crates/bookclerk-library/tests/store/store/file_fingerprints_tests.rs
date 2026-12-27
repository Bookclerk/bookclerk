//! Stored audio fingerprints, under every database profile.

use super::*;
use crate::test_support::{sqlite::memory, Profile};
use sea_orm::{ActiveModelTrait, EntityTrait, Set};

/// A cutoff after every row a test writes.
const LATER: &str = "9999-01-01T00:00:00Z";

/// The algorithm the tests store prints under.
const ALGORITHM: &str = "chromaprint-1";

/// A lowercase hex digest made of one repeated hex digit.
fn digest(digit: char) -> String {
    std::iter::repeat_n(digit, 64).collect()
}

/// Records a probed audio file at `key` on `local` and returns it as the
/// walk lists it.
async fn probed_file(store: &LibraryStore, key: &str) -> UnprintedFile {
    let owner = crate::FileOwner::Edition(format!("ed-{key}"));
    assert!(store
        .record_edition_file("local", key, &owner, crate::FileRole::Audio)
        .await
        .unwrap());
    let destinations = ["local".to_string()];
    let unprobed = store
        .unprobed_audio_files(&destinations, LATER, None, 100)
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
    let stream = crate::AudioStream {
        duration_ms: Some(60_000),
        ..crate::AudioStream::default()
    };
    assert!(store
        .set_backfilled_file_probe(&unprobed, &probe, std::slice::from_ref(&stream))
        .await
        .unwrap());
    UnprintedFile {
        destination: unprobed.destination,
        storage_key: unprobed.storage_key,
        owner: unprobed.owner,
        written_at: unprobed.written_at,
    }
}

/// The unprinted files on `local`, by key.
async fn unprinted(store: &LibraryStore) -> Vec<String> {
    store
        .unprinted_audio_files(&["local".to_string()], ALGORITHM, LATER, None, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|file| file.storage_key)
        .collect()
}

/// Sets the file row's `written_at`, as a rewrite of the file does.
async fn rewrite(store: &LibraryStore, key: &str, written_at: &str) {
    let row =
        crate::entities::edition_files::Entity::find_by_id(("local".to_owned(), key.to_owned()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
    let mut row: crate::entities::edition_files::ActiveModel = row.into();
    row.written_at = Set(written_at.to_owned());
    row.update(store.db()).await.unwrap();
}

#[tokio::test]
async fn a_print_is_stored_whole_and_read_back() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let file = probed_file(&store, "A/A.m4b").await;
        assert_eq!(unprinted(&store).await, ["A/A.m4b"]);
        assert_eq!(
            store.file_fingerprint("local", "A/A.m4b").await.unwrap(),
            FilePrintState::Missing
        );
        // More bytes than one write batch or one inline read holds: the
        // segments go and come back in several round trips.
        let segments: Vec<Vec<u8>> = (0..9u8)
            .map(|i| vec![i + 1; MAX_PRINT_SEGMENT_BYTES - usize::from(i)])
            .collect();
        let hex = digest('a');
        let print = NewFilePrint {
            algorithm: ALGORITHM,
            hashes: 9 * 2048,
            duration_ms: 4_563_000,
            digest: &hex,
            segments: &segments,
        };
        assert!(store.store_file_fingerprint(&file, &print).await.unwrap());
        let FilePrintState::Stored(read) =
            store.file_fingerprint("local", "A/A.m4b").await.unwrap()
        else {
            panic!("no print under {profile:?}");
        };
        assert_eq!(read.algorithm, ALGORITHM);
        assert_eq!(read.hashes, 9 * 2048);
        assert_eq!(read.duration_ms, 4_563_000);
        assert_eq!(read.digest, hex);
        assert_eq!(read.segments, segments);
        assert!(unprinted(&store).await.is_empty());

        // A print of another algorithm counts as none for the walk.
        let other = store
            .unprinted_audio_files(&["local".to_string()], "chromaprint-9", LATER, None, 10)
            .await
            .unwrap();
        assert_eq!(other.len(), 1);

        // A second print of the key replaces the first.
        let short = [vec![7u8; 10]];
        let hex = digest('b');
        let again = NewFilePrint {
            algorithm: ALGORITHM,
            hashes: 3,
            duration_ms: 400,
            digest: &hex,
            segments: &short,
        };
        assert!(store.store_file_fingerprint(&file, &again).await.unwrap());
        let FilePrintState::Stored(read) =
            store.file_fingerprint("local", "A/A.m4b").await.unwrap()
        else {
            panic!("no second print under {profile:?}");
        };
        assert_eq!(read.segments, short);
        assert_eq!(read.digest, hex);
    }
}

#[tokio::test]
async fn a_print_describes_only_the_bytes_it_was_made_from() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let file = probed_file(&store, "B/B.mp3").await;
        let segments = [vec![1u8; 32], vec![2u8; 16]];
        let hex = digest('c');
        let print = NewFilePrint {
            algorithm: ALGORITHM,
            hashes: 5000,
            duration_ms: 619_000,
            digest: &hex,
            segments: &segments,
        };
        // The file was rewritten after the walk listed it: nothing lands.
        let stale = UnprintedFile {
            written_at: "2000-01-01T00:00:00Z".into(),
            ..file.clone()
        };
        assert!(!store.store_file_fingerprint(&stale, &print).await.unwrap());
        assert!(!store
            .mark_file_fingerprint_unreadable(&stale, ALGORITHM)
            .await
            .unwrap());
        assert_eq!(
            store.file_fingerprint("local", "B/B.mp3").await.unwrap(),
            FilePrintState::Missing
        );
        assert_eq!(unprinted(&store).await, ["B/B.mp3"]);

        assert!(store.store_file_fingerprint(&file, &print).await.unwrap());
        assert!(unprinted(&store).await.is_empty());
        // A late write for the bytes the key held before leaves the print
        // of the bytes it holds now alone.
        assert!(!store.store_file_fingerprint(&stale, &print).await.unwrap());
        assert!(!store
            .mark_file_fingerprint_unreadable(&stale, ALGORITHM)
            .await
            .unwrap());
        assert!(matches!(
            store.file_fingerprint("local", "B/B.mp3").await.unwrap(),
            FilePrintState::Stored(_)
        ));
        // A rewrite of the file makes its print stale and lists it again.
        rewrite(&store, "B/B.mp3", "2001-02-03T04:05:06Z").await;
        assert_eq!(
            store.file_fingerprint("local", "B/B.mp3").await.unwrap(),
            FilePrintState::Missing
        );
        assert_eq!(unprinted(&store).await, ["B/B.mp3"]);
        // A key the library never recorded has no print.
        assert_eq!(
            store.file_fingerprint("local", "none").await.unwrap(),
            FilePrintState::Missing
        );
    }
}

#[tokio::test]
async fn unreadable_audio_is_remembered_until_the_file_changes() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let file = probed_file(&store, "C/C.m4b").await;
        let other = probed_file(&store, "D/D.m4b").await;
        assert!(store
            .mark_file_fingerprint_unreadable(&file, ALGORITHM)
            .await
            .unwrap());
        assert_eq!(
            store.file_fingerprint("local", "C/C.m4b").await.unwrap(),
            FilePrintState::Unreadable
        );
        assert_eq!(unprinted(&store).await, ["D/D.m4b"]);
        // The walk pages by key and honours the settle cutoff.
        let page = store
            .unprinted_audio_files(
                &["local".to_string()],
                ALGORITHM,
                LATER,
                Some(("local", "D/D.m4b")),
                10,
            )
            .await
            .unwrap();
        assert!(page.is_empty());
        assert!(store
            .unprinted_audio_files(
                &["local".to_string()],
                ALGORITHM,
                "2000-01-01T00:00:00Z",
                None,
                10
            )
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .unprinted_audio_files(&[], ALGORITHM, LATER, None, 10)
            .await
            .unwrap()
            .is_empty());
        // A print replaces the mark.
        let segments = [vec![3u8; 8]];
        let hex = digest('d');
        let print = NewFilePrint {
            algorithm: ALGORITHM,
            hashes: 2,
            duration_ms: 250,
            digest: &hex,
            segments: &segments,
        };
        assert!(store.store_file_fingerprint(&file, &print).await.unwrap());
        assert!(matches!(
            store.file_fingerprint("local", "C/C.m4b").await.unwrap(),
            FilePrintState::Stored(_)
        ));
        // Removing the file removes its print and segments with it.
        crate::entities::edition_files::Entity::delete_by_id((
            "local".to_owned(),
            "C/C.m4b".to_owned(),
        ))
        .exec(store.db())
        .await
        .unwrap();
        let left = crate::entities::edition_file_fingerprint_segments::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert!(left.is_empty(), "{left:?}");
        drop(other);
    }
}

#[tokio::test]
async fn a_missing_segment_makes_the_print_unreadable_to_readers() {
    let store = memory(Profile::FirstParty).await.into_store();
    let file = probed_file(&store, "E/E.m4b").await;
    let segments = [vec![1u8; 4], vec![2u8; 4], vec![3u8; 4]];
    let hex = digest('e');
    let print = NewFilePrint {
        algorithm: ALGORITHM,
        hashes: 9000,
        duration_ms: 1_114_000,
        digest: &hex,
        segments: &segments,
    };
    assert!(store.store_file_fingerprint(&file, &print).await.unwrap());
    crate::entities::edition_file_fingerprint_segments::Entity::delete_by_id((
        "local".to_owned(),
        "E/E.m4b".to_owned(),
        0,
        1,
    ))
    .exec(store.db())
    .await
    .unwrap();
    assert_eq!(
        store.file_fingerprint("local", "E/E.m4b").await.unwrap(),
        FilePrintState::Missing
    );
}

#[tokio::test]
async fn malformed_prints_are_refused() {
    let store = memory(Profile::FirstParty).await.into_store();
    let file = probed_file(&store, "F/F.m4b").await;
    let good = [vec![1u8; 4]];
    let hex = digest('f');
    let base = NewFilePrint {
        algorithm: ALGORITHM,
        hashes: 1,
        duration_ms: 124,
        digest: &hex,
        segments: &good,
    };
    let too_big = [vec![0u8; MAX_PRINT_SEGMENT_BYTES + 1]];
    let empty_segment = [Vec::new()];
    let upper = digest('F');
    for bad in [
        NewFilePrint {
            algorithm: "Chromaprint 1",
            ..base
        },
        NewFilePrint {
            algorithm: "",
            ..base
        },
        NewFilePrint { hashes: 0, ..base },
        NewFilePrint {
            hashes: u64::MAX,
            ..base
        },
        NewFilePrint {
            duration_ms: u64::MAX,
            ..base
        },
        NewFilePrint {
            digest: "abc",
            ..base
        },
        NewFilePrint {
            digest: &upper,
            ..base
        },
        NewFilePrint {
            segments: &[],
            ..base
        },
        NewFilePrint {
            segments: &too_big,
            ..base
        },
        NewFilePrint {
            segments: &empty_segment,
            ..base
        },
    ] {
        let err = store.store_file_fingerprint(&file, &bad).await.unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{bad:?}: {err}");
    }
    let err = store
        .mark_file_fingerprint_unreadable(&file, "NOPE")
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
    assert!(store.store_file_fingerprint(&file, &base).await.unwrap());
}
