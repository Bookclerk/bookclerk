//! Reading a media worker's reply to one job.
//!
//! The worker decodes files the host did not make, so its answer is as
//! untrusted as they are. [`parse_reply`] is sans-IO (a function over the
//! bytes the worker wrote) and holds the reply to what the job could have
//! answered ([`ReplyRules`]): its size, the kind of result, how many
//! chapters, their titles, and an expansion's totals. It is what the
//! `media_job_reply` fuzz target drives.

use bookclerk_archive::Limits;

use crate::job::{MediaJob, MediaJobOutput, MediaJobReply};

/// Most bytes any reply may take, whatever its job could answer.
pub const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;

/// Room for a reply's fixed fields or a failure's message, in bytes.
const REPLY_BASE_BYTES: usize = 64 * 1024;

/// Bytes one character may take in JSON: `\u0000` for a control character.
const JSON_ESCAPE_BYTES: usize = 6;

/// Room for one listed item's punctuation, field names and numbers, in bytes.
const ITEM_BYTES: usize = 160;

/// Longest chapter title packaging may name that the job did not, in bytes:
/// a part's file name.
const MAX_FILE_NAME_BYTES: usize = 1024;

/// Most characters of a worker's own words kept in an error.
pub const MAX_MESSAGE_CHARS: usize = 2000;

/// What a job's reply may say, from the job alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyRules {
    /// The job writes one file and says nothing about it.
    File,
    /// Packaging: at most one chapter per part, in order.
    Package {
        /// How many parts the job packages.
        parts: usize,
        /// Longest title allowed, in bytes.
        max_title_bytes: usize,
    },
    /// Chapter alignment: the job's own titles, each with a new start.
    Align {
        /// The titles the job sent, in order.
        titles: Vec<String>,
    },
    /// A stream view's header and the range that follows it.
    StreamView,
    /// An archive expansion under these caps.
    Extract {
        /// The caps the job ran under.
        limits: Limits,
    },
}

impl ReplyRules {
    /// What the reply to `job` may say.
    #[must_use]
    pub fn of(job: &MediaJob) -> Self {
        match job {
            MediaJob::EncodeMp3 { .. }
            | MediaJob::EncodeOpus { .. }
            | MediaJob::RemuxTrimmed { .. }
            | MediaJob::KeepStream { .. }
            | MediaJob::Fixup { .. } => Self::File,
            MediaJob::PackageM4b { request } => Self::Package {
                parts: request.parts.len(),
                max_title_bytes: request
                    .chapter_titles
                    .iter()
                    .map(String::len)
                    .max()
                    .unwrap_or(0)
                    .max(MAX_FILE_NAME_BYTES),
            },
            MediaJob::AlignChapters { chapters, .. } => Self::Align {
                titles: chapters.iter().map(|(title, _)| title.clone()).collect(),
            },
            MediaJob::StreamView { .. } => Self::StreamView,
            MediaJob::ExtractArchive { limits, .. } => Self::Extract { limits: *limits },
        }
    }

    /// Most bytes the reply may take, never over [`MAX_REPLY_BYTES`]: the
    /// host stops reading, and stops the worker, past it.
    #[must_use]
    pub fn max_bytes(&self) -> usize {
        let items = match self {
            Self::File | Self::StreamView => 0,
            Self::Package {
                parts,
                max_title_bytes,
            } => max_title_bytes
                .saturating_mul(JSON_ESCAPE_BYTES)
                .saturating_add(ITEM_BYTES)
                .saturating_mul(*parts),
            Self::Align { titles } => titles.iter().fold(0, |sum: usize, title| {
                title
                    .len()
                    .saturating_mul(JSON_ESCAPE_BYTES)
                    .saturating_add(ITEM_BYTES)
                    .saturating_add(sum)
            }),
            Self::Extract { limits } => bookclerk_archive::MAX_PATH_BYTES
                .saturating_mul(JSON_ESCAPE_BYTES)
                .saturating_add(ITEM_BYTES)
                .saturating_mul(usize::try_from(limits.max_entries).unwrap_or(usize::MAX)),
        };
        items.saturating_add(REPLY_BASE_BYTES).min(MAX_REPLY_BYTES)
    }

