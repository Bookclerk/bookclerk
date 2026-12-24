//! What a signed-in caller's `filters` on `GET /api/library/works` says,
//! and what their `sort` and `min_match` on `GET /api/discover/search` say
//! of their taste, read sans IO.
//!
//! The value is a caller's bytes: one JSON object naming, per facet, the
//! values a work may have (`{"genre":["fantasy","horror"],
//! "status":["acquired"]}`). A work passes when it has any value of every
//! facet named. The `works_filters_request` fuzz target and its corpus
//! replay drive [`parse_works_filters`] and [`ByTaste::parse`] (`docs/contributing/fuzzing.md`).

use std::marker::PhantomData;

use bookclerk_resolve::{MediaKind, WorkKind};
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::library_index::{WorkFacet, WorkFilter};
use crate::models::AcquireStatus;
use crate::{LibraryError, Result};

/// Most values one `filters` may name, over all its facets: few enough
/// that a page's statement stays within the smallest database plugin's
/// binds. A `genre` value is matched by each store label it lists
/// (`Fiction, Fantasy`), so it counts once for each.
pub const MAX_WORKS_FILTER_VALUES: usize = 40;

/// Longest value one `filters` may name, in bytes; the page index stores
/// none longer.
pub const MAX_WORKS_FILTER_VALUE_BYTES: usize = 256;

/// A listener's place in a work, as a filter names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListeningStage {
    /// They are part way through it.
    Listening,
    /// They neither started nor finished it.
    NotStarted,
    /// They finished it.
    Finished,
    /// They did not finish it, started or not.
    NotFinished,
}

impl ListeningStage {
    /// Every stage, in the order a menu lists them.
    pub const ALL: [Self; 4] = [
        Self::Listening,
        Self::NotStarted,
        Self::Finished,
        Self::NotFinished,
    ];

    /// The wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Listening => "listening",
            Self::NotStarted => "not_started",
            Self::Finished => "finished",
            Self::NotFinished => "not_finished",
        }
    }

    /// The stage a wire name names.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| stage.as_str() == name)
    }

    /// The page filter for one listener at this stage.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The listener (`users.id`); `None` for a caller with no
    ///   listening of their own.
    #[must_use]
    pub fn filter(self, user_id: Option<i64>) -> WorkFilter {
        match self {
            Self::Listening => WorkFilter::Listening { user_id },
            Self::NotStarted => WorkFilter::NotStarted { user_id },
            Self::Finished => WorkFilter::Finished {
                user_id,
                finished: true,
            },
            Self::NotFinished => WorkFilter::Finished {
                user_id,
                finished: false,
            },
        }
    }
}

/// The least match with the caller's taste a filter lets through, in the
/// percent a match is shown as.
///
/// The page index holds no match: the taste is the caller's own and is
/// measured on the node, so this is not a [`WorkFilter`]. The reader of a
/// page applies it to the ids the other filters let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchFloor {
    /// 60% or more: most of what the caller has chosen themselves.
    Good,
    /// 80% or more: as close as the books at the heart of their taste.
    Strong,
}

impl MatchFloor {
    /// Every floor, lowest first.
    pub const ALL: [Self; 2] = [Self::Good, Self::Strong];

    /// The wire name: the percent.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Good => "60",
            Self::Strong => "80",
        }
    }

    /// The least percent let through.
    #[must_use]
    pub const fn percent(self) -> u8 {
        match self {
            Self::Good => 60,
            Self::Strong => 80,
        }
    }

    /// The floor a wire name names.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|floor| floor.as_str() == name)
    }
}

/// What a page of store results is ordered or filtered by, of the
/// searcher's taste.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ByTaste {
    /// Order the page best match first, the unknown last.
    pub order: bool,
    /// Leave out results below this match, and those with none known.
    pub floor: Option<MatchFloor>,
}

impl ByTaste {
    /// The `sort` that orders a page by the caller's taste.
    pub const SORT: &'static str = "for_you";

    /// Reads the taste's part of a store search's query.
    ///
    /// # Arguments
    ///
    /// * `sort` - The `sort` value; every other name is one of the stores'
    ///   own orders and is not judged here.
    /// * `min_match` - The `min_match` value; absent and blank filter by
    ///   nothing. White space around either value is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when `min_match` names no floor.
    pub fn parse(sort: Option<&str>, min_match: Option<&str>) -> Result<Self> {
        let floor = match min_match.map(str::trim) {
            None | Some("") => None,
            Some(name) => Some(MatchFloor::parse(name).ok_or_else(|| {
                LibraryError::Invalid(String::from("min_match must be 60 or 80"))
            })?),
        };
        Ok(Self {
            order: sort.map(str::trim) == Some(Self::SORT),
            floor,
        })
    }

