//! The passages of a transcript a text-embedding model reads
//! (`docs/adr/transcripts.md`, *Vectors*).
//!
//! A copy's transcript becomes one vector for each two-minute window of
//! what was listened to and one for the book. [`windows`] says which
//! windows a copy has and what text each holds, in pieces short enough
//! for a model to read whole; [`mean`] makes one vector of several, the
//! way a window's vector is made of its pieces' and the book's of its
//! windows'.

use crate::file::Transcript;

/// Length of a window, in milliseconds: two minutes.
pub const WINDOW_MS: u64 = 120_000;

/// The shortest end of a listened span that is a window of its own, in
/// milliseconds. A shorter end joins the window before it, so half a
/// sentence does not count as much in the book's vector as two minutes.
pub const MIN_WINDOW_MS: u64 = WINDOW_MS / 4;

/// Most characters in one piece of a window's text, whatever the model:
/// a model that reads 512 tokens of a text reads about 2,000 characters
/// of English, so a piece of this length is read whole.
pub const PIECE_CHARS: usize = 1600;

/// Characters counted for each token a model reads. English runs to
/// about four characters a token; three leaves room for the other
/// languages written in an alphabet. A script that takes a token or more
/// for every character needs a count of its own, which no speech model
/// the library ships writes yet.
pub const CHARS_PER_TOKEN: usize = 3;

/// Fewest characters in a piece, however little a model says it reads.
pub const MIN_PIECE_CHARS: usize = 64;

/// Most characters in one piece of text for a model that reads at most
/// `max_tokens` tokens of a text: [`CHARS_PER_TOKEN`] for each token,
/// between [`MIN_PIECE_CHARS`] and [`PIECE_CHARS`]; [`PIECE_CHARS`] for a
/// model that lists no limit.
#[must_use]
pub fn piece_chars(max_tokens: Option<u32>) -> usize {
    max_tokens.map_or(PIECE_CHARS, |tokens| {
        usize::try_from(tokens)
            .unwrap_or(usize::MAX)
            .saturating_mul(CHARS_PER_TOKEN)
            .clamp(MIN_PIECE_CHARS, PIECE_CHARS)
    })
}

/// Most windows one copy is given: more than 1,000 hours of audio. What
/// follows them is left out.
pub const MAX_WINDOWS: usize = 32_768;

/// Version of how a transcript's vectors are made: how long a window is,
/// which text it holds, how the text is cut into pieces and how the
/// pieces' vectors are put together. A vector is comparable only with
/// vectors made the same way. Raise it with any change to [`windows`],
/// [`piece_chars`] or [`mean`], together with a migration that removes the stored
/// `transcript` and `section` vectors, which do not say which version
/// made them.
pub const VECTOR_FORMAT: u32 = 1;

/// One audio file's transcript with its place in the copy.
#[derive(Debug, Clone, Copy)]
pub struct CopyFile<'a> {
    /// Where the file starts in the copy's running time, in milliseconds.
    pub offset_ms: u64,
    /// What was heard in the file.
    pub transcript: &'a Transcript,
}

/// One window of a copy with the text heard in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Where the window starts in the copy's running time, in
    /// milliseconds.
    pub start_ms: u64,
    /// Where it ends; after it starts.
    pub end_ms: u64,
    /// The text of the stretches that start in the window, in spoken
    /// order, in pieces of at most the characters [`windows`] was given;
    /// never empty, and no piece is empty.
    pub pieces: Vec<String>,
}

/// The spans of the copy that were listened to, in order, with spans that
/// touch or overlap joined (a span that ends where the next file starts
/// continues in it). `silent` are spans of the copy's running time that
/// were listened to and are in no transcript.
fn listened(files: &[CopyFile<'_>], silent: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u64, u64)> = files
        .iter()
        .flat_map(|file| {
            file.transcript.header.covered.iter().map(|(start, end)| {
                (
                    file.offset_ms.saturating_add(*start),
                    file.offset_ms.saturating_add(*end),
                )
            })
        })
        .chain(silent.iter().copied())
        .filter(|(start, end)| end > start)
        .collect();
    spans.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match joined.last_mut() {
            Some((_, last)) if *last >= start => *last = (*last).max(end),
            _ => joined.push((start, end)),
        }
    }
    joined
}