    /// Checks a result against the job it answers.
    ///
    /// # Errors
    ///
    /// Returns [`ReplyError::Broken`] naming the first rule broken.
    fn check(&self, output: &MediaJobOutput) -> Result<(), ReplyError> {
        let broken = |what: &str| Err(ReplyError::Broken(what.to_string()));
        match (self, output) {
            (Self::File, MediaJobOutput::File)
            | (Self::StreamView, MediaJobOutput::StreamView { .. }) => Ok(()),
            (
                Self::Package {
                    parts,
                    max_title_bytes,
                },
                MediaJobOutput::FileWithChapters { chapters, .. },
            ) => {
                if chapters.len() > *parts {
                    return broken("it lists more chapters than parts");
                }
                if chapters.iter().any(|(t, _)| t.len() > *max_title_bytes) {
                    return broken("a chapter title is too long");
                }
                if chapters.windows(2).any(|pair| pair[0].1 > pair[1].1) {
                    return broken("its chapters are out of order");
                }
                Ok(())
            }
            (Self::Align { titles }, MediaJobOutput::Chapters { chapters }) => {
                if chapters.iter().map(|(title, _)| title).eq(titles) {
                    Ok(())
                } else {
                    broken("its chapters are not the ones the job sent")
                }
            }
            (Self::Extract { limits }, MediaJobOutput::Extracted { report }) => report
                .validate(limits)
                .map_err(|err| ReplyError::Broken(shown(&err.to_string()))),
            (
                Self::File
                | Self::Package { .. }
                | Self::Align { .. }
                | Self::StreamView
                | Self::Extract { .. },
                MediaJobOutput::File
                | MediaJobOutput::FileWithChapters { .. }
                | MediaJobOutput::Chapters { .. }
                | MediaJobOutput::StreamView { .. }
                | MediaJobOutput::Extracted { .. },
            ) => broken("it answers another kind of job"),
        }
    }
}

/// Why a reply gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyError {
    /// The worker wrote nothing.
    Empty,
    /// The reply is larger than this many bytes.
    TooLarge(usize),
    /// The reply is not a reply: why, and how it begins.
    Unparseable(String),
    /// The reply breaks a rule of the job it answers.
    Broken(String),
    /// The job failed, in the worker's words (cut to [`MAX_MESSAGE_CHARS`],
    /// control characters as spaces).
    Failed(String),
}

