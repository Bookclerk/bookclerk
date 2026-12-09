//! Shared oracle for the `embed_text` fuzz target and the
//! `bookclerk-discover` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the text a book is embedded from
//! ([`embed_text`]): a store's title, genre line and description, cut into
//! pieces at sentence ends and parted by control characters
//! ([`KindPlan`] splits them again). An input is the title, a zero byte,
//! the genre line, a zero byte, then the description; an input with fewer
//! than two zero bytes, or a part that is not UTF-8, is not checked.
//!
//! The oracle reads the fields itself. A field is trimmed after U+001E
//! and U+001F become spaces. The description is read as the model reads
//! it: everything from `<` to the next `>` becomes a space, `&nbsp;`,
//! `&lt;`, `&gt;`, `&quot;`, `&#39;`, `&apos;` and `&amp;` are decoded,
//! control characters become spaces, and runs of white space become one.
//! Then:
//!
//! - with a description, the text is one piece per part of it, each the
//!   title, the genre line when there is one, and the part, a line each;
//!   without one, a single piece of the title (and the genre line, or
//!   else no names: no authors or series are given here);
//! - there are at most 16 parts of at most 1,600 characters, none empty,
//!   and they follow one another from the start of the read description
//!   (with the space between two parts dropped where a cut fell on one):
//!   all of it when fewer than 16 parts were made;
//! - the genre line, when there is one, follows U+001E as the kind;
//! - [`KindPlan`] asks the model for exactly the pieces, then the kind.

use bookclerk_discover::{embed_text, EmbedFields, KindPlan};

/// Largest input worth checking: past the 25,600 characters a
/// description is embedded to, more bytes only repeat the cut.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// What parts the pieces of a book's text.
const CHUNK_MARK: char = '\u{1f}';

/// What parts a book's text from its kind.
const KIND_MARK: char = '\u{1e}';

/// Most characters of a description in one piece.
const PIECE_CHARS: usize = 1600;

/// Most pieces a description is embedded in.
const MOST_PIECES: usize = 16;

/// A field as the oracle reads it: the marks made spaces, then trimmed.
fn field(text: &str) -> String {
    text.replace([KIND_MARK, CHUNK_MARK], " ")
        .trim()
        .to_string()
}

/// A description as the oracle reads it.
fn description(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        if in_tag {
            if c == '>' {
                in_tag = false;
                out.push(' ');
            }
        } else if c == '<' {
            in_tag = true;
        } else if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks one input against [`embed_text`] and [`KindPlan`].
///
/// # Returns
///
/// `true` when the book was embedded in more than one piece, `false`
/// otherwise or when the input was not checked.
///
/// # Panics
///
/// When the text breaks a rule of the module documentation.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let mut parts = data.splitn(3, |&b| b == 0);
    let (Some(title), Some(genres), Some(about)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Ok(title), Ok(genres), Ok(about)) = (
        std::str::from_utf8(title),
        std::str::from_utf8(genres),
        std::str::from_utf8(about),
    ) else {
        return false;
    };
    let text = embed_text(&EmbedFields {
        title,
        genres: Some(genres),
        description: Some(about),
        ..EmbedFields::default()
    });
    let (title, genres, about) = (field(title), field(genres), description(about));
    let head = if genres.is_empty() {
        title.clone()
    } else {
        format!("{title}\n{genres}")
    };
    let (body, kind) = match text.split_once(KIND_MARK) {
        Some((body, kind)) => (body, Some(kind)),
        None => (text.as_str(), None),
    };
    assert_eq!(
        kind,
        (!genres.is_empty()).then_some(genres.as_str()),
        "kind of {text:?}"
    );
    let pieces: Vec<&str> = body.split(CHUNK_MARK).collect();
    if about.is_empty() {
        assert_eq!(pieces, [head.as_str()], "text of {text:?}");
    } else {
        assert!(pieces.len() <= MOST_PIECES, "{} pieces", pieces.len());
        let prefix = format!("{head}\n");
        let said: Vec<&str> = pieces
            .iter()
            .map(|piece| {
                let part = piece
                    .strip_prefix(&prefix)
                    .unwrap_or_else(|| panic!("piece {piece:?} lacks its head {head:?}"));
                assert!(!part.is_empty(), "an empty piece in {text:?}");
                assert!(
                    part.chars().count() <= PIECE_CHARS,
                    "a piece of {} characters",
                    part.chars().count()
                );
                part
            })
            .collect();
        // The parts follow one another through the description, with the
        // one space between them dropped where the cut fell on a space.
        let mut rest = about.as_str();
        for part in &said {
            rest = rest.strip_prefix(' ').unwrap_or(rest);
            rest = rest
                .strip_prefix(part)
                .unwrap_or_else(|| panic!("part {part:?} does not follow in {about:?}"));
        }
        if pieces.len() < MOST_PIECES {
            assert!(rest.is_empty(), "a description cut short: {rest:?} left");
        }
    }
    let plan = KindPlan::of(std::slice::from_ref(&text));
    let mut asked: Vec<String> = pieces.iter().map(|piece| (*piece).to_string()).collect();
    asked.extend(kind.map(str::to_string));
    assert_eq!(
        plan.texts(),
        asked.as_slice(),
        "what the model is asked for {text:?}"
    );
    pieces.len() > 1
}