    /// Whether the page needs every result's match, so that the unknown
    /// ones are worth asking the model for.
    #[must_use]
    pub const fn needs_all(self) -> bool {
        self.order || self.floor.is_some()
    }
}

/// The filters one Library page applies together: values under one facet
/// widen it, facets narrow each other. An empty list does not filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorksFilters {
    /// Authors.
    pub author: Vec<String>,
    /// Narrators.
    pub narrator: Vec<String>,
    /// Series; an empty value is works in no series.
    pub series: Vec<String>,
    /// Genre concept ids, names or store labels.
    pub genre: Vec<String>,
    /// Publishers.
    pub publisher: Vec<String>,
    /// Storefront plugin keys.
    pub source: Vec<String>,
    /// The caller's own tags.
    pub tag: Vec<String>,
    /// Library tags.
    pub library_tag: Vec<String>,
    /// Collections.
    pub collection: Vec<String>,
    /// The caller's place in the work.
    pub progress: Vec<ListeningStage>,
    /// Furthest acquire states.
    pub status: Vec<AcquireStatus>,
    /// Media kinds of the work's editions.
    pub media_kind: Vec<MediaKind>,
    /// Kinds of work.
    pub kind: Vec<WorkKind>,
    /// Least matches with the caller's taste (`match` on the wire); the
    /// lowest named counts ([`Self::match_floor`]).
    pub taste_match: Vec<MatchFloor>,
}

impl WorksFilters {
    /// The indexed facets with their values, in the order they are applied.
    fn indexed(&self) -> [(WorkFacet, &Vec<String>); 8] {
        [
            (WorkFacet::Author, &self.author),
            (WorkFacet::Narrator, &self.narrator),
            (WorkFacet::Series, &self.series),
            (WorkFacet::Genre, &self.genre),
            (WorkFacet::Publisher, &self.publisher),
            (WorkFacet::Source, &self.source),
            (WorkFacet::Tag, &self.library_tag),
            (WorkFacet::Collection, &self.collection),
        ]
    }

    /// How many values are named over all facets.
    #[must_use]
    pub fn values(&self) -> usize {
        self.indexed()
            .iter()
            .map(|(_, values)| values.len())
            .sum::<usize>()
            + self.tag.len()
            + self.progress.len()
            + self.status.len()
            + self.media_kind.len()
            + self.kind.len()
            + self.taste_match.len()
    }

    /// Whether the filters read the caller's own tags, listening or taste.
    #[must_use]
    pub fn is_personal(&self) -> bool {
        !self.tag.is_empty() || !self.progress.is_empty() || !self.taste_match.is_empty()
    }

    /// The least match with the caller's taste a work must have: a work
    /// passes with any value of a facet, so the lowest floor named.
    #[must_use]
    pub fn match_floor(&self) -> Option<MatchFloor> {
        self.taste_match.iter().min().copied()
    }

    /// The page filter these make.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The caller (`users.id`), for tags and progress.
    ///
    /// # Returns
    ///
    /// One [`WorkFilter`] per facet named, but for the taste match
    /// ([`Self::match_floor`]); empty when none is.
    #[must_use]
    pub fn page_filters(&self, user_id: Option<i64>) -> Vec<WorkFilter> {
        let mut filters: Vec<WorkFilter> = self
            .indexed()
            .into_iter()
            .filter(|(_, values)| !values.is_empty())
            .map(|(facet, values)| WorkFilter::AnyFacet {
                facet,
                values: values.clone(),
            })
            .collect();
        if !self.tag.is_empty() {
            filters.push(WorkFilter::Any(
                self.tag
                    .iter()
                    .map(|tag| WorkFilter::Tag {
                        user_id,
                        tag: tag.clone(),
                    })
                    .collect(),
            ));
        }
        if !self.progress.is_empty() {
            filters.push(WorkFilter::Any(
                self.progress
                    .iter()
                    .map(|stage| stage.filter(user_id))
                    .collect(),
            ));
        }
        if !self.status.is_empty() {
            filters.push(WorkFilter::AnyStatus(self.status.clone()));
        }
        if !self.media_kind.is_empty() {
            filters.push(WorkFilter::AnyMedia(self.media_kind.clone()));
        }
        if !self.kind.is_empty() {
            filters.push(WorkFilter::AnyKind(self.kind.clone()));
        }
        filters
    }
}

/// How many labels a genre value lists beyond its first, by the separators
/// store labels are split at.
fn more_labels(genre: &str) -> usize {
    genre.matches([',', ';', '|', '>']).count()
}

