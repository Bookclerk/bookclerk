//! What a patron sends the follow routes, read sans IO.
//!
//! The bodies of `PUT /api/follows/{kind}/{id}` and
//! `POST /api/series/{id}/wish`, and the `{id}` in their paths and in
//! `DELETE /api/follows/{kind}/{id}`, are a signed-in patron's bytes. Each
//! body has a typed form the route extracts and a `parse_*` function over
//! the raw bytes that does the same read and the same checks; the id is
//! read by [`FollowEntityId::parse`]. The `follow_request` fuzz target and
//! its corpus replay drive them (`docs/contributing/fuzzing.md`).

use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::{LibraryError, Result};

/// Most bytes a recording track key may take (`narration:full:en`).
pub const MAX_TRACK_KEY_BYTES: usize = 64;

/// Most bytes a followed series' or person's id may take.
pub const MAX_FOLLOW_ID_BYTES: usize = 128;

/// Body of `PUT /api/follows/{kind}/{id}`: how to follow.
#[derive(Debug, Clone, PartialEq, Eq, utoipa::ToSchema)]
pub struct FollowRequest {
    /// Whether a new title sends a notification (to the inbox, and to the
    /// addresses the caller chose for new titles). On unless false. Only a
    /// caller with a patron account receives them; the operator and a
    /// sign-in with no patron behind it get none.
    #[schema(example = true)]
    pub notify: bool,
    /// For a series: keep wishing for every entry in this recording track
    /// (a key from the series page's `tracks`). Ignored for a person; a
    /// blank key wishes for nothing.
    #[schema(example = "narration:full:en")]
    pub wish_track: Option<String>,
}

impl Default for FollowRequest {
    fn default() -> Self {
        Self {
            notify: true,
            wish_track: None,
        }
    }
}

/// Body of `POST /api/series/{id}/wish`: which track to keep wishing in.
#[derive(Debug, Default, Clone, PartialEq, Eq, utoipa::ToSchema)]
pub struct SeriesWishRequest {
    /// A key from the series page's `tracks`; the page's default track
    /// when absent or blank.
    #[schema(example = "narration:full:en")]
    pub track: Option<String>,
}

/// The follow body as written: every field, unchecked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowFields {
    /// `notify`, absent for the default.
    #[serde(default)]
    notify: Option<bool>,
    /// `wish_track`, absent or `null` for none.
    #[serde(default)]
    wish_track: Option<String>,
}

/// The series wish body as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeriesWishFields {
    /// `track`, absent or `null` for the default.
    #[serde(default)]
    track: Option<String>,
}

/// Reads `T` only from a JSON object, never from the array form a derived
/// struct also accepts.
struct ObjectOnly<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectOnly<T> {
    type Value = T;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

/// A track key with the white space around it removed; `None` when blank.
///
/// # Errors
///
/// A message naming the rule a key that is not blank breaks: at most
/// [`MAX_TRACK_KEY_BYTES`] bytes of ASCII letters, digits, `:`, `-`, `_`
/// and `*`.
fn track_key(raw: Option<String>) -> std::result::Result<Option<String>, String> {
    let Some(raw) = raw else { return Ok(None) };
    let key = raw.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if key.len() > MAX_TRACK_KEY_BYTES {
        return Err(format!(
            "a track key takes at most {MAX_TRACK_KEY_BYTES} bytes"
        ));
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'*'))
    {
        return Err("a track key is letters, digits, ':', '-', '_' and '*'".to_string());
    }
    Ok(Some(key.to_string()))
}

impl<'de> Deserialize<'de> for FollowRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let fields: FollowFields = d.deserialize_map(ObjectOnly(PhantomData))?;
        Ok(Self {
            notify: fields.notify.unwrap_or(true),
            wish_track: track_key(fields.wish_track).map_err(serde::de::Error::custom)?,
        })
    }
}

impl<'de> Deserialize<'de> for SeriesWishRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let fields: SeriesWishFields = d.deserialize_map(ObjectOnly(PhantomData))?;
        Ok(Self {
            track: track_key(fields.track).map_err(serde::de::Error::custom)?,
        })
    }
}

