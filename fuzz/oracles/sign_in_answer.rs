//! Shared oracle for the `sign_in_answer` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one thing that crosses the browser sign-in the host serves
//! on the library's own origin (`bookclerk-plugin-abi::sign_in`). Byte 0
//! modulo 4 selects the form, and the rest is the value (lossy UTF-8 where
//! it is text):
//!
//! - 0: a browser request target, checked against the fixed sign-in path
//!   [`PATH`];
//! - 1: a URL a guest sends the browser to (the `loginStart` URL or a
//!   `location` header);
//! - 2: a guest's `SignInResponse` as JSON;
//! - 3: browser request header lines (`name:value`, split at `\n`).
//!
//! The invariants:
//!
//! - checking never panics;
//! - a target is accepted exactly when the independent restatement below
//!   holds, and a WHATWG URL parser (the `url` crate) resolves every
//!   accepted target against the library's origin to a path that is the
//!   sign-in path or lies under it, so a browser cannot be walked out of
//!   the sandboxed path;
//! - a URL is accepted exactly when it is an accepted target or the
//!   restated `https://` rule holds; every accepted URL the `url` crate
//!   parses is `https` with no user name or password;
//! - a response is accepted exactly when the restated status, size, count
//!   and syntax rules hold; an accepted one keeps its status, body and
//!   `finished` and
//!   exactly its `content-type` and `location` fields, in order and
//!   lowercase, so `set-cookie` and every other field are dropped. A form
//!   it asks the host to write is at most one, posts under the sign-in path
//!   and holds only bounded plain text;
//! - forwarded request headers are an in-order subset of the browser's,
//!   lowercase tokens with visible values, within the count and size caps,
//!   and never a credential, the authority, forwarding or connection field.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::sign_in::{
    check_sign_in_response, check_sign_in_target, forwarded_request_headers, sign_in_url_ok,
};
use bookclerk_plugin_abi::{
    OriginHeader, SignInFieldKind, SignInForm, SignInResponse, MAX_SIGN_IN_HEADERS,
    MAX_SIGN_IN_HEADER_BYTES, MAX_SIGN_IN_RESPONSE_BODY_BYTES, MAX_SIGN_IN_TARGET_BYTES,
};

/// The sign-in path every check runs against: the shape the portal mounts.
pub const PATH: &str = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";

/// Largest input worth parsing: a target at its limit plus some slack.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Request fields that must never reach the guest, restated (lowercase).
const NEVER_FORWARDED: [&str; 17] = [
    "authorization",
    "connection",
    "content-length",
    "cookie",
    "forwarded",
    "host",
    "keep-alive",
    "origin",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "via",
    "x-real-ip",
];

/// RFC 9110 `token`, restated.
fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// A field value with only visible ASCII, space and tab, restated.
fn field_value(s: &str) -> bool {
    s.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b))
}

/// The target rule, restated: visible ASCII with no `#`, starting with the
/// path and then nothing, `/` or `?`; before any `?`, no backslash and no
/// segment that is `.`, `..` or carries `%`.
fn target_ok(target: &str) -> bool {
    if !target
        .bytes()
        .all(|b| (b'!'..=b'~').contains(&b) && b != b'#')
    {
        return false;
    }
    let Some(rest) = target.strip_prefix(PATH) else {
        return false;
    };
    if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('?')) {
        return false;
    }
    let path_part = match rest.find('?') {
        Some(at) => &rest[..at],
        None => rest,
    };
    !path_part.contains('\\')
        && path_part
            .split('/')
            .all(|s| s != "." && s != ".." && !s.contains('%'))
}

/// The `https://` URL rule, restated.
fn https_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if !url.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return false;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    !authority.is_empty() && !authority.contains('@') && !authority.contains('\\')
}

/// Asserts the WHATWG reading of an accepted target stays under the path.
// Fuzz oracle: a failed assertion is the finding.
#[allow(clippy::expect_used)]
fn assert_resolves_under_path(target: &str) {
    let base = url::Url::parse("https://lib.example/").expect("base");
    let joined = base.join(target).expect("an accepted target resolves");
    assert_eq!(
        joined.host_str(),
        Some("lib.example"),
        "{target:?} left the origin"
    );
    let path = joined.path();
    assert!(
        path == PATH || path.starts_with(&format!("{PATH}/")),
        "{target:?} resolves to {path:?}, outside the sign-in path"
    );
}

/// Runs the invariants for one input.
pub fn check(data: &[u8]) {
    if data.is_empty() || data.len() > MAX_INPUT_BYTES {
        return;
    }
    let body = &data[1..];
    match data[0] % 4 {
        0 => check_target(&String::from_utf8_lossy(body)),
        1 => check_url(&String::from_utf8_lossy(body)),
        2 => check_response(body),
        _ => check_request_headers(body),
    }
}

/// Form 0: a browser request target.
fn check_target(target: &str) {
    let accepted = check_sign_in_target(target, PATH).is_ok();
    let expected = target.len() <= MAX_SIGN_IN_TARGET_BYTES as usize && target_ok(target);
    assert_eq!(accepted, expected, "target {target:?}");
    if accepted {
        assert_resolves_under_path(target);
    }
}

/// Form 1: a URL the guest sends the browser to.
fn check_url(url: &str) {
    let accepted = sign_in_url_ok(url, PATH);
    assert_eq!(accepted, target_ok(url) || https_ok(url), "url {url:?}");
    if !accepted {
        return;
    }
    if url.starts_with('/') {
        assert_resolves_under_path(url);
    } else if let Ok(parsed) = url::Url::parse(url) {
        assert_eq!(parsed.scheme(), "https", "{url:?}");
        assert_eq!(parsed.username(), "", "{url:?} carries a user name");
        assert_eq!(parsed.password(), None, "{url:?} carries a password");
    }
}

