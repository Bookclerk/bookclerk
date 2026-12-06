//! One-click unsubscribe tokens: the link a patron notification carries so
//! its recipient can stop that notification type at that address without
//! signing in (RFC 8058).
//!
//! A token names one patron, one personal destination and one notification
//! type, plus the version of the format and when it was issued, and carries
//! a truncated HMAC-SHA256 over all of that under a key derived from the
//! library's master key. It grants nothing but turning that one type off
//! for that one address, so the routes that take it need no session.
//! Shared branches hold the same master key, so a token any of them issued
//! opens on all of them.
//!
//! The token is one unpadded base64url string of
//! `version (1) || issued_at (u64 BE, Unix seconds) || patron (i64 BE) ||
//! destination (16 UUID bytes) || notification type (the rest) ||
//! tag (MAC_BYTES)`. Decoding rejects non-canonical spellings, so a token
//! has exactly one. [`open`] is the parser for tokens arriving in request
//! paths; it is a function over a string so the `unsubscribe_token` fuzz
//! target drives exactly what the daemon runs.

use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::master_key::MasterKey;

/// The token format this build issues and opens.
pub const TOKEN_VERSION: u8 = 1;

/// Bytes of the HMAC-SHA256 tag a token carries (128 bits).
pub const MAC_BYTES: usize = 16;

/// Longest notification type a token names, in bytes: a plugin id of up to
/// 32 bytes, a colon and a local type id of up to 64.
pub const MAX_TYPE_BYTES: usize = 97;

/// Bytes before the notification type: version, issue time, patron and
/// destination.
const FIXED_BYTES: usize = 1 + 8 + 8 + 16;

/// Longest token [`open`] reads, in characters.
pub const MAX_TOKEN_CHARS: usize = (FIXED_BYTES + MAX_TYPE_BYTES + MAC_BYTES).div_ceil(3) * 4;

/// Domain-separation label for deriving the token key from the master key.
const KEY_DOMAIN: &[u8] = b"bookclerk-unsubscribe-key-v1";

/// HMAC-SHA256, the token MAC.
type TokenMac = Hmac<Sha256>;

/// Base64url without padding; decoding rejects non-canonical trailing bits,
/// so a token has one spelling.
const ENGINE: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The secret that signs unsubscribe tokens, derived from the master key;
/// never printed.
#[derive(Clone)]
pub struct UnsubscribeKey([u8; 32]);

impl UnsubscribeKey {
    /// The library's token key: `HMAC-SHA256(DEK, "bookclerk-unsubscribe-key-v1")`.
    ///
    /// # Arguments
    ///
    /// * `dek` - The process data-encryption key
    ///   ([`crate::master_key::require_master_key`]).
    #[must_use]
    pub fn from_master(dek: &MasterKey) -> Self {
        let mut mac = keyed(dek.as_bytes());
        mac.update(KEY_DOMAIN);
        Self(mac.finalize().into_bytes().into())
    }

    /// A key from its 32 bytes (tests and the fuzz oracle).
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A fresh MAC under this key.
    fn mac(&self) -> TokenMac {
        keyed(&self.0)
    }
}

impl std::fmt::Debug for UnsubscribeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsubscribeKey(..)")
    }
}

/// A MAC under `key`.
fn keyed(key: &[u8]) -> TokenMac {
    #[allow(clippy::expect_used)] // HMAC accepts a key of any length.
    TokenMac::new_from_slice(key).expect("hmac key")
}

/// What one token turns off: one notification type at one patron's
/// personal address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsubscribeScope {
    /// The patron (`users.id`), always positive.
    pub patron: i64,
    /// The personal destination (`notify_destinations.id`, a UUID).
    pub destination_id: uuid::Uuid,
    /// The routed notification type id (`book_ready`,
    /// `<plugin>:<type>`), at most [`MAX_TYPE_BYTES`].
    pub notification_type: String,
}