/// The object as the JSON names it.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FiltersFields {
    /// See [`WorksFilters::author`].
    author: Vec<String>,
    /// See [`WorksFilters::narrator`].
    narrator: Vec<String>,
    /// See [`WorksFilters::series`].
    series: Vec<String>,
    /// See [`WorksFilters::genre`].
    genre: Vec<String>,
    /// See [`WorksFilters::publisher`].
    publisher: Vec<String>,
    /// See [`WorksFilters::source`].
    source: Vec<String>,
    /// See [`WorksFilters::tag`].
    tag: Vec<String>,
    /// See [`WorksFilters::library_tag`].
    library_tag: Vec<String>,
    /// See [`WorksFilters::collection`].
    collection: Vec<String>,
    /// See [`WorksFilters::progress`].
    progress: Vec<String>,
    /// See [`WorksFilters::status`].
    status: Vec<String>,
    /// See [`WorksFilters::media_kind`].
    media_kind: Vec<String>,
    /// See [`WorksFilters::kind`].
    kind: Vec<String>,
    /// See [`WorksFilters::taste_match`].
    #[serde(rename = "match")]
    taste_match: Vec<String>,
}

/// Accepts a JSON object only, never the array form serde would also take
/// for a struct.
struct ObjectOnly(PhantomData<FiltersFields>);

impl<'de> Visitor<'de> for ObjectOnly {
    type Value = FiltersFields;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        map: A,
    ) -> std::result::Result<FiltersFields, A::Error> {
        FiltersFields::deserialize(MapAccessDeserializer::new(map))
    }
}

/// One facet's free-text values, trimmed, repeats dropped.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a value over
/// [`MAX_WORKS_FILTER_VALUE_BYTES`], or an empty one unless `blank` allows
/// it.
fn texts(facet: &str, values: Vec<String>, blank: bool) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for value in values {
        let value = value.trim();
        if value.is_empty() && !blank {
            return Err(LibraryError::Invalid(format!(
                "`filters`: a `{facet}` value is empty"
            )));
        }
        if value.len() > MAX_WORKS_FILTER_VALUE_BYTES {
            return Err(LibraryError::Invalid(format!(
                "`filters`: a `{facet}` value is longer than {MAX_WORKS_FILTER_VALUE_BYTES} bytes"
            )));
        }
        if !out.iter().any(|seen| seen == value) {
            out.push(value.to_string());
        }
    }
    Ok(out)
}

