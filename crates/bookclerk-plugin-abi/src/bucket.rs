//! Keys of a bucket binding (`[[buckets]]`), checked before the host
//! touches storage.
//!
//! A bucket binding is the part of one storage destination under a prefix
//! the operator chose. The guest names objects relative to that prefix; the
//! host joins the two and calls the destination's storage backend. These
//! functions are the whole boundary, sans IO, so the `bucket_request` fuzz
//! target and the host run the same code:
//!
//! - [`BucketPrefix::parse`] reads the operator's prefix (one or more
//!   segments, stored with a trailing `/`);
//! - [`BucketKey::parse`] reads a key the guest sends to `head`, `get`,
//!   `put` or `delete`;
//! - [`list_prefix`] reads the prefix the guest sends to `list`, which may
//!   end part way through a segment;
//! - [`BucketPrefix::scope`] joins a checked key to the prefix, and
//!   [`BucketPrefix::strip`] turns a key the backend listed back into a
//!   guest key, refusing one outside the prefix.
//!
//! The syntax is the host key syntax of `bookclerk-storage`: segments
//! joined by `/`, none empty, `.` or `..`, none holding `\` or a control
//! character. So no key the guest sends can name an object outside its
//! prefix, whatever the destination does with the joined key.
//!
//! A key also may not have a segment ending in [`RESERVED_KEY_SUFFIX`]: a
//! local destination keeps its own record of an object under such a name,
//! so the guest can neither write one nor see it listed.

use crate::PluginError;

/// Longest key a guest may send, in UTF-8 bytes (R2's object-key limit).
pub const MAX_BUCKET_KEY_BYTES: usize = 1024;

/// Longest prefix an operator may set, in UTF-8 bytes, trailing `/`
/// included.
pub const MAX_BUCKET_PREFIX_BYTES: usize = 512;

/// End of the names a destination keeps for itself: a local one writes the
/// digest and dates of `<key>` to `<key>.bookclerk-meta.json` beside it.
///
/// Compared without regard to ASCII case or to dots and spaces after it:
/// the file systems of macOS and Windows take both cases for one file, and
/// Windows drops dots and spaces at the end of a name.
pub const RESERVED_KEY_SUFFIX: &str = ".bookclerk-meta.json";

/// Whether `segment` ends in [`RESERVED_KEY_SUFFIX`], in any ASCII case and
/// with any dots and spaces after it.
fn is_reserved(segment: &str) -> bool {
    let bytes = segment.trim_end_matches(['.', ' ']).as_bytes();
    bytes
        .len()
        .checked_sub(RESERVED_KEY_SUFFIX.len())
        .is_some_and(|at| bytes[at..].eq_ignore_ascii_case(RESERVED_KEY_SUFFIX.as_bytes()))
}

/// Checks one segment of a key or prefix.
///
/// # Errors
///
/// Returns `invalid_params` when the segment is empty, `.` or `..`, or holds
/// a backslash or a control character.
fn check_segment(what: &str, segment: &str) -> Result<(), PluginError> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(PluginError::invalid_params(format!(
            "bucket {what} has an empty or dot segment"
        )));
    }
    if segment.chars().any(|c| c == '\\' || c.is_control()) {
        return Err(PluginError::invalid_params(format!(
            "bucket {what} holds a backslash or a control character"
        )));
    }
    Ok(())
}

/// The prefix of a storage destination a bucket binding is confined to.
///
/// Always one or more valid segments followed by `/`, at most
/// [`MAX_BUCKET_PREFIX_BYTES`] bytes. An empty prefix is refused: a bucket
/// never sees a whole destination, which also holds the library's books.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BucketPrefix(String);

