//! Validation of `ContentSource.listWantedTitles` replies before the host
//! turns an account holder's want-to-read list into wishes.
//!
//! The reply is bytes a jailed storefront guest produced, so the host checks
//! it here, sans-IO, against the bounds below. The `personal_state_reply`
//! fuzz target drives these functions (`fuzz/oracles/personal_state_reply.rs`)
//! with the same code the host runs. See `docs/adr/store-personal-state.md`.

use crate::feed::attribution_url_ok;
use crate::metadata_editions::identifier_ok;
use crate::{
    Identifier, PluginError, WantedTitle, WantedTitles, MAX_PERSONAL_STORE_REF_BYTES,
    MAX_PERSONAL_TITLE_IDENTIFIERS, MAX_REFRESHED_CREDENTIAL_BYTES, MAX_SCAN_CURSOR_BYTES,
};

/// Most titles on one page.
pub const MAX_WANTED_TITLES: usize = crate::plugin_capnp::MAX_WANTED_TITLES as usize;

/// Longest title name, and longest cover URL, in bytes.
pub const MAX_WANTED_TITLE_BYTES: usize = crate::plugin_capnp::MAX_WANTED_TITLE_BYTES as usize;

/// Most authors on one title.
pub const MAX_WANTED_TITLE_AUTHORS: usize = crate::plugin_capnp::MAX_WANTED_TITLE_AUTHORS as usize;

/// Longest author name in bytes.
pub const MAX_WANTED_TITLE_AUTHOR_BYTES: usize =
    crate::plugin_capnp::MAX_WANTED_TITLE_AUTHOR_BYTES as usize;

/// The field of a [`WantedTitle`] that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantedField {
    /// `storeRef` was empty, over [`MAX_PERSONAL_STORE_REF_BYTES`] or held a
    /// control character.
    StoreRef,
    /// `title` was blank, over [`MAX_WANTED_TITLE_BYTES`] or held a control
    /// character.
    Title,
    /// There were over [`MAX_WANTED_TITLE_AUTHORS`] authors, or a name was
    /// blank, over [`MAX_WANTED_TITLE_AUTHOR_BYTES`] or held a control
    /// character.
    Authors,
    /// `identifiers` or `otherIdentifiers` held over
    /// [`MAX_PERSONAL_TITLE_IDENTIFIERS`] entries or an invalid one.
    Identifiers,
    /// `coverUrl` was not an `https` URL within [`MAX_WANTED_TITLE_BYTES`].
    CoverUrl,
}

impl WantedField {
    /// The field's wire name, for messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StoreRef => "storeRef",
            Self::Title => "title",
            Self::Authors => "authors",
            Self::Identifiers => "identifiers/otherIdentifiers",
            Self::CoverUrl => "coverUrl",
        }
    }
}

/// Why the host refused a `listWantedTitles` reply; nothing from a refused
/// reply is wished for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WantedTitlesError {
    /// The page carried more than [`MAX_WANTED_TITLES`] titles.
    TooMany {
        /// Titles the page carried.
        count: usize,
    },
    /// Two titles of the page named the same `storeRef`.
    Duplicate {
        /// Position of the second title.
        index: usize,
    },
    /// A title's field broke a bound.
    Title {
        /// Position of the title on the page.
        index: usize,
        /// The field that broke a rule.
        field: WantedField,
    },
    /// `nextCursor` was over [`MAX_SCAN_CURSOR_BYTES`].
    CursorTooLong,
    /// `nextCursor` named the page the host just asked for, so following it
    /// would loop.
    CursorRepeats,
    /// `refreshedCredentials` was over [`MAX_REFRESHED_CREDENTIAL_BYTES`].
    CredentialsTooLong,
}

impl std::fmt::Display for WantedTitlesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany { count } => write!(
                f,
                "wanted-titles page carries {count} titles, at most {MAX_WANTED_TITLES}"
            ),
            Self::Duplicate { index } => {
                write!(f, "wanted title {index} repeats an earlier storeRef")
            }
            Self::Title { index, field } => {
                write!(f, "wanted title {index} has an invalid {}", field.as_str())
            }
            Self::CursorTooLong => write!(
                f,
                "wanted-titles cursor is over {MAX_SCAN_CURSOR_BYTES} bytes"
            ),
            Self::CursorRepeats => {
                f.write_str("wanted-titles nextCursor repeats the cursor asked for")
            }
            Self::CredentialsTooLong => write!(
                f,
                "wanted-titles refreshed credentials are over {MAX_REFRESHED_CREDENTIAL_BYTES} bytes"
            ),
        }
    }
}

impl std::error::Error for WantedTitlesError {}

