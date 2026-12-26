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
//!   more audio than the file is long.

use bookclerk_transcript::file::{
    Transcript, TranscriptError, MAX_COVERED_SPANS, MAX_FILE_BYTES, MAX_LINE_BYTES, MAX_STRETCHES,
};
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
}
