//! Shared oracle for the `taste_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron sends the taste routes. An
//! input's first byte picks the part under test:
//!
//! - `r`: the rest is the body of `POST /api/discover/taste/radar`, read
//!   by [`parse_taste_radar_request`]. Accepted exactly when it is one
//!   JSON object in which `work_id`, `title`, `authors`, `series`,
//!   `genres` and `description` are each absent, `null` or a string and
//!   written at most once (other keys are not read), and it names a book:
//!   a `work_id` that is not blank, or else a `title` that is not blank
//!   with the five text fields taking at most 16,384 bytes together. An
//!   accepted body names the work by its id trimmed, or the title by its
//!   title trimmed. A body that names a work also has the fallback title
//!   of a `title` that is not blank, trimmed, when the five text fields
//!   take at most 16,384 bytes together.
//! - `m`: the rest is the body of `POST /api/discover/taste/matches`,
//!   read by [`parse_taste_matches_request`]. Accepted exactly when it is
//!   one JSON object whose one key `books`, written once, is a list of at
//!   most 48 objects, each with the six fields of a radar body absent,
//!   `null` or a string and written at most once (other keys are not
//!   read). Each book is then the one a radar body with those fields would
//!   name, or none where a radar would refuse it.
//! - `a`: the rest is the body of
//!   `PATCH /api/discover/taste/axes/{axis_id}`, read by
//!   [`parse_taste_axis_request`]. Accepted exactly when it is one JSON
//!   object with no repeated keys and no keys besides `name` and
//!   `importance`, where `name` is absent, `null` or a string that, with
//!   its white space runs made one space and trimmed, has 1 to 60
//!   characters and no control character, and `importance` is absent,
//!   `null`, `less`, `usual` or `more`. An accepted body yields the
//!   cleaned name (`null` gives the name back) and the importance.
//! - `s`: the rest is the body of `PATCH /api/discover/taste`, read by
//!   [`parse_taste_settings_request`]. Accepted exactly when it is one
//!   JSON object with the one key `library_prior`, written once, of `on`
//!   or `off`.
//! - `x`: the rest is the `{axis_id}` path part, read by
//!   [`TasteAxisId::parse`]. Accepted exactly when it is `ax_` and 1 to
//!   40 ASCII letters, digits or underscores; the id is kept unchanged.
//! - `w`: the rest is the `{work_id}` path part of
//!   `/api/discover/taste/exclusions/{work_id}`, read by
//!   [`TasteWorkId::parse`]. Accepted exactly when it is 1 to 64 ASCII
//!   letters, digits or hyphens; the id is kept unchanged.
//!
//! The bodies are checked against this file's own reading of the bytes,
//! key by key, rather than the typed bodies; the ids byte by byte. A
//! refused body is `Invalid`, never another error. Any other first byte,
//! and an id that is not UTF-8 (a path part always is), is not checked.

use bookclerk_library::{
    parse_taste_axis_request, parse_taste_matches_request, parse_taste_radar_request,
    parse_taste_settings_request, LibraryError, LibraryPrior, RadarBook, RadarRequest,
    TasteAxisChange, TasteAxisId, TasteImportance, TasteWorkId,
};
use serde::de::{Deserialize, Deserializer, Error as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking: a radar body at its bound, with room
/// for escapes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Most bytes the route documents for a store title's five text fields.
const DOCUMENTED_RADAR_BYTES: usize = 16 * 1024;

/// Most books the route documents for one list of matches.
const DOCUMENTED_MATCH_BOOKS: usize = 48;

/// Most characters the route documents for an axis name.
const DOCUMENTED_NAME_CHARS: usize = 60;

/// The radar body's fields, written out rather than read from the parser.
const RADAR_KEYS: [&str; 6] = [
    "work_id",
    "title",
    "authors",
    "series",
    "genres",
    "description",
];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body or path part.
///
/// # Returns
///
/// True when the parser accepted the input.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((selector, rest)) = data.split_first() else {
        return false;
    };
    match selector {
        b'r' => check_radar(rest),
        b'm' => check_matches(rest),
        b'a' => check_axis(rest),
        b's' => check_settings(rest),
        b'x' => check_axis_id(rest),
        b'w' => check_work_id(rest),
        _ => false,
    }
}

/// Asserts `got` is the refusal a bad body gets.
fn assert_refused<T: std::fmt::Debug>(got: &Result<T, LibraryError>, data: &[u8]) {
    assert!(
        matches!(got, Err(LibraryError::Invalid(_))),
        "{:?}: {got:?}",
        String::from_utf8_lossy(data)
    );
}