impl From<WantedTitlesError> for PluginError {
    fn from(err: WantedTitlesError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether `text` is not blank, at most `max` bytes, and free of control
/// characters.
fn line_ok(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

/// Whether `ids` is short enough and every one of them valid.
fn ids_ok(ids: &[Identifier]) -> bool {
    ids.len() <= MAX_PERSONAL_TITLE_IDENTIFIERS && ids.iter().all(identifier_ok)
}

/// Whether `url` is an `https` URL that names a host by a well-formed name
/// and no user, by the rule of a list's attribution page
/// ([`attribution_url_ok`]), within [`MAX_WANTED_TITLE_BYTES`] and free of
/// spaces and control characters.
fn cover_ok(url: &str) -> bool {
    url.len() <= MAX_WANTED_TITLE_BYTES
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && attribution_url_ok(url)
}

/// The first field of `title` that breaks a bound, if any.
fn title_fault(title: &WantedTitle) -> Option<WantedField> {
    if !line_ok(&title.store_ref, MAX_PERSONAL_STORE_REF_BYTES) {
        return Some(WantedField::StoreRef);
    }
    if !line_ok(&title.title, MAX_WANTED_TITLE_BYTES) {
        return Some(WantedField::Title);
    }
    if title.authors.len() > MAX_WANTED_TITLE_AUTHORS
        || !title
            .authors
            .iter()
            .all(|name| line_ok(name, MAX_WANTED_TITLE_AUTHOR_BYTES))
    {
        return Some(WantedField::Authors);
    }
    if !ids_ok(&title.identifiers) || !ids_ok(&title.other_identifiers) {
        return Some(WantedField::Identifiers);
    }
    if title.cover_url.as_deref().is_some_and(|url| !cover_ok(url)) {
        return Some(WantedField::CoverUrl);
    }
    None
}

/// Validates one page of a `listWantedTitles` reply.
///
/// # Arguments
///
/// * `page` - The decoded page (untrusted).
/// * `cursor` - The cursor the host sent; a `nextCursor` equal to it is a loop.
///
/// # Errors
///
/// Returns the first rule the page breaks.
pub fn validate_wanted_titles(page: &WantedTitles, cursor: &str) -> Result<(), WantedTitlesError> {
    if page.titles.len() > MAX_WANTED_TITLES {
        return Err(WantedTitlesError::TooMany {
            count: page.titles.len(),
        });
    }
    let mut seen: Vec<&str> = Vec::with_capacity(page.titles.len());
    for (index, title) in page.titles.iter().enumerate() {
        if let Some(field) = title_fault(title) {
            return Err(WantedTitlesError::Title { index, field });
        }
        if seen.contains(&title.store_ref.as_str()) {
            return Err(WantedTitlesError::Duplicate { index });
        }
        seen.push(&title.store_ref);
    }
    if page.next_cursor.len() > usize::try_from(MAX_SCAN_CURSOR_BYTES).unwrap_or(usize::MAX) {
        return Err(WantedTitlesError::CursorTooLong);
    }
    if !page.next_cursor.is_empty() && page.next_cursor == cursor {
        return Err(WantedTitlesError::CursorRepeats);
    }
    let limit = usize::try_from(MAX_REFRESHED_CREDENTIAL_BYTES).unwrap_or(usize::MAX);
    if page
        .refreshed_credentials
        .as_ref()
        .is_some_and(|c| c.len() > limit)
    {
        return Err(WantedTitlesError::CredentialsTooLong);
    }
    Ok(())
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `WantedTitles`, with a traversal budget derived from the input size. The
/// host decodes replies through the RPC layer; this byte entry point serves
/// the `personal_state_reply` fuzz target and its replay.
///
/// # Arguments
///
/// * `bytes` - The message bytes (untrusted).
///
/// # Returns
///
/// The decoded page.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_wanted_titles_bytes(bytes: &[u8]) -> capnp::Result<WantedTitles> {
    let reader = capnp::serialize::read_message(
        &mut std::io::Cursor::new(bytes),
        crate::personal_state::reader_options(bytes),
    )?;
    crate::read_wanted_titles(reader.get_root::<crate::plugin_capnp::wanted_titles::Reader<'_>>()?)
}

/// Encodes `page` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_wanted_titles_bytes`].
///
/// # Arguments
///
/// * `page` - The page to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_wanted_titles_bytes(page: &WantedTitles) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_wanted_titles(
        message.init_root::<crate::plugin_capnp::wanted_titles::Builder<'_>>(),
        page,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// The page rules, one refusal at a time, and the codec round trip.
#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::IdentifierScheme;

    /// A well-formed title with every field set.
    fn title(store_ref: &str) -> WantedTitle {
        WantedTitle {
            store_ref: store_ref.into(),
            title: "Project Hail Mary".into(),
            authors: vec!["Andy Weir".into()],
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::HardcoverBook,
                value: store_ref.into(),
                marketplace: None,
            }],
            other_identifiers: vec![Identifier {
                scheme: IdentifierScheme::Isbn,
                value: "9780593135204".into(),
                marketplace: None,
            }],
            cover_url: Some("https://assets.example/cover.jpg".into()),
        }
    }

    /// A last page carrying `titles`.
    fn page(titles: Vec<WantedTitle>) -> WantedTitles {
        WantedTitles {
            titles,
            ..WantedTitles::default()
        }
    }

    /// A page inside every bound validates and survives encode and decode.
    #[test]
    fn a_well_formed_page_passes_and_round_trips() {
        let page = page(vec![title("7"), title("8")]);
        assert_eq!(validate_wanted_titles(&page, ""), Ok(()));
        let bytes = encode_wanted_titles_bytes(&page).expect("encode");
        assert_eq!(decode_wanted_titles_bytes(&bytes).expect("decode"), page);
    }

    /// Each field has a bound of its own, and the message names it.
    #[test]
    fn a_title_over_a_bound_is_refused_by_field() {
        let fault = |change: &dyn Fn(&mut WantedTitle)| {
            let mut bad = title("7");
            change(&mut bad);
            match validate_wanted_titles(&page(vec![title("6"), bad]), "") {
                Err(err @ WantedTitlesError::Title { index: 1, field }) => {
                    assert!(err.to_string().contains(field.as_str()));
                    Some(field)
                }
                _ => None,
            }
        };
        assert_eq!(fault(&|t| t.store_ref.clear()), Some(WantedField::StoreRef));
        assert_eq!(
            fault(&|t| t.store_ref = "x".repeat(MAX_PERSONAL_STORE_REF_BYTES + 1)),
            Some(WantedField::StoreRef)
        );
        assert_eq!(fault(&|t| t.title = " ".into()), Some(WantedField::Title));
        assert_eq!(
            fault(&|t| t.title = "a\nb".into()),
            Some(WantedField::Title)
        );
        assert_eq!(
            fault(&|t| t.authors = vec!["A".into(); MAX_WANTED_TITLE_AUTHORS + 1]),
            Some(WantedField::Authors)
        );
        assert_eq!(
            fault(&|t| t.authors.push(String::new())),
            Some(WantedField::Authors)
        );
        assert_eq!(
            fault(&|t| t.identifiers[0].value.clear()),
            Some(WantedField::Identifiers)
        );
        assert_eq!(
            fault(&|t| {
                let one = t.other_identifiers[0].clone();
                t.other_identifiers = vec![one; MAX_PERSONAL_TITLE_IDENTIFIERS + 1];
            }),
            Some(WantedField::Identifiers)
        );
        for url in [
            "http://a.example/c",
            "https://",
            "https:///c",
            "https://a b",
            "https://?x",
            "https://#x",
            "https://:443/c",
            "https://user@/c",
            "https://user@a.example/c",
            "https://[::1/c",
            "https://[::1]/c",
            "https://192.0.2.1/c",
            "https://a..example/c",
            "https://a.example:99999/c",
            "https://a.example\\c",
        ] {
            assert_eq!(
                fault(&|t| t.cover_url = Some(url.into())),
                Some(WantedField::CoverUrl)
            );
        }
        for url in ["https://a.example", "https://a.example:8443/c?w=2#x@y"] {
            assert_eq!(fault(&|t| t.cover_url = Some(url.into())), None);
        }
        assert_eq!(fault(&|t| t.cover_url = None), None);
    }

    /// The page's own rules: its length, repeats, cursor and credentials.
    #[test]
    fn a_page_is_bounded_and_never_loops() {
        let many = page(
            (0..=MAX_WANTED_TITLES)
                .map(|n| title(&n.to_string()))
                .collect(),
        );
        let twice = page(vec![title("7"), title("7")]);
        let mut again = page(Vec::new());
        again.next_cursor = "c1".into();
        let mut long = page(Vec::new());
        long.next_cursor = "c".repeat(MAX_SCAN_CURSOR_BYTES as usize + 1);
        let mut keys = page(Vec::new());
        keys.refreshed_credentials = Some(vec![0; MAX_REFRESHED_CREDENTIAL_BYTES as usize + 1]);
        for (page, want) in [
            (
                many,
                WantedTitlesError::TooMany {
                    count: MAX_WANTED_TITLES + 1,
                },
            ),
            (twice, WantedTitlesError::Duplicate { index: 1 }),
            (again.clone(), WantedTitlesError::CursorRepeats),
            (long, WantedTitlesError::CursorTooLong),
            (keys, WantedTitlesError::CredentialsTooLong),
        ] {
            assert!(!want.to_string().is_empty());
            assert_eq!(validate_wanted_titles(&page, "c1"), Err(want));
        }
        assert_eq!(validate_wanted_titles(&again, "c0"), Ok(()));
    }
}
