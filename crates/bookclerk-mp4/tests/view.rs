//! The single-stream view of a multi-stream MP4 decodes to exactly the
//! samples of the stream it keeps, and nothing else.

// Test code: expect and plain casts are fine here.
#![allow(clippy::cast_possible_truncation, clippy::expect_used)]

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use bookclerk_mp4::fixture::ProgressiveFixture;
use bookclerk_mp4::{parse_mp4, stream_view, StreamView, TopLevelBox, TOP_LEVEL_HEADER_BYTES};

/// The bytes of the file at `path`.
fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read fixture")
}

/// The `ftyp` and `moov` boxes of `file`, found by walking its top-level
/// boxes as the host does.
fn ftyp_and_moov(file: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let size = file.len() as u64;
    let (mut ftyp, mut moov) = (None, None);
    let mut at = 0u64;
    while at < size {
        let start = at as usize;
        let end = (start + TOP_LEVEL_HEADER_BYTES).min(file.len());
        let top = TopLevelBox::parse(&file[start..end], at, size).expect("top-level box");
        let bytes = file[start..top.end() as usize].to_vec();
        match &top.kind {
            b"ftyp" => ftyp = Some(bytes),
            b"moov" => moov = Some(bytes),
            _ => {}
        }
        at = top.end();
    }
    (ftyp.expect("ftyp"), moov.expect("moov"))
}

/// The view's bytes: its header, then its range of the stored file.
fn assemble(view: &StreamView, file: &[u8]) -> Vec<u8> {
    let start = view.source_start as usize;
    let end = start + view.source_len as usize;
    [view.header.as_slice(), &file[start..end]].concat()
}

/// Every sample payload of the first audio track of the file at `path`.
fn payloads(path: &Path) -> Vec<Vec<u8>> {
    let mp4 = parse_mp4(path).expect("parse view");
    assert!(mp4.more_audio.is_empty(), "a view holds one audio track");
    let mut file = std::fs::File::open(path).expect("open view");
    mp4.audio
        .samples
        .iter()
        .map(|sample| {
            let mut buf = vec![0u8; sample.size as usize];
            file.seek(SeekFrom::Start(sample.offset)).expect("seek");
            file.read_exact(&mut buf).expect("read sample");
            buf
        })
        .collect()
}

#[test]
fn each_streams_view_plays_its_own_samples() {
    let dir = tempfile::tempdir().expect("tempdir");
    let english = ProgressiveFixture::with_generated_samples(24);
    let spanish: Vec<Vec<u8>> = (0..30u8)
        .map(|i| vec![0xE0 ^ i; 40 + usize::from(i)])
        .collect();
    let fixture = english
        .clone()
        .with_chapter_track()
        .with_more_audio(spanish.clone());
    let stored = dir.path().join("book.m4b");
    fixture.write(&stored).expect("write fixture");
    let file = read(&stored);
    let parsed = parse_mp4(&stored).expect("parse");
    let first = parsed.audio.track_id.expect("first id");
    let second = parsed.more_audio[0].track_id.expect("second id");
    let (ftyp, moov) = ftyp_and_moov(&file);

    for (track, expected) in [(first, &english.samples), (second, &spanish)] {
        let view = stream_view(&ftyp, &moov, track).expect("view");
        assert_eq!(view.len(), view.header.len() as u64 + view.source_len);
        assert!(view.source_start + view.source_len <= file.len() as u64);
        let path = dir.path().join(format!("view-{track}.m4b"));
        std::fs::write(&path, assemble(&view, &file)).expect("write view");
        assert_eq!(&payloads(&path), expected, "track {track}");
        let mp4 = parse_mp4(&path).expect("parse view");
        assert_eq!(mp4.audio.track_id, Some(track));
    }

    // A track that is not audio, or not there, has no view.
    assert!(stream_view(&ftyp, &moov, 999).is_err());
    let text = (1..10)
        .find(|id| *id != first && *id != second)
        .expect("a third id");
    assert!(stream_view(&ftyp, &moov, text).is_err());
}
