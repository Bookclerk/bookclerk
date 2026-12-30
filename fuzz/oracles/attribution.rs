//! Shared oracle for the `attribution` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Three things about a campaign reach the library from anyone who can
//! follow a link. Byte 0 modulo 3 picks which the rest is:
//!
//! - **0, the open image's token** in `GET /m/{token}`
//!   ([`open_message_token`]). It opens only when re-signing what it names
//!   with an independent HMAC-SHA256 gives it back byte for byte, before
//!   the time it expires, and never under a second key.
//! - **1, a link's query** ([`Attribution::from_query`]). It is an
//!   attribution exactly when the reading here, which counts each
//!   parameter over the whole query, finds the five once each and well
//!   formed.
//! - **2, a link and an attribution**, on four lines: the link, the
//!   campaign, the run and the placement. Decorating
//!   ([`Attribution::decorate`]) keeps the link's page, its fragment and
//!   every parameter that is not one of the five, in order; reads back as
//!   the attribution; and changes nothing the second time. The link is also
//!   read as a landing path ([`is_attributable`]): one is accepted exactly
//!   when it is a book's, series', author's or narrator's page, decided
//!   here part by part.

use base64::Engine as _;
use bookclerk_library::engagement::{
    is_attributable, open_message_token, Attribution, OpenImageKey, UTM_PARAMETERS,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// The time tokens are opened at, in Unix seconds.
const NOW: u64 = 1_800_000_000;

/// The key every token is checked against and the seeds are signed with:
/// the SHA-256 of a label joined at runtime, so static analysis does not
/// read it as a production secret.
fn key_bytes(label: &str) -> [u8; 32] {
    Sha256::digest(["attribution ", label].concat()).into()
}

/// Whether `s` is 1 to `max` letters, digits, `_`, `-` and `.`, decided
/// here.
fn plain(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.chars()
            .all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' | '.'))
}

/// Runs the oracle on one input.
///
/// # Returns
///
/// Whether the token opened, the query was an attribution, or the link was
/// a landing path with a well-formed attribution.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((pick, rest)) = data.split_first() else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return false;
    };
    match pick % 3 {
        0 => check_token(text),
        1 => check_query(text),
        _ => check_link(text),
    }
}

/// Checks `token` as an open image's.
fn check_token(token: &str) -> bool {
    let bytes = key_bytes("fuzz key");
    let key = OpenImageKey::from_bytes(bytes);
    let Some(opened) = open_message_token(&key, token, NOW) else {
        return false;
    };
    let mut body = vec![1];
    body.extend_from_slice(&opened.expires_at.to_be_bytes());
    body.extend_from_slice(&opened.nonce);
    body.push(u8::try_from(opened.campaign.len()).expect("a short campaign"));
    body.extend_from_slice(opened.campaign.as_bytes());
    body.extend_from_slice(opened.run.as_bytes());
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&bytes).expect("hmac key");
    mac.update(&body);
    body.extend_from_slice(&mac.finalize().into_bytes()[..16]);
    let issued = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body);
    assert_eq!(issued, token, "a token the library never issued opened");
    assert!(plain(&opened.campaign, 64) && plain(&opened.run, 64));
    assert!(opened.expires_at > NOW, "an expired token opened");
    assert_eq!(open_message_token(&key, token, opened.expires_at), None);
    let other = OpenImageKey::from_bytes(key_bytes("other key"));
    assert_eq!(open_message_token(&other, token, NOW), None);
    true
}

/// The value of `name` in `query` when it is there exactly once.
fn only<'q>(query: &'q str, name: &str) -> Option<&'q str> {
    let mut values = query.split('&').filter_map(|pair| {
        if pair == name {
            return Some("");
        }
        pair.strip_prefix(name)?.strip_prefix('=')
    });
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

/// Checks `query` as a decorated link's.
fn check_query(query: &str) -> bool {
    let part = |name, max| only(query, name).filter(|value| plain(value, max));
    let expected = (only(query, "utm_source") == Some("bookclerk")
        && only(query, "utm_medium") == Some("email"))
    .then(|| {
        Some((
            part("utm_campaign", 64)?,
            part("utm_id", 64)?,
            part("utm_content", 128)?,
        ))
    })
    .flatten();
    let read = Attribution::from_query(query);
    assert_eq!(
        read.as_ref()
            .map(|at| (at.campaign(), at.run(), at.placement())),
        expected,
        "query {query:?}"
    );
    read.is_some()
}

/// `link` as its page, its parameters without the five, and its fragment.
fn taken_apart(link: &str) -> (&str, Vec<&str>, Option<&str>) {
    let hash = link.find('#');
    let (rest, fragment) = match hash {
        Some(at) => (&link[..at], Some(&link[at + 1..])),
        None => (link, None),
    };
    let (page, query) = match rest.find('?') {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (rest, ""),
    };
    let kept = query
        .split('&')
        .filter(|pair| {
            let name = &pair[..pair.find('=').unwrap_or(pair.len())];
            !pair.is_empty() && UTM_PARAMETERS.iter().all(|known| *known != name)
        })
        .collect();
    (page, kept, fragment)
}

/// Whether `path` is a page a decorated link may lead to, decided part by
/// part.
fn is_page(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    path.len() <= 512
        && (3..=4).contains(&parts.len())
        && parts[0].is_empty()
        && ["books", "series", "authors", "narrators"].contains(&parts[1])
        && parts[2..]
            .iter()
            .all(|part| plain(part, 512) && ![".", ".."].contains(part))
}

/// Checks the link and the attribution on the lines of `text`.
fn check_link(text: &str) -> bool {
    let mut lines = text.split('\n');
    let mut line = || lines.next().unwrap_or("");
    let (link, campaign, run, placement) = (line(), line(), line(), line());
    let page = is_attributable(link);
    assert_eq!(page, is_page(link), "landing {link:?}");
    let attribution = Attribution::new(campaign, run, placement);
    assert_eq!(
        attribution.is_some(),
        plain(campaign, 64) && plain(run, 64) && plain(placement, 128)
    );
    let Some(attribution) = attribution else {
        return false;
    };
    let decorated = attribution.decorate(link);
    assert_eq!(taken_apart(&decorated), taken_apart(link), "{decorated:?}");
    let before_fragment = decorated.split('#').next().expect("a first part");
    let (_, query) = before_fragment.split_once('?').expect("a query");
    assert_eq!(Attribution::from_query(query), Some(attribution.clone()));
    assert_eq!(attribution.decorate(&decorated), decorated);
    page
}
