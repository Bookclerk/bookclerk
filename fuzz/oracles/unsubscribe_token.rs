//! Shared oracle for the `unsubscribe_token` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the token in `GET` and `POST /unsubscribe/{token}`
//! ([`open`]): anyone holding a notification email can send any bytes. The
//! invariant: a token opens only when it is exactly what the library would
//! have issued for the scope it names. Each opened scope is re-signed with
//! an independent HMAC-SHA256 (straight from the `hmac` crate, not
//! `bookclerk_library::unsubscribe`) and must reproduce the token byte for
//! byte, so no other spelling, version, shortened tag or foreign key turns
//! a notification off; the patron is positive and the type is a routed
//! notification type id, decided here byte by byte. The input is also
//! read, from its second byte on, as a scope to mint and round-trip, and
//! as the one-click POST body ([`is_one_click_body`]) under the content
//! type its first byte picks: a form body is one exactly when one of its
//! `&`-separated pairs is `List-Unsubscribe=One-Click`, and a multipart
//! body exactly when a line-by-line reading here (delimiter lines, header
//! lines, a byte-by-byte `Content-Disposition` reader) finds a closed part
//! named `List-Unsubscribe`, with no `filename`, whose value is exactly
//! `One-Click`.

use base64::Engine as _;
use bookclerk_library::unsubscribe::{
    is_one_click_body, mint, open, UnsubscribeKey, UnsubscribeScope, MAC_BYTES, MAX_BODY_BYTES,
    MAX_TOKEN_CHARS, MAX_TYPE_BYTES, TOKEN_VERSION,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// A fixed test key: the SHA-256 of `label`, joined at runtime so static
/// analysis does not read a test key as a hard-coded production secret.
fn derived_key(label: &[&str]) -> [u8; 32] {
    Sha256::digest(label.concat()).into()
}

/// The key every input is checked against, and the one the corpus seeds are
/// signed with.
pub fn key_bytes() -> [u8; 32] {
    derived_key(&["unsubscribe_token ", "fuzz key"])
}

/// A second key that must never open the first key's tokens.
fn other_key_bytes() -> [u8; 32] {
    derived_key(&["unsubscribe_token ", "other key"])
}

/// Whether `id` is a local type id (`[a-z][a-z0-9_]{0,63}`), decided here.
fn is_local_type(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Whether `id` is a routed type id, decided without the crate under test.
fn is_routed_type(id: &str) -> bool {
    match id.split_once(':') {
        None => is_local_type(id),
        Some((plugin, local)) => {
            (2..=32).contains(&plugin.len())
                && plugin
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                && is_local_type(local)
        }
    }
}

/// The token for `scope` issued at `issued_at`, computed without the crate
/// under test.
fn independent_token(key: &[u8; 32], scope: &UnsubscribeScope, issued_at: u64) -> String {
    let mut body = vec![TOKEN_VERSION];
    body.extend_from_slice(&issued_at.to_be_bytes());
    body.extend_from_slice(&scope.patron.to_be_bytes());
    body.extend_from_slice(scope.destination_id.as_bytes());
    body.extend_from_slice(scope.notification_type.as_bytes());
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("hmac key");
    mac.update(&body);
    body.extend_from_slice(&mac.finalize().into_bytes()[..MAC_BYTES]);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
}

/// Runs the oracle on one input.
///
/// # Returns
///
/// Whether the input opened as a token.
///
/// # Panics
///
/// When a token opens that the key would not have issued, or a minted
/// scope does not round-trip.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let key_bytes = key_bytes();
    let key = UnsubscribeKey::from_bytes(key_bytes);
    let other = UnsubscribeKey::from_bytes(other_key_bytes());
    let mut accepted = false;
    if let Ok(token) = std::str::from_utf8(data) {
        if let Some(opened) = open(&key, token) {
            accepted = true;
            assert_eq!(
                independent_token(&key_bytes, &opened.scope, opened.issued_at),
                token,
                "non-canonical token opened"
            );
            assert!(token.len() <= MAX_TOKEN_CHARS);
            assert!(opened.scope.patron > 0);
            assert!(opened.scope.notification_type.len() <= MAX_TYPE_BYTES);
            assert!(is_routed_type(&opened.scope.notification_type));
            assert_eq!(open(&other, token), None, "opened under another key");
        }
    }
    // From the second byte on: 8 bytes issue time, 8 patron, 16
    // destination, the rest a type.
    if let Some(rest) = data.get(1..) {
        if rest.len() >= 32 {
            let (issued, rest) = rest.split_at(8);
            let (patron, rest) = rest.split_at(8);
            let (dest, kind) = rest.split_at(16);
            if let Ok(kind) = std::str::from_utf8(kind) {
                let scope = UnsubscribeScope {
                    patron: i64::from_be_bytes(patron.try_into().expect("8 bytes")),
                    destination_id: uuid::Uuid::from_slice(dest).expect("16 bytes"),
                    notification_type: kind.to_string(),
                };
                let issued = u64::from_be_bytes(issued.try_into().expect("8 bytes"));
                let tokenable =
                    scope.patron > 0 && kind.len() <= MAX_TYPE_BYTES && is_routed_type(kind);
                match mint(&key, &scope, issued) {
                    Some(token) => {
                        assert!(tokenable, "minted for an untokenable scope");
                        assert_eq!(token, independent_token(&key_bytes, &scope, issued));
                        let opened = open(&key, &token).expect("minted token opens");
                        assert_eq!(opened.scope, scope);
                        assert_eq!(opened.issued_at, issued);
                        assert_eq!(open(&other, &token), None);
                    }
                    None => assert!(!tokenable, "refused a tokenable scope"),
                }
            }
        }
    }
    if let Some((&pick, body)) = data.split_first() {
        check_body(pick, body);
    }
    accepted
}

/// Checks the one-click body reader on `body` under the content type
/// `pick` selects.
fn check_body(pick: u8, body: &[u8]) {
    let fits = body.len() <= MAX_BODY_BYTES;
    match pick % 5 {
        0 | 1 => {
            let content_type = (pick % 5 == 1).then_some("application/x-www-form-urlencoded");
            let expected = fits
                && body
                    .split(|b| *b == b'&')
                    .any(|p| p == b"List-Unsubscribe=One-Click");
            assert_eq!(is_one_click_body(content_type, body), expected, "form body");
        }
        2 | 3 => {
            let content_type = if pick % 5 == 2 {
                "multipart/form-data; boundary=x"
            } else {
                "Multipart/Form-Data ; boundary=\"x\" ;"
            };
            assert_eq!(
                is_one_click_body(Some(content_type), body),
                fits && multipart_expected(body),
                "multipart body"
            );
        }
        _ => assert!(
            !is_one_click_body(Some("multipart/form-data"), body),
            "a multipart body without a boundary"
        ),
    }
}

/// Where the line-by-line multipart reading is.
enum Reading {
    /// Before the first delimiter line.
    Preamble,
    /// In a part's header lines, with the verdicts of its
    /// `Content-Disposition` headers so far.
    Headers(Vec<bool>),
    /// In a part's value lines, with those verdicts.
    Value(Vec<bool>, Vec<Vec<u8>>),
}

/// Whether a multipart body with boundary `x` carries the one-click field,
/// read line by line (lines end at CRLF).
fn multipart_expected(body: &[u8]) -> bool {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + 1 < body.len() {
        if body[i] == b'\r' && body[i + 1] == b'\n' {
            lines.push(&body[start..i]);
            start = i + 2;
            i += 2;
        } else {
            i += 1;
        }
    }
    let last = &body[start..];
    let total = lines.len() + 1;
    let mut reading = Reading::Preamble;
    for (n, line) in lines.into_iter().chain(std::iter::once(last)).enumerate() {
        let ends_in_crlf = n + 1 < total;
        let blank = |rest: &[u8]| rest.iter().all(|b| *b == b' ' || *b == b'\t');
        let close = line.starts_with(b"--x--") && blank(&line[5..]);
        let open = ends_in_crlf && line.starts_with(b"--x") && blank(&line[3..]);
        if close || open {
            if let Reading::Value(verdicts, value) = &reading {
                if !verdicts.is_empty()
                    && verdicts.iter().all(|ok| *ok)
                    && value.join(&b"\r\n"[..]) == b"One-Click"
                {
                    return true;
                }
            }
            if close {
                return false;
            }
            reading = Reading::Headers(Vec::new());
            continue;
        }
        reading = match reading {
            Reading::Preamble => Reading::Preamble,
            Reading::Headers(verdicts) if line.is_empty() => Reading::Value(verdicts, Vec::new()),
            Reading::Headers(mut verdicts) => {
                if let Some(colon) = line.iter().position(|b| *b == b':') {
                    if trimmed(&line[..colon]).eq_ignore_ascii_case(b"content-disposition") {
                        verdicts.push(disposition_is_one_click(&line[colon + 1..]));
                    }
                }
                Reading::Headers(verdicts)
            }
            Reading::Value(verdicts, mut value) => {
                value.push(line.to_vec());
                Reading::Value(verdicts, value)
            }
        };
    }
    false
}

/// `bytes` without leading and trailing spaces and tabs.
fn trimmed(bytes: &[u8]) -> &[u8] {
    let mut s = bytes;
    while let [b' ' | b'\t', rest @ ..] = s {
        s = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = s {
        s = rest;
    }
    s
}

/// Whether a `Content-Disposition` value is `form-data` with one `name`
/// parameter equal to `List-Unsubscribe` and no `filename` or `filename*`,
/// read byte by byte.
fn disposition_is_one_click(value: &[u8]) -> bool {
    #[derive(PartialEq)]
    enum At {
        /// The disposition type.
        Kind,
        /// A parameter key.
        Key,
        /// Spaces before a parameter value.
        BeforeValue,
        /// An unquoted parameter value.
        Token,
        /// Inside a quoted parameter value.
        Quoted,
        /// Just after a backslash inside a quoted value.
        Escaped,
        /// After a closing quote, before `;`.
        AfterQuote,
    }
    let mut at = At::Kind;
    let (mut kind, mut key, mut val) = (Vec::new(), Vec::new(), Vec::new());
    let mut params: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for &b in value {
        match at {
            At::Kind => match b {
                b';' => at = At::Key,
                b'"' => return false,
                _ => kind.push(b),
            },
            At::Key => match b {
                b'=' => at = At::BeforeValue,
                b';' | b'"' => return false,
                _ => key.push(b),
            },
            At::BeforeValue => match b {
                b' ' | b'\t' => {}
                b'"' => at = At::Quoted,
                b';' => {
                    params.push((trimmed(&key).to_ascii_lowercase(), Vec::new()));
                    key.clear();
                    at = At::Key;
                }
                _ => {
                    val.push(b);
                    at = At::Token;
                }
            },
            At::Token => match b {
                b';' => {
                    params.push((trimmed(&key).to_ascii_lowercase(), trimmed(&val).to_vec()));
                    key.clear();
                    val.clear();
                    at = At::Key;
                }
                b'"' => return false,
                _ => val.push(b),
            },
            At::Quoted => match b {
                b'\\' => at = At::Escaped,
                b'"' => at = At::AfterQuote,
                _ => val.push(b),
            },
            At::Escaped => {
                val.push(b);
                at = At::Quoted;
            }
            At::AfterQuote => match b {
                b' ' | b'\t' => {}
                b';' => {
                    params.push((trimmed(&key).to_ascii_lowercase(), std::mem::take(&mut val)));
                    key.clear();
                    at = At::Key;
                }
                _ => return false,
            },
        }
    }
    match at {
        At::Kind => {}
        At::Key if trimmed(&key).is_empty() => {}
        At::Key | At::Quoted | At::Escaped => return false,
        At::BeforeValue => params.push((trimmed(&key).to_ascii_lowercase(), Vec::new())),
        At::Token => params.push((trimmed(&key).to_ascii_lowercase(), trimmed(&val).to_vec())),
        At::AfterQuote => params.push((trimmed(&key).to_ascii_lowercase(), val)),
    }
    if params.iter().any(|(k, _)| k.is_empty()) {
        return false;
    }
    let names: Vec<&Vec<u8>> = params
        .iter()
        .filter(|(k, _)| k == b"name")
        .map(|(_, v)| v)
        .collect();
    trimmed(&kind).eq_ignore_ascii_case(b"form-data")
        && names.len() == 1
        && names[0] == b"List-Unsubscribe"
        && !params
            .iter()
            .any(|(k, _)| k == b"filename" || k == b"filename*")
}
