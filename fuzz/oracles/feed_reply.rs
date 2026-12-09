//! Shared oracle for the `feed_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `ContentSource.listFeeds` or `readFeed` reply a
//! storefront guest could return, framed with the request it answers. Byte 0
//! picks the reply: even is a `FeedList`, odd is a `FeedPage`. For a page,
//! byte 1 is the page size the host asked for, byte 2 the length of the
//! cursor it sent, then that many cursor bytes (read as Latin-1 text), and
//! the rest is the unpacked message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_feed_list`] and [`validate_feed_page`] accept the reply
//!   exactly when the independent restatement below finds every rule kept;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_feed_list_bytes, decode_feed_page_bytes, encode_feed_list_bytes, encode_feed_page_bytes,
    validate_feed_list, validate_feed_page, FeedDescriptor, FeedList, FeedPage, MediaKind,
    MAX_FEEDS, MAX_FEED_CODES, MAX_FEED_CODE_BYTES, MAX_FEED_CURSOR_BYTES, MAX_FEED_ID_BYTES,
    MAX_FEED_PAGE, MAX_FEED_TEXT_BYTES, MAX_FEED_TITLE_BYTES, MAX_FEED_URL_BYTES,
};

/// Largest input worth decoding; real replies at every cap are far smaller.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;

/// A code list restated: few enough codes, each short ASCII letters, digits
/// and dashes.
fn codes_kept(codes: &[String]) -> bool {
    codes.len() <= MAX_FEED_CODES
        && codes.iter().all(|c| {
            (1..=MAX_FEED_CODE_BYTES).contains(&c.len())
                && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
}

/// One descriptor's rules restated.
fn descriptor_kept(feed: &FeedDescriptor) -> bool {
    let id_ok = (1..=MAX_FEED_ID_BYTES).contains(&feed.feed_id.len())
        && feed
            .feed_id
            .chars()
            .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '_' | '.'));
    let kinds_ok = feed
        .media_kinds
        .iter()
        .all(|k| *k != MediaKind::Unspecified)
        && (0..feed.media_kinds.len())
            .all(|i| !feed.media_kinds[i + 1..].contains(&feed.media_kinds[i]));
    id_ok
        && (1..=MAX_FEED_TITLE_BYTES).contains(&feed.title.len())
        && feed
            .subtitle
            .as_ref()
            .is_none_or(|s| s.len() <= MAX_FEED_TEXT_BYTES)
        && codes_kept(&feed.regions)
        && codes_kept(&feed.languages)
        && (1..=MAX_FEED_TEXT_BYTES).contains(&feed.attribution.label.len())
        && feed
            .attribution
            .url
            .as_ref()
            .is_none_or(|u| u.len() <= MAX_FEED_URL_BYTES && url_kept(u))
        && kinds_ok
}

/// The list rules restated: few enough feeds, each valid, ids unique.
fn list_kept(list: &FeedList) -> bool {
    list.feeds.len() <= MAX_FEEDS
        && list.feeds.iter().all(descriptor_kept)
        && (0..list.feeds.len()).all(|i| {
            list.feeds[i + 1..]
                .iter()
                .all(|later| later.feed_id != list.feeds[i].feed_id)
        })
}

/// The attribution URL rule restated with a regular expression: `https://`,
/// then a host name of dot-separated labels of 1 to 63 letters, digits and
/// `-`, then an optional port of one to five digits no greater than 65535,
/// then the end or a `/`, `?` or `#`. No user info, no IP literal, and the
/// last label is not a number (decimal, or `0x` and hex digits), which
/// URL parsers read as IPv4.
fn url_kept(url: &str) -> bool {
    static AUTHORITY: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static NUMBER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::expect_used)] // Fixed patterns that compile.
    let pattern = AUTHORITY.get_or_init(|| {
        regex::Regex::new(
            r"^https://(?:[A-Za-z0-9-]{1,63}\.)*([A-Za-z0-9-]{1,63})(?::([0-9]{1,5}))?(?:[/?#]|$)",
        )
        .expect("the authority pattern compiles")
    });
    #[allow(clippy::expect_used)] // Fixed patterns that compile.
    let number = NUMBER.get_or_init(|| {
        regex::Regex::new(r"^(?:[0-9]+|0[xX][0-9A-Fa-f]*)$").expect("the number pattern compiles")
    });
    pattern.captures(url).is_some_and(|found| {
        let last_named = found
            .get(1)
            .is_some_and(|last| !number.is_match(last.as_str()));
        let port_ok = found
            .get(2)
            .is_none_or(|port| port.as_str().parse::<u32>().is_ok_and(|n| n <= 65_535));
        last_named && port_ok
    })
}

