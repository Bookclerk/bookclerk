//! Shared oracle for the `episode_page` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `ContentSource.listEpisodes` reply a storefront guest
//! could return, framed with the call it answers: the show's id, the token
//! and the cursor the host sent, each as one length byte and that many bytes
//! (lossy UTF-8), then the unpacked `EpisodePage` message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_episode_page`] accepts the page exactly when the
//!   independent restatement below finds every rule kept, against a fixed
//!   declaration of audio podcasts;
//! - an accepted page re-encodes, decodes back equal, and is accepted again;
//! - a refusal repeats no address or id of the page, since either may hold
//!   somebody's key.

use bookclerk_plugin_abi::{
    decode_episode_page_bytes, encode_episode_page_bytes, validate_episode_page, EpisodePage,
    ExpressionKind, ListEpisodesParams, MediaKind, MediaSupport, ScanBook, WorkKind,
    MAX_SCAN_CURSOR_BYTES,
};

/// Largest input worth decoding.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Most episodes on a page, restated.
const EPISODES: usize = 200;

/// Longest product id, restated.
const PRODUCT_ID_BYTES: usize = 256;

/// Longest web address, restated.
const ADDRESS_BYTES: usize = 2048;

/// A thousand hours in milliseconds: the longest episode, restated.
const EPISODE_MS: u64 = 1000 * 60 * 60 * 1000;

/// Shortest guest text whose absence from a refusal is worth asserting; a
/// shorter one can be a word of the message.
const TELLING_BYTES: usize = 24;

/// The storefront declaration every input is checked against.
fn declaration() -> MediaSupport {
    MediaSupport {
        work_kinds: vec![WorkKind::Podcast],
        lists: vec![MediaKind::Audio],
        fetches: vec![MediaKind::Audio],
    }
}

/// Splits one length-prefixed field off `data`.
fn take(data: &[u8]) -> Option<(String, &[u8])> {
    let (&len, rest) = data.split_first()?;
    let (field, rest) = rest.split_at_checked(usize::from(len))?;
    Some((String::from_utf8_lossy(field).into_owned(), rest))
}

/// Whether `text` holds a control character, by code point ranges.
fn has_control(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(u32::from(c), 0..=0x1f | 0x7f..=0x9f))
}

/// A web address restated with a regular expression: `https://` or
/// `http://`, a host name of dot-separated labels of 1 to 63 letters, digits
/// and `-` whose last is not a number (decimal, or `0x` and hex digits), an
/// optional port no greater than 65535, then the end or a `/`, `?` or `#`.
fn address_kept(url: &str) -> bool {
    static ADDRESS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::expect_used)] // A fixed pattern that compiles.
    let address = ADDRESS.get_or_init(|| {
        regex::Regex::new(
            r"^https?://(?:[A-Za-z0-9-]{1,63}\.)*([A-Za-z0-9-]{1,63})(?::([0-9]{1,5}))?(?:[/?#]|$)",
        )
        .expect("the address pattern compiles")
    });
    url.len() <= ADDRESS_BYTES
        && !has_control(url)
        && url.split_whitespace().count() == 1
        && url.trim() == url
        && address.captures(url).is_some_and(|found| {
            let last = found.get(1).map_or("", |m| m.as_str());
            let number = match last.strip_prefix("0x").or_else(|| last.strip_prefix("0X")) {
                Some(hex) => hex.chars().all(|c| c.is_ascii_hexdigit()),
                None => last.chars().all(|c| c.is_ascii_digit()),
            };
            let port_kept = found
                .get(2)
                .is_none_or(|port| port.as_str().parse::<u32>().is_ok_and(|n| n < 65_536));
            !number && port_kept
        })
}

/// The rules of any record on the page, restated.
fn record_kept(book: &ScanBook) -> bool {
    let id = &book.product_id;
    id.split_whitespace().next().is_some()
        && id.len() <= PRODUCT_ID_BYTES
        && !has_control(id)
        && book.account_id.is_empty()
        && book.work_kind == WorkKind::Podcast
        && book.media_kind == MediaKind::Audio
        && book.expression_kind != ExpressionKind::Unspecified
}

