//! Shared oracle for the `transcript_file` fuzz target and the
//! `bookclerk-transcript` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a transcript file as a storage destination or a linked
//! library hands it over. The invariants:
//!
//! - reading never panics, and a file that does not end in a line feed or
//!   is larger than a transcript may be is refused;
//! - an accepted file, read again here as untyped JSON lines (the
//!   independent oracle), keeps every rule of the layout: the header names
//!   layout 1, a model and a revision, a length of at most 1,000 hours and
//!   spans that are in order, apart and inside the audio; every stretch
//!   starts no earlier than the one before ended, lies inside one span,
//!   holds one line of text, and its words (present only when the header
//!   says so) are in order inside the stretch with no white space;
//! - an accepted file writes back to bytes that read to the same
//!   transcript, and its text has one line per stretch and never covers
//!   more audio than the file is long;
//! - the windows an accepted file is embedded in
//!   (`bookclerk_transcript::passages::windows`) are in order and apart,
//!   each inside what was listened to, their pieces are never empty nor
//!   longer than a model reads, and together they hold every word of the
//!   text in order.

use bookclerk_transcript::captions::{self, LINE_CHARS};
use bookclerk_transcript::ebook;
use bookclerk_transcript::file::{
    Transcript, TranscriptError, MAX_COVERED_SPANS, MAX_FILE_BYTES, MAX_LINE_BYTES, MAX_STRETCHES,
};
use bookclerk_transcript::passages::{self, CopyFile, MIN_WINDOW_MS, PIECE_CHARS, WINDOW_MS};
use serde_json::Value;

/// Longest audio a transcript describes, in milliseconds: 1,000 hours.
const MAX_AUDIO_MS: u64 = 3_600_000_000;

/// The unsigned number at `key` of `object`, or at that place of a list.
fn number<I: serde_json::value::Index + std::fmt::Display>(object: &Value, key: I) -> u64 {
    object[&key]
        .as_u64()
        .unwrap_or_else(|| panic!("`{key}` is not a number in {object}"))
}

/// The text at `key` of `object`.
fn text<'a>(object: &'a Value, key: &str) -> &'a str {
    object[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is not text in {object}"))
}

/// Checks an accepted file's lines against the layout's rules.
fn check_lines(data: &[u8]) {
    assert!(data.len() <= MAX_FILE_BYTES);
    let body = data.strip_suffix(b"\n").expect("ends in a line feed");
    let lines: Vec<Value> = body
        .split(|byte| *byte == b'\n')
        .map(|line| {
            assert!(line.len() <= MAX_LINE_BYTES);
            serde_json::from_slice(line).expect("every line is JSON")
        })
        .collect();
    let (header, stretches) = lines.split_first().expect("a header");
    assert!(stretches.len() <= MAX_STRETCHES);

    assert_eq!(number(header, "transcript"), 1);
    let model = text(header, "model");
    assert!(!model.is_empty() && !model.chars().any(char::is_control));
    let revision = text(header, "revision");
    assert!(!revision.is_empty() && revision.bytes().all(|b| b.is_ascii_graphic()));
    assert!(matches!(text(header, "mode"), "sample" | "full"));
    let duration_ms = number(header, "duration_ms");
    assert!(duration_ms <= MAX_AUDIO_MS);
    let word_times = header["word_times"].as_bool().expect("word_times");
    let covered: Vec<(u64, u64)> = header["covered"]
        .as_array()
        .expect("covered")
        .iter()
        .map(|span| (number(span, 0), number(span, 1)))
        .collect();
    assert!(covered.len() <= MAX_COVERED_SPANS);
    for (index, (start, end)) in covered.iter().enumerate() {
        assert!(start < end && *end <= duration_ms, "span {index}");
        assert!(index == 0 || covered[index - 1].1 < *start, "span {index}");
    }

    let mut after_ms = 0;
    for stretch in stretches {
        let (start, end) = (number(stretch, "s"), number(stretch, "e"));
        assert!(after_ms <= start && start < end, "{stretch}");
        assert!(
            covered
                .iter()
                .any(|(from, to)| *from <= start && end <= *to),
            "{stretch} is outside what was listened to"
        );
        after_ms = end;
        let said = text(stretch, "t");
        assert!(!said.is_empty() && !said.chars().any(char::is_control));
        if let Some(sure) = stretch.get("c").filter(|sure| !sure.is_null()) {
            assert!((1..=100).contains(&sure.as_u64().expect("c")));
        }
        let empty = Vec::new();
        let words = stretch.get("w").and_then(Value::as_array).unwrap_or(&empty);
        assert!(word_times || words.is_empty(), "{stretch}");
        let mut last_start = start;
        for word in words {
            let (from, to) = (number(word, 1), number(word, 2));
            let written = word[0].as_str().expect("a word");
            assert!(!written.is_empty() && !written.chars().any(char::is_whitespace));
            assert!(last_start <= from && from <= to && to <= end, "{word}");
            last_start = from;
        }
    }
}

