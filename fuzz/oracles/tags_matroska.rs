//! Shared oracle for the `tags_matroska` fuzz target and the
//! `bookclerk-tags` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the body of a Matroska or WebM file: the target puts the
//! EBML magic number in front of it when it is missing, so every input
//! reaches the Matroska reader rather than the other containers' sniffing.
//! On top of the `tags_read` invariants, which the target checks too, an
//! accepted file:
//!
//! - is a Matroska or WebM record, with at most [`MAX_STREAMS`] streams
//!   whose ids are distinct track numbers from 1 to `u32::MAX`;
//! - names Matroska as its chapters' source exactly when it has chapters;
//! - never gives a stream its own chapters and also says it plays the
//!   file-wide list, and every chapter list is in start order.

use bookclerk_tags::{read_all, ChapterSource, Container, MAX_STREAMS};

/// The four bytes every EBML document starts with.
pub const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

/// The file the reader sees for a fuzz input: the input itself when it
/// starts with [`EBML_MAGIC`], else the input behind it.
pub fn file_for(data: &[u8]) -> Vec<u8> {
    if data.starts_with(&EBML_MAGIC) {
        data.to_vec()
    } else {
        let mut file = EBML_MAGIC.to_vec();
        file.extend_from_slice(data);
        file
    }
}

/// Runs the Matroska invariants on one file (already prefixed by
/// [`file_for`]).
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(file: &[u8]) {
    let Ok(record) = read_all(file) else {
        return;
    };
    assert!(
        matches!(record.container, Container::Matroska | Container::Webm),
        "an EBML file read as {:?}",
        record.container
    );
    assert!(
        !record.streams.is_empty() && record.streams.len() <= MAX_STREAMS,
        "{} streams",
        record.streams.len()
    );
    let mut ids: Vec<u64> = record.streams.iter().map(|s| s.track_ref).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(
        ids.len(),
        record.streams.len(),
        "two streams share a number"
    );
    assert!(
        ids.iter().all(|&id| id >= 1 && u32::try_from(id).is_ok()),
        "track numbers {ids:?}"
    );
    assert_eq!(
        record.chapter_source == Some(ChapterSource::Matroska),
        !record.chapters.is_empty(),
        "chapter source {:?} for {} chapters",
        record.chapter_source,
        record.chapters.len()
    );
    let in_order = |chapters: &[bookclerk_tags::Chapter]| {
        chapters
            .windows(2)
            .all(|pair| pair[0].start_ms <= pair[1].start_ms)
    };
    assert!(in_order(&record.chapters), "file chapters out of order");
    for stream in &record.streams {
        assert!(
            !(stream.plays_file_chapters && !stream.chapters.is_empty()),
            "stream {} has its own chapters and plays the file's",
            stream.track_ref
        );
        assert!(in_order(&stream.chapters), "stream chapters out of order");
    }
}
