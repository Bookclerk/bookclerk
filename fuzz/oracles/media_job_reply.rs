//! Shared oracle for the `media_job_reply` fuzz target and the
//! `bookclerk-media` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A media worker decodes untrusted files, so the host treats its reply to
//! a job as untrusted too and reads it through `parse_reply`. The input's
//! first byte, modulo 5, picks the job that was asked for; the rest is
//! everything the worker wrote. A result that is accepted
//!
//! - is the kind that job answers with, and nothing else;
//! - stays inside what the job allows, checked here on the values and not by
//!   the parser's own code: chapters no more than the parts, in order and
//!   with short titles; an alignment's titles exactly those sent; an
//!   expansion's counts, sizes and relative paths;
//! - encodes to a reply that is accepted as the same result.
//!
//! A refusal's words are short and hold no control characters, since they
//! are logged and shown.

use bookclerk_archive::Limits;
use bookclerk_media::{parse_reply, MediaJobOutput, MediaJobReply, ReplyRules, MAX_MESSAGE_CHARS};

/// Largest input worth checking: just past the smallest reply cap.
pub const MAX_INPUT_BYTES: usize = 80 * 1024;

/// Parts of the packaging job asked for.
const PARTS: usize = 2;
/// Longest chapter title that job allows, in bytes.
const MAX_TITLE_BYTES: usize = 8;
/// Titles of the alignment job asked for.
const TITLES: [&str; 2] = ["One", "Two"];
/// Caps of the archive job asked for.
const LIMITS: Limits = Limits {
    max_entries: 4,
    max_total_bytes: 4096,
    max_entry_bytes: 2048,
    max_ratio: 100,
    ratio_floor_bytes: 1024,
};

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - Selector byte, then the reply.
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, reply)) = data.split_first() else {
        return;
    };
    let rules = match selector % 5 {
        0 => ReplyRules::File,
        1 => ReplyRules::Package {
            parts: PARTS,
            max_title_bytes: MAX_TITLE_BYTES,
        },
        2 => ReplyRules::Align {
            titles: TITLES.map(String::from).to_vec(),
        },
        3 => ReplyRules::StreamView,
        _ => ReplyRules::Extract { limits: LIMITS },
    };
    let output = match parse_reply(&rules, reply) {
        Ok(output) => output,
        Err(err) => {
            let words = err.to_string();
            assert!(
                words.chars().count() <= MAX_MESSAGE_CHARS + 100,
                "a long refusal"
            );
            assert!(!words.contains(char::is_control), "control characters");
            return;
        }
    };
    match (&output, selector % 5) {
        (MediaJobOutput::File, 0) | (MediaJobOutput::StreamView { .. }, 3) => {}
        (MediaJobOutput::FileWithChapters { chapters, .. }, 1) => {
            assert!(chapters.len() <= PARTS, "more chapters than parts");
            assert!(chapters.iter().all(|(t, _)| t.len() <= MAX_TITLE_BYTES));
            assert!(chapters.is_sorted_by_key(|(_, start)| *start), "order");
        }
        (MediaJobOutput::Chapters { chapters }, 2) => {
            let titles: Vec<&str> = chapters.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(titles, TITLES, "another book's chapters");
        }
        (MediaJobOutput::Extracted { report }, 4) => {
            assert!(report.written.len() <= 4, "too many entries");
            let total: u64 = report.written.iter().map(|entry| entry.bytes).sum();
            assert!(total <= LIMITS.max_total_bytes, "too many bytes");
            for entry in &report.written {
                assert!(entry.bytes <= LIMITS.max_entry_bytes, "a large entry");
                let path = entry.path.to_string();
                assert!(!path.contains(['\\', '\0']) && !path.starts_with('/'));
                assert!(path.split('/').all(|p| !matches!(p, "" | "." | "..")));
            }
        }
        (output, _) => panic!("another job's result: {output:?}"),
    }
    let again = serde_json::to_vec(&MediaJobReply::Ok(output.clone())).expect("encode");
    assert_eq!(parse_reply(&rules, &again), Ok(output), "two readings");
}
