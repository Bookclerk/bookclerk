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

use bookclerk_mp4::{parse_mp4, stream_view, TopLevelBox, TOP_LEVEL_HEADER_BYTES};

/// The payload of `sample` in `data`; `None` when it lies outside it.
fn slice<'a>(data: &'a [u8], sample: &bookclerk_mp4::SampleInfo) -> Option<&'a [u8]> {
    let start = usize::try_from(sample.offset).ok()?;
    data.get(start..start.checked_add(usize::try_from(sample.size).ok()?)?)
}

/// Reads `size` bytes at `offset` of `file` into `buf`; `None` when they
/// lie outside it.
fn read_sample(file: &mut File, offset: u64, size: u32, buf: &mut Vec<u8>) -> Option<()> {
    buf.resize(usize::try_from(size).ok()?, 0);
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(buf).ok()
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
        // As the host does: stop once both are found, whatever follows.
        if let (Some(ftyp), Some(moov)) = (ftyp, moov) {
            return Some((ftyp, moov));
        }
        at = top.end();
    }
    None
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
        if track
            .samples
            .iter()
            .any(|sample| slice(data, sample).is_none())
        {
            continue;
        }
        if std::fs::write(scratch, [view.header.as_slice(), range].concat()).is_err() {
            return;
        }
        let kept = parse_mp4(scratch).expect("a view that builds parses");
        assert!(kept.more_audio.is_empty(), "a view holds one audio track");
        assert_eq!(kept.audio.track_id, Some(id), "a view keeps its track");
        assert_eq!(
            kept.audio.samples.len(),
            track.samples.len(),
            "a view keeps every sample"
        );
        // One sample at a time, so memory follows the largest sample
        // rather than the expanded track.
        let mut view_file = File::open(scratch).expect("open view");
        let mut buf = Vec::new();
        for (source, copy) in track.samples.iter().zip(&kept.audio.samples) {
            assert!(
                read_sample(&mut view_file, copy.offset, copy.size, &mut buf).is_some(),
                "view samples lie inside it"
            );
            assert!(
                slice(data, source) == Some(buf.as_slice()),
                "a view's payloads are the track's"
            );
        }
    }
}
