//! Shared oracle for the single-stream view checks of the `mp4_parse` fuzz
//! target and the `bookclerk-mp4` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! For each audio track the input's own parser finds, the oracle finds the
//! input's `ftyp` and `moov` by walking its top-level boxes, as the host
//! does, and builds that track's view. When the view builds and its range
//! lies inside the input, the view's bytes (header, then the range) must
//! parse with the same parser as one audio track, with that track's id,
//! whose sample payloads equal the input track's, one by one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use bookclerk_mp4::{parse_mp4, stream_view, AudioTrack, TopLevelBox, TOP_LEVEL_HEADER_BYTES};

/// The payloads of `track` read from `file`; `None` when one lies outside it.
fn payloads(file: &mut File, track: &AudioTrack) -> Option<Vec<Vec<u8>>> {
    track
        .samples
        .iter()
        .map(|sample| {
            let mut buf = vec![0u8; usize::try_from(sample.size).ok()?];
            file.seek(SeekFrom::Start(sample.offset)).ok()?;
            file.read_exact(&mut buf).ok()?;
            Some(buf)
        })
        .collect()
}

/// The input's `ftyp` and `moov` boxes, whole; `None` when it lacks either.
fn ftyp_and_moov(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let size = u64::try_from(data.len()).ok()?;
    let (mut ftyp, mut moov) = (None, None);
    let mut at = 0u64;
    for _ in 0..bookclerk_mp4::MAX_TOP_LEVEL_BOXES {
        if at >= size {
            break;
        }
        let start = usize::try_from(at).ok()?;
        let header = data.get(start..data.len().min(start + TOP_LEVEL_HEADER_BYTES))?;
        let top = TopLevelBox::parse(header, at, size).ok()?;
        let bytes = data.get(start..usize::try_from(top.end()).ok()?)?;
        match &top.kind {
            b"ftyp" if ftyp.is_none() => ftyp = Some(bytes),
            b"moov" if moov.is_none() => moov = Some(bytes),
            _ => {}
        }
        at = top.end();
    }
    Some((ftyp?, moov?))
}

/// Checks every audio track's view of the file at `input` (whose bytes
/// are `data`), writing each view to `scratch`.
///
/// # Panics
///
/// When a view that builds does not parse as exactly the track it keeps.
pub fn check(data: &[u8], input: &Path, scratch: &Path) {
    let Ok(mp4) = parse_mp4(input) else { return };
    let Some((ftyp, moov)) = ftyp_and_moov(data) else {
        return;
    };
    let Ok(mut file) = File::open(input) else {
        return;
    };
    for track in std::iter::once(&mp4.audio).chain(&mp4.more_audio) {
        let Some(id) = track.track_id else { continue };
        let Ok(view) = stream_view(ftyp, moov, id) else {
            continue;
        };
        let range = usize::try_from(view.source_start)
            .ok()
            .zip(usize::try_from(view.source_len).ok())
            .and_then(|(start, len)| data.get(start..start.checked_add(len)?));
        let Some(range) = range else { continue };
        let Some(expected) = payloads(&mut file, track) else {
            continue;
        };
        if std::fs::write(scratch, [view.header.as_slice(), range].concat()).is_err() {
            return;
        }
        let kept = parse_mp4(scratch).expect("a view that builds parses");
        assert!(kept.more_audio.is_empty(), "a view holds one audio track");
        assert_eq!(kept.audio.track_id, Some(id), "a view keeps its track");
        let mut view_file = File::open(scratch).expect("open view");
        let got = payloads(&mut view_file, &kept.audio).expect("view samples lie inside it");
        assert_eq!(got.len(), expected.len(), "a view keeps every sample");
        assert!(got == expected, "a view's payloads are the track's");
    }
}
