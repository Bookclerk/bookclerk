//! Shared oracle for the `chapter_write` fuzz target and the
//! `bookclerk-codecs` corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is an M4B the media worker writes a chapter list into: a store
//! download, or an M4B remuxed from one. The writer reads the track ids,
//! chapter references and chunk offsets of its `moov` itself, to replace the
//! main stream's list only. Whether the main stream has a list to begin with
//! is checked against a walk of the boxes here, for files with one and
//! without. The oracle then writes two lists, one after the other,
//! and reads each result with the independent parser in `bookclerk-mp4`:
//!
//! - a file the parser read before is still readable;
//! - every audio track keeps its samples: their number, sizes and durations,
//!   and the bytes of each one that lies inside an `mdat`;
//! - the main stream (the enabled track, else the first) and each track that
//!   shared its list play the list just written;
//! - another track's own list keeps its titles, byte for byte.
//!
//! Tracks are matched by id, so a file in which two tracks share an id is
//! only written, not compared. Lists are compared only when the parser reads
//! every audio and text track the file has, because the main stream and the
//! list a reference names depend on all of them.

use std::path::Path;

use bookclerk_codecs::{main_stream_has_chapters, write_audiobook_chapters};
use bookclerk_mp4::{parse_mp4, AudioTrack, Mp4File};

use crate::mp4_audio::{audio, audio_kept, boxes, child, payloads, tracks};

/// Largest input worth checking; real headers fit well inside this.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// The two lists written, one after the other.
const LISTS: [[(&str, u64); 2]; 2] = [[("One", 0), ("Two", 500)], [("Longer", 0), ("L", 9)]];

/// Whether the main stream of `data` (the enabled audio track, else the
/// first) names a `text` track with a chunk of titles; `None` when there is
/// no whole `moov`.
fn names_a_list(data: &[u8]) -> Option<bool> {
    let moov = child(data, (0, data.len()), b"moov")?;
    let word = |at: usize| {
        data.get(at..)?
            .first_chunk()
            .map(|b| u32::from_be_bytes(*b))
    };
    let mut audio = Vec::new();
    let mut lists = Vec::new();
    for (kind, from, to) in boxes(data, moov.0, moov.1) {
        if kind != *b"trak" {
            continue;
        }
        // The same readable tracks as `tracks`, with what they hold.
        let read = || {
            let (head, head_end) = child(data, (from, to), b"tkhd")?;
            let enabled = data[head..head_end].get(3)? & 1 != 0;
            let at = head + if data[head] == 0 { 12 } else { 20 };
            let id = word(at).filter(|_| at + 4 <= head_end)?;
            let mdia = child(data, (from, to), b"mdia")?;
            let (hdlr, hdlr_end) = child(data, mdia, b"hdlr")?;
            let handler: [u8; 4] = *data[hdlr..hdlr_end].get(8..)?.first_chunk()?;
            Some((enabled, id, mdia, handler))
        };
        let Some((enabled, id, mdia, handler)) = read() else {
            continue;
        };
        if handler == *b"soun" {
            let chap = child(data, (from, to), b"tref").and_then(|tref| child(data, tref, b"chap"));
            let named: Vec<u32> = chap.map_or_else(Vec::new, |(from, to)| {
                let ids = data[from..to].as_chunks::<4>().0.iter();
                ids.map(|id| u32::from_be_bytes(*id)).collect()
            });
            audio.push((enabled, named));
        } else if handler == *b"text" {
            let tables = child(data, mdia, b"minf").and_then(|minf| child(data, minf, b"stbl"));
            // Version, flags and a count come before the offsets.
            let filled = tables.is_some_and(|(from, to)| {
                boxes(data, from, to).iter().any(|(kind, from, to)| {
                    (kind == b"stco" && to - from >= 12) || (kind == b"co64" && to - from >= 16)
                })
            });
            if filled {
                lists.push(id);
            }
        }
    }
    let main = audio.iter().find(|(enabled, _)| *enabled).or(audio.first());
    Some(main.is_some_and(|(_, named)| named.iter().any(|id| lists.contains(id))))
}