/// Asserts the invariants on one input.
pub fn check(data: &[u8]) {
    let transcript = match Transcript::parse(data) {
        Ok(transcript) => transcript,
        Err(err) => {
            if data.len() > MAX_FILE_BYTES {
                assert_eq!(err, TranscriptError::TooLarge);
            } else if !data.ends_with(b"\n") {
                assert_eq!(err, TranscriptError::Unfinished);
            }
            return;
        }
    };
    check_lines(data);
    let written = transcript.to_bytes().expect("an accepted file writes back");
    assert_eq!(Transcript::parse(&written).as_ref(), Ok(&transcript));
    assert_eq!(
        transcript.text().lines().count(),
        transcript.stretches.len()
    );
    assert!(transcript.covered_ms() <= transcript.header.duration_ms);
    check_windows(&transcript);
    check_captions(&transcript);
    check_ebook(&transcript);
}

/// Checks the windows an accepted file is embedded in.
fn check_windows(transcript: &Transcript) {
    let windows = passages::windows(
        &[CopyFile {
            offset_ms: 0,
            transcript,
        }],
        PIECE_CHARS,
    );
    let mut after_ms = 0;
    for window in &windows {
        assert!(after_ms <= window.start_ms && window.start_ms < window.end_ms);
        assert!(window.end_ms - window.start_ms < WINDOW_MS + MIN_WINDOW_MS);
        assert!(
            transcript
                .header
                .covered
                .iter()
                .any(|(from, to)| *from <= window.start_ms && window.end_ms <= *to),
            "a window outside what was listened to"
        );
        after_ms = window.end_ms;
        assert!(!window.pieces.is_empty());
        for piece in &window.pieces {
            assert!(!piece.is_empty() && piece.chars().count() <= PIECE_CHARS);
        }
    }
    // A piece is cut only at white space or inside a word longer than a
    // piece, so the text without its white space is the same.
    let squeezed = |texts: &mut dyn Iterator<Item = &str>| -> String {
        texts
            .flat_map(str::chars)
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let said = squeezed(&mut transcript.stretches.iter().map(|s| s.text.as_str()));
    let embedded = squeezed(
        &mut windows
            .iter()
            .flat_map(|window| window.pieces.iter().map(String::as_str)),
    );
    assert_eq!(said, embedded);
}

/// Checks the captions an accepted file is shown as: cues in order that
/// do not overlap and are never of no length, every word of the file in
/// exactly one of them, and a WebVTT file that says no more than the
/// cues do.
fn check_captions(transcript: &Transcript) {
    let cues = captions::cues(transcript);
    let mut after_ms = 0;
    for cue in &cues {
        assert!(after_ms <= cue.start_ms && cue.start_ms < cue.end_ms);
        after_ms = cue.end_ms;
        assert!((1..=2).contains(&cue.lines.len()));
        assert!(cue
            .lines
            .iter()
            .all(|line| !line.is_empty() && !line.contains('\n')));
        // A line is longer than a line holds only when it is one word
        // and the whole cue.
        assert!(cue.lines.iter().all(|line| {
            line.chars().count() <= LINE_CHARS || (cue.lines.len() == 1 && !line.contains(' '))
        }));
    }
    let said: Vec<&str> = transcript
        .stretches
        .iter()
        .flat_map(|stretch| {
            if stretch.words.is_empty() {
                stretch.text.split_whitespace().collect::<Vec<_>>()
            } else {
                stretch.words.iter().map(|word| word.0.as_str()).collect()
            }
        })
        .collect();
    let shown: Vec<String> = cues.iter().map(captions::Cue::text).collect();
    let shown: Vec<&str> = shown.iter().flat_map(|text| text.split(' ')).collect();
    assert_eq!(said, shown);
    // The file: a header, then for each cue a blank line, a timing line
    // and its text, in which no markup and no arrow can start.
    let vtt = captions::to_vtt(&cues);
    let mut lines = vtt.lines();
    assert_eq!(lines.next(), Some("WEBVTT"));
    for cue in &cues {
        assert_eq!(lines.next(), Some(""));
        let timing = lines.next().expect("a timing line");
        assert_eq!(timing.matches(" --> ").count(), 1, "{timing}");
        for _ in &cue.lines {
            let text = lines.next().expect("a line of text");
            assert!(!text.is_empty() && !text.contains(['<', '>']), "{text}");
        }
    }
    assert_eq!(lines.next(), None);
}

/// Checks the ebook an accepted file is written as: every word of the
/// file in exactly one paragraph and in order, whatever the chapters, and
/// pages in which what was heard is text and never markup.
fn check_ebook(transcript: &Transcript) {
    // A page shows no control character; a word of nothing else is not
    // written.
    let shown = |word: &str| -> String {
        let kept: String = word
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
            .collect();
        kept.trim().to_owned()
    };
    let said: Vec<String> = transcript
        .stretches
        .iter()
        .flat_map(|stretch| {
            if stretch.words.is_empty() {
                stretch
                    .text
                    .split_whitespace()
                    .map(shown)
                    .collect::<Vec<_>>()
            } else {
                stretch.words.iter().map(|word| shown(&word.0)).collect()
            }
        })
        .filter(|word| !word.is_empty())
        .collect();
    let half = transcript.header.duration_ms / 2;
    let chapters = [
        ebook::Chapter {
            title: "<a>".into(),
            start_ms: 0,
        },
        ebook::Chapter {
            title: "b & c".into(),
            start_ms: half,
        },
    ];
    for chapters in [&chapters[..0], &chapters[..]] {
        let files = [(0, transcript.clone()), (half, transcript.clone())];
        let sections = ebook::sections(&files, chapters, "title");
        assert_eq!(sections.len(), chapters.len().max(1));
        let written: Vec<&str> = sections
            .iter()
            .flat_map(|section| section.paragraphs.iter().map(String::as_str))
            .collect();
        assert!(written.iter().all(|paragraph| !paragraph.is_empty()));
        assert_eq!(
            written.join(" "),
            [said.join(" "), said.join(" ")].join(" ").trim()
        );
        let book = ebook::Book {
            identifier: "urn:x:1",
            title: "title",
            authors: &[],
            language: transcript.header.language.as_deref(),
            modified: "2026-01-01T00:00:00Z",
        };
        let paragraphs = written.len();
        let mut pages = 0;
        for (path, text) in ebook::documents(&book, &sections) {
            assert!(!text.chars().any(|c| c != '\n' && c.is_control()), "{path}");
            // An ampersand only ever starts one of the escapes.
            for (at, _) in text.match_indices('&') {
                let rest = &text[at..];
                assert!(
                    ["&amp;", "&lt;", "&gt;", "&quot;", "&#39;"]
                        .iter()
                        .any(|escape| rest.starts_with(escape)),
                    "{path}"
                );
            }
            for line in text.lines().filter(|line| line.starts_with("<p>")) {
                let inner = line
                    .strip_prefix("<p>")
                    .and_then(|line| line.strip_suffix("</p>"))
                    .expect("a whole paragraph on one line");
                assert!(!inner.is_empty() && !inner.contains(['<', '>']), "{path}");
                pages += 1;
            }
        }
        assert_eq!(pages, paragraphs);
    }
}
