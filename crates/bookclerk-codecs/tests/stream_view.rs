//! A stream view built through a pool, from the host's side.
// Test code: a failed assertion is the test failing.
#![allow(clippy::expect_used)]

use std::path::Path;

use bookclerk_media::FileRange;

/// A progressive two-track fixture on disk, with its bytes.
fn two_tracks(dir: &Path) -> (std::path::PathBuf, Vec<u8>) {
    let stored = dir.join("book.m4b");
    bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
        .with_more_audio(vec![vec![7; 6]; 2])
        .write(&stored)
        .expect("fixture");
    let bytes = std::fs::read(&stored).expect("read");
    (stored, bytes)
}

#[tokio::test]
async fn the_pool_builds_a_checked_view() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (stored, bytes) = two_tracks(dir.path());
    let size = u64::try_from(bytes.len()).expect("len");
    let pool = bookclerk_codecs::in_process_pool();
    let output = dir.path().join("view.head");
    let range = pool
        .stream_view(
            size,
            &FileRange::new(&stored),
            2,
            &dir.path().join("boxes.bin"),
            &output,
        )
        .await
        .expect("view");
    assert!(
        !dir.path().join("boxes.bin").exists(),
        "the scratch is removed"
    );
    let header = std::fs::read(&output).expect("header");
    let start = usize::try_from(range.source_start).expect("start");
    let len = usize::try_from(range.source_len).expect("len");
    let view = dir.path().join("view.m4b");
    std::fs::write(
        &view,
        [header.as_slice(), &bytes[start..start + len]].concat(),
    )
    .expect("view");
    let kept = bookclerk_mp4::parse_mp4(&view).expect("parse");
    assert_eq!(kept.audio.track_id, Some(2));
}
