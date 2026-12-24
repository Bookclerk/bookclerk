//! Validation of `ContentSource.listFeeds` and `readFeed` replies before the
//! host stores a storefront's feeds or their entries.
//!
//! Both replies are bytes a jailed storefront guest produced, so the host
//! checks them here, sans-IO, against the request and the bounds below. The
//! `feed_reply` fuzz target drives these functions (`fuzz/oracles/feed_reply.rs`)
//! with the same code the host runs. Each entry's book is checked later by
//! the same rules as any catalog hit, when the host resolves it.

use crate::{FeedDescriptor, FeedList, FeedPage, MediaKind, PluginError};

/// Most feeds one storefront may offer.
pub const MAX_FEEDS: usize = 32;

/// Longest feed id in bytes.
pub const MAX_FEED_ID_BYTES: usize = 64;

/// Longest feed title (the shelf heading) in bytes.
pub const MAX_FEED_TITLE_BYTES: usize = 256;

/// Longest feed subtitle or attribution label in bytes.
pub const MAX_FEED_TEXT_BYTES: usize = 512;

/// Longest attribution URL in bytes.
pub const MAX_FEED_URL_BYTES: usize = 2048;

/// Most region or language codes one feed may name.
pub const MAX_FEED_CODES: usize = 64;

/// Longest region or language code in bytes.
pub const MAX_FEED_CODE_BYTES: usize = 16;

/// Most entries one page of a feed may carry, whatever page size the host
/// asked for.
pub const MAX_FEED_PAGE: usize = 200;

/// Longest page cursor in bytes.
pub const MAX_FEED_CURSOR_BYTES: usize = 512;

/// The descriptor field that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedField {
    /// `feedId` was empty, too long, or not lowercase ASCII letters, digits,
    /// `-`, `_` and `.`.
    FeedId,
    /// `title` was empty or over [`MAX_FEED_TITLE_BYTES`].
    Title,
    /// `subtitle` was over [`MAX_FEED_TEXT_BYTES`].
    Subtitle,
    /// `regions` held too many codes, or a code that is empty, too long or
    /// not ASCII letters, digits and `-`.
    Regions,
    /// `languages` broke the same rules as `regions`.
    Languages,
    /// `attribution.label` was empty or over [`MAX_FEED_TEXT_BYTES`].
    AttributionLabel,
    /// `attribution.url` was over [`MAX_FEED_URL_BYTES`] or not `https://`
    /// with a host (an optional port, no user info).
    AttributionUrl,
    /// `mediaKinds` named `unspecified` or a kind twice.
    MediaKinds,
}

impl FeedField {
    /// The field's wire name, for messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FeedId => "feedId",
            Self::Title => "title",
            Self::Subtitle => "subtitle",
            Self::Regions => "regions",
            Self::Languages => "languages",
            Self::AttributionLabel => "attribution.label",
            Self::AttributionUrl => "attribution.url",
            Self::MediaKinds => "mediaKinds",
        }
    }
}

/// Why the host refused a feed reply; nothing from a refused reply is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedReplyError {
    /// `listFeeds` named more than [`MAX_FEEDS`] feeds.
    TooManyFeeds {
        /// Feeds the reply named.
        count: usize,
    },
    /// Two feeds share an id.
    DuplicateFeedId {
        /// Position of the second feed with the id.
        index: usize,
    },
    /// A descriptor field broke a bound.
    Descriptor {
        /// Position of the feed in the reply.
        index: usize,
        /// The field that broke a rule.
        field: FeedField,
    },
    /// The page carried more entries than the host asked for, or than
    /// [`MAX_FEED_PAGE`].
    TooManyEntries {
        /// Entries the reply carried.
        count: usize,
        /// Most the host accepts for this request.
        most: usize,
    },
    /// An entry's rank was 0, or lower than the entry before it.
    RankOutOfOrder {
        /// Position of the entry in the page.
        index: usize,
    },
    /// `listDate` was not a `YYYY-MM-DD` date.
    ListDate,
    /// `nextCursor` was over [`MAX_FEED_CURSOR_BYTES`].
    CursorTooLong,
    /// `nextCursor` named the page the host just asked for, so following it
    /// would loop.
    CursorRepeats,
}

