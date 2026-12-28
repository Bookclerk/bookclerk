//! The transcript as it is stored beside the audio it was made from.
//!
//! A transcript file is UTF-8 text of JSON lines, each ended by a line
//! feed. The first line is the [`Header`]: which model wrote the text,
//! how much of the audio was listened to, and whether the words carry
//! times. Every further line is one [`Stretch`] of the audio that held
//! speech, in order: where it starts and ends, the text, and the words
//! with their times.
//!
//! ```text
//! {"transcript":1,"model":"@transcriber/parakeet-tdt-v3","revision":"sha256:…","mode":"sample","duration_ms":36000000,"word_times":true,"covered":[[1065000,1185000]]}
//! {"s":1065000,"e":1088400,"t":"It is a truth universally acknowledged,","c":97,"w":[["It",1065080,1065240],["is",1065240,1065400]]}
//! ```
//!
//! The file sits on a storage destination, where anything may rewrite it,
//! and a linked library may send one along with the audio, so
//! [`Transcript::parse`] treats it as untrusted: it is bounded in size,
//! and every time, word and name in it is checked against the rules a
//! model's reply is held to before anything is rendered from it.

use bookclerk_plugin_abi::{
    MAX_AI_MODEL_NAME_BYTES, MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS,
    MAX_AI_SPEECH_WORD_BYTES,
};
use serde::{Deserialize, Serialize};

use crate::plan::{Mode, MAX_AUDIO_MS};

/// The number in a header's `transcript` field: this layout.
pub const FORMAT: u32 = 1;

/// Largest transcript file read, in bytes. A full transcript of a
/// 100-hour book with word times is about 30 MiB.
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Longest line read, in bytes: the longest text a model may write and
/// the most words, each with the longest times, fit in under 200 KiB.
pub const MAX_LINE_BYTES: usize = 256 * 1024;

/// Most stretches in one transcript: 1,000 hours cut every 25 seconds
/// is 144,000.
pub const MAX_STRETCHES: usize = 1 << 18;

/// Most spans of audio a header lists as listened to.
pub const MAX_COVERED_SPANS: usize = 4096;

/// Longest model revision, in bytes, as the model contract has it.
pub const MAX_REVISION_BYTES: usize = 128;

/// Longest language tag, in bytes, as the model contract has it.
pub const MAX_LANGUAGE_TAG_BYTES: usize = 35;

/// Why a transcript file is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    /// The file is longer than [`MAX_FILE_BYTES`], a line is longer than
    /// [`MAX_LINE_BYTES`], or there are more than [`MAX_STRETCHES`] lines.
    #[error("the transcript is larger than a transcript may be")]
    TooLarge,
    /// The file is empty or does not end in a line feed.
    #[error("the transcript does not end in a whole line")]
    Unfinished,
    /// A line is not the JSON this layout has. Lines count from 1.
    #[error("line {line} of the transcript is not readable: {reason}")]
    Syntax {
        /// The line, counting the header as 1.
        line: usize,
        /// What the JSON reader said.
        reason: String,
    },
    /// A field holds a value this layout does not allow. Lines count
    /// from 1.
    #[error("line {line} of the transcript has a bad `{field}`")]
    Field {
        /// The line, counting the header as 1.
        line: usize,
        /// The field, by its name in the file.
        field: &'static str,
    },
}

/// The first line of a transcript file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// The layout: [`FORMAT`].
    pub transcript: u32,
    /// Full name of the model that wrote the text
    /// (`@<plugin id>/<model id>`): one line of at most 192 bytes.
    pub model: String,
    /// The model's revision when it wrote the text: 1 to
    /// [`MAX_REVISION_BYTES`] bytes of printable ASCII without spaces.
    pub revision: String,
    /// Whether the file was sampled or listened to whole.
    pub mode: Mode,
    /// Length of the audio file, in milliseconds; at most 1,000 hours.
    pub duration_ms: u64,
    /// The language the model was told or said it wrote, as a BCP 47
    /// tag, when one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Whether the stretches carry a time for every word.
    pub word_times: bool,
    /// The spans of the audio that were listened to, as `[start, end]` in
    /// milliseconds, in order and apart. Audio in a span with no stretch
    /// over it held no speech.
    pub covered: Vec<(u64, u64)>,
}