/// The page rules restated: true when the page keeps them all.
fn keeps_every_rule(page: &EpisodePage, asked: &ListEpisodesParams) -> bool {
    let cap = MAX_SCAN_CURSOR_BYTES as usize;
    let bounds = page.episodes.len() <= EPISODES
        && page.next_cursor.len() <= cap
        && page.token.len() <= cap
        && (page.next_cursor.is_empty() || page.next_cursor != asked.cursor)
        && [&page.moved_to, &page.website]
            .into_iter()
            .all(|url| url.as_deref().is_none_or(address_kept));
    if !bounds {
        return false;
    }
    let first = asked.cursor.is_empty();
    let shown = !page.show.product_id.is_empty();
    if page.unchanged {
        return first
            && !asked.token.is_empty()
            && !shown
            && page.episodes.is_empty()
            && page.next_cursor.is_empty();
    }
    if shown != first {
        return false;
    }
    let show = if first {
        let named = asked.show_id.is_empty() || asked.show_id == page.show.product_id;
        let alone = page
            .show
            .parent_product_id
            .as_deref()
            .is_none_or(str::is_empty);
        if !named || !alone || !record_kept(&page.show) {
            return false;
        }
        page.show.product_id.as_str()
    } else {
        asked.show_id.as_str()
    };
    let mut ids: Vec<&str> = page
        .episodes
        .iter()
        .map(|e| e.record.product_id.as_str())
        .chain([show])
        .collect();
    ids.sort_unstable();
    ids.windows(2).all(|pair| pair[0] != pair[1])
        && page.episodes.iter().all(|episode| {
            record_kept(&episode.record)
                && episode.record.parent_product_id.as_deref() == Some(show)
                && episode.duration_ms <= EPISODE_MS
                && episode.url.as_deref().is_none_or(address_kept)
        })
}

/// Every address and id on the page.
fn guest_text(page: &EpisodePage) -> impl Iterator<Item = &str> {
    page.episodes
        .iter()
        .flat_map(|e| [Some(e.record.product_id.as_str()), e.url.as_deref()])
        .chain([
            Some(page.show.product_id.as_str()),
            page.moved_to.as_deref(),
            page.website.as_deref(),
        ])
        .flatten()
}

/// Runs every invariant on one input; panics on a violation.
///
/// # Returns
///
/// Whether the page was accepted.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((show_id, rest)) = take(data) else {
        return false;
    };
    let Some((token, rest)) = take(rest) else {
        return false;
    };
    let Some((cursor, message)) = take(rest) else {
        return false;
    };
    let Ok(page) = decode_episode_page_bytes(message) else {
        return false;
    };
    let asked = ListEpisodesParams {
        show_id,
        token,
        cursor,
        ..ListEpisodesParams::default()
    };
    let media = declaration();
    let verdict = validate_episode_page(&page, &asked, &media);
    assert_eq!(
        verdict.is_ok(),
        keeps_every_rule(&page, &asked),
        "validation disagrees with the oracle: {verdict:?}"
    );
    if let Err(err) = verdict {
        let said = format!("{err} {err:?}");
        for text in guest_text(&page) {
            assert!(
                text.len() < TELLING_BYTES || !said.contains(text),
                "a refusal repeats what the guest sent: {said}"
            );
        }
        return false;
    }
    let bytes = encode_episode_page_bytes(&page)
        .unwrap_or_else(|err| panic!("an accepted page must encode: {err}"));
    let again = decode_episode_page_bytes(&bytes)
        .unwrap_or_else(|err| panic!("an encoded page must decode: {err}"));
    assert_eq!(again, page, "an accepted page round-trips");
    assert!(validate_episode_page(&again, &asked, &media).is_ok());
    true
}