/// Reads the body of `PUT /api/follows/{kind}/{id}`, as the route does.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON
/// object with only `notify` (`null` or a boolean) and `wish_track` (`null` or a
/// track key), each written at most once.
pub fn parse_follow_request(body: &[u8]) -> Result<FollowRequest> {
    serde_json::from_slice(body).map_err(|err| LibraryError::Invalid(format!("follow body: {err}")))
}

/// Reads the body of `POST /api/series/{id}/wish`, as the route does; an
/// empty body or `null` is the default.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are neither empty,
/// `null` nor one JSON object with only `track` (`null` or a track key), written at
/// most once.
pub fn parse_series_wish_request(body: &[u8]) -> Result<SeriesWishRequest> {
    if body.is_empty() {
        return Ok(SeriesWishRequest::default());
    }
    serde_json::from_slice::<Option<SeriesWishRequest>>(body)
        .map(Option::unwrap_or_default)
        .map_err(|err| LibraryError::Invalid(format!("series wish body: {err}")))
}

/// A followed series' or person's id from a route path, as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowEntityId(String);

impl FollowEntityId {
    /// Reads an id: 1 to [`MAX_FOLLOW_ID_BYTES`] ASCII letters, digits,
    /// hyphens or underscores, kept unchanged.
    ///
    /// # Returns
    ///
    /// The id, or `None` for any other text (which names nothing).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        ((1..=MAX_FOLLOW_ID_BYTES).contains(&raw.len())
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| Self(raw.to_string()))
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
// Test code: a failed unwrap is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_body_is_one_object_of_known_fields() {
        assert_eq!(
            parse_follow_request(b"{}").unwrap(),
            FollowRequest::default()
        );
        let body = parse_follow_request(br#"{"notify":false,"wish_track":" narration:full:en "}"#)
            .unwrap();
        assert!(!body.notify);
        assert_eq!(body.wish_track.as_deref(), Some("narration:full:en"));
        assert_eq!(
            parse_follow_request(br#"{"wish_track":"  "}"#)
                .unwrap()
                .wish_track,
            None
        );
        for bad in [
            &b"[]"[..],
            b"[false]",
            br#"{"notify":1}"#,
            br#"{"other":1}"#,
            br#"{"notify":true,"notify":false}"#,
            br#"{"wish_track":"a b"}"#,
            b"",
        ] {
            assert!(
                matches!(parse_follow_request(bad), Err(LibraryError::Invalid(_))),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        let long = format!(
            r#"{{"wish_track":"{}"}}"#,
            "a".repeat(MAX_TRACK_KEY_BYTES + 1)
        );
        assert!(parse_follow_request(long.as_bytes()).is_err());
    }

    #[test]
    fn a_series_wish_body_may_be_empty_or_null() {
        for none in [&b""[..], b"null", b" null\n", b"{}"] {
            assert_eq!(
                parse_series_wish_request(none).unwrap(),
                SeriesWishRequest::default()
            );
        }
        assert!(parse_series_wish_request(b"null null").is_err());
        assert!(parse_follow_request(b"null").is_err());
        assert_eq!(
            parse_series_wish_request(br#"{"track":"narration:full:*"}"#)
                .unwrap()
                .track
                .as_deref(),
            Some("narration:full:*")
        );
        assert!(parse_series_wish_request(br#"{"track":1}"#).is_err());
        assert!(parse_series_wish_request(br#"["x"]"#).is_err());
    }

    #[test]
    fn an_id_is_a_short_token() {
        assert_eq!(
            FollowEntityId::parse("8f3c2a1e-5b7d").unwrap().as_str(),
            "8f3c2a1e-5b7d"
        );
        for bad in ["", "a/b", "a b", "é", &"a".repeat(MAX_FOLLOW_ID_BYTES + 1)] {
            assert!(FollowEntityId::parse(bad).is_none(), "{bad:?}");
        }
    }
}