/// An opened token: its scope and when it was issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedToken {
    /// What the token turns off.
    pub scope: UnsubscribeScope,
    /// When it was issued, in Unix seconds.
    pub issued_at: u64,
}

/// Whether `scope` may get a token: a positive patron and a well-formed
/// routed notification type of at most [`MAX_TYPE_BYTES`].
#[must_use]
pub fn is_tokenable(scope: &UnsubscribeScope) -> bool {
    scope.patron > 0
        && scope.notification_type.len() <= MAX_TYPE_BYTES
        && bookclerk_plugin_abi::notifications::is_qualified_notification_type(
            &scope.notification_type,
        )
}

/// The token for `scope`, issued at `issued_at` (Unix seconds).
///
/// # Returns
///
/// `None` when the scope is not [tokenable](is_tokenable).
#[must_use]
pub fn mint(key: &UnsubscribeKey, scope: &UnsubscribeScope, issued_at: u64) -> Option<String> {
    if !is_tokenable(scope) {
        return None;
    }
    let mut bytes = Vec::with_capacity(FIXED_BYTES + scope.notification_type.len() + MAC_BYTES);
    bytes.push(TOKEN_VERSION);
    bytes.extend_from_slice(&issued_at.to_be_bytes());
    bytes.extend_from_slice(&scope.patron.to_be_bytes());
    bytes.extend_from_slice(scope.destination_id.as_bytes());
    bytes.extend_from_slice(scope.notification_type.as_bytes());
    let mut mac = key.mac();
    mac.update(&bytes);
    let tag = mac.finalize().into_bytes();
    bytes.extend_from_slice(&tag[..MAC_BYTES]);
    Some(ENGINE.encode(bytes))
}

/// What a token names, when `key` issued it.
///
/// # Returns
///
/// `None` for a malformed or over-long token, another format version, a
/// wrong or shortened tag, or a scope that is not
/// [tokenable](is_tokenable).
#[must_use]
pub fn open(key: &UnsubscribeKey, token: &str) -> Option<OpenedToken> {
    if token.len() > MAX_TOKEN_CHARS {
        return None;
    }
    let bytes = ENGINE.decode(token).ok()?;
    let body_len = bytes.len().checked_sub(MAC_BYTES)?;
    if body_len <= FIXED_BYTES {
        return None;
    }
    let (body, tag) = bytes.split_at(body_len);
    let mut expected = key.mac();
    expected.update(body);
    // Constant-time comparison of the leftmost MAC_BYTES bytes.
    expected.verify_truncated_left(tag).ok()?;
    let (&version, rest) = body.split_first()?;
    if version != TOKEN_VERSION {
        return None;
    }
    let (issued, rest) = rest.split_first_chunk::<8>()?;
    let (patron, rest) = rest.split_first_chunk::<8>()?;
    let (destination, notification_type) = rest.split_first_chunk::<16>()?;
    let scope = UnsubscribeScope {
        patron: i64::from_be_bytes(*patron),
        destination_id: uuid::Uuid::from_bytes(*destination),
        notification_type: String::from_utf8(notification_type.to_vec()).ok()?,
    };
    is_tokenable(&scope).then_some(OpenedToken {
        scope,
        issued_at: u64::from_be_bytes(*issued),
    })
}

/// Longest one-click POST body the route reads, in bytes.
pub const MAX_BODY_BYTES: usize = 1024;

/// The form pair RFC 8058 requires in a one-click POST.
const ONE_CLICK_PAIR: &[u8] = b"List-Unsubscribe=One-Click";