/// The windows `span` is cut into: [`WINDOW_MS`] each from its start, the
/// last one shorter, or longer by an end under [`MIN_WINDOW_MS`].
fn cut(span: (u64, u64), into: &mut Vec<(u64, u64)>) {
    let (mut start, end) = span;
    while start < end && into.len() < MAX_WINDOWS {
        let next = start.saturating_add(WINDOW_MS);
        let stop = if end.saturating_sub(next) < MIN_WINDOW_MS {
            end
        } else {
            next
        };
        into.push((start, stop));
        start = stop;
    }
}

/// Adds `text` to `pieces`: onto the last piece while it stays within
/// `limit` characters, else as new pieces, cut at a space where a text
/// longer than a piece has one in its second half.
fn add(pieces: &mut Vec<String>, last_chars: &mut usize, text: &str, limit: usize) {
    let mut rest = text.trim();
    while !rest.is_empty() {
        let length = rest.chars().count();
        if *last_chars > 0 && *last_chars + 1 + length <= limit {
            if let Some(last) = pieces.last_mut() {
                last.push(' ');
                last.push_str(rest);
                *last_chars += 1 + length;
                return;
            }
        }
        if length <= limit {
            pieces.push(rest.to_owned());
            *last_chars = length;
            return;
        }
        let end = rest
            .char_indices()
            .nth(limit)
            .map_or(rest.len(), |(at, _)| at);
        let at = rest[..end]
            .rfind(' ')
            .filter(|at| rest[..*at].chars().count() >= limit / 2)
            .unwrap_or(end);
        pieces.push(rest[..at].trim_end().to_owned());
        // A whole piece: the next text starts another.
        *last_chars = limit;
        rest = rest[at..].trim_start();
    }
}