/// What the oracle expects a radar body to ask about.
#[derive(Debug, PartialEq, Eq)]
enum Book {
    /// A library work, by its trimmed id, with the trimmed title read
    /// while it has no vector.
    Work(String, Option<String>),
    /// A store title, by its trimmed title.
    Title(String),
}

/// Checks one radar body.
fn check_radar(data: &[u8]) -> bool {
    let got = parse_taste_radar_request(data);
    let Some(want) = expected_radar(data) else {
        assert_refused(&got, data);
        return false;
    };
    let request =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(
        book_of(&request),
        Some(want),
        "{:?}",
        String::from_utf8_lossy(data)
    );
    true
}

/// The book `request` names; `None` when it names none.
fn book_of(request: &RadarRequest) -> Option<Book> {
    match request.book() {
        Ok(RadarBook::Work(id)) => Some(Book::Work(
            id.to_string(),
            request.fallback_title().map(str::to_string),
        )),
        Ok(RadarBook::Title(title)) => Some(Book::Title(title.to_string())),
        Err(LibraryError::Invalid(_)) => None,
        Err(err) => panic!("a request that names no book is invalid, not {err:?}"),
    }
}

/// Checks one body that asks for the matches of a list.
fn check_matches(data: &[u8]) -> bool {
    /// The object with its one list, each book as its entries.
    struct Books(Vec<BookEntries>);

    impl<'de> Visitor<'de> for Books {
        type Value = Self;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with books")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
            let mut books = None;
            while let Some(key) = map.next_key::<String>()? {
                if key != "books" || books.is_some() {
                    return Err(A::Error::custom("another or a repeated key"));
                }
                books = Some(map.next_value::<Vec<BookEntries>>()?);
            }
            books.map(Self).ok_or_else(|| A::Error::custom("no books"))
        }
    }

    /// One book's entries, repeats included.
    struct BookEntries(Vec<(String, Option<Value>)>);

    impl<'de> Deserialize<'de> for BookEntries {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            de.deserialize_map(Entries(&RADAR_KEYS)).map(Self)
        }
    }

    let read = || {
        let mut de = serde_json::Deserializer::from_slice(data);
        let books = de.deserialize_map(Books(Vec::new())).ok()?;
        de.end().ok()?;
        let books: Vec<Option<Book>> = books
            .0
            .iter()
            .map(|book| radar_fields(&book.0).map(|fields| named_book(&fields)))
            .collect::<Option<_>>()?;
        (books.len() <= DOCUMENTED_MATCH_BOOKS).then_some(books)
    };
    let got = parse_taste_matches_request(data);
    let Some(want) = read() else {
        assert_refused(&got, data);
        return false;
    };
    let request =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    let books: Vec<Option<Book>> = request.books.iter().map(book_of).collect();
    assert_eq!(books, want, "{:?}", String::from_utf8_lossy(data));
    true
}

/// The book a radar body asks about by the documented rules; `None` when
/// it must be refused.
fn expected_radar(data: &[u8]) -> Option<Book> {
    named_book(&radar_fields(&entries(data, &RADAR_KEYS)?)?)
}

/// The fields of a radar body from its entries; `None` when one is written
/// twice or is neither `null` nor a string.
fn radar_fields(entries: &[(String, Option<Value>)]) -> Option<Vec<(&str, Option<&str>)>> {
    let mut fields: Vec<(&str, Option<&str>)> = Vec::new();
    for (key, value) in entries {
        // A key the body does not have is not read, however often written.
        let Some(value) = value else { continue };
        if fields.iter().any(|(seen, _)| seen == key) {
            return None;
        }
        match value {
            Value::Null => fields.push((key, None)),
            Value::String(text) => fields.push((key, Some(text))),
            _ => return None,
        }
    }
    Some(fields)
}

/// The book a radar body with `fields` names by the documented rules;
/// `None` when it names none.
fn named_book(fields: &[(&str, Option<&str>)]) -> Option<Book> {
    let text = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| *value)
    };
    let named = |name: &str| text(name).map(str::trim).filter(|text| !text.is_empty());
    let bytes: usize = RADAR_KEYS[1..]
        .iter()
        .map(|name| text(name).map_or(0, str::len))
        .sum();
    let fits = bytes <= DOCUMENTED_RADAR_BYTES;
    if let Some(id) = named("work_id") {
        let fallback = named("title").filter(|_| fits).map(str::to_string);
        return Some(Book::Work(id.to_string(), fallback));
    }
    let title = named("title")?;
    fits.then(|| Book::Title(title.to_string()))
}