/// The samples of the chapter track `id` of `file`, as `(offset, size)`.
fn list(file: &Mp4File, id: Option<u32>) -> Option<Vec<(u64, u32)>> {
    let track = file
        .chapter_tracks
        .iter()
        .find(|track| Some(track.track_id) == id)?;
    Some(track.samples.iter().map(|s| (s.offset, s.size)).collect())
}

/// Checks the file `after` the list `written` went into it against the file
/// `before`, both with their bytes.
fn compare(before: (&Mp4File, &[u8]), after: (&Mp4File, &[u8]), written: &[(String, u64)]) {
    let (source, source_bytes) = before;
    let (file, bytes) = after;
    if !audio_kept(before, after) {
        return;
    }
    let found = tracks(source_bytes);
    let copy_of = |track: &AudioTrack| audio(file).find(|copy| copy.track_id == track.track_id);

    let of_kind = |kind: [u8; 4]| {
        found
            .iter()
            .filter(move |(_, handler)| *handler == Some(kind))
    };
    let all_read = of_kind(*b"soun").count() == audio(source).count()
        && of_kind(*b"text").all(|(id, _)| list(source, *id).is_some());
    if source.more_audio.is_empty() || !all_read {
        return;
    }
    let main = audio(source)
        .find(|track| track.enabled)
        .unwrap_or(&source.audio);
    let titles: Vec<Vec<u8>> = written
        .iter()
        .map(|(title, _)| {
            let len = u16::try_from(title.len()).expect("a short title");
            [&len.to_be_bytes(), title.as_bytes()].concat()
        })
        .collect();
    for track in audio(source) {
        let copy = copy_of(track).expect("found above");
        let now = list(file, copy.chapter_track);
        let shares = track.chapter_track.is_some() && track.chapter_track == main.chapter_track;
        if track.track_id == main.track_id || shares {
            let now = now.expect("the list is there");
            assert_eq!(now.len(), titles.len(), "the main list is replaced");
            for ((offset, _), want) in now.into_iter().zip(&titles) {
                // Read by offset alone: a cut-off file's last box claims
                // what was appended after it.
                let from = usize::try_from(offset).expect("an offset in memory");
                let got = bytes.get(from..).expect("a title inside the file");
                assert!(got.starts_with(want), "the main list is the one written");
            }
            continue;
        }
        let Some(own) = list(source, track.chapter_track) else {
            assert_eq!(now, None, "a track without a list stays without");
            continue;
        };
        let now = now.expect("another stream's list is kept");
        assert_eq!(now.len(), own.len(), "every title is kept");
        let now = payloads(bytes, now.into_iter());
        for (want, got) in payloads(source_bytes, own.into_iter()).iter().zip(now) {
            assert!(want.is_none() || got == *want, "a title is untouched");
        }
    }
}

/// Runs every check on `data`; returns whether a list could be written.
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("book.m4b");
    std::fs::write(&path, data).expect("write input");
    let source = parse_mp4(&path);
    has_list(&path);
    for chapters in LISTS {
        let chapters = chapters.map(|(title, start)| (title.to_string(), start));
        if write_audiobook_chapters(&path, &chapters).is_err() {
            return false;
        }
        assert!(has_list(&path), "the main stream has its list");
        if let Ok(source) = &source {
            let written = parse_mp4(&path).expect("a readable file stays readable");
            let bytes = std::fs::read(&path).expect("read output");
            compare((source, data), (&written, &bytes), &chapters);
        }
    }
    true
}

/// Checks what the writer says of the main stream's list in the file at
/// `path` against [`names_a_list`], and returns it. True as well when two
/// tracks share an id, which leaves open whose list it is.
fn has_list(path: &Path) -> bool {
    let bytes = std::fs::read(path).expect("read file");
    let found = main_stream_has_chapters(path);
    if let (Ok(found), Some(want)) = (&found, names_a_list(&bytes)) {
        assert_eq!(*found, want, "the main stream's list is seen");
    }
    let mut ids: Vec<_> = tracks(&bytes).into_iter().map(|(id, _)| id).collect();
    ids.sort_unstable();
    ids.windows(2).any(|pair| pair[0] == pair[1]) || found.unwrap_or(false)
}
