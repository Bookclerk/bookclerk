//! What a patron sends the taste routes, read sans IO.
//!
//! The bodies of `POST /api/discover/taste/radar`,
//! `POST /api/discover/taste/matches`,
//! `PATCH /api/discover/taste/axes/{axis_id}` and
//! `PATCH /api/discover/taste` are a signed-in patron's bytes. Each has a
//! typed body the route extracts and a `parse_*` function over the raw
//! bytes that does the same read and the same checks, which the
//! `taste_request` fuzz target and its corpus replay drive
//! (`docs/contributing/fuzzing.md`). The ids in those routes' paths are
//! read by [`TasteAxisId::parse`](super::TasteAxisId::parse) and
//! [`TasteWorkId::parse`](super::TasteWorkId::parse).

use serde::Deserialize;

use super::taste_choices::{clean_name, LibraryPrior, TasteAxisChange, TasteImportance};
use crate::{LibraryError, Result};

/// Most bytes the text fields of a store title sent for a radar may take
/// together: its title, authors, series, genres and description.
pub const MAX_RADAR_TITLE_BYTES: usize = 16 * 1024;

/// Most books one `POST /api/discover/taste/matches` asks about: the
/// largest page of store results a list shows at once.
pub const MAX_MATCH_BOOKS: usize = 48;

/// Body of `POST /api/discover/taste/radar`: a library work by id, or a
/// store title by what is known of it, or both for a store title whose
/// work is known: that work, and its text for while that work has no
/// vector or the caller may not see it.
#[derive(Debug, Default, Clone, PartialEq, Eq, utoipa::ToSchema)]
pub struct RadarRequest {
    /// The library work to place. When set, the other fields are read
    /// as the store title they describe only when its text fields take
    /// at most 16,384 bytes together, and then: to measure the book
    /// while the work has no vector yet, while the library knows it by
    /// its title alone and they name a genre, a series or a synopsis, or
    /// when the caller may not see it and their taste holds no wish for
    /// it; and `genres` to pick spokes while
    /// neither the work nor a wish for it has genres. Otherwise the work
    /// waits for its own vector, or is refused.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    pub work_id: Option<String>,
    /// Display title of a store title; required without `work_id`.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Its authors, as one comma-separated line.
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Its series names, as one comma-separated line.
    #[schema(example = "Hainish Cycle")]
    pub series: Option<String>,
    /// Its genres or categories, as one line.
    #[schema(example = "Science Fiction, Classics")]
    pub genres: Option<String>,
    /// Its synopsis, embedded in pieces of whole sentences of up to 1,600
    /// characters, at most 16 pieces; the text fields take at most 16,384
    /// bytes together.
    #[schema(example = "An envoy is sent to a planet of perpetual winter.")]
    pub description: Option<String>,
}

/// The book a radar is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadarBook<'a> {
    /// A library work, by its id with the white space around it removed.
    Work(&'a str),
    /// A store title, by its display title with the white space around
    /// it removed; the request's other fields say the rest.
    Title(&'a str),
}

impl RadarRequest {
    /// Which book the request asks about.
    ///
    /// A `work_id` that is not blank names a library work; the other
    /// fields are then only a fallback ([`Self::fallback_title`]). Without
    /// one the request needs a `title` that is not
    /// blank, and its text fields may take at most
    /// [`MAX_RADAR_TITLE_BYTES`] together.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for a request that names neither
    /// a work nor a title, or whose title fields are too long.
    pub fn book(&self) -> Result<RadarBook<'_>> {
        if let Some(id) = named(self.work_id.as_ref()) {
            return Ok(RadarBook::Work(id));
        }
        let Some(title) = named(self.title.as_ref()) else {
            return Err(LibraryError::Invalid(
                "a radar needs a work_id or a title".to_string(),
            ));
        };
        self.check_title_bytes()?;
        Ok(RadarBook::Title(title))
    }

    /// The store title a request that names a work also describes, to be
    /// read where that work says too little (`work_id`): its display title with the
    /// white space around it removed, when it is not blank and the text
    /// fields fit in [`MAX_RADAR_TITLE_BYTES`] together.
    #[must_use]
    pub fn fallback_title(&self) -> Option<&str> {
        named(self.work_id.as_ref())?;
        let title = named(self.title.as_ref())?;
        self.check_title_bytes().ok()?;
        Some(title)
    }

    /// Whether the store title a request that names a work also describes
    /// ([`Self::fallback_title`]) says more than its title and authors: a
    /// genre, a series or a synopsis. A title alone says less of a book
    /// than the vector the library keeps for it.
    #[must_use]
    pub fn fallback_says_something(&self) -> bool {
        self.fallback_title().is_some()
            && [&self.series, &self.genres, &self.description]
                .into_iter()
                .any(|field| named(field.as_ref()).is_some())
    }

    /// Checks that the text fields fit in [`MAX_RADAR_TITLE_BYTES`]
    /// together.
    fn check_title_bytes(&self) -> Result<()> {
        let bytes: usize = [
            &self.title,
            &self.authors,
            &self.series,
            &self.genres,
            &self.description,
        ]
        .into_iter()
        .map(|field| field.as_deref().map_or(0, str::len))
        .sum();
        if bytes > MAX_RADAR_TITLE_BYTES {
            return Err(LibraryError::Invalid(format!(
                "a title's fields take at most {MAX_RADAR_TITLE_BYTES} bytes together"
            )));
        }
        Ok(())
    }
}