/// The windows of a copy that hold text, in order.
///
/// What was listened to is cut into windows of [`WINDOW_MS`] from the
/// start of each listened span, so a sampled copy has a window for each
/// two minutes it was sampled at and a copy heard whole has one for every
/// two minutes of it. A stretch belongs to the window it starts in. A
/// window in which nothing was said is left out.
///
/// # Arguments
///
/// * `files` - The copy's transcripts, each with where its file starts.
///   Any order.
/// * `piece_chars` - Most characters in one piece of a window's text
///   ([`piece_chars`]); at least 1 is used.
#[must_use]
pub fn windows(files: &[CopyFile<'_>], piece_chars: usize) -> Vec<Window> {
    windows_with(files, &[], piece_chars)
}

/// [`windows`] of a copy some of whose files were listened to and hold
/// no speech.
///
/// Such a file has no transcript, but it was listened to all the same:
/// were it left out, the span around it would start elsewhere, and the
/// windows after it would hold other text than in a copy whose every
/// file has speech.
///
/// # Arguments
///
/// * `files` - The copy's transcripts, each with where its file starts.
///   Any order.
/// * `silent` - Spans of the copy's running time, in milliseconds, that
///   were listened to and are in no transcript. Any order; a span that
///   does not end after it starts is left out.
/// * `piece_chars` - Most characters in one piece of a window's text
///   ([`piece_chars`]); at least 1 is used.
#[must_use]
pub fn windows_with(
    files: &[CopyFile<'_>],
    silent: &[(u64, u64)],
    piece_chars: usize,
) -> Vec<Window> {
    let piece_chars = piece_chars.max(1);
    let mut bounds = Vec::new();
    for span in listened(files, silent) {
        cut(span, &mut bounds);
    }
    let mut stretches: Vec<(u64, &str)> = files
        .iter()
        .flat_map(|file| {
            file.transcript.stretches.iter().map(|stretch| {
                (
                    file.offset_ms.saturating_add(stretch.start_ms),
                    stretch.text.as_str(),
                )
            })
        })
        .collect();
    stretches.sort_by_key(|(start, _)| *start);
    let mut windows = Vec::new();
    let mut next = 0;
    for (start_ms, end_ms) in bounds {
        // Stretches before the window started where nothing is listed as
        // listened to.
        while stretches.get(next).is_some_and(|(at, _)| *at < start_ms) {
            next += 1;
        }
        let mut pieces = Vec::new();
        let mut last_chars = 0;
        while let Some((_, text)) = stretches.get(next).filter(|(at, _)| *at < end_ms) {
            add(&mut pieces, &mut last_chars, text, piece_chars);
            next += 1;
        }
        if !pieces.is_empty() {
            windows.push(Window {
                start_ms,
                end_ms,
                pieces,
            });
        }
    }
    windows
}

/// The Euclidean length of `vector`, counted in 64 bits so the squares
/// of large numbers do not overflow and those of small ones are not lost.
fn length(vector: impl IntoIterator<Item = f64>) -> f64 {
    vector.into_iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// One vector of several: each at length 1, added, and made length 1, so
/// a long vector counts no more than a short one.
///
/// # Arguments
///
/// * `vectors` - The vectors. One that is all zeros, holds a number that
///   is not finite, or is of another size than the first usable one is
///   left out; one that points somewhere counts, however long or short.
///
/// # Returns
///
/// The vector and how many went into it; `None` when none could, or they
/// cancel each other out.
#[must_use]
pub fn mean<'a>(vectors: impl IntoIterator<Item = &'a [f32]>) -> Option<(Vec<f32>, usize)> {
    let mut sum: Vec<f64> = Vec::new();
    let mut count = 0_usize;
    for vector in vectors {
        let size = length(vector.iter().map(|x| f64::from(*x)));
        if !size.is_finite() || size == 0.0 || (count > 0 && vector.len() != sum.len()) {
            continue;
        }
        if count == 0 {
            sum = vec![0.0; vector.len()];
        }
        for (into, x) in sum.iter_mut().zip(vector) {
            *into += f64::from(*x) / size;
        }
        count += 1;
    }
    let size = length(sum.iter().copied());
    // Unit vectors that cancel out leave only rounding behind.
    if count == 0 || !size.is_finite() || size <= f64::from(f32::EPSILON) {
        return None;
    }
    Some((sum.iter().map(|x| narrow(x / size)).collect(), count))
}

/// `x`, a number between -1 and 1, in 32 bits.
#[allow(clippy::cast_possible_truncation)] // of a unit vector: rounding, by design
fn narrow(x: f64) -> f32 {
    x as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{Header, Stretch, FORMAT};
    use crate::plan::Mode;

    /// A transcript of a file `duration_ms` long, listened to at
    /// `covered`, with a stretch of `text` at each `(start, text)`.
    fn transcript(duration_ms: u64, covered: &[(u64, u64)], said: &[(u64, &str)]) -> Transcript {
        Transcript {
            header: Header {
                transcript: FORMAT,
                model: "@speech/tiny".into(),
                revision: "r1".into(),
                mode: Mode::Sample,
                duration_ms,
                language: None,
                word_times: false,
                covered: covered.to_vec(),
            },
            stretches: said
                .iter()
                .map(|(start, text)| Stretch {
                    start_ms: *start,
                    end_ms: start + 1_000,
                    text: (*text).to_owned(),
                    confidence: None,
                    words: Vec::new(),
                })
                .collect(),
        }
    }

    /// The windows as `(start, end, pieces)`.
    fn plain(windows: &[Window]) -> Vec<(u64, u64, Vec<&str>)> {
        windows
            .iter()
            .map(|window| {
                (
                    window.start_ms,
                    window.end_ms,
                    window.pieces.iter().map(String::as_str).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_copy_heard_whole_has_a_window_every_two_minutes() {
        let heard = transcript(
            300_000,
            &[(0, 300_000)],
            &[
                (0, "one"),
                (119_000, "two"),
                (120_000, "three"),
                (299_000, "four"),
            ],
        );
        let windows = windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        assert_eq!(
            plain(&windows),
            vec![
                (0, 120_000, vec!["one two"]),
                (120_000, 240_000, vec!["three"]),
                (240_000, 300_000, vec!["four"]),
            ]
        );
    }

    #[test]
    fn a_silent_file_is_listened_to_all_the_same() {
        // A silent minute, then a file of three minutes with speech.
        let heard = transcript(
            180_000,
            &[(0, 180_000)],
            &[(1_000, "one"), (61_000, "two"), (179_000, "three")],
        );
        let spoken = [CopyFile {
            offset_ms: 60_000,
            transcript: &heard,
        }];
        let windows = windows_with(&spoken, &[(0, 60_000), (9, 9)], PIECE_CHARS);
        assert_eq!(
            plain(&windows),
            vec![
                (0, 120_000, vec!["one"]),
                (120_000, 240_000, vec!["two three"]),
            ]
        );
        // Without the silent file the windows start where speech does.
        assert_eq!(
            plain(&super::windows(&spoken, PIECE_CHARS)),
            vec![
                (60_000, 180_000, vec!["one two"]),
                (180_000, 240_000, vec!["three"]),
            ]
        );
    }

    #[test]
    fn a_short_end_joins_the_window_before_it() {
        let heard = transcript(
            140_000,
            &[(0, 140_000)],
            &[(1_000, "start"), (139_000, "end")],
        );
        let windows = windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        assert_eq!(plain(&windows), vec![(0, 140_000, vec!["start end"])]);
        // An end of a quarter window stands alone.
        let heard = transcript(150_000, &[(0, 150_000)], &[(1_000, "a"), (149_000, "b")]);
        let windows = super::windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        assert_eq!(
            plain(&windows),
            vec![(0, 120_000, vec!["a"]), (120_000, 150_000, vec!["b"])]
        );
    }

    #[test]
    fn a_sampled_copy_has_a_window_for_each_sample() {
        // The second sample runs over the end of the first file into the
        // second; the files are given out of order.
        let first = transcript(
            400_000,
            &[(10_000, 130_000), (340_000, 400_000)],
            &[(10_000, "alpha"), (341_000, "beta")],
        );
        let second = transcript(
            200_000,
            &[(0, 60_000)],
            &[(5_000, "gamma"), (59_000, "delta")],
        );
        let windows = windows(
            &[
                CopyFile {
                    offset_ms: 400_000,
                    transcript: &second,
                },
                CopyFile {
                    offset_ms: 0,
                    transcript: &first,
                },
            ],
            PIECE_CHARS,
        );
        assert_eq!(
            plain(&windows),
            vec![
                (10_000, 130_000, vec!["alpha"]),
                (340_000, 460_000, vec!["beta gamma delta"]),
            ]
        );
    }

    #[test]
    fn silence_and_text_outside_what_was_heard_make_no_window() {
        let heard = transcript(
            600_000,
            &[(0, 120_000), (240_000, 360_000), (240_000, 240_000)],
            &[(130_000, "stray"), (250_000, "kept")],
        );
        let windows = windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        assert_eq!(plain(&windows), vec![(240_000, 360_000, vec!["kept"])]);
        assert!(super::windows(&[], PIECE_CHARS).is_empty());
    }

    #[test]
    fn long_text_is_cut_into_pieces() {
        let sentence = "word ".repeat(100);
        let said: Vec<(u64, &str)> = (0..5).map(|n| (n * 10_000, sentence.as_str())).collect();
        let heard = transcript(120_000, &[(0, 120_000)], &said);
        let windows = windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        let [window] = windows.as_slice() else {
            panic!("one window");
        };
        // Three stretches of 499 characters fit a piece with the spaces
        // between them; the fourth starts the next.
        assert_eq!(window.pieces.len(), 2);
        assert_eq!(window.pieces[0].chars().count(), 3 * 499 + 2);
        assert_eq!(window.pieces[1].chars().count(), 2 * 499 + 1);
        assert!(window
            .pieces
            .iter()
            .all(|piece| piece.chars().count() <= PIECE_CHARS));
    }

    #[test]
    fn a_stretch_longer_than_a_piece_is_cut_at_a_space() {
        let spaced = "é ".repeat(2_000);
        let solid = "x".repeat(PIECE_CHARS * 2 + 10);
        let heard = transcript(
            120_000,
            &[(0, 120_000)],
            &[
                (0, "short"),
                (1_000, &spaced),
                (2_000, &solid),
                (3_000, "tail"),
            ],
        );
        let windows = windows(
            &[CopyFile {
                offset_ms: 0,
                transcript: &heard,
            }],
            PIECE_CHARS,
        );
        let pieces = &windows[0].pieces;
        assert!(pieces
            .iter()
            .all(|piece| !piece.is_empty() && piece.chars().count() <= PIECE_CHARS));
        assert_eq!(pieces[0], "short");
        assert!(pieces[1].ends_with('é'));
        let joined: String = pieces.concat().split_whitespace().collect();
        let said: String = format!("short{spaced}{solid}tail")
            .split_whitespace()
            .collect();
        assert_eq!(joined, said);
        // The short text after a cut one continues its last piece.
        assert!(pieces.last().is_some_and(|last| last.ends_with("x tail")));
    }

    #[test]
    fn a_piece_is_as_long_as_the_model_reads() {
        assert_eq!(piece_chars(None), PIECE_CHARS);
        assert_eq!(piece_chars(Some(512)), 1536);
        assert_eq!(piece_chars(Some(8192)), PIECE_CHARS);
        assert_eq!(piece_chars(Some(4)), MIN_PIECE_CHARS);
        assert_eq!(piece_chars(Some(u32::MAX)), PIECE_CHARS);
        let heard = transcript(
            120_000,
            &[(0, 120_000)],
            &[(0, "one two three"), (1_000, "four five"), (2_000, "six")],
        );
        let file = [CopyFile {
            offset_ms: 0,
            transcript: &heard,
        }];
        assert_eq!(
            plain(&windows(&file, 13)),
            vec![(0, 120_000, vec!["one two three", "four five six"])]
        );
        // A limit of nothing is a limit of one character.
        assert_eq!(windows(&file, 0)[0].pieces.len(), 22);
    }

    #[test]
    fn a_copy_has_no_more_windows_than_the_limit() {
        let end = WINDOW_MS * (u64::try_from(MAX_WINDOWS).unwrap() + 5);
        let mut bounds = Vec::new();
        cut((0, end), &mut bounds);
        assert_eq!(bounds.len(), MAX_WINDOWS);
    }

    #[test]
    fn the_mean_counts_every_vector_the_same() {
        let (vector, count) = mean([[10.0_f32, 0.0].as_slice(), &[0.0, 0.5]]).expect("a vector");
        assert_eq!(count, 2);
        assert!((vector[0] - vector[1]).abs() < 1e-6);
        assert!((length(vector.iter().map(|x| f64::from(*x))) - 1.0).abs() < 1e-6);
        // One vector comes back at length 1.
        let (vector, count) = mean([[3.0_f32, 4.0].as_slice()]).expect("a vector");
        assert_eq!(count, 1);
        assert!((vector[0] - 0.6).abs() < 1e-6 && (vector[1] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn a_very_long_or_very_short_vector_still_counts() {
        for second in [[0.0_f32, 1e-8], [0.0, 1e20], [0.0, 1e-30]] {
            let (vector, count) = mean([[1.0_f32, 0.0].as_slice(), &second]).expect("a vector");
            assert_eq!(count, 2, "{second:?}");
            assert!((vector[0] - vector[1]).abs() < 1e-6, "{vector:?}");
        }
    }

    #[test]
    fn the_mean_leaves_out_what_is_no_vector() {
        let (vector, count) = mean([
            [0.0_f32, 0.0].as_slice(),
            &[f32::NAN, 1.0],
            &[0.0, 2.0],
            &[1.0, 2.0, 3.0],
        ])
        .expect("a vector");
        assert_eq!(count, 1);
        assert_eq!(vector, vec![0.0, 1.0]);
        assert!(mean(std::iter::empty::<&[f32]>()).is_none());
        assert!(mean([[0.0_f32].as_slice()]).is_none());
        // Opposite vectors have no direction together.
        assert!(mean([[1.0_f32, 0.0].as_slice(), &[-1.0, 0.0]]).is_none());
    }
}
