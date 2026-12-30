//! Shared oracle for the `tag_fixup` fuzz target and the `bookclerk-codecs`
//! corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! After a download the media worker writes the library's title, author,
//! series, cover and chapters into the file, in place: a store's MP4, MP3,
//! FLAC or Ogg file, whose existing tags, boxes and blocks the writers read
//! and move. The first byte is the options, the rest the file. A file no
//! writer takes is refused; of one that is, written twice:
//!
//! - the tag reader, which shares no code with the writers, reads it as the
//!   same container, with the title just written;
//! - the audio is the audio it held: every MP4 sample
//!   (`fuzz/oracles/mp4_audio.rs`), everything after an MP3's first ID3 tag
//!   and its padding, a FLAC file's frames, and each Ogg page with audio on
//!   it, byte for byte.

use std::collections::HashMap;
use std::path::Path;

use bookclerk_codecs::fixup_audiobook_sync;
use bookclerk_media::FixupRequest;
use bookclerk_mp4::parse_mp4;
use bookclerk_tags::{read_all, Container, TagField};

use crate::mp4_audio::audio_kept;

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// A cover the fixup embeds: only its first bytes are ever looked at.
const COVER: &[u8] = b"\x89PNG\r\n\x1a\nnot really a png";

/// `N` big-endian bytes of `data` at `at`, as a number.
fn number(data: &[u8], at: usize, bytes: usize) -> Option<usize> {
    let field = data.get(at..at.checked_add(bytes)?)?;
    Some(field.iter().fold(0, |sum, b| sum << 8 | usize::from(*b)))
}

/// What follows the ID3v2 tag an MP3 starts with, from its first byte that is
/// not zero (zeros after a tag are its padding, which a writer may use up);
/// the whole file when it starts with none.
fn after_id3(data: &[u8]) -> &[u8] {
    let head = data
        .first_chunk::<10>()
        .filter(|head| head.starts_with(b"ID3"));
    let Some([_, _, _, _, _, flags, size @ ..]) = head else {
        return data;
    };
    if size.iter().any(|byte| *byte > 127) {
        return data;
    }
    let size = size.iter().fold(0, |sum, b| sum << 7 | usize::from(*b));
    let footer = if flags & 0x10 == 0 { 0 } else { 10 };
    let rest = data.get(10 + size + footer..).unwrap_or_default();
    let padding = rest.iter().take_while(|byte| **byte == 0).count();
    &rest[padding..]
}

/// A FLAC file's frames: what follows its last metadata block.
fn flac_frames(data: &[u8]) -> Option<&[u8]> {
    let mut at = 4;
    data.starts_with(b"fLaC").then_some(())?;
    loop {
        let last = data.get(at)? & 0x80 != 0;
        at += 4 + number(data, at + 1, 3)?;
        if last {
            return data.get(at..);
        }
    }
}

/// An Ogg page's stream, time and bytes.
type OggPage<'a> = (&'a [u8], &'a [u8], &'a [u8]);

/// An Ogg file's pages with audio on them; `None` when the file is not whole
/// pages.
///
/// A stream's first two packets are its headers, the second one the tags. A
/// page on which one of them ends holds no audio, whatever time it says, and
/// neither does one that says time 0. A page on which no packet ends says no
/// time at all, and may be either. An empty page has none.
fn ogg_audio(data: &[u8]) -> Option<Vec<OggPage<'_>>> {
    let mut pages = Vec::new();
    let mut headers: HashMap<&[u8], usize> = HashMap::new();
    let mut at = 0;
    while at < data.len() {
        data.get(at..)?.starts_with(b"OggS").then_some(())?;
        let time = data.get(at + 6..at + 14)?;
        let stream = data.get(at + 14..at + 18)?;
        let count = number(data, at + 26, 1)?;
        let sizes = data.get(at + 27..at + 27 + count)?;
        let from = at + 27 + count;
        let to = from + sizes.iter().map(|size| usize::from(*size)).sum::<usize>();
        let body = data.get(from..to)?;
        let ended = headers.entry(stream).or_default();
        let header = *ended < 2;
        *ended += sizes.iter().filter(|size| **size < 255).count();
        if count > 0 && !header && time != [0; 8] && time != [255; 8] {
            pages.push((stream, time, body));
        }
        at = to;
    }
    Some(pages)
}

/// The fixup of the file at `path` that `options` ask for.
fn request(path: &Path, cover: &Path, title: &str, options: u8) -> FixupRequest {
    let on = |bit: u8| options >> bit & 1 == 1;
    let full = |text: &str| on(0).then(|| text.to_owned());
    FixupRequest {
        input: path.to_path_buf(),
        output: path.to_path_buf(),
        title: title.to_owned(),
        author: full("An Author"),
        narrator: full("A Narrator"),
        cover: on(1).then(|| cover.to_path_buf()),
        chapters: if on(2) {
            vec![("Opening".to_owned(), 0), ("Second".to_owned(), 40)]
        } else {
            Vec::new()
        },
        replace_chapters: on(3),
        subtitle: full("A Subtitle"),
        publisher: full("A House"),
        year: full("2011"),
        genre: full("Fantasy; Epic"),
        series: full("Cycle"),
        series_index: full("2"),
        asin: full("B000TEST01"),
        isbn: full("9780000000002"),
        description: full("A book about books."),
        language: full("en"),
        tool: None,
        keep_album: on(4),
    }
}

/// Checks the written file `after`, titled `title`, against `before`.
fn compare(path: &Path, before: &[u8], after: &[u8], title: &str) {
    let was = read_all(before).expect("the fixup read it");
    let is = read_all(after).expect("a tagged file stays readable");
    assert_eq!(is.container, was.container, "the container stays");
    let found = is
        .entries
        .iter()
        .find(|entry| entry.field == TagField::Title);
    if !is.truncated {
        assert_eq!(
            found.map(|entry| entry.value.as_str()),
            Some(title),
            "the title is the one written"
        );
    }
    match is.container {
        Container::Mp4 => {
            let source = tempfile::NamedTempFile::new().expect("scratch file");
            std::fs::write(source.path(), before).expect("write source");
            if let Ok(source) = parse_mp4(source.path()) {
                let written = parse_mp4(path).expect("a readable MP4 stays readable");
                let _ = audio_kept((&source, before), (&written, after));
            }
        }
        Container::Mp3 => {
            assert!(after.ends_with(after_id3(before)), "the audio is untouched");
        }
        Container::Flac => {
            if let Some(frames) = flac_frames(before) {
                assert_eq!(flac_frames(after), Some(frames), "the frames are untouched");
            }
        }
        Container::Ogg => {
            if let Some(pages) = ogg_audio(before) {
                assert_eq!(ogg_audio(after), Some(pages), "the pages are untouched");
            }
        }
        Container::Matroska | Container::Webm => panic!("no writer takes Matroska"),
    }
}

/// Runs every check on `data`; returns whether the file was tagged.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    let Some((options, file)) = data.split_first() else {
        return false;
    };
    if file.len() > MAX_INPUT_BYTES {
        return false;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("book.m4b");
    let cover = dir.path().join("cover.png");
    std::fs::write(&path, file).expect("write input");
    std::fs::write(&cover, COVER).expect("write cover");
    let mut before = file.to_vec();
    for title in ["The Book", "A Rather Longer Title"] {
        if fixup_audiobook_sync(&request(&path, &cover, title, *options)).is_err() {
            return false;
        }
        let after = std::fs::read(&path).expect("read output");
        compare(&path, &before, &after, title);
        before = after;
    }
    true
}