impl std::fmt::Display for ReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("no reply"),
            Self::TooLarge(max) => write!(f, "the reply is larger than {max} bytes"),
            Self::Unparseable(why) => write!(f, "unparseable reply ({why})"),
            Self::Broken(why) => write!(f, "the reply was refused: {why}"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ReplyError {}

/// Reads the reply a worker wrote to the job `rules` describes.
///
/// # Arguments
///
/// * `rules` - What the job's reply may say.
/// * `bytes` - Everything the worker wrote to stdout (untrusted).
///
/// # Returns
///
/// The job's result. The files it speaks of are not looked at here.
///
/// # Errors
///
/// Returns the [`ReplyError`] saying why there is no result.
pub fn parse_reply(rules: &ReplyRules, bytes: &[u8]) -> Result<MediaJobOutput, ReplyError> {
    if bytes.is_empty() {
        return Err(ReplyError::Empty);
    }
    let max = rules.max_bytes();
    if bytes.len() > max {
        return Err(ReplyError::TooLarge(max));
    }
    match serde_json::from_slice::<MediaJobReply>(bytes) {
        Ok(MediaJobReply::Ok(output)) => {
            rules.check(&output)?;
            Ok(output)
        }
        Ok(MediaJobReply::Err { message }) => Err(ReplyError::Failed(shown(&message))),
        Err(err) => {
            let head = bytes.get(..MAX_MESSAGE_CHARS).unwrap_or(bytes);
            Err(ReplyError::Unparseable(shown(&format!(
                "{err}: {}",
                String::from_utf8_lossy(head).trim()
            ))))
        }
    }
}

/// A worker's words made safe to log and show: control characters as spaces,
/// at most [`MAX_MESSAGE_CHARS`] characters.
fn shown(text: &str) -> String {
    text.chars()
        .take(MAX_MESSAGE_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Splits a worker's stderr into lines of a bounded length, so a stream
/// without a line break never grows in memory.
#[derive(Debug, Default)]
pub(crate) struct LineCap {
    /// The line so far, at most [`MAX_STDERR_LINE_BYTES`] of it.
    line: Vec<u8>,
}

/// Most bytes of one stderr line kept; the rest of the line is dropped.
pub(crate) const MAX_STDERR_LINE_BYTES: usize = 8 * 1024;

impl LineCap {
    /// Takes the next bytes and hands each line they finish to `emit`.
    pub(crate) fn push(&mut self, bytes: &[u8], mut emit: impl FnMut(&str)) {
        let mut pieces = bytes.split(|byte| *byte == b'\n').peekable();
        while let Some(piece) = pieces.next() {
            let room = MAX_STDERR_LINE_BYTES.saturating_sub(self.line.len());
            self.line
                .extend_from_slice(piece.get(..room).unwrap_or(piece));
            if pieces.peek().is_some() {
                self.finish(&mut emit);
            }
        }
    }

    /// Hands the unfinished last line, if any, to `emit`.
    pub(crate) fn finish(&mut self, mut emit: impl FnMut(&str)) {
        if !self.line.is_empty() {
            emit(&String::from_utf8_lossy(&self.line));
            self.line.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules of a packaging job with two parts.
    fn two_parts() -> ReplyRules {
        ReplyRules::Package {
            parts: 2,
            max_title_bytes: 8,
        }
    }

    /// A packaging reply with these chapters.
    fn packaged(chapters: &[(&str, u64)]) -> Vec<u8> {
        serde_json::to_vec(&MediaJobReply::Ok(MediaJobOutput::FileWithChapters {
            chapters: chapters.iter().map(|(t, s)| ((*t).into(), *s)).collect(),
            track: None,
        }))
        .unwrap()
    }

    #[test]
    fn a_reply_says_only_what_its_job_could() {
        let rules = two_parts();
        assert!(parse_reply(&rules, &packaged(&[("One", 0), ("Two", 5)])).is_ok());
        for wrong in [
            packaged(&[("One", 0), ("Two", 5), ("Three", 9)]),
            packaged(&[("a long title", 0)]),
            packaged(&[("One", 5), ("Two", 0)]),
            br#"{"status":"ok","result":"file"}"#.to_vec(),
            br#"{"status":"ok","result":"chapters","chapters":[]}"#.to_vec(),
        ] {
            assert!(
                matches!(parse_reply(&rules, &wrong), Err(ReplyError::Broken(_))),
                "{}",
                String::from_utf8_lossy(&wrong)
            );
        }
        let align = ReplyRules::Align {
            titles: vec!["One".into(), "Two".into()],
        };
        let aligned = |body: &str| {
            parse_reply(
                &align,
                format!(r#"{{"status":"ok","result":"chapters","chapters":{body}}}"#).as_bytes(),
            )
        };
        assert!(aligned(r#"[["One",0],["Two",7]]"#).is_ok());
        assert!(aligned(r#"[["One",0]]"#).is_err());
        assert!(aligned(r#"[["One",0],["Evil",7]]"#).is_err());
    }

    #[test]
    fn a_reply_is_bounded_by_its_job() {
        let max = ReplyRules::File.max_bytes();
        assert_eq!(
            parse_reply(&ReplyRules::File, &vec![b' '; max + 1]),
            Err(ReplyError::TooLarge(max))
        );
        let extract = ReplyRules::Extract {
            limits: Limits::UPLOAD_DEFAULTS,
        };
        assert!(extract.max_bytes() <= MAX_REPLY_BYTES);
        assert!(two_parts().max_bytes() > max);
        assert_eq!(parse_reply(&ReplyRules::File, b""), Err(ReplyError::Empty));
    }

    #[test]
    fn a_workers_words_are_cut_and_cleaned() {
        let reply = serde_json::to_vec(&MediaJobReply::Err {
            message: format!("bad\n\u{1b}[31m{}", "x".repeat(MAX_MESSAGE_CHARS)),
        })
        .unwrap();
        let Err(ReplyError::Failed(message)) = parse_reply(&ReplyRules::File, &reply) else {
            panic!("a failure is a failure");
        };
        assert_eq!(message.chars().count(), MAX_MESSAGE_CHARS);
        assert!(message.starts_with("bad  [31mx"), "{message}");
    }

    #[test]
    fn stderr_lines_are_split_and_capped() {
        let mut cap = LineCap::default();
        let mut lines = Vec::new();
        let long = vec![b'x'; MAX_STDERR_LINE_BYTES];
        for bytes in [&b"one\ntw"[..], b"o\n\n", &long, &long, b"\nlast"] {
            cap.push(bytes, |line| lines.push(line.to_string()));
            assert!(cap.line.len() <= MAX_STDERR_LINE_BYTES);
        }
        cap.finish(|line| lines.push(line.to_string()));
        let lengths: Vec<usize> = lines.iter().map(String::len).collect();
        assert_eq!(&lines[..2], ["one", "two"]);
        assert_eq!(lengths, [3, 3, MAX_STDERR_LINE_BYTES, 4]);
    }
}