/// Body of `POST /api/discover/taste/matches`: the books of a list whose
/// match with the caller's taste is asked for, each as a radar names one.
#[derive(Debug, Default, Clone, PartialEq, Eq, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct MatchesRequest {
    /// At most 48 books, answered in this order. One that names neither a
    /// work nor a title, or whose text is too long for a radar, has no
    /// known match; the others are still answered.
    pub books: Vec<RadarRequest>,
}

impl MatchesRequest {
    /// Checks that no more than [`MAX_MATCH_BOOKS`] books are asked about.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for a longer list.
    pub fn validate(&self) -> Result<()> {
        if self.books.len() > MAX_MATCH_BOOKS {
            return Err(LibraryError::Invalid(format!(
                "at most {MAX_MATCH_BOOKS} books are matched at once"
            )));
        }
        Ok(())
    }
}

/// `field` trimmed, when it is set and not blank.
fn named(field: Option<&String>) -> Option<&str> {
    field
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
}

/// Body of `PATCH /api/discover/taste/axes/{axis_id}`: each field left
/// out stays as it is.
#[derive(Debug, Default, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct AxisChoiceBody {
    /// The caller's name for the axis, at most 60 characters; `null`
    /// gives back the profile's name.
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "Cosy mysteries")]
    pub name: Option<Option<String>>,
    /// How much the axis should count.
    pub importance: Option<TasteImportance>,
}

impl AxisChoiceBody {
    /// Checks the body and gives the change it asks for, a name trimmed
    /// with its runs of white space made one space.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for a name that is empty, longer
    /// than [`MAX_TASTE_AXIS_NAME_CHARS`](super::MAX_TASTE_AXIS_NAME_CHARS)
    /// or holds control characters.
    pub fn validate(self) -> Result<TasteAxisChange> {
        let name = match self.name {
            Some(Some(name)) => Some(Some(clean_name(&name)?)),
            Some(None) => Some(None),
            None => None,
        };
        Ok(TasteAxisChange {
            name,
            importance: self.importance,
        })
    }
}

/// Body of `PATCH /api/discover/taste`.
#[derive(Debug, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct TasteSettingsBody {
    /// Whether the library's shelves may stand in while the caller has few
    /// books of their own.
    pub library_prior: LibraryPrior,
}

impl TasteSettingsBody {
    /// Whether the library's shelves may stand in.
    #[must_use]
    pub fn library_prior(&self) -> LibraryPrior {
        self.library_prior
    }
}

/// Implements `Deserialize` for a body from its field-for-field remote
/// shadow, accepting only a JSON object: a derived struct also reads from
/// an array of its fields in order, which the routes refuse.
macro_rules! object_body {
    ($body:ty, $shadow:ty, $expecting:literal) => {
        impl<'de> Deserialize<'de> for $body {
            fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                /// Reads the body from a map only.
                struct ObjectOnly;
                impl<'de> serde::de::Visitor<'de> for ObjectOnly {
                    type Value = $body;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str($expecting)
                    }
                    fn visit_map<A>(self, map: A) -> std::result::Result<$body, A::Error>
                    where
                        A: serde::de::MapAccess<'de>,
                    {
                        <$shadow>::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    }
                }
                deserializer.deserialize_map(ObjectOnly)
            }
        }
    };
}

/// The fields of [`RadarRequest`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "RadarRequest")]
struct RadarRequestFields {
    /// See [`RadarRequest::work_id`].
    work_id: Option<String>,
    /// See [`RadarRequest::title`].
    title: Option<String>,
    /// See [`RadarRequest::authors`].
    authors: Option<String>,
    /// See [`RadarRequest::series`].
    series: Option<String>,
    /// See [`RadarRequest::genres`].
    genres: Option<String>,
    /// See [`RadarRequest::description`].
    description: Option<String>,
}

pub(super) use object_body;

object_body!(RadarRequest, RadarRequestFields, "a radar request object");

/// The fields of [`MatchesRequest`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "MatchesRequest", deny_unknown_fields)]
struct MatchesRequestFields {
    /// See [`MatchesRequest::books`].
    books: Vec<RadarRequest>,
}