/// Whether a POST body is the RFC 8058 one-click request: the pair
/// `List-Unsubscribe=One-Click` in an `application/x-www-form-urlencoded`
/// body (also read when no type is sent), or a `multipart/form-data` body
/// (split on the content type's `boundary`, RFC 2046) with a part whose
/// `Content-Disposition` is `form-data` named `List-Unsubscribe`, with no
/// `filename`, and whose value is exactly `One-Click`.
///
/// # Arguments
///
/// * `content_type` - The request's `Content-Type`, if any.
/// * `body` - The body, at most [`MAX_BODY_BYTES`].
#[must_use]
pub fn is_one_click_body(content_type: Option<&str>, body: &[u8]) -> bool {
    if body.len() > MAX_BODY_BYTES {
        return false;
    }
    let media = content_type
        .map(|t| t.split_once(';').map_or(t, |(media, _params)| media))
        .map(|t| t.trim().to_ascii_lowercase());
    match media.as_deref() {
        None | Some("application/x-www-form-urlencoded") => body
            .split(|b| *b == b'&')
            .any(|pair| pair == ONE_CLICK_PAIR),
        Some("multipart/form-data") => content_type
            .and_then(|t| header_params(t.as_bytes()))
            .and_then(|(_, params)| only_param(&params, b"boundary"))
            .filter(|b| (1..=MAX_BOUNDARY_BYTES).contains(&b.len()))
            .is_some_and(|boundary| multipart_has_one_click(&boundary, body)),
        Some(_) => false,
    }
}

/// Longest multipart boundary RFC 2046 allows, in bytes.
const MAX_BOUNDARY_BYTES: usize = 70;

/// Whether a multipart body split on `boundary` has a part that is the
/// one-click field ([`is_one_click_part`]).
///
/// A delimiter is CRLF, `--`, the boundary, optionally `--` (the close
/// delimiter, after which nothing is read), then optional spaces and tabs
/// and a CRLF (or, for the close delimiter, the body's end). The body's
/// first line may be a delimiter too. Only a part closed by a later
/// delimiter counts.
fn multipart_has_one_click(boundary: &[u8], body: &[u8]) -> bool {
    let mut data = Vec::with_capacity(body.len() + 2);
    data.extend_from_slice(b"\r\n");
    data.extend_from_slice(body);
    let mut delimiter = b"\r\n--".to_vec();
    delimiter.extend_from_slice(boundary);
    let mut part_start = None;
    let mut from = 0;
    while let Some(at) = find(&data[from..], &delimiter).map(|i| i + from) {
        let after_at = at + delimiter.len();
        let after = &data[after_at..];
        let close = after.starts_with(b"--");
        // After the boundary (and `--` for the close delimiter) only spaces
        // and tabs may follow before the line's CRLF, or the body's end
        // for the close delimiter; anything else is part content.
        let tail = if close { &after[2..] } else { after };
        let pad = tail.iter().take_while(|b| is_ows(b)).count();
        let line_ends = tail[pad..].starts_with(b"\r\n");
        if !(line_ends || (close && pad == tail.len())) {
            from = at + 1;
            continue;
        }
        let line_end = (!close).then_some(after_at + pad + 2);
        // A delimiter line right after another leaves no part between.
        if let Some(part) = part_start.and_then(|start| data.get(start..at)) {
            if is_one_click_part(part) {
                return true;
            }
        }
        match line_end {
            None => return false,
            Some(end) => {
                part_start = Some(end);
                // The CRLF that ends this delimiter line can start the next.
                from = end - 2;
            }
        }
    }
    false
}

/// Whether one multipart part (its headers, a blank line and its value) is
/// the one-click field: every `Content-Disposition` header it has (at
/// least one) is `form-data` with exactly one `name`, equal to
/// `List-Unsubscribe`, and no `filename` or `filename*`, and its value is
/// exactly `One-Click`.
fn is_one_click_part(part: &[u8]) -> bool {
    let (headers, value) = if let Some(value) = part.strip_prefix(b"\r\n") {
        (&[][..], value)
    } else if let Some(at) = find(part, b"\r\n\r\n") {
        (&part[..at], &part[at + 4..])
    } else {
        return false;
    };
    if value != b"One-Click" {
        return false;
    }
    let mut dispositions = 0;
    let mut lines = Vec::new();
    let mut rest = headers;
    while let Some(at) = find(rest, b"\r\n") {
        lines.push(&rest[..at]);
        rest = &rest[at + 2..];
    }
    lines.push(rest);
    for line in lines {
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            continue;
        };
        if !trim_ows(&line[..colon]).eq_ignore_ascii_case(b"content-disposition") {
            continue;
        }
        dispositions += 1;
        let Some((kind, params)) = header_params(&line[colon + 1..]) else {
            return false;
        };
        let names_field = kind.eq_ignore_ascii_case(b"form-data")
            && only_param(&params, b"name").as_deref() == Some(b"List-Unsubscribe".as_slice())
            && !params
                .iter()
                .any(|(key, _)| key == b"filename" || key == b"filename*");
        if !names_field {
            return false;
        }
    }
    dispositions > 0
}