/// One facet's named values, repeats dropped.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a value `parse` does not know.
fn names<T: PartialEq>(
    facet: &str,
    values: Vec<String>,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Vec<T>> {
    let mut out: Vec<T> = Vec::with_capacity(values.len());
    for value in values {
        let Some(named) = parse(&value) else {
            return Err(LibraryError::Invalid(format!(
                "`filters`: `{facet}` has no value `{}`",
                value.chars().take(64).collect::<String>()
            )));
        };
        if !out.contains(&named) {
            out.push(named);
        }
    }
    Ok(out)
}

/// Reads `filters` of `GET /api/library/works`.
///
/// # Arguments
///
/// * `text` - The query value, already percent-decoded.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for text that is not one JSON object
/// of string lists under known facets (each at most once), for more than
/// [`MAX_WORKS_FILTER_VALUES`] values (a genre counts once for each label
/// it lists), a value over
/// [`MAX_WORKS_FILTER_VALUE_BYTES`], an empty value of a facet other than
/// `series`, or a name `progress`, `status`, `media_kind`, `kind` or
/// `match` does not have.
pub fn parse_works_filters(text: &str) -> Result<WorksFilters> {
    let invalid = |err: serde_json::Error| LibraryError::Invalid(format!("`filters`: {err}"));
    let mut de = serde_json::Deserializer::from_str(text);
    let fields = de
        .deserialize_map(ObjectOnly(PhantomData))
        .map_err(invalid)?;
    de.end().map_err(invalid)?;
    let filters = WorksFilters {
        author: texts("author", fields.author, false)?,
        narrator: texts("narrator", fields.narrator, false)?,
        series: texts("series", fields.series, true)?,
        genre: texts("genre", fields.genre, false)?,
        publisher: texts("publisher", fields.publisher, false)?,
        source: texts("source", fields.source, false)?,
        tag: texts("tag", fields.tag, false)?,
        library_tag: texts("library_tag", fields.library_tag, false)?,
        collection: texts("collection", fields.collection, false)?,
        progress: names("progress", fields.progress, ListeningStage::parse)?,
        status: names("status", fields.status, AcquireStatus::parse)?,
        media_kind: names("media_kind", fields.media_kind, MediaKind::parse)?,
        kind: names("kind", fields.kind, WorkKind::parse)?,
        taste_match: names("match", fields.taste_match, MatchFloor::parse)?,
    };
    let labels: usize = filters.genre.iter().map(|genre| more_labels(genre)).sum();
    if filters.values().saturating_add(labels) > MAX_WORKS_FILTER_VALUES {
        return Err(LibraryError::Invalid(format!(
            "`filters` names more than {MAX_WORKS_FILTER_VALUES} values"
        )));
    }
    Ok(filters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_facet_named_makes_one_filter() {
        let filters = parse_works_filters(
            r#"{"genre":[" fantasy ","fantasy","horror"],"series":[""],"status":["acquired","queued"],
                "progress":["listening"],"tag":["reread"],"media_kind":["audio"],"kind":["book"],"author":[]}"#,
        )
        .unwrap();
        assert_eq!(filters.values(), 9);
        assert!(filters.is_personal());
        assert_eq!(
            filters.page_filters(Some(7)),
            vec![
                WorkFilter::AnyFacet {
                    facet: WorkFacet::Series,
                    values: vec![String::new()],
                },
                WorkFilter::AnyFacet {
                    facet: WorkFacet::Genre,
                    values: vec!["fantasy".into(), "horror".into()],
                },
                WorkFilter::Any(vec![WorkFilter::Tag {
                    user_id: Some(7),
                    tag: "reread".into(),
                }]),
                WorkFilter::Any(vec![WorkFilter::Listening { user_id: Some(7) }]),
                WorkFilter::AnyStatus(vec![AcquireStatus::Acquired, AcquireStatus::Queued]),
                WorkFilter::AnyMedia(vec![MediaKind::Audio]),
                WorkFilter::AnyKind(vec![WorkKind::Book]),
            ]
        );
        let none = parse_works_filters("{}").unwrap();
        assert_eq!(none, WorksFilters::default());
        assert!(!none.is_personal() && none.page_filters(None).is_empty());
    }

    #[test]
    fn a_match_is_a_floor_and_the_lowest_named_counts() {
        let filters = parse_works_filters(r#"{"match":["80","60","80"]}"#).unwrap();
        assert_eq!(filters.values(), 2);
        assert!(filters.is_personal());
        assert_eq!(filters.match_floor(), Some(MatchFloor::Good));
        // The page index cannot apply it, so it makes no page filter.
        assert!(filters.page_filters(Some(7)).is_empty());
        let one = parse_works_filters(r#"{"match":["80"]}"#).unwrap();
        assert_eq!(one.match_floor().map(MatchFloor::percent), Some(80));
        assert_eq!(WorksFilters::default().match_floor(), None);
    }

    #[test]
    fn a_store_search_reads_its_order_and_floor_by_taste() {
        let read = |sort, min_match| ByTaste::parse(sort, min_match).unwrap();
        assert_eq!(read(None, None), ByTaste::default());
        assert_eq!(read(Some("price"), Some(" ")), ByTaste::default());
        assert!(!read(Some("For_You"), Some("")).needs_all());
        let both = read(Some(" for_you "), Some(" 80 "));
        assert!(both.order && both.needs_all());
        assert_eq!(both.floor, Some(MatchFloor::Strong));
        for name in ["70", "060", "60%", "6 0"] {
            let refused = ByTaste::parse(None, Some(name));
            assert!(matches!(refused, Err(LibraryError::Invalid(_))), "{name}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        let many = format!(
            r#"{{"author":[{}]}}"#,
            (0..=MAX_WORKS_FILTER_VALUES)
                .map(|n| format!(r#""a{n}""#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let long = format!(
            r#"{{"tag":["{}"]}}"#,
            "x".repeat(MAX_WORKS_FILTER_VALUE_BYTES + 1)
        );
        let labels = format!(r#"{{"genre":["{}"]}}"#, "a,".repeat(MAX_WORKS_FILTER_VALUES));
        for bad in [
            "",
            "[]",
            "null",
            "{} {}",
            r#"{"genre":"fantasy"}"#,
            r#"{"genre":[1]}"#,
            r#"{"genre":[""]}"#,
            r#"{"genre":["a"],"genre":["b"]}"#,
            r#"{"colour":["red"]}"#,
            r#"{"status":["Acquired"]}"#,
            r#"{"progress":["halfway"]}"#,
            r#"{"match":["70"]}"#,
            r#"{"match":[80]}"#,
            &many,
            &long,
            &labels,
        ] {
            assert!(
                matches!(parse_works_filters(bad), Err(LibraryError::Invalid(_))),
                "{bad}"
            );
        }
    }
}