object_body!(
    MatchesRequest,
    MatchesRequestFields,
    "a taste matches request object"
);

/// The fields of [`AxisChoiceBody`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "AxisChoiceBody", deny_unknown_fields)]
struct AxisChoiceFields {
    /// See [`AxisChoiceBody::name`].
    #[serde(default, deserialize_with = "present")]
    name: Option<Option<String>>,
    /// See [`AxisChoiceBody::importance`].
    importance: Option<TasteImportance>,
}

object_body!(AxisChoiceBody, AxisChoiceFields, "an axis choice object");

/// The fields of [`TasteSettingsBody`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "TasteSettingsBody", deny_unknown_fields)]
struct TasteSettingsFields {
    /// See [`TasteSettingsBody::library_prior`].
    library_prior: LibraryPrior,
}

object_body!(
    TasteSettingsBody,
    TasteSettingsFields,
    "a taste settings object"
);

/// Reads a field that is present, `null` included, as `Some`.
fn present<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

/// Parses and checks a `POST /api/discover/taste/radar` body from its raw
/// bytes, the way the route reads it: JSON into [`RadarRequest`], then
/// [`RadarRequest::book`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's
/// JSON shape (a field written twice, a field that is not a string or
/// `null`, an array instead of an object) or a request
/// [`RadarRequest::book`] refuses.
pub fn parse_taste_radar_request(body: &[u8]) -> Result<RadarRequest> {
    let request = serde_json::from_slice::<RadarRequest>(body)
        .map_err(|err| LibraryError::Invalid(format!("radar body: {err}")))?;
    request.book()?;
    Ok(request)
}

/// Parses and checks a `POST /api/discover/taste/matches` body from its
/// raw bytes, the way the route reads it: JSON into [`MatchesRequest`],
/// then [`MatchesRequest::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's
/// JSON shape (a missing, repeated or unknown field, or a book a radar's
/// JSON would not read as) or more than [`MAX_MATCH_BOOKS`] books.
pub fn parse_taste_matches_request(body: &[u8]) -> Result<MatchesRequest> {
    let request = serde_json::from_slice::<MatchesRequest>(body)
        .map_err(|err| LibraryError::Invalid(format!("taste matches body: {err}")))?;
    request.validate()?;
    Ok(request)
}

/// Parses and checks a `PATCH /api/discover/taste/axes/{axis_id}` body
/// from its raw bytes, the way the route reads it: JSON into
/// [`AxisChoiceBody`], then [`AxisChoiceBody::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's
/// JSON shape (unknown or repeated fields, wrong types, an importance
/// that is none of `less`, `usual` and `more`) or a name outside its
/// bounds.
pub fn parse_taste_axis_request(body: &[u8]) -> Result<TasteAxisChange> {
    serde_json::from_slice::<AxisChoiceBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("axis body: {err}")))?
        .validate()
}

/// Parses a `PATCH /api/discover/taste` body from its raw bytes, the way
/// the route reads it: JSON into [`TasteSettingsBody`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's
/// JSON shape (unknown or repeated fields, a missing `library_prior`, or
/// one that is neither `on` nor `off`).
pub fn parse_taste_settings_request(body: &[u8]) -> Result<LibraryPrior> {
    serde_json::from_slice::<TasteSettingsBody>(body)
        .map(|body| body.library_prior())
        .map_err(|err| LibraryError::Invalid(format!("taste settings body: {err}")))
}