impl std::fmt::Display for FeedReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyFeeds { count } => {
                write!(f, "feed list names {count} feeds, at most {MAX_FEEDS}")
            }
            Self::DuplicateFeedId { index } => {
                write!(f, "feed {index} repeats an earlier feed id")
            }
            Self::Descriptor { index, field } => {
                write!(f, "feed {index} has an invalid {}", field.as_str())
            }
            Self::TooManyEntries { count, most } => {
                write!(f, "feed page carries {count} entries, at most {most}")
            }
            Self::RankOutOfOrder { index } => {
                write!(f, "feed entry {index} has a rank out of order")
            }
            Self::ListDate => f.write_str("feed page has an invalid listDate"),
            Self::CursorTooLong => write!(
                f,
                "feed page nextCursor is over {MAX_FEED_CURSOR_BYTES} bytes"
            ),
            Self::CursorRepeats => f.write_str("feed page nextCursor repeats the cursor asked for"),
        }
    }
}

impl std::error::Error for FeedReplyError {}

impl From<FeedReplyError> for PluginError {
    fn from(err: FeedReplyError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether `id` is a valid feed id: 1 to [`MAX_FEED_ID_BYTES`] bytes of
/// lowercase ASCII letters, digits, `-`, `_` and `.`.
#[must_use]
pub fn is_valid_feed_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_FEED_ID_BYTES
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Whether a list of region or language codes keeps its bounds.
fn codes_ok(codes: &[String]) -> bool {
    codes.len() <= MAX_FEED_CODES
        && codes.iter().all(|code| {
            !code.is_empty()
                && code.len() <= MAX_FEED_CODE_BYTES
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Whether `kinds` names each real carrier at most once.
fn media_kinds_ok(kinds: &[MediaKind]) -> bool {
    let mut seen = Vec::with_capacity(kinds.len());
    for kind in kinds {
        let real = match kind {
            MediaKind::Unspecified => return false,
            MediaKind::Audio | MediaKind::Ebook | MediaKind::Print => *kind,
        };
        if seen.contains(&real) {
            return false;
        }
        seen.push(real);
    }
    true
}

/// The first descriptor field out of bounds, if any.
fn descriptor_fault(feed: &FeedDescriptor) -> Option<FeedField> {
    if !is_valid_feed_id(&feed.feed_id) {
        return Some(FeedField::FeedId);
    }
    if feed.title.is_empty() || feed.title.len() > MAX_FEED_TITLE_BYTES {
        return Some(FeedField::Title);
    }
    if feed
        .subtitle
        .as_deref()
        .is_some_and(|s| s.len() > MAX_FEED_TEXT_BYTES)
    {
        return Some(FeedField::Subtitle);
    }
    if !codes_ok(&feed.regions) {
        return Some(FeedField::Regions);
    }
    if !codes_ok(&feed.languages) {
        return Some(FeedField::Languages);
    }
    let label = &feed.attribution.label;
    if label.is_empty() || label.len() > MAX_FEED_TEXT_BYTES {
        return Some(FeedField::AttributionLabel);
    }
    if feed
        .attribution
        .url
        .as_deref()
        .is_some_and(|url| url.len() > MAX_FEED_URL_BYTES || !attribution_url_ok(url))
    {
        return Some(FeedField::AttributionUrl);
    }
    if !media_kinds_ok(&feed.media_kinds) {
        return Some(FeedField::MediaKinds);
    }
    None
}

/// Checks one `listFeeds` reply.
///
/// # Arguments
///
/// * `list` - The decoded reply (untrusted).
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_feed_list(list: &FeedList) -> Result<(), FeedReplyError> {
    if list.feeds.len() > MAX_FEEDS {
        return Err(FeedReplyError::TooManyFeeds {
            count: list.feeds.len(),
        });
    }
    for (index, feed) in list.feeds.iter().enumerate() {
        if let Some(field) = descriptor_fault(feed) {
            return Err(FeedReplyError::Descriptor { index, field });
        }
        if list.feeds[..index]
            .iter()
            .any(|earlier| earlier.feed_id == feed.feed_id)
        {
            return Err(FeedReplyError::DuplicateFeedId { index });
        }
    }
    Ok(())
}

/// Whether `url` is `https://` followed by a real authority.
///
/// The authority is the part before the first `/`, `?` or `#`. It must be
/// a host name, optionally followed by `:` and a port of one to five
/// digits no greater than 65535, with no user info (`@`). The host name is
/// one or more labels separated by `.`, each 1 to 63 ASCII letters, digits
/// and `-`, whose last label is not a number (decimal, or hex after `0x`),
/// since URL parsers read such a host as an IPv4 address. IP literals are
/// not accepted: a list's page has a name. So `https://:443`, `https://@example.com`, `https://a..b`,
/// `https://[::1]`, `https://192.0.2.1` and `https://example.com:99999`
/// are refused.
pub(crate) fn attribution_url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let labels_ok = host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    // A host whose last label is a number (`192.0.2.1`, `999.999.999.999`,
    // `a.0x1f`) is read by URL parsers as an IPv4 address, not a name.
    let last = host.rsplit('.').next().unwrap_or_default();
    let numeric = last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
    let host_ok = labels_ok && !numeric;
    let port_ok = port.is_none_or(|digits| {
        (1..=5).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && digits.parse::<u32>().is_ok_and(|n| n <= 65_535)
    });
    host_ok && port_ok
}

/// Days in `month` (1 to 12) of `year`, by the Gregorian calendar.
fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Whether `date` is `YYYY-MM-DD` and a real calendar date (a month of 1 to
/// 12, a day that month has, leap years counted).
fn list_date_ok(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| {
        bytes[range.clone()]
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| {
                bytes[range]
                    .iter()
                    .fold(0_u32, |n, b| n * 10 + u32::from(b - b'0'))
            })
    };
    match (digits(0..4), digits(5..7), digits(8..10)) {
        (Some(year), Some(month @ 1..=12), Some(day)) => {
            (1..=days_in_month(year, month)).contains(&day)
        }
        _ => false,
    }
}

/// Checks one `readFeed` page against the request it answers.
///
/// # Arguments
///
/// * `page` - The decoded reply (untrusted).
/// * `cursor` - The cursor the host sent (empty for the first page).
/// * `limit` - The page size the host asked for; 0 means [`MAX_FEED_PAGE`].
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_feed_page(page: &FeedPage, cursor: &str, limit: u32) -> Result<(), FeedReplyError> {
    let asked = usize::try_from(limit).unwrap_or(usize::MAX);
    let most = if asked == 0 {
        MAX_FEED_PAGE
    } else {
        asked.min(MAX_FEED_PAGE)
    };
    if page.entries.len() > most {
        return Err(FeedReplyError::TooManyEntries {
            count: page.entries.len(),
            most,
        });
    }
    let mut last = 1;
    for (index, entry) in page.entries.iter().enumerate() {
        if entry.rank == 0 || entry.rank < last {
            return Err(FeedReplyError::RankOutOfOrder { index });
        }
        last = entry.rank;
    }
    if page
        .list_date
        .as_deref()
        .is_some_and(|d| !d.is_empty() && !list_date_ok(d))
    {
        return Err(FeedReplyError::ListDate);
    }
    if let Some(next) = page.next_cursor.as_deref().filter(|n| !n.is_empty()) {
        if next.len() > MAX_FEED_CURSOR_BYTES {
            return Err(FeedReplyError::CursorTooLong);
        }
        if next == cursor {
            return Err(FeedReplyError::CursorRepeats);
        }
    }
    Ok(())
}

/// Reader options for a fuzz input: a traversal budget derived from its size.
pub(crate) fn reader_options(bytes: &[u8]) -> capnp::message::ReaderOptions {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    opts
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `FeedList`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `feed_reply` fuzz target and its corpus replay.
///
/// # Arguments
///
/// * `bytes` - The message bytes (untrusted).
///
/// # Returns
///
/// The decoded reply.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_feed_list_bytes(bytes: &[u8]) -> capnp::Result<FeedList> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_feed_list(reader.get_root::<crate::plugin_capnp::feed_list::Reader<'_>>()?)
}

/// Encodes `list` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_feed_list_bytes`].
///
/// # Arguments
///
/// * `list` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_feed_list_bytes(list: &FeedList) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_feed_list(
        message.init_root::<crate::plugin_capnp::feed_list::Builder<'_>>(),
        list,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `FeedPage`, with a traversal budget derived from the input size.
///
/// # Arguments
///
/// * `bytes` - The message bytes (untrusted).
///
/// # Returns
///
/// The decoded reply.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_feed_page_bytes(bytes: &[u8]) -> capnp::Result<FeedPage> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_feed_page(reader.get_root::<crate::plugin_capnp::feed_page::Reader<'_>>()?)
}

/// Encodes `page` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_feed_page_bytes`].
///
/// # Arguments
///
/// * `page` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_feed_page_bytes(page: &FeedPage) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_feed_page(
        message.init_root::<crate::plugin_capnp::feed_page::Builder<'_>>(),
        page,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{CatalogHit, FeedAttribution, FeedEntry, FeedKind};

    fn feed(id: &str) -> FeedDescriptor {
        FeedDescriptor {
            feed_id: id.into(),
            title: "Fiction".into(),
            subtitle: Some("x".repeat(MAX_FEED_TEXT_BYTES)),
            kind: FeedKind::Bestseller,
            regions: vec!["us".into(), "en-GB".into()],
            languages: vec!["en".into()],
            refresh_every_hours: Some(168),
            attribution: FeedAttribution {
                label: "Data from Example Lists".into(),
                url: Some("https://lists.example/fiction".into()),
            },
            media_kinds: vec![MediaKind::Print, MediaKind::Ebook],
        }
    }

    fn entry(rank: u32) -> FeedEntry {
        FeedEntry {
            rank,
            previous_rank: None,
            weeks_on_list: Some(2),
            hit: CatalogHit::default(),
        }
    }

    fn page(ranks: &[u32]) -> FeedPage {
        FeedPage {
            list_date: Some("2026-12-06".into()),
            entries: ranks.iter().copied().map(entry).collect(),
            next_cursor: Some("p2".into()),
        }
    }

    #[test]
    fn accepts_lists_at_every_bound() {
        let feeds = (0..MAX_FEEDS).map(|n| feed(&format!("f-{n}"))).collect();
        assert_eq!(validate_feed_list(&FeedList { feeds }), Ok(()));
        assert_eq!(validate_feed_list(&FeedList::default()), Ok(()));
        let bare = FeedDescriptor {
            subtitle: None,
            regions: Vec::new(),
            languages: Vec::new(),
            media_kinds: Vec::new(),
            attribution: FeedAttribution {
                label: "Lists".into(),
                url: None,
            },
            ..feed("a.b_c-9")
        };
        assert_eq!(validate_feed_list(&FeedList { feeds: vec![bare] }), Ok(()));
    }

    #[test]
    fn refuses_each_broken_list_rule() {
        let feeds = (0..=MAX_FEEDS).map(|n| feed(&format!("f-{n}"))).collect();
        assert_eq!(
            validate_feed_list(&FeedList { feeds }),
            Err(FeedReplyError::TooManyFeeds {
                count: MAX_FEEDS + 1
            })
        );
        assert_eq!(
            validate_feed_list(&FeedList {
                feeds: vec![feed("a"), feed("a")]
            }),
            Err(FeedReplyError::DuplicateFeedId { index: 1 })
        );
        let broken: Vec<(FeedField, FeedDescriptor)> = vec![
            (FeedField::FeedId, feed("")),
            (FeedField::FeedId, feed("Upper")),
            (FeedField::FeedId, feed(&"a".repeat(MAX_FEED_ID_BYTES + 1))),
            (
                FeedField::Title,
                FeedDescriptor {
                    title: String::new(),
                    ..feed("a")
                },
            ),
            (
                FeedField::Subtitle,
                FeedDescriptor {
                    subtitle: Some("x".repeat(MAX_FEED_TEXT_BYTES + 1)),
                    ..feed("a")
                },
            ),
            (
                FeedField::Regions,
                FeedDescriptor {
                    regions: vec!["u s".into()],
                    ..feed("a")
                },
            ),
            (
                FeedField::Languages,
                FeedDescriptor {
                    languages: vec![String::new()],
                    ..feed("a")
                },
            ),
            (
                FeedField::AttributionLabel,
                FeedDescriptor {
                    attribution: FeedAttribution {
                        label: String::new(),
                        url: None,
                    },
                    ..feed("a")
                },
            ),
            (
                FeedField::AttributionUrl,
                FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("http://lists.example".into()),
                    },
                    ..feed("a")
                },
            ),
            (
                FeedField::AttributionUrl,
                FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https:///lists".into()),
                    },
                    ..feed("a")
                },
            ),
            (
                FeedField::MediaKinds,
                FeedDescriptor {
                    media_kinds: vec![MediaKind::Print, MediaKind::Print],
                    ..feed("a")
                },
            ),
            (
                FeedField::MediaKinds,
                FeedDescriptor {
                    media_kinds: vec![MediaKind::Unspecified],
                    ..feed("a")
                },
            ),
        ];
        for (field, bad) in broken {
            assert_eq!(
                validate_feed_list(&FeedList { feeds: vec![bad] }),
                Err(FeedReplyError::Descriptor { index: 0, field }),
                "{}",
                field.as_str()
            );
        }
    }

    #[test]
    fn accepts_pages_at_every_bound() {
        assert_eq!(validate_feed_page(&page(&[1, 2, 2, 5]), "", 4), Ok(()));
        let full = page(&vec![1; MAX_FEED_PAGE]);
        assert_eq!(validate_feed_page(&full, "", 0), Ok(()));
        let last = FeedPage {
            list_date: None,
            next_cursor: Some(String::new()),
            ..page(&[16])
        };
        assert_eq!(validate_feed_page(&last, "p2", 15), Ok(()));
        assert_eq!(validate_feed_page(&FeedPage::default(), "", 15), Ok(()));
    }

    #[test]
    fn refuses_each_broken_page_rule() {
        assert_eq!(
            validate_feed_page(&page(&[1, 2, 3]), "", 2),
            Err(FeedReplyError::TooManyEntries { count: 3, most: 2 })
        );
        assert!(validate_feed_page(&page(&vec![1; MAX_FEED_PAGE + 1]), "", 0).is_err());
        assert_eq!(
            validate_feed_page(&page(&[0]), "", 0),
            Err(FeedReplyError::RankOutOfOrder { index: 0 })
        );
        assert_eq!(
            validate_feed_page(&page(&[2, 1]), "", 0),
            Err(FeedReplyError::RankOutOfOrder { index: 1 })
        );
        for date in [
            "2026-13-01",
            "2026-12-00",
            "26-12-06",
            "2026/12/06",
            "2026-1a-06",
            "2026-02-29",
            "2100-02-29",
            "2026-04-31",
        ] {
            let dated = FeedPage {
                list_date: Some(date.into()),
                ..page(&[1])
            };
            assert_eq!(
                validate_feed_page(&dated, "", 0),
                Err(FeedReplyError::ListDate),
                "{date}"
            );
        }
        for date in ["2024-02-29", "2000-02-29", "2026-12-31"] {
            let dated = FeedPage {
                list_date: Some(date.into()),
                ..page(&[1])
            };
            assert_eq!(validate_feed_page(&dated, "", 0), Ok(()), "{date}");
        }
        let long = FeedPage {
            next_cursor: Some("c".repeat(MAX_FEED_CURSOR_BYTES + 1)),
            ..page(&[1])
        };
        assert_eq!(
            validate_feed_page(&long, "", 0),
            Err(FeedReplyError::CursorTooLong)
        );
        assert_eq!(
            validate_feed_page(&page(&[1]), "p2", 0),
            Err(FeedReplyError::CursorRepeats)
        );
        let err: PluginError = FeedReplyError::CursorRepeats.into();
        assert!(err.to_string().contains("repeats"));
        for err in [
            FeedReplyError::TooManyFeeds { count: 33 },
            FeedReplyError::DuplicateFeedId { index: 1 },
            FeedReplyError::Descriptor {
                index: 0,
                field: FeedField::Title,
            },
            FeedReplyError::TooManyEntries { count: 3, most: 2 },
            FeedReplyError::RankOutOfOrder { index: 1 },
            FeedReplyError::ListDate,
            FeedReplyError::CursorTooLong,
        ] {
            assert!(!err.to_string().is_empty());
        }
    }

    #[test]
    fn replies_round_trip_through_bytes() {
        let list = FeedList {
            feeds: vec![feed("a"), feed("b")],
        };
        let bytes = encode_feed_list_bytes(&list).expect("encode list");
        assert_eq!(decode_feed_list_bytes(&bytes).expect("decode list"), list);
        let one = page(&[1, 2]);
        let bytes = encode_feed_page_bytes(&one).expect("encode page");
        assert_eq!(decode_feed_page_bytes(&bytes).expect("decode page"), one);
        assert!(decode_feed_list_bytes(b"short").is_err());
        assert!(decode_feed_page_bytes(b"short").is_err());
    }
    #[test]
    fn attribution_urls_need_a_real_host() {
        for good in [
            "https://lists.example",
            "https://lists.example:8443/fiction?week=1#top",
            "https://lists.example:65535",
            "https://a#b",
            "https://lists2.example.com1",
            "https://1.example",
        ] {
            assert!(attribution_url_ok(good), "{good}");
        }
        for bad in [
            "https://",
            "https://:443",
            "https://:443/lists",
            "https://user@lists.example",
            "https://@lists.example",
            "https://[]",
            "https://[::1]",
            "https://[::::]/",
            "https://[2001:db8::1]/lists",
            "https://lists.example:65536",
            "https://lists.example:99999/",
            "https://a..b",
            "https://192.0.2.1/lists",
            "https://999.999.999.999/",
            "https://lists.0x1F",
            "https://lists.0x",
            "https://42",
            "https://.a",
            "https://a.",
            "https://lists.example:",
            "https://lists.example:123456",
            "https://lists.example:1:2",
            "https://lists example",
            "https://bücher.example",
            "http://lists.example",
        ] {
            assert!(!attribution_url_ok(bad), "{bad}");
        }
    }
}