impl BucketPrefix {
    /// Parses the operator's prefix; a trailing `/` is optional.
    ///
    /// # Arguments
    ///
    /// * `text` - The prefix as the consent form or CLI sent it.
    ///
    /// # Returns
    ///
    /// The prefix, stored with exactly one trailing `/`.
    ///
    /// # Errors
    ///
    /// Returns `invalid_params` when the prefix is empty, longer than
    /// [`MAX_BUCKET_PREFIX_BYTES`] with its `/`, starts with `/`, or has an
    /// empty or dot segment or one holding a backslash or a control
    /// character. [`RESERVED_KEY_SUFFIX`] is reserved in keys only.
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        let body = text.strip_suffix('/').unwrap_or(text);
        if body.is_empty() {
            return Err(PluginError::invalid_params("bucket prefix is empty"));
        }
        if body.len() + 1 > MAX_BUCKET_PREFIX_BYTES {
            return Err(PluginError::invalid_params(format!(
                "bucket prefix is longer than {MAX_BUCKET_PREFIX_BYTES} bytes"
            )));
        }
        for segment in body.split('/') {
            check_segment("prefix", segment)?;
        }
        Ok(Self(format!("{body}/")))
    }

    /// The prefix as stored, with its trailing `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The destination key for a checked guest key: the prefix, then the
    /// key.
    #[must_use]
    pub fn scope(&self, key: &BucketKey) -> String {
        format!("{}{}", self.0, key.0)
    }

    /// The destination prefix to list for a checked guest list prefix.
    #[must_use]
    pub fn scope_list(&self, prefix: &ListPrefix) -> String {
        format!("{}{}", self.0, prefix.0)
    }

    /// The guest key for a key the backend listed or returned.
    ///
    /// # Arguments
    ///
    /// * `stored` - A key the destination's backend reported.
    ///
    /// # Returns
    ///
    /// The key relative to this prefix, or `None` when `stored` is not under
    /// the prefix or what follows it is not a valid guest key, such as a
    /// record the destination keeps ([`RESERVED_KEY_SUFFIX`]). The host
    /// leaves such an object out rather than show the guest a name it could
    /// not use.
    #[must_use]
    pub fn strip(&self, stored: &str) -> Option<String> {
        let rest = stored.strip_prefix(self.0.as_str())?;
        BucketKey::parse(rest).ok().map(|key| key.0)
    }
}

impl std::fmt::Display for BucketPrefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A key a guest names inside its bucket, checked.
///
/// One or more valid segments joined by `/`, none reserved
/// ([`RESERVED_KEY_SUFFIX`]), at most [`MAX_BUCKET_KEY_BYTES`] bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BucketKey(String);