#[cfg(test)]
// Test code: a failed unwrap is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A body written as an array of its fields in order is refused, as
    /// the routes refuse it: each body is a JSON object only.
    #[test]
    fn an_array_of_the_fields_is_refused() {
        let radar = parse_taste_radar_request(br#"["s","x_id","tes","x_id","s","aix_des"]"#);
        assert!(matches!(radar, Err(LibraryError::Invalid(_))), "{radar:?}");
        let axis = parse_taste_axis_request(br#"[null,"more"]"#);
        assert!(matches!(axis, Err(LibraryError::Invalid(_))), "{axis:?}");
        let settings = parse_taste_settings_request(br#"["on"]"#);
        assert!(
            matches!(settings, Err(LibraryError::Invalid(_))),
            "{settings:?}"
        );
        // The object forms still read.
        parse_taste_axis_request(br#"{"name":null,"importance":"more"}"#).unwrap();
        parse_taste_settings_request(br#"{"library_prior":"on"}"#).unwrap();
    }

    /// A radar names a work, or a title within the bound; a work id wins.
    #[test]
    fn a_radar_asks_about_a_work_or_a_title() {
        let work = parse_taste_radar_request(br#"{"work_id":" w1 ","title":"T"}"#).unwrap();
        assert_eq!(work.book().unwrap(), RadarBook::Work("w1"));
        let title = parse_taste_radar_request(br#"{"work_id":" ","title":" T "}"#).unwrap();
        assert_eq!(title.book().unwrap(), RadarBook::Title("T"));
        for body in [
            &br#"{}"#[..],
            br#"{"title":"  "}"#,
            br#"{"title":"T","title":"U"}"#,
            br#"{"title":7}"#,
            br#"["T"]"#,
        ] {
            assert!(matches!(
                parse_taste_radar_request(body),
                Err(LibraryError::Invalid(_))
            ));
        }
        let long = RadarRequest {
            title: Some("T".into()),
            description: Some("d".repeat(MAX_RADAR_TITLE_BYTES)),
            ..RadarRequest::default()
        };
        assert!(matches!(long.book(), Err(LibraryError::Invalid(_))));
        // A work id is read first, whatever else was sent; a title too
        // long is no fallback.
        let with_work = RadarRequest {
            work_id: Some("w1".into()),
            ..long
        };
        assert_eq!(with_work.book().unwrap(), RadarBook::Work("w1"));
        assert_eq!(with_work.fallback_title(), None);
        assert_eq!(work.fallback_title(), Some("T"));
        assert_eq!(title.fallback_title(), None);
        // A title and authors alone say less than the work's own vector;
        // a genre, a series or a synopsis say more.
        let titled = RadarRequest {
            work_id: Some("w1".into()),
            title: Some("T".into()),
            authors: Some("A".into()),
            genres: Some("  ".into()),
            ..RadarRequest::default()
        };
        assert!(!titled.fallback_says_something());
        let described = RadarRequest {
            series: Some("S".into()),
            ..titled
        };
        assert!(described.fallback_says_something());
        assert!(!with_work.fallback_says_something());
    }

    /// A list of books is read whole: one that names nothing is still in
    /// its place, and only the length is bounded.
    #[test]
    fn a_matches_body_is_a_bounded_list_of_books() {
        let body = parse_taste_matches_request(
            br#"{"books":[{"work_id":"w1"},{"title":" "},{"title":"T","other":1}]}"#,
        )
        .unwrap();
        assert_eq!(body.books.len(), 3);
        assert_eq!(body.books[0].book().unwrap(), RadarBook::Work("w1"));
        assert!(body.books[1].book().is_err());
        assert_eq!(body.books[2].book().unwrap(), RadarBook::Title("T"));
        let of = |books: usize| {
            let list = vec!["{}"; books].join(",");
            parse_taste_matches_request(format!(r#"{{"books":[{list}]}}"#).as_bytes())
        };
        assert_eq!(of(MAX_MATCH_BOOKS).unwrap().books.len(), MAX_MATCH_BOOKS);
        assert!(matches!(
            of(MAX_MATCH_BOOKS + 1),
            Err(LibraryError::Invalid(_))
        ));
        for body in [
            &b"{}"[..],
            br#"[[]]"#,
            br#"{"books":null}"#,
            br#"{"books":[["w1"]]}"#,
            br#"{"books":[{"title":"T","title":"U"}]}"#,
            br#"{"books":[],"more":1}"#,
        ] {
            assert!(matches!(
                parse_taste_matches_request(body),
                Err(LibraryError::Invalid(_))
            ));
        }
    }

    /// An axis body renames, gives the name back, sets the importance, or
    /// leaves each as it is.
    #[test]
    fn an_axis_body_says_what_changes() {
        assert_eq!(
            parse_taste_axis_request(br#"{"name":"  Cosy \t mysteries ","importance":"more"}"#)
                .unwrap(),
            TasteAxisChange {
                name: Some(Some("Cosy mysteries".into())),
                importance: Some(TasteImportance::More),
            }
        );
        assert_eq!(
            parse_taste_axis_request(br#"{"name":null}"#).unwrap(),
            TasteAxisChange {
                name: Some(None),
                importance: None,
            }
        );
        assert_eq!(
            parse_taste_axis_request(b"{}").unwrap(),
            TasteAxisChange::default()
        );
        for body in [
            &br#"{"name":" "}"#[..],
            br#"{"name":"a\u0007b"}"#,
            br#"{"importance":"lots"}"#,
            br#"{"other":1}"#,
        ] {
            assert!(matches!(
                parse_taste_axis_request(body),
                Err(LibraryError::Invalid(_))
            ));
        }
    }

    /// A settings body is the library setting and nothing else.
    #[test]
    fn a_settings_body_is_the_library_setting() {
        assert_eq!(
            parse_taste_settings_request(br#"{"library_prior":"off"}"#).unwrap(),
            LibraryPrior::Off
        );
        for body in [
            &b"{}"[..],
            br#"{"library_prior":"maybe"}"#,
            br#"{"library_prior":"on","x":1}"#,
        ] {
            assert!(matches!(
                parse_taste_settings_request(body),
                Err(LibraryError::Invalid(_))
            ));
        }
    }
}