/// One `key=value` header parameter: the key in lowercase and the value
/// with any quoting removed.
type HeaderParam = (Vec<u8>, Vec<u8>);

/// Splits a header value such as `form-data; name="x"` (RFC 2183, RFC 2045
/// `Content-Type` parameters) into its leading value and its parameters.
///
/// Spaces and tabs around each piece are ignored. A parameter value is a
/// token, or a quoted string in which a backslash takes the next byte as
/// is. A trailing `;` is allowed.
///
/// # Returns
///
/// `None` when the value is malformed: a quote in the leading value, a key
/// or a token, a parameter without `=`, an unterminated quoted string, or
/// anything but `;` after a quoted string.
fn header_params(value: &[u8]) -> Option<(Vec<u8>, Vec<HeaderParam>)> {
    let skip_ows = |at: &mut usize| {
        while value.get(*at).is_some_and(is_ows) {
            *at += 1;
        }
    };
    let mut at = 0;
    let lead_end = value.iter().position(|b| *b == b';').unwrap_or(value.len());
    let lead = trim_ows(&value[..lead_end]);
    if lead.contains(&b'"') {
        return None;
    }
    at += lead_end;
    let mut params = Vec::new();
    while at < value.len() {
        // `value[at]` is the `;` that ends the last piece.
        at += 1;
        skip_ows(&mut at);
        if at >= value.len() {
            break;
        }
        let eq = at + value[at..].iter().position(|b| *b == b'=')?;
        let key = trim_ows(&value[at..eq]);
        if key.is_empty() || key.iter().any(|b| *b == b';' || *b == b'"') {
            return None;
        }
        at = eq + 1;
        skip_ows(&mut at);
        let mut param = Vec::new();
        if value.get(at) == Some(&b'"') {
            at += 1;
            loop {
                match value.get(at)? {
                    b'"' => break,
                    b'\\' => {
                        param.push(*value.get(at + 1)?);
                        at += 2;
                    }
                    other => {
                        param.push(*other);
                        at += 1;
                    }
                }
            }
            at += 1;
            skip_ows(&mut at);
            if at < value.len() && value[at] != b';' {
                return None;
            }
        } else {
            let end = at
                + value[at..]
                    .iter()
                    .position(|b| *b == b';')
                    .unwrap_or(value.len() - at);
            let token = trim_ows(&value[at..end]);
            if token.contains(&b'"') {
                return None;
            }
            param.extend_from_slice(token);
            at = end;
        }
        params.push((key.to_ascii_lowercase(), param));
    }
    Some((lead.to_vec(), params))
}

/// Whether `b` is a space or a tab.
fn is_ows(b: &u8) -> bool {
    *b == b' ' || *b == b'\t'
}

/// `bytes` without leading and trailing spaces and tabs.
fn trim_ows(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !is_ows(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ows(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// The value of parameter `key` (lowercase) when it appears exactly once.
fn only_param(params: &[HeaderParam], key: &[u8]) -> Option<Vec<u8>> {
    let mut found = params.iter().filter(|(k, _)| k == key);
    let first = found.next()?;
    found.next().is_none().then(|| first.1.clone())
}

/// The first index of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
#[path = "unsubscribe_tests.rs"]
mod tests;