impl BucketKey {
    /// Parses a key the guest sent.
    ///
    /// # Errors
    ///
    /// Returns `invalid_params` when the key is empty, longer than
    /// [`MAX_BUCKET_KEY_BYTES`], or has an empty or dot segment or one
    /// holding a backslash or a control character (so a leading or trailing
    /// `/` and `//` are refused too), or one ending in
    /// [`RESERVED_KEY_SUFFIX`].
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        if text.is_empty() {
            return Err(PluginError::invalid_params("bucket key is empty"));
        }
        if text.len() > MAX_BUCKET_KEY_BYTES {
            return Err(PluginError::invalid_params(format!(
                "bucket key is longer than {MAX_BUCKET_KEY_BYTES} bytes"
            )));
        }
        for segment in text.split('/') {
            check_segment("key", segment)?;
            if is_reserved(segment) {
                return Err(PluginError::invalid_params(format!(
                    "bucket key has a segment ending in the reserved {RESERVED_KEY_SUFFIX}"
                )));
            }
        }
        Ok(Self(text.to_string()))
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A prefix a guest lists by, checked: empty, or whole segments each
/// followed by `/` and then an optional partial last segment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListPrefix(String);

impl ListPrefix {
    /// The prefix as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Parses the prefix a guest sent to `list`.
///
/// # Arguments
///
/// * `text` - The guest's `ListOptions.prefix`.
///
/// # Returns
///
/// The checked prefix. An empty prefix lists the whole bucket.
///
/// # Errors
///
/// Returns `invalid_params` when the prefix is longer than
/// [`MAX_BUCKET_KEY_BYTES`], starts with `/`, has an empty, `.` or `..`
/// segment before the last `/`, or holds a backslash or a control
/// character anywhere. The partial last segment may not be `.` or `..`
/// either, since it could only match a dot segment.
pub fn list_prefix(text: &str) -> Result<ListPrefix, PluginError> {
    if text.len() > MAX_BUCKET_KEY_BYTES {
        return Err(PluginError::invalid_params(format!(
            "bucket list prefix is longer than {MAX_BUCKET_KEY_BYTES} bytes"
        )));
    }
    if text.is_empty() {
        return Ok(ListPrefix::default());
    }
    let mut segments: Vec<&str> = text.split('/').collect();
    // `split` always yields at least one piece; the last is the partial
    // segment (empty when the prefix ends with `/`).
    let partial = segments.pop().unwrap_or_default();
    for segment in segments {
        check_segment("list prefix", segment)?;
    }
    if partial == "." || partial == ".." {
        return Err(PluginError::invalid_params(
            "bucket list prefix ends in a dot segment",
        ));
    }
    if partial.chars().any(|c| c == '\\' || c.is_control()) {
        return Err(PluginError::invalid_params(
            "bucket list prefix holds a backslash or a control character",
        ));
    }
    Ok(ListPrefix(text.to_string()))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_is_stored_with_one_trailing_slash() {
        assert_eq!(BucketPrefix::parse("obs").unwrap().as_str(), "obs/");
        assert_eq!(BucketPrefix::parse("a/b/").unwrap().as_str(), "a/b/");
        for bad in [
            "", "/", "/a", "a//b", "a/../b", "./a", "a\\b", "a\nb", "a//",
        ] {
            assert!(BucketPrefix::parse(bad).is_err(), "{bad:?}");
        }
        let long = "a".repeat(MAX_BUCKET_PREFIX_BYTES);
        assert!(BucketPrefix::parse(&long).is_err());
        let fits = "a".repeat(MAX_BUCKET_PREFIX_BYTES - 1);
        assert!(BucketPrefix::parse(&fits).is_ok());
    }

    #[test]
    fn keys_stay_inside_the_prefix() {
        let prefix = BucketPrefix::parse("plugins/store").unwrap();
        let key = BucketKey::parse("logs/2026/12/08/00/n-1.parquet").unwrap();
        let stored = prefix.scope(&key);
        assert_eq!(stored, "plugins/store/logs/2026/12/08/00/n-1.parquet");
        assert_eq!(prefix.strip(&stored).as_deref(), Some(key.as_str()));
        for bad in [
            "", "/a", "a/", "a//b", "..", "a/..", "./a", "a\\b", "a\0b", "a\u{7f}",
        ] {
            assert!(BucketKey::parse(bad).is_err(), "{bad:?}");
        }
        assert!(BucketKey::parse(&"k".repeat(MAX_BUCKET_KEY_BYTES)).is_ok());
        assert!(BucketKey::parse(&"k".repeat(MAX_BUCKET_KEY_BYTES + 1)).is_err());
    }

    #[test]
    fn listed_keys_outside_the_prefix_are_left_out() {
        let prefix = BucketPrefix::parse("p").unwrap();
        assert_eq!(prefix.strip("p/a"), Some("a".into()));
        assert_eq!(prefix.strip("pa/b"), None);
        assert_eq!(prefix.strip("q/a"), None);
        assert_eq!(prefix.strip("p/"), None);
        assert_eq!(prefix.strip("p//a"), None);
        assert_eq!(prefix.strip("p/../a"), None);
    }

    #[test]
    fn a_destinations_own_records_are_out_of_reach() {
        for bad in [
            "a.bookclerk-meta.json",
            ".bookclerk-meta.json",
            "logs/a.BookClerk-Meta.JSON",
            "a.bookclerk-meta.json/b",
            "a.bookclerk-meta.json.",
            "a.bookclerk-meta.json . ",
        ] {
            assert!(BucketKey::parse(bad).is_err(), "{bad:?}");
        }
        for good in [
            "bookclerk-meta.json",
            "a.bookclerk-meta.json5",
            "\u{e9}.json",
        ] {
            assert!(BucketKey::parse(good).is_ok(), "{good:?}");
        }
        let prefix = BucketPrefix::parse("p").unwrap();
        assert_eq!(prefix.strip("p/a.bookclerk-meta.json"), None);
        // Listing under such a name is allowed and finds nothing.
        assert!(list_prefix("a.bookclerk-meta.json").is_ok());
    }

    #[test]
    fn list_prefixes_may_end_part_way_through_a_segment() {
        for good in ["", "logs/", "logs/20", "a/b/c", "x"] {
            let parsed = list_prefix(good).unwrap();
            assert_eq!(parsed.as_str(), good);
        }
        for bad in ["/", "/a", "a//", "../a", "a/..", "a/.", ".", "a\\", "a\r"] {
            assert!(list_prefix(bad).is_err(), "{bad:?}");
        }
        let prefix = BucketPrefix::parse("p").unwrap();
        assert_eq!(prefix.scope_list(&list_prefix("lo").unwrap()), "p/lo");
        assert_eq!(prefix.scope_list(&ListPrefix::default()), "p/");
    }
}