/// One word of a stretch with its place in the audio file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word(
    /// The word as written, with its punctuation: 1 to 128 bytes, no white
    /// space.
    pub String,
    /// When it starts, in milliseconds from the start of the file.
    pub u64,
    /// When it ends; not before it starts.
    pub u64,
);

/// One stretch of audio that held speech.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stretch {
    /// Where the stretch starts, in milliseconds from the start of the
    /// file.
    #[serde(rename = "s")]
    pub start_ms: u64,
    /// Where it ends; after it starts.
    #[serde(rename = "e")]
    pub end_ms: u64,
    /// What was said: one line of 1 to 16,384 bytes.
    #[serde(rename = "t")]
    pub text: String,
    /// How sure the model was of the text, 1 to 100, when it said.
    #[serde(rename = "c", default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    /// The words of the text in spoken order, each inside the stretch;
    /// empty unless the header says `word_times`.
    #[serde(rename = "w", default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

/// A transcript: its header and its stretches in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// The first line.
    pub header: Header,
    /// The stretches that held speech, in order, none overlapping.
    pub stretches: Vec<Stretch>,
}

/// A limit of the model contract as a length.
fn cap(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// Whether `text` is one line of plain text: no control character.
fn is_plain_line(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// Whether `tag` has the shape of a language tag: ASCII letters and
/// digits in `-`-separated parts of 1 to 8 characters.
fn is_language_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_LANGUAGE_TAG_BYTES
        && tag.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// Reads one line as a JSON object with named fields.
///
/// The derived readers would also take the fields as an array in the
/// order they are declared, which is not this layout.
///
/// # Errors
///
/// The JSON error, or one that says an object was expected.
fn named<'de, T: Deserialize<'de>>(line: &'de [u8]) -> Result<T, serde_json::Error> {
    let first = line.iter().find(|byte| !byte.is_ascii_whitespace());
    if first.is_some_and(|byte| *byte != b'{') {
        return Err(serde::de::Error::custom("expected an object"));
    }
    serde_json::from_slice(line)
}

impl Header {
    /// The name of the first field that breaks a rule.
    fn bad_field(&self) -> Option<&'static str> {
        if self.transcript != FORMAT {
            return Some("transcript");
        }
        if self.model.is_empty()
            || self.model.len() > cap(MAX_AI_MODEL_NAME_BYTES)
            || !is_plain_line(&self.model)
        {
            return Some("model");
        }
        if self.revision.is_empty()
            || self.revision.len() > MAX_REVISION_BYTES
            || !self.revision.bytes().all(|b| b.is_ascii_graphic())
        {
            return Some("revision");
        }
        if self.duration_ms > MAX_AUDIO_MS {
            return Some("duration_ms");
        }
        if self
            .language
            .as_deref()
            .is_some_and(|tag| !is_language_tag(tag))
        {
            return Some("language");
        }
        let mut last_end = 0;
        let apart = self
            .covered
            .iter()
            .enumerate()
            .all(|(index, (start, end))| {
                let ok =
                    start < end && *end <= self.duration_ms && (index == 0 || *start > last_end);
                last_end = *end;
                ok
            });
        if self.covered.len() > MAX_COVERED_SPANS || !apart {
            return Some("covered");
        }
        None
    }
}

impl Stretch {
    /// The name of the first field that breaks a rule, for a stretch that
    /// follows one ending at `after_ms`.
    ///
    /// `span` is the first covered span that does not end before the
    /// stretches read so far; it moves forward with them, so a file of
    /// many spans and many stretches is checked in one pass over each.
    fn bad_field(&self, header: &Header, after_ms: u64, span: &mut usize) -> Option<&'static str> {
        if self.start_ms < after_ms {
            return Some("s");
        }
        // Spans stand apart and in order, and no later stretch starts
        // before this one, so a span that ends by this start holds none
        // of what follows.
        while header
            .covered
            .get(*span)
            .is_some_and(|(_, end)| *end <= self.start_ms)
        {
            *span += 1;
        }
        let covered = header
            .covered
            .get(*span)
            .is_some_and(|(start, end)| *start <= self.start_ms && self.end_ms <= *end);
        if self.end_ms <= self.start_ms || !covered {
            return Some("e");
        }
        if self.text.is_empty()
            || self.text.len() > cap(MAX_AI_SPEECH_TEXT_BYTES)
            || !is_plain_line(&self.text)
        {
            return Some("t");
        }
        if self
            .confidence
            .is_some_and(|sure| !(1..=100).contains(&sure))
        {
            return Some("c");
        }
        if self.words.len() > cap(MAX_AI_SPEECH_WORDS)
            || (!header.word_times && !self.words.is_empty())
        {
            return Some("w");
        }
        let mut last_start = self.start_ms;
        let in_order = self.words.iter().all(|Word(word, start, end)| {
            let ok = !word.is_empty()
                && word.len() <= cap(MAX_AI_SPEECH_WORD_BYTES)
                && !word.chars().any(|c| c.is_control() || c.is_whitespace())
                && *start >= last_start
                && start <= end
                && *end <= self.end_ms;
            last_start = *start;
            ok
        });
        (!in_order).then_some("w")
    }
}

