//! Validation of one `ContentSource.listEpisodes` page before the host
//! writes a show or its episodes.
//!
//! The page is bytes a jailed storefront guest produced from a feed anyone
//! may have written, so the host checks it here, sans-IO, against the bounds
//! `schema/plugin.capnp` declares and against the call it answers. The
//! `episode_page` fuzz target drives these functions
//! (`fuzz/oracles/episode_page.rs`) with the same code the host runs. See
//! `docs/adr/followed-shows.md`.

use crate::feed::attribution_url_ok;
use crate::limits::MAX_SCAN_CURSOR_BYTES;
use crate::media::{check_record_kinds, MediaError};
use crate::personal_state::MAX_PERSONAL_PRODUCT_ID_BYTES;
use crate::{
    Episode, EpisodePage, ListEpisodesParams, MediaSupport, PluginError, ScanBook, WorkKind,
};

/// Most episodes on one page.
pub const MAX_EPISODE_PAGE: usize = crate::plugin_capnp::MAX_EPISODE_PAGE as usize;

/// Longest show address, and longest page link of a show or an episode, in
/// bytes.
pub const MAX_SHOW_ADDRESS_BYTES: usize = crate::plugin_capnp::MAX_SHOW_ADDRESS_BYTES as usize;

/// A thousand hours in milliseconds: the longest episode the host believes.
const MAX_EPISODE_MS: u64 = 3_600_000_000;

/// The record of a page that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeRecord {
    /// The show's own record.
    Show,
    /// The episode at this index of `episodes`.
    Episode(usize),
}

impl std::fmt::Display for EpisodeRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Show => f.write_str("the show"),
            Self::Episode(index) => write!(f, "episode {index}"),
        }
    }
}

/// Why the host refused a page of episodes; nothing from a refused page is
/// written. No variant carries guest text: it could hold a show's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EpisodePageError {
    /// The page carried more episodes than `maxEpisodePage`.
    TooMany {
        /// Episodes the page carried.
        count: usize,
    },
    /// `nextCursor` or `token` was longer than `maxScanCursorBytes`.
    OpaqueTooLong,
    /// `nextCursor` repeated the cursor the page answered.
    CursorRepeats,
    /// An `unchanged` page carried a show, episodes or a next cursor, or
    /// answered a call that sent no token.
    UnchangedWithContent,
    /// A changed first page left out the show's record.
    ShowMissing,
    /// A later page carried the show's record again.
    ShowRepeated,
    /// The show's product id is not the one the host asked about.
    OtherShow,
    /// A product id was blank, over 256 bytes or held a
    /// control character.
    ProductId(EpisodeRecord),
    /// Two episodes share a product id, or one has the show's.
    Duplicate {
        /// Index of the later episode.
        index: usize,
    },
    /// A record's `parentProductId` is not the show's id (or, on the show,
    /// is not empty).
    Parent(EpisodeRecord),
    /// A record named a library account, which these calls have none of.
    Account(EpisodeRecord),
    /// A record is not of a podcast.
    NotPodcast(EpisodeRecord),
    /// A record named a kind outside the plugin's declaration.
    Media {
        /// The record.
        record: EpisodeRecord,
        /// The rule it broke.
        error: MediaError,
    },
    /// An episode claimed to run over a thousand hours.
    TooLong {
        /// Index of the episode.
        index: usize,
    },
    /// A web address was not `https` or `http` with a host's name, was over
    /// `maxShowAddressBytes`, or carried a user name or password.
    Address {
        /// Field that holds it: `movedTo`, `website` or `url`.
        field: &'static str,
    },
}

impl std::fmt::Display for EpisodePageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany { count } => write!(
                f,
                "episode page carries {count} episodes, at most {MAX_EPISODE_PAGE}"
            ),
            Self::OpaqueTooLong => write!(
                f,
                "episode page cursor or token is over {MAX_SCAN_CURSOR_BYTES} bytes"
            ),
            Self::CursorRepeats => {
                f.write_str("episode page nextCursor repeats the cursor asked for")
            }
            Self::UnchangedWithContent => {
                f.write_str("episode page says unchanged but carries content or answers no token")
            }
            Self::ShowMissing => f.write_str("episode page leaves out the show"),
            Self::ShowRepeated => f.write_str("a later episode page repeats the show"),
            Self::OtherShow => f.write_str("episode page is of another show"),
            Self::ProductId(record) => write!(f, "{record} has an invalid product id"),
            Self::Duplicate { index } => write!(f, "episode {index} repeats an earlier product id"),
            Self::Parent(record) => write!(f, "{record} has a wrong parentProductId"),
            Self::Account(record) => write!(f, "{record} names an account"),
            Self::NotPodcast(record) => write!(f, "{record} is not of a podcast"),
            Self::Media { record, error } => write!(f, "{record}: {error}"),
            Self::TooLong { index } => write!(f, "episode {index} is over a thousand hours long"),
            Self::Address { field } => write!(f, "episode page has an invalid {field}"),
        }
    }
}