/// A list date restated: empty, or four digits, a dash, two-digit month and
/// day, naming a day the calendar has (chrono checks it).
fn date_kept(date: &str) -> bool {
    if date.is_empty() {
        return true;
    }
    let parts: Vec<&str> = date.split('-').collect();
    let number = |s: &str, len: usize| {
        (s.len() == len && s.chars().all(|c| c.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    matches!(
        parts.as_slice(),
        [y, m, d] if matches!(
            (number(y, 4), number(m, 2), number(d, 2)),
            (Some(y), Some(m), Some(d))
                if i32::try_from(y).is_ok_and(|y| chrono::NaiveDate::from_ymd_opt(y, m, d).is_some())
        )
    )
}

/// The page rules restated.
fn page_kept(page: &FeedPage, cursor: &str, limit: u32) -> bool {
    let cap = if limit == 0 {
        MAX_FEED_PAGE
    } else {
        MAX_FEED_PAGE.min(limit as usize)
    };
    let ranks_ok = page.entries.iter().all(|e| e.rank >= 1)
        && page.entries.windows(2).all(|w| w[0].rank <= w[1].rank);
    let cursor_ok = match page.next_cursor.as_deref() {
        None | Some("") => true,
        Some(next) => next.len() <= MAX_FEED_CURSOR_BYTES && next != cursor,
    };
    page.entries.len() <= cap
        && ranks_ok
        && page.list_date.as_deref().is_none_or(date_kept)
        && cursor_ok
}

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let [selector, rest @ ..] = data else {
        return;
    };
    if selector % 2 == 0 {
        let Ok(list) = decode_feed_list_bytes(rest) else {
            return;
        };
        let verdict = validate_feed_list(&list);
        assert_eq!(
            verdict.is_ok(),
            list_kept(&list),
            "list validation disagrees with the oracle: {verdict:?}"
        );
        if verdict.is_ok() {
            let bytes = encode_feed_list_bytes(&list)
                .unwrap_or_else(|err| panic!("an accepted list must encode: {err}"));
            let again = decode_feed_list_bytes(&bytes)
                .unwrap_or_else(|err| panic!("an encoded list must decode: {err}"));
            assert_eq!(again, list, "an accepted list round-trips");
            assert!(validate_feed_list(&again).is_ok());
        }
        return;
    }
    let [limit, cursor_len, rest @ ..] = rest else {
        return;
    };
    let cursor_len = usize::from(*cursor_len).min(rest.len());
    let (cursor, message) = rest.split_at(cursor_len);
    let cursor: String = cursor.iter().map(|b| char::from(*b)).collect();
    let limit = u32::from(*limit);
    let Ok(page) = decode_feed_page_bytes(message) else {
        return;
    };
    let verdict = validate_feed_page(&page, &cursor, limit);
    assert_eq!(
        verdict.is_ok(),
        page_kept(&page, &cursor, limit),
        "page validation disagrees with the oracle: {verdict:?}"
    );
    if verdict.is_ok() {
        let bytes = encode_feed_page_bytes(&page)
            .unwrap_or_else(|err| panic!("an accepted page must encode: {err}"));
        let again = decode_feed_page_bytes(&bytes)
            .unwrap_or_else(|err| panic!("an encoded page must decode: {err}"));
        // Compared through `Debug`: a rating of NaN is not equal to itself
        // under `PartialEq`, but prints the same both times.
        assert_eq!(
            format!("{again:?}"),
            format!("{page:?}"),
            "an accepted page round-trips"
        );
        assert!(validate_feed_page(&again, &cursor, limit).is_ok());
    }
}