/// Checks one axis body.
fn check_axis(data: &[u8]) -> bool {
    let got = parse_taste_axis_request(data);
    let Some(want) = expected_axis(data) else {
        assert_refused(&got, data);
        return false;
    };
    let change =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(change, want, "{:?}", String::from_utf8_lossy(data));
    true
}

/// The change an axis body asks for by the documented rules; `None` when
/// it must be refused.
fn expected_axis(data: &[u8]) -> Option<TasteAxisChange> {
    let entries = known_once(data, &["name", "importance"])?;
    let mut change = TasteAxisChange::default();
    for (key, value) in entries {
        match (key.as_str(), value) {
            ("name", Value::Null) => change.name = Some(None),
            ("name", Value::String(name)) => {
                // Runs of white space made one space, none at the ends.
                let mut cleaned = String::new();
                for word in name.split(char::is_whitespace).filter(|w| !w.is_empty()) {
                    if !cleaned.is_empty() {
                        cleaned.push(' ');
                    }
                    cleaned.push_str(word);
                }
                let chars = cleaned.chars().count();
                if chars == 0
                    || chars > DOCUMENTED_NAME_CHARS
                    || cleaned.chars().any(char::is_control)
                {
                    return None;
                }
                change.name = Some(Some(cleaned));
            }
            ("importance", Value::Null) => {}
            ("importance", Value::String(importance)) => {
                change.importance = Some(match importance.as_str() {
                    "less" => TasteImportance::Less,
                    "usual" => TasteImportance::Usual,
                    "more" => TasteImportance::More,
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    Some(change)
}

/// Checks one settings body.
fn check_settings(data: &[u8]) -> bool {
    let got = parse_taste_settings_request(data);
    let want = known_once(data, &["library_prior"]).and_then(|entries| match entries.as_slice() {
        [(_, Value::String(prior))] if prior == "on" => Some(LibraryPrior::On),
        [(_, Value::String(prior))] if prior == "off" => Some(LibraryPrior::Off),
        _ => None,
    });
    let Some(want) = want else {
        assert_refused(&got, data);
        return false;
    };
    let prior =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(prior, want, "{:?}", String::from_utf8_lossy(data));
    true
}

/// Checks one axis id.
fn check_axis_id(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let want = data.strip_prefix(b"ax_").is_some_and(|tail| {
        (1..=40).contains(&tail.len())
            && tail
                .iter()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_'))
    });
    let got = TasteAxisId::parse(text);
    assert_eq!(got.is_some(), want, "{text:?}");
    if let Some(id) = &got {
        assert_eq!(id.as_str(), text);
    }
    want
}

/// Checks one work id.
fn check_work_id(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let want = (1..=64).contains(&data.len())
        && data
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-'));
    let got = TasteWorkId::parse(text);
    assert_eq!(got.is_some(), want, "{text:?}");
    if let Some(id) = &got {
        assert_eq!(id.as_str(), text);
    }
    want
}

/// The entries of a body that has only the keys in `known`, each written
/// at most once; `None` for any other bytes.
fn known_once(data: &[u8], known: &[&str]) -> Option<Vec<(String, Value)>> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for (key, value) in entries(data, known)? {
        let value = value?;
        if out.iter().any(|(seen, _)| *seen == key) {
            return None;
        }
        out.push((key, value));
    }
    Some(out)
}

/// The top-level entries of the JSON object in `data`, in the order
/// written, repeats included: the value of each key in `known`, and
/// `None` for any other key, whose value is skipped unread as a typed
/// body skips it. `None` when `data` is not one JSON object.
fn entries(data: &[u8], known: &[&str]) -> Option<Vec<(String, Option<Value>)>> {
    let mut de = serde_json::Deserializer::from_slice(data);
    let entries = de.deserialize_map(Entries(known)).ok()?;
    de.end().ok()?;
    Some(entries)
}

/// Collects an object's entries.
struct Entries<'a>(&'a [&'a str]);

impl<'de> Visitor<'de> for Entries<'_> {
    type Value = Vec<(String, Option<Value>)>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = if self.0.contains(&key.as_str()) {
                Some(map.next_value::<Value>()?)
            } else {
                map.next_value::<IgnoredAny>()?;
                None
            };
            entries.push((key, value));
        }
        Ok(entries)
    }
}