impl std::error::Error for EpisodePageError {}

impl From<EpisodePageError> for PluginError {
    fn from(err: EpisodePageError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether `url` is an `https` or `http` address that names a host by a
/// well-formed name and no user, within [`MAX_SHOW_ADDRESS_BYTES`] and free
/// of spaces and control characters.
///
/// # Arguments
///
/// * `url` - The address (untrusted).
#[must_use]
pub fn web_address_ok(url: &str) -> bool {
    if url.len() > MAX_SHOW_ADDRESS_BYTES
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    match url.strip_prefix("http://") {
        Some(rest) => attribution_url_ok(&format!("https://{rest}")),
        None => attribution_url_ok(url),
    }
}

/// Checks the rules a show and an episode share: a sound product id, no
/// account, and a podcast's kinds within the plugin's declaration.
///
/// # Errors
///
/// Returns the rule the record breaks.
fn check_record(
    book: &ScanBook,
    record: EpisodeRecord,
    media: &MediaSupport,
) -> Result<(), EpisodePageError> {
    let id = &book.product_id;
    if id.trim().is_empty()
        || id.len() > MAX_PERSONAL_PRODUCT_ID_BYTES
        || id.chars().any(char::is_control)
    {
        return Err(EpisodePageError::ProductId(record));
    }
    if !book.account_id.is_empty() {
        return Err(EpisodePageError::Account(record));
    }
    if book.work_kind != WorkKind::Podcast {
        return Err(EpisodePageError::NotPodcast(record));
    }
    check_record_kinds(media, book.work_kind, book.expression_kind, book.media_kind)
        .map_err(|error| EpisodePageError::Media { record, error })
}

/// Checks `episode` alone, as an episode of `show_id`.
///
/// # Errors
///
/// Returns the first rule the episode breaks.
fn check_episode(
    episode: &Episode,
    index: usize,
    show_id: &str,
    media: &MediaSupport,
) -> Result<(), EpisodePageError> {
    let record = EpisodeRecord::Episode(index);
    check_record(&episode.record, record, media)?;
    if episode.record.parent_product_id.as_deref() != Some(show_id) {
        return Err(EpisodePageError::Parent(record));
    }
    if episode.duration_ms > MAX_EPISODE_MS {
        return Err(EpisodePageError::TooLong { index });
    }
    if episode
        .url
        .as_deref()
        .is_some_and(|url| !web_address_ok(url))
    {
        return Err(EpisodePageError::Address { field: "url" });
    }
    Ok(())
}

/// Validates one page of a `listEpisodes` reply against the call it answers.
///
/// # Arguments
///
/// * `page` - The decoded page (untrusted).
/// * `asked` - The params the host sent.
/// * `media` - What the plugin declares to list.
///
/// # Errors
///
/// Returns the first rule the page breaks.
pub fn validate_episode_page(
    page: &EpisodePage,
    asked: &ListEpisodesParams,
    media: &MediaSupport,
) -> Result<(), EpisodePageError> {
    if page.episodes.len() > MAX_EPISODE_PAGE {
        return Err(EpisodePageError::TooMany {
            count: page.episodes.len(),
        });
    }
    let opaque = usize::try_from(MAX_SCAN_CURSOR_BYTES).unwrap_or(usize::MAX);
    if page.next_cursor.len() > opaque || page.token.len() > opaque {
        return Err(EpisodePageError::OpaqueTooLong);
    }
    if !page.next_cursor.is_empty() && page.next_cursor == asked.cursor {
        return Err(EpisodePageError::CursorRepeats);
    }
    for (field, url) in [("movedTo", &page.moved_to), ("website", &page.website)] {
        if url.as_deref().is_some_and(|url| !web_address_ok(url)) {
            return Err(EpisodePageError::Address { field });
        }
    }
    let has_show = !page.show.product_id.is_empty();
    if page.unchanged {
        let clean = !has_show && page.episodes.is_empty() && page.next_cursor.is_empty();
        return if clean && !asked.token.is_empty() && asked.cursor.is_empty() {
            Ok(())
        } else {
            Err(EpisodePageError::UnchangedWithContent)
        };
    }
    let show_id = if asked.cursor.is_empty() {
        if !has_show {
            return Err(EpisodePageError::ShowMissing);
        }
        check_record(&page.show, EpisodeRecord::Show, media)?;
        if page.show.parent_product_id.as_deref().unwrap_or_default() != "" {
            return Err(EpisodePageError::Parent(EpisodeRecord::Show));
        }
        if !asked.show_id.is_empty() && page.show.product_id != asked.show_id {
            return Err(EpisodePageError::OtherShow);
        }
        &page.show.product_id
    } else {
        if has_show {
            return Err(EpisodePageError::ShowRepeated);
        }
        &asked.show_id
    };
    let mut seen = std::collections::HashSet::with_capacity(page.episodes.len() + 1);
    seen.insert(show_id.as_str());
    for (index, episode) in page.episodes.iter().enumerate() {
        check_episode(episode, index, show_id, media)?;
        if !seen.insert(episode.record.product_id.as_str()) {
            return Err(EpisodePageError::Duplicate { index });
        }
    }
    Ok(())
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is an
/// `EpisodePage`, with a traversal budget derived from the input size. The
/// host decodes replies through the RPC layer; this byte entry point serves
/// the `episode_page` fuzz target and its replay.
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
pub fn decode_episode_page_bytes(bytes: &[u8]) -> capnp::Result<EpisodePage> {
    let reader = capnp::serialize::read_message(
        &mut std::io::Cursor::new(bytes),
        crate::personal_state::reader_options(bytes),
    )?;
    crate::read_episode_page(reader.get_root::<crate::plugin_capnp::episode_page::Reader<'_>>()?)
}

/// Encodes `page` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_episode_page_bytes`].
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
pub fn encode_episode_page_bytes(page: &EpisodePage) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_episode_page(
        message.init_root::<crate::plugin_capnp::episode_page::Builder<'_>>(),
        page,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// The page rules, one refusal at a time, and the codec round trip.
#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{ExpressionKind, MediaKind};

    /// What a podcast store declares.
    fn media() -> MediaSupport {
        MediaSupport {
            work_kinds: vec![WorkKind::Podcast],
            lists: vec![MediaKind::Audio],
            fetches: vec![MediaKind::Audio],
        }
    }

    /// A podcast's record.
    fn record(id: &str, parent: Option<&str>) -> ScanBook {
        ScanBook {
            product_id: id.into(),
            title: "The Example Hour".into(),
            work_kind: WorkKind::Podcast,
            expression_kind: ExpressionKind::OriginalAudio,
            media_kind: MediaKind::Audio,
            parent_product_id: parent.map(Into::into),
            ..ScanBook::default()
        }
    }

    /// An episode of `show`.
    fn episode(id: &str) -> Episode {
        Episode {
            record: record(id, Some("show")),
            duration_ms: 1_800_000,
            url: Some("https://example.org/1".into()),
            ..Episode::default()
        }
    }

    /// A first page of two episodes.
    fn page() -> EpisodePage {
        EpisodePage {
            show: record("show", None),
            episodes: vec![episode("a"), episode("b")],
            token: "t2".into(),
            website: Some("http://example.org/".into()),
            ..EpisodePage::default()
        }
    }

    /// The call `page` answers.
    fn asked() -> ListEpisodesParams {
        ListEpisodesParams {
            show_id: "show".into(),
            token: "t1".into(),
            limit: 200,
            ..ListEpisodesParams::default()
        }
    }

    /// A page inside every bound validates and survives encode and decode,
    /// and so do an unchanged one and a later one.
    #[test]
    fn well_formed_pages_pass_and_round_trip() {
        let first = page();
        assert_eq!(validate_episode_page(&first, &asked(), &media()), Ok(()));
        let bytes = encode_episode_page_bytes(&first).expect("encode");
        assert_eq!(decode_episode_page_bytes(&bytes).expect("decode"), first);

        let new = ListEpisodesParams::default();
        assert_eq!(validate_episode_page(&first, &new, &media()), Ok(()));

        let unchanged = EpisodePage {
            unchanged: true,
            token: "t1".into(),
            ..EpisodePage::default()
        };
        assert_eq!(
            validate_episode_page(&unchanged, &asked(), &media()),
            Ok(())
        );

        let later = EpisodePage {
            show: ScanBook::default(),
            ..page()
        };
        let next = ListEpisodesParams {
            cursor: "2".into(),
            ..asked()
        };
        assert_eq!(validate_episode_page(&later, &next, &media()), Ok(()));
        assert_eq!(
            validate_episode_page(&page(), &next, &media()),
            Err(EpisodePageError::ShowRepeated)
        );
        assert_eq!(
            validate_episode_page(&unchanged, &new, &media()),
            Err(EpisodePageError::UnchangedWithContent)
        );
    }

    /// One broken rule at a time, each with a message.
    #[test]
    fn a_page_that_breaks_a_rule_is_refused() {
        type Change = Box<dyn Fn(&mut EpisodePage)>;
        let first = EpisodeRecord::Episode(0);
        let cases: Vec<(Change, EpisodePageError)> = vec![
            (
                Box::new(|p| {
                    p.episodes = (0..=MAX_EPISODE_PAGE)
                        .map(|n| episode(&n.to_string()))
                        .collect();
                }),
                EpisodePageError::TooMany {
                    count: MAX_EPISODE_PAGE + 1,
                },
            ),
            (
                Box::new(|p| p.token = "t".repeat(MAX_SCAN_CURSOR_BYTES as usize + 1)),
                EpisodePageError::OpaqueTooLong,
            ),
            (
                Box::new(|p| p.unchanged = true),
                EpisodePageError::UnchangedWithContent,
            ),
            (
                Box::new(|p| p.show = ScanBook::default()),
                EpisodePageError::ShowMissing,
            ),
            (
                Box::new(|p| p.show.product_id = "other".into()),
                EpisodePageError::OtherShow,
            ),
            (
                Box::new(|p| p.show.parent_product_id = Some("x".into())),
                EpisodePageError::Parent(EpisodeRecord::Show),
            ),
            (
                Box::new(|p| p.episodes[0].record.product_id = "a\nb".into()),
                EpisodePageError::ProductId(first),
            ),
            (
                Box::new(|p| p.episodes[1] = p.episodes[0].clone()),
                EpisodePageError::Duplicate { index: 1 },
            ),
            (
                Box::new(|p| p.episodes[0].record.product_id = "show".into()),
                EpisodePageError::Duplicate { index: 0 },
            ),
            (
                Box::new(|p| p.episodes[0].record.parent_product_id = None),
                EpisodePageError::Parent(first),
            ),
            (
                Box::new(|p| p.episodes[0].record.account_id = "me".into()),
                EpisodePageError::Account(first),
            ),
            (
                Box::new(|p| p.episodes[0].record.work_kind = WorkKind::Book),
                EpisodePageError::NotPodcast(first),
            ),
            (
                Box::new(|p| p.show.media_kind = MediaKind::Print),
                EpisodePageError::Media {
                    record: EpisodeRecord::Show,
                    error: MediaError::MediaKindNotDeclared(MediaKind::Print),
                },
            ),
            (
                Box::new(|p| p.episodes[0].duration_ms = MAX_EPISODE_MS + 1),
                EpisodePageError::TooLong { index: 0 },
            ),
            (
                Box::new(|p| p.episodes[0].url = Some("javascript:alert(1)".into())),
                EpisodePageError::Address { field: "url" },
            ),
            (
                Box::new(|p| p.moved_to = Some("https://me:pw@example.org/feed".into())),
                EpisodePageError::Address { field: "movedTo" },
            ),
            (
                Box::new(|p| p.website = Some("https://example.org/a b".into())),
                EpisodePageError::Address { field: "website" },
            ),
        ];
        for (change, want) in cases {
            let mut bad = page();
            change(&mut bad);
            let err = validate_episode_page(&bad, &asked(), &media()).expect_err("refused");
            assert_eq!(err, want);
            assert!(!PluginError::from(err).message.is_empty());
        }
        let mut looping = page();
        looping.show = ScanBook::default();
        looping.next_cursor = "2".into();
        let next = ListEpisodesParams {
            cursor: "2".into(),
            ..asked()
        };
        assert_eq!(
            validate_episode_page(&looping, &next, &media()),
            Err(EpisodePageError::CursorRepeats)
        );
    }
}