/// Form 2: a guest's answer.
fn check_response(json: &[u8]) {
    let Ok(response) = serde_json::from_slice::<SignInResponse>(json) else {
        return;
    };
    let expected = response_ok(&response);
    match check_sign_in_response(response.clone(), PATH) {
        Ok(served) => {
            assert!(expected, "accepted a response the rules refuse");
            assert_eq!(served.status, response.status);
            assert_eq!(served.body, response.body);
            assert_eq!(served.finished, response.finished);
            assert_eq!(served.form.as_ref(), response.form.first());
            let kept: Vec<OriginHeader> = response
                .headers
                .iter()
                .filter_map(|h| {
                    let name = h.name.to_ascii_lowercase();
                    (name == "content-type" || name == "location").then(|| OriginHeader {
                        name,
                        value: h.value.clone(),
                    })
                })
                .collect();
            assert_eq!(served.headers, kept);
        }
        Err(_) => assert!(!expected, "refused a response the rules accept"),
    }
}

/// The form rules, restated: plain text of a bounded size everywhere, one to
/// sixteen uniquely named fields whose names need no escaping, options on
/// `choice` fields alone and never a prefilled password.
fn form_ok(form: &SignInForm) -> bool {
    let text = |t: &str| t.len() <= 1024 && t.chars().all(|c| !c.is_control());
    let label = |t: &str| text(t) && t.chars().any(|c| !c.is_whitespace());
    let maybe = |t: &Option<String>| t.as_ref().map_or(true, |t| text(t));
    let names: BTreeSet<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    form.action.len() <= MAX_SIGN_IN_TARGET_BYTES as usize
        && target_ok(&form.action)
        && maybe(&form.note)
        && maybe(&form.error)
        && maybe(&form.other_label)
        && label(&form.submit_label)
        && (1..=16).contains(&form.fields.len())
        && names.len() == form.fields.len()
        && !names.contains("other")
        && form.fields.iter().all(|field| {
            let choice = field.kind == SignInFieldKind::Choice;
            let hidden = field.kind == SignInFieldKind::Hidden;
            let password = field.kind == SignInFieldKind::Password;
            (1..=1024).contains(&field.name.len())
                && field
                    .name
                    .chars()
                    .all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '_'))
                && (label(&field.label) || (hidden && field.label.is_empty()))
                && maybe(&field.value)
                && !(password && field.value.is_some())
                && (if choice { 1..=64 } else { 0..=0 }).contains(&field.options.len())
                && field
                    .options
                    .iter()
                    .all(|option| text(&option.value) && label(&option.label))
        })
}

/// The response rules, restated.
fn response_ok(response: &SignInResponse) -> bool {
    if !(200..=599).contains(&response.status)
        || response.body.len() > MAX_SIGN_IN_RESPONSE_BODY_BYTES as usize
        || response.headers.len() > MAX_SIGN_IN_HEADERS as usize
        || response.form.len() > 1
        || !response.form.iter().all(form_ok)
    {
        return false;
    }
    let total: usize = response
        .headers
        .iter()
        .map(|h| h.name.len() + h.value.len())
        .sum();
    if total > MAX_SIGN_IN_HEADER_BYTES as usize {
        return false;
    }
    let mut seen: Vec<String> = Vec::new();
    for h in &response.headers {
        if !token(&h.name) || !field_value(&h.value) {
            return false;
        }
        let name = h.name.to_ascii_lowercase();
        if name != "content-type" && name != "location" {
            continue;
        }
        if seen.contains(&name) {
            return false;
        }
        if name == "location" && !(target_ok(&h.value) || https_ok(&h.value)) {
            return false;
        }
        seen.push(name);
    }
    true
}

/// Form 3: browser request header lines.
fn check_request_headers(bytes: &[u8]) {
    let lines: Vec<(String, Vec<u8>)> = bytes
        .split(|b| *b == b'\n')
        .map(|line| match line.iter().position(|b| *b == b':') {
            Some(at) => (
                String::from_utf8_lossy(&line[..at]).into_owned(),
                line[at + 1..].to_vec(),
            ),
            None => (String::from_utf8_lossy(line).into_owned(), Vec::new()),
        })
        .collect();
    let forwarded =
        forwarded_request_headers(lines.iter().map(|(n, v)| (n.as_str(), v.as_slice())));
    assert!(forwarded.len() <= MAX_SIGN_IN_HEADERS as usize);
    let total: usize = forwarded.iter().map(|h| h.name.len() + h.value.len()).sum();
    assert!(total <= MAX_SIGN_IN_HEADER_BYTES as usize);
    let mut from = 0;
    for h in &forwarded {
        assert!(
            token(&h.name) && h.name == h.name.to_ascii_lowercase(),
            "{:?}",
            h.name
        );
        assert!(field_value(&h.value));
        assert!(
            !NEVER_FORWARDED.contains(&h.name.as_str()) && !h.name.starts_with("x-forwarded-"),
            "forwarded {:?}",
            h.name
        );
        // In order: each forwarded field is a later browser field.
        let at = lines[from..]
            .iter()
            .position(|(n, v)| n.eq_ignore_ascii_case(&h.name) && v == h.value.as_bytes())
            .map(|i| from + i);
        let at = at.unwrap_or_else(|| panic!("{:?} was not sent, or out of order", h.name));
        from = at + 1;
    }
}