impl Transcript {
    /// Checks every rule of the layout.
    ///
    /// # Errors
    ///
    /// [`TranscriptError::Field`] for the first field that breaks a rule,
    /// and [`TranscriptError::TooLarge`] for more than [`MAX_STRETCHES`]
    /// stretches.
    pub fn check(&self) -> Result<(), TranscriptError> {
        if let Some(field) = self.header.bad_field() {
            return Err(TranscriptError::Field { line: 1, field });
        }
        if self.stretches.len() > MAX_STRETCHES {
            return Err(TranscriptError::TooLarge);
        }
        let mut after_ms = 0;
        let mut span = 0;
        for (index, stretch) in self.stretches.iter().enumerate() {
            if let Some(field) = stretch.bad_field(&self.header, after_ms, &mut span) {
                return Err(TranscriptError::Field {
                    line: index + 2,
                    field,
                });
            }
            after_ms = stretch.end_ms;
        }
        Ok(())
    }

    /// Reads a transcript file.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The whole file.
    ///
    /// # Errors
    ///
    /// [`TranscriptError`] for a file that is too large, cut short, not
    /// this layout's JSON, or that breaks one of its rules.
    pub fn parse(bytes: &[u8]) -> Result<Self, TranscriptError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(TranscriptError::TooLarge);
        }
        let Some(body) = bytes.strip_suffix(b"\n") else {
            return Err(TranscriptError::Unfinished);
        };
        let mut lines = body.split(|byte| *byte == b'\n').enumerate();
        let syntax = |line: usize, err: &serde_json::Error| TranscriptError::Syntax {
            line: line + 1,
            reason: err.to_string(),
        };
        let (_, first) = lines.next().ok_or(TranscriptError::Unfinished)?;
        if first.len() > MAX_LINE_BYTES {
            return Err(TranscriptError::TooLarge);
        }
        let header: Header = named(first).map_err(|err| syntax(0, &err))?;
        let mut stretches = Vec::new();
        for (index, line) in lines {
            if line.len() > MAX_LINE_BYTES || stretches.len() == MAX_STRETCHES {
                return Err(TranscriptError::TooLarge);
            }
            stretches.push(named(line).map_err(|err| syntax(index, &err))?);
        }
        let transcript = Self { header, stretches };
        transcript.check()?;
        Ok(transcript)
    }

    /// Writes the transcript as a file.
    ///
    /// # Errors
    ///
    /// What [`Transcript::check`] refuses, and
    /// [`TranscriptError::TooLarge`] for a file or line over the limits
    /// [`Transcript::parse`] reads.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TranscriptError> {
        self.check()?;
        let mut bytes = Vec::new();
        let mut write = |value: Result<Vec<u8>, serde_json::Error>, line: usize| {
            let json = value.map_err(|err| TranscriptError::Syntax {
                line,
                reason: err.to_string(),
            })?;
            if json.len() > MAX_LINE_BYTES || bytes.len() + json.len() >= MAX_FILE_BYTES {
                return Err(TranscriptError::TooLarge);
            }
            bytes.extend_from_slice(&json);
            bytes.push(b'\n');
            Ok(())
        };
        write(serde_json::to_vec(&self.header), 1)?;
        for (index, stretch) in self.stretches.iter().enumerate() {
            write(serde_json::to_vec(stretch), index + 2)?;
        }
        Ok(bytes)
    }

    /// The text of the transcript: one line for each stretch.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for stretch in &self.stretches {
            text.push_str(&stretch.text);
            text.push('\n');
        }
        text
    }

    /// How much audio was listened to, in milliseconds.
    #[must_use]
    pub fn covered_ms(&self) -> u64 {
        self.header
            .covered
            .iter()
            .map(|(start, end)| end.saturating_sub(*start))
            .sum()
    }

    /// The number of words in the text, counted at white space.
    #[must_use]
    pub fn word_count(&self) -> u64 {
        self.stretches
            .iter()
            .map(|stretch| {
                u64::try_from(stretch.text.split_whitespace().count()).unwrap_or(u64::MAX)
            })
            .sum()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            transcript: FORMAT,
            model: "@transcriber/parakeet-tdt-v3".into(),
            revision: "sha256:0123abcd".into(),
            mode: Mode::Sample,
            duration_ms: 600_000,
            language: Some("en".into()),
            word_times: true,
            covered: vec![(10_000, 130_000), (300_000, 420_000)],
        }
    }

    fn transcript() -> Transcript {
        Transcript {
            header: header(),
            stretches: vec![
                Stretch {
                    start_ms: 10_000,
                    end_ms: 12_400,
                    text: "It is a truth,".into(),
                    confidence: Some(97),
                    words: vec![
                        Word("It".into(), 10_080, 10_240),
                        Word("is".into(), 10_240, 10_400),
                        Word("a".into(), 10_400, 10_400),
                        Word("truth,".into(), 10_480, 12_400),
                    ],
                },
                Stretch {
                    start_ms: 12_400,
                    end_ms: 30_000,
                    text: "universally acknowledged".into(),
                    confidence: None,
                    words: Vec::new(),
                },
                Stretch {
                    start_ms: 300_000,
                    end_ms: 420_000,
                    text: "é".into(),
                    confidence: Some(1),
                    words: vec![Word("é".into(), 300_000, 420_000)],
                },
            ],
        }
    }

    /// The field `change` makes bad, as writing and reading both report it.
    fn refused(change: impl FnOnce(&mut Transcript)) -> (usize, &'static str) {
        let mut changed = transcript();
        change(&mut changed);
        let Err(TranscriptError::Field { line, field }) = changed.to_bytes() else {
            panic!("expected a refused field");
        };
        (line, field)
    }

    #[test]
    fn a_transcript_reads_back_as_it_was_written() {
        let bytes = transcript().to_bytes().unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            r#"{"transcript":1,"model":"@transcriber/parakeet-tdt-v3","revision":"sha256:0123abcd","mode":"sample","duration_ms":600000,"language":"en","word_times":true,"covered":[[10000,130000],[300000,420000]]}"#
        );
        assert_eq!(
            lines[1],
            r#"{"s":10000,"e":12400,"t":"It is a truth,","c":97,"w":[["It",10080,10240],["is",10240,10400],["a",10400,10400],["truth,",10480,12400]]}"#
        );
        assert_eq!(
            lines[2],
            r#"{"s":12400,"e":30000,"t":"universally acknowledged"}"#
        );
        assert!(text.ends_with('\n'));
        assert_eq!(Transcript::parse(&bytes).unwrap(), transcript());
    }

    #[test]
    fn a_transcript_with_no_speech_is_a_header_alone() {
        let silent = Transcript {
            header: Header {
                language: None,
                word_times: false,
                mode: Mode::Full,
                covered: vec![(0, 600_000)],
                ..header()
            },
            stretches: Vec::new(),
        };
        let bytes = silent.to_bytes().unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("language"));
        assert_eq!(Transcript::parse(&bytes).unwrap(), silent);
        assert_eq!((silent.text().as_str(), silent.word_count()), ("", 0));
        assert_eq!(silent.covered_ms(), 600_000);
    }

    #[test]
    fn text_and_counts_come_from_the_stretches() {
        let transcript = transcript();
        assert_eq!(
            transcript.text(),
            "It is a truth,\nuniversally acknowledged\né\n"
        );
        assert_eq!(transcript.word_count(), 7);
        assert_eq!(transcript.covered_ms(), 240_000);
    }

    #[test]
    fn header_fields_out_of_range_are_refused() {
        assert_eq!(refused(|t| t.header.transcript = 2), (1, "transcript"));
        assert_eq!(refused(|t| t.header.model.clear()), (1, "model"));
        assert_eq!(refused(|t| t.header.model = "a".repeat(193)), (1, "model"));
        assert_eq!(refused(|t| t.header.model = "a\nb".into()), (1, "model"));
        assert_eq!(refused(|t| t.header.revision.clear()), (1, "revision"));
        assert_eq!(
            refused(|t| t.header.revision = "a b".into()),
            (1, "revision")
        );
        assert_eq!(
            refused(|t| t.header.revision = "a".repeat(129)),
            (1, "revision")
        );
        assert_eq!(
            refused(|t| t.header.duration_ms = MAX_AUDIO_MS + 1),
            (1, "duration_ms")
        );
        for tag in ["", "en_US", "toolongpart", &"a-".repeat(18)] {
            assert_eq!(
                refused(|t| t.header.language = Some(tag.to_owned())),
                (1, "language"),
                "{tag}"
            );
        }
        // Spans must be in order, apart, not empty and inside the file.
        for covered in [
            vec![(5, 5)],
            vec![(0, 600_001)],
            vec![(0, 100), (100, 200)],
            vec![(300, 400), (0, 100)],
            vec![(0, 1); MAX_COVERED_SPANS + 1],
        ] {
            assert_eq!(
                refused(|t| {
                    t.stretches.clear();
                    t.header.covered = covered;
                }),
                (1, "covered")
            );
        }
        // The longest names allowed pass.
        let mut longest = transcript();
        longest.header.model = "a".repeat(192);
        longest.header.revision = "a".repeat(128);
        longest.header.language = Some("zh-Hant-TW".into());
        assert!(longest.check().is_ok());
    }

    #[test]
    fn stretches_out_of_place_are_refused() {
        // Before the one ahead, outside what was listened to, or empty.
        assert_eq!(refused(|t| t.stretches[1].start_ms = 12_399), (3, "s"));
        assert_eq!(refused(|t| t.stretches[0].end_ms = 10_000), (2, "e"));
        assert_eq!(refused(|t| t.stretches[1].end_ms = 130_001), (3, "e"));
        assert_eq!(refused(|t| t.stretches[0].start_ms = 9_999), (2, "e"));
        assert_eq!(
            refused(|t| {
                t.stretches[1].start_ms = 100_000;
                t.stretches[1].end_ms = 310_000;
            }),
            (3, "e")
        );
        assert_eq!(refused(|t| t.stretches[2].text.clear()), (4, "t"));
        assert_eq!(refused(|t| t.stretches[1].text = "a\tb".into()), (3, "t"));
        assert_eq!(
            refused(|t| t.stretches[1].text = "a".repeat(16_385)),
            (3, "t")
        );
        assert_eq!(refused(|t| t.stretches[0].confidence = Some(0)), (2, "c"));
        assert_eq!(refused(|t| t.stretches[0].confidence = Some(101)), (2, "c"));
    }

    #[test]
    fn words_out_of_place_are_refused() {
        let word = |t: &mut Transcript, change: fn(&mut Word)| change(&mut t.stretches[0].words[1]);
        assert_eq!(refused(|t| word(t, |w| w.0.clear())), (2, "w"));
        assert_eq!(refused(|t| word(t, |w| w.0 = "two words".into())), (2, "w"));
        assert_eq!(refused(|t| word(t, |w| w.0 = "a".repeat(129))), (2, "w"));
        assert_eq!(refused(|t| word(t, |w| w.1 = 10_079)), (2, "w"));
        assert_eq!(refused(|t| word(t, |w| w.2 = 10_239)), (2, "w"));
        assert_eq!(refused(|t| t.stretches[0].words[3].2 = 12_401), (2, "w"));
        assert_eq!(refused(|t| t.stretches[0].words[0].1 = 9_999), (2, "w"));
        assert_eq!(
            refused(|t| {
                t.stretches[1].words = vec![Word("a".into(), 12_400, 12_400); 1025];
            }),
            (3, "w")
        );
        // A transcript without word times carries none.
        assert_eq!(refused(|t| t.header.word_times = false), (2, "w"));
    }

    #[test]
    fn files_that_are_not_this_layout_are_refused() {
        let good = transcript().to_bytes().unwrap();
        assert_eq!(Transcript::parse(b""), Err(TranscriptError::Unfinished));
        assert_eq!(
            Transcript::parse(&good[..good.len() - 1]),
            Err(TranscriptError::Unfinished)
        );
        let syntax = |bytes: &[u8]| match Transcript::parse(bytes) {
            Err(TranscriptError::Syntax { line, .. }) => line,
            other => panic!("expected a syntax error, got {other:?}"),
        };
        assert_eq!(syntax(b"\n"), 1);
        assert_eq!(syntax(b"{}\n"), 1);
        assert_eq!(syntax(b"[1]\n"), 1);
        // The fields in their order without their names, which the
        // derived readers would take for a header or a stretch.
        assert_eq!(syntax(b"[1,\"m\",\"r\",\"sample\",1,null,false,[]]\n"), 1);
        let header_line = good.split(|byte| *byte == b'\n').next().unwrap();
        let mut unnamed = header_line.to_vec();
        unnamed.extend_from_slice(b"\n [10000,12400,\"It\",null,[]]\n");
        assert_eq!(syntax(&unnamed), 2);
        // A field this layout does not have, in the header or a stretch.
        let text = String::from_utf8(good.clone()).unwrap();
        assert_eq!(
            syntax(
                text.replacen("{\"transcript\"", "{\"x\":1,\"transcript\"", 1)
                    .as_bytes()
            ),
            1
        );
        assert_eq!(
            syntax(
                text.replacen("{\"s\":12400", "{\"x\":1,\"s\":12400", 1)
                    .as_bytes()
            ),
            3
        );
        // An empty line, a number too large, and a line that is not UTF-8.
        assert_eq!(syntax(text.replacen("}\n{", "}\n\n{", 1).as_bytes()), 2);
        assert_eq!(syntax(text.replace("\"c\":97", "\"c\":256").as_bytes()), 2);
        let mut broken = good.clone();
        let at = broken.iter().position(|b| *b == b'I').unwrap();
        broken[at] = 0xff;
        assert_eq!(syntax(&broken), 2);
        assert!(Transcript::parse(&good).is_ok());
    }

    #[test]
    fn files_over_the_limits_are_refused() {
        let good = transcript().to_bytes().unwrap();
        let mut long_line = good.clone();
        long_line.extend(vec![b' '; MAX_LINE_BYTES + 1]);
        long_line.push(b'\n');
        assert_eq!(
            Transcript::parse(&long_line),
            Err(TranscriptError::TooLarge)
        );
        let mut long_header = vec![b' '; MAX_LINE_BYTES + 1];
        long_header.extend(&good);
        assert_eq!(
            Transcript::parse(&long_header),
            Err(TranscriptError::TooLarge)
        );
        let mut huge = good;
        huge.resize(MAX_FILE_BYTES + 1, b'\n');
        assert_eq!(Transcript::parse(&huge), Err(TranscriptError::TooLarge));

        // More stretches than a transcript holds, read or written.
        let mut many = Transcript {
            header: Header {
                word_times: false,
                duration_ms: MAX_AUDIO_MS,
                covered: vec![(0, MAX_AUDIO_MS)],
                ..header()
            },
            stretches: Vec::new(),
        };
        let mut lines = many.to_bytes().unwrap();
        for index in 0..=u64::try_from(MAX_STRETCHES).unwrap() {
            lines.extend(format!("{{\"s\":{index},\"e\":{},\"t\":\"a\"}}\n", index + 1).bytes());
        }
        assert_eq!(Transcript::parse(&lines), Err(TranscriptError::TooLarge));
        many.stretches = (0..=u64::try_from(MAX_STRETCHES).unwrap())
            .map(|index| Stretch {
                start_ms: index,
                end_ms: index + 1,
                text: "a".into(),
                confidence: None,
                words: Vec::new(),
            })
            .collect();
        assert_eq!(many.to_bytes(), Err(TranscriptError::TooLarge));
        many.stretches.pop();
        assert_eq!(Transcript::parse(&many.to_bytes().unwrap()).unwrap(), many);
    }

    #[test]
    fn errors_say_where() {
        let field = TranscriptError::Field {
            line: 3,
            field: "w",
        };
        assert_eq!(field.to_string(), "line 3 of the transcript has a bad `w`");
        assert!(TranscriptError::TooLarge.to_string().contains("larger"));
        assert!(TranscriptError::Unfinished
            .to_string()
            .contains("whole line"));
        let syntax = Transcript::parse(b"{\n").unwrap_err().to_string();
        assert!(
            syntax.starts_with("line 1 of the transcript is not readable"),
            "{syntax}"
        );
    }
}
