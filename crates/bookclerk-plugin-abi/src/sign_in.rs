//! Sans-IO rules for the browser sign-in the host serves on the library's
//! own origin (`SignInOffer`, `ContentSource.loginRequest`).
//!
//! The host serves a storefront's sign-in pages under a path it chose and
//! hands each browser request to the guest. These checks decide what of the
//! browser's request the guest sees and what of the guest's answer the
//! browser gets. They run over plain values so the fuzz target and the unit
//! tests drive the code the host runs.

use sha2::{Digest, Sha256};

use crate::generated::{OriginHeader, SignInResponse};
use crate::limits::{
    MAX_SIGN_IN_HEADERS, MAX_SIGN_IN_HEADER_BYTES, MAX_SIGN_IN_PATH_BYTES,
    MAX_SIGN_IN_RESPONSE_BODY_BYTES, MAX_SIGN_IN_TARGET_BYTES,
};
use crate::origin::{is_field_value, is_origin_form, named};
use crate::sockets::is_token;
use crate::{PluginError, Result};

/// Content-Security-Policy of every page the host serves for a sign-in.
///
/// `sandbox` without `allow-same-origin` gives the page an opaque origin:
/// its scripts cannot read the library's cookies or storage, and requests
/// it makes to the library are cross-site, so they carry no session. The
/// storefront's own pages (or a proxied store's, with scripts, styles and
/// images from the store) still render, run scripts and post forms back
/// under the sign-in path. No other site may frame the page.
pub const SIGN_IN_CSP: &str = "sandbox allow-scripts allow-forms allow-popups \
     allow-popups-to-escape-sandbox allow-top-navigation-by-user-activation; \
     default-src https: data: blob: 'unsafe-inline' 'unsafe-eval'; \
     form-action 'self' https:; base-uri 'none'; object-src 'none'; \
     frame-ancestors 'none'";

/// Response headers the host sets on every sign-in answer, after the
/// guest's: the policy above, no referrer (the path carries the token), no
/// content sniffing and no caching.
pub const SIGN_IN_SECURITY_HEADERS: &[(&str, &str)] = &[
    ("content-security-policy", SIGN_IN_CSP),
    ("referrer-policy", "no-referrer"),
    ("x-content-type-options", "nosniff"),
    ("cache-control", "no-store"),
    ("cross-origin-opener-policy", "same-origin"),
];

/// Request header fields the host never forwards: the library's own sign-in
/// (`cookie`, `authorization`), the authority and client address (the
/// host's to state), framing the host recomputes, and the connection.
const DROPPED_REQUEST_HEADERS: &[&str] = &[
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

/// Response header fields of the guest's answer the host keeps. Everything
/// else, `set-cookie` above all, is dropped.
const KEPT_RESPONSE_HEADERS: &[&str] = &["content-type", "location"];

/// Checks the path the host offers (`SignInOffer.path`).
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the path is empty, longer than
/// `maxSignInPathBytes`, not origin form, ends in `/`, or carries a query.
pub fn check_sign_in_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > MAX_SIGN_IN_PATH_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in path must be 1 to {MAX_SIGN_IN_PATH_BYTES} bytes"
        )));
    }
    if !is_origin_form(path) || path.ends_with('/') || path.contains('?') {
        return Err(PluginError::invalid_params(
            "sign-in path must be an origin-form path with no query or trailing slash",
        ));
    }
    Ok(())
}

/// True when `target` (path and query in origin form) is the sign-in path
/// itself or lies under it.
///
/// # Arguments
///
/// * `target` - Path and optional query.
/// * `path` - The offered sign-in path.
#[must_use]
pub fn is_under_sign_in_path(target: &str, path: &str) -> bool {
    if path.is_empty() || !is_origin_form(target) {
        return false;
    }
    let Some(rest) = target.strip_prefix(path) else {
        return false;
    };
    let Some(first) = rest.bytes().next() else {
        return true;
    };
    if first != b'/' && first != b'?' {
        return false;
    }
    // A dot segment would let the browser resolve the address out from
    // under the path, as would an encoded one or a backslash (which
    // browsers read as `/` in an `https` URL).
    let path_part = rest.split('?').next().unwrap_or_default();
    !path_part.contains('\\')
        && !path_part
            .split('/')
            .any(|segment| segment == ".." || segment == "." || segment.contains('%'))
}

/// True for an absolute `https://` URL with a host and no credentials,
/// spaces or control characters.
fn is_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if !url.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty() && !authority.contains('@') && !authority.contains('\\')
}

/// True when the guest may send the browser to `url`: the sign-in path or a
/// path under it, or an absolute `https://` URL (the provider's own page).
///
/// # Arguments
///
/// * `url` - The `loginStart` URL or a `location` header.
/// * `path` - The offered sign-in path.
#[must_use]
pub fn sign_in_url_ok(url: &str, path: &str) -> bool {
    is_under_sign_in_path(url, path) || is_https_url(url)
}

/// Picks the browser request header fields the guest may see.
///
/// Drops credentials, the authority, forwarding and connection fields,
/// names that are not HTTP tokens and values that are not visible ASCII;
/// stops at `maxSignInHeaders` fields or `maxSignInHeaderBytes`.
///
/// # Arguments
///
/// * `headers` - The browser's fields, in order, as name and raw value.
///
/// # Returns
///
/// The fields to forward, names lowercase.
pub fn forwarded_request_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> Vec<OriginHeader> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for (name, value) in headers {
        if out.len() >= MAX_SIGN_IN_HEADERS as usize {
            break;
        }
        let name = name.to_ascii_lowercase();
        if !is_token(&name)
            || named(&name, DROPPED_REQUEST_HEADERS)
            || name.starts_with("x-forwarded-")
        {
            continue;
        }
        let Ok(value) = std::str::from_utf8(value) else {
            continue;
        };
        if !is_field_value(value) {
            continue;
        }
        let next = total.saturating_add(name.len()).saturating_add(value.len());
        if next > MAX_SIGN_IN_HEADER_BYTES as usize {
            break;
        }
        total = next;
        out.push(OriginHeader {
            name,
            value: value.to_owned(),
        });
    }
    out
}

/// What a request for a sign-in's page needs before its answer is shown.
///
/// A sign-in connects a store account to the person who started it, so only
/// that person may be led through its pages. [`sign_in_visit`] settles what
/// the request itself says; whether it comes from the person's own session is
/// the host's to look up, and [`SignInVisit::settle`] takes that answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInVisit {
    /// The browser carries the page cookie, or asks for a part of a page (a
    /// script, an image, a fetch), which is never shown as a page.
    Open,
    /// Only the person who started the sign-in may see the answer.
    StarterOnly,
    /// A form from a page with an opaque origin, as a sign-in's own pages
    /// have. It carries no cookie whoever sent it, so it reaches the store,
    /// but its answer waits for a request that carries the cookie.
    StarterOrFetchAgain,
}

/// What the host does with a request for a sign-in's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInAdmission {
    /// Answer it.
    Answer,
    /// Answer it and give the browser the page cookie.
    AnswerWithCookie,
    /// Send it to the store, but keep a page it answers with until the
    /// browser fetches it with the page cookie ([`opens_kept_answer`]).
    FetchAgain,
    /// Refuse it before the store sees it.
    Refuse,
}

impl SignInVisit {
    /// The admission, once the host knows whether the request comes from the
    /// person who started the sign-in.
    ///
    /// # Arguments
    ///
    /// * `starter` - Whether the browser is signed in to the library as that
    ///   person. Not read for [`SignInVisit::Open`].
    #[must_use]
    pub fn settle(self, starter: bool) -> SignInAdmission {
        match (self, starter) {
            (Self::Open, _) => SignInAdmission::Answer,
            (Self::StarterOnly | Self::StarterOrFetchAgain, true) => {
                SignInAdmission::AnswerWithCookie
            }
            (Self::StarterOnly, false) => SignInAdmission::Refuse,
            (Self::StarterOrFetchAgain, false) => SignInAdmission::FetchAgain,
        }
    }
}

/// The first field called `name`, when its value is visible ASCII.
fn field<'a>(headers: &[(&str, &'a [u8])], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
        .filter(|value| is_field_value(value))
}

/// Whether a request carries the page cookie of one sign-in.
///
/// # Arguments
///
/// * `headers` - The browser's fields, in order, as name and raw value.
/// * `cookie` - The cookie's name.
/// * `proof` - The value that sign-in gave out; an empty one is never
///   carried.
#[must_use]
pub fn carries_page_cookie(headers: &[(&str, &[u8])], cookie: &str, proof: &str) -> bool {
    // Hashed first, so the comparison's time tells nothing of the value.
    let wanted = Sha256::digest(proof);
    !proof.is_empty()
        && headers
            .iter()
            .filter(|(field, _)| field.eq_ignore_ascii_case("cookie"))
            .filter_map(|(_, value)| std::str::from_utf8(value).ok())
            .filter(|value| is_field_value(value))
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .any(|(name, value)| name == cookie && Sha256::digest(value) == wanted)
}

/// Whether the answer to a request may be shown as a page, going by the
/// fields browsers set themselves.
///
/// Browsers send `Sec-Fetch-Mode` to `https` and localhost addresses only; on
/// another one, a visit is told from the parts a page loads by its `Accept`.
/// A request that says neither counts as a visit.
fn shows_a_page(headers: &[(&str, &[u8])]) -> bool {
    match field(headers, "sec-fetch-mode") {
        Some("cors" | "no-cors" | "same-origin") => matches!(
            field(headers, "sec-fetch-dest"),
            Some("document" | "embed" | "fencedframe" | "frame" | "iframe" | "object")
        ),
        Some(_) => true,
        None => field(headers, "accept")
            .is_none_or(|accept| accept.to_ascii_lowercase().contains("text/html")),
    }
}

/// Decides what a browser's request for a sign-in's page needs.
///
/// A form another site posts here names that site in `Origin`, so a store
/// can't return to somebody else's browser with a `POST`: only `null`, the
/// opaque origin of the sandboxed pages, is let through to the store.
///
/// # Arguments
///
/// * `method` - The request's method.
/// * `headers` - The browser's fields, in order, as name and raw value.
/// * `cookie` - The page cookie's name.
/// * `proof` - The page cookie's value for this sign-in.
#[must_use]
pub fn sign_in_visit(
    method: &str,
    headers: &[(&str, &[u8])],
    cookie: &str,
    proof: &str,
) -> SignInVisit {
    if !shows_a_page(headers) || carries_page_cookie(headers, cookie, proof) {
        SignInVisit::Open
    } else if !matches!(method, "GET" | "HEAD") && field(headers, "origin") == Some("null") {
        SignInVisit::StarterOrFetchAgain
    } else {
        SignInVisit::StarterOnly
    }
}

/// Whether a request opens an answer that was kept for it
/// ([`SignInAdmission::FetchAgain`]): a `GET` of the very target the form was
/// posted to, with the sign-in's page cookie.
///
/// # Arguments
///
/// * `method` - The request's method.
/// * `target` - The request's target.
/// * `kept_for` - The target the kept answer belongs to.
/// * `headers` - The browser's fields, in order, as name and raw value.
/// * `cookie` - The page cookie's name.
/// * `proof` - The page cookie's value for this sign-in.
#[must_use]
pub fn opens_kept_answer(
    method: &str,
    target: &str,
    kept_for: &str,
    headers: &[(&str, &[u8])],
    cookie: &str,
    proof: &str,
) -> bool {
    method == "GET" && target == kept_for && carries_page_cookie(headers, cookie, proof)
}

/// Checks a browser request target before the host forwards it.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when it is longer than
/// `maxSignInTargetBytes` or not under the sign-in path.
pub fn check_sign_in_target(target: &str, path: &str) -> Result<()> {
    if target.len() > MAX_SIGN_IN_TARGET_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in request target exceeds {MAX_SIGN_IN_TARGET_BYTES} bytes"
        )));
    }
    if !is_under_sign_in_path(target, path) {
        return Err(PluginError::invalid_params(
            "sign-in request target is not under the sign-in path",
        ));
    }
    Ok(())
}

/// The part of a guest's [`SignInResponse`] the host serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedSignIn {
    /// HTTP status code, 200 to 599.
    pub status: u16,
    /// The kept fields (`content-type`, `location`), names lowercase; the
    /// host adds [`SIGN_IN_SECURITY_HEADERS`] after them.
    pub headers: Vec<OriginHeader>,
    /// The body, at most `maxSignInResponseBodyBytes`.
    pub body: Vec<u8>,
    /// Whether the browser's part is over; the host then serves its own
    /// finish page rather than `headers` and `body`.
    pub finished: bool,
}

/// Checks a guest's answer to one sign-in request and keeps what the host
/// serves.
///
/// # Arguments
///
/// * `response` - The guest's answer.
/// * `path` - The offered sign-in path.
///
/// # Returns
///
/// The status, the kept headers, the body and whether the sign-in is over.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the status is outside 200 to 599,
/// the body is longer than `maxSignInResponseBodyBytes`, the headers break
/// the count, size or syntax rules, or a `location` leads anywhere but
/// under the sign-in path or to an `https://` URL. Values are never echoed.
pub fn check_sign_in_response(response: SignInResponse, path: &str) -> Result<ServedSignIn> {
    if !(200..=599).contains(&response.status) {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer status {} is outside 200 to 599",
            response.status
        )));
    }
    if response.body.len() > MAX_SIGN_IN_RESPONSE_BODY_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer body exceeds {MAX_SIGN_IN_RESPONSE_BODY_BYTES} bytes"
        )));
    }
    if response.headers.len() > MAX_SIGN_IN_HEADERS as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer headers exceed {MAX_SIGN_IN_HEADERS}"
        )));
    }
    let mut total = 0usize;
    let mut kept = Vec::new();
    for header in response.headers {
        total = total
            .saturating_add(header.name.len())
            .saturating_add(header.value.len());
        if total > MAX_SIGN_IN_HEADER_BYTES as usize {
            return Err(PluginError::invalid_params(format!(
                "sign-in answer headers exceed {MAX_SIGN_IN_HEADER_BYTES} bytes"
            )));
        }
        if !is_token(&header.name) || !is_field_value(&header.value) {
            return Err(PluginError::invalid_params(
                "a sign-in answer header is not a valid field",
            ));
        }
        let name = header.name.to_ascii_lowercase();
        if !named(&name, KEPT_RESPONSE_HEADERS) {
            continue;
        }
        if kept.iter().any(|h: &OriginHeader| h.name == name) {
            return Err(PluginError::invalid_params(format!(
                "sign-in answer repeats `{name}`"
            )));
        }
        if name == "location" && !sign_in_url_ok(&header.value, path) {
            return Err(PluginError::invalid_params(
                "sign-in answer redirects outside the sign-in path",
            ));
        }
        kept.push(OriginHeader {
            name,
            value: header.value,
        });
    }
    Ok(ServedSignIn {
        status: response.status,
        headers: kept,
        body: response.body,
        finished: response.finished,
    })
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
mod tests {
    use super::*;

    const PATH: &str = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";

    fn header(name: &str, value: &str) -> OriginHeader {
        OriginHeader {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn paths_must_be_plain_origin_form() {
        check_sign_in_path(PATH).expect("ok");
        for bad in ["", "x", "/a/", "/a?b", "//evil", "/a b"] {
            check_sign_in_path(bad).expect_err(bad);
        }
        check_sign_in_path(&format!("/{}", "a".repeat(400))).expect_err("long");
    }

    #[test]
    fn targets_stay_under_the_path() {
        assert!(is_under_sign_in_path(PATH, PATH));
        assert!(is_under_sign_in_path(&format!("{PATH}/"), PATH));
        assert!(is_under_sign_in_path(
            &format!("{PATH}/ap/signin?x=1"),
            PATH
        ));
        assert!(is_under_sign_in_path(&format!("{PATH}?x=/../"), PATH));
        assert!(!is_under_sign_in_path(&format!("{PATH}x"), PATH));
        assert!(!is_under_sign_in_path(
            &format!("{PATH}/../../status"),
            PATH
        ));
        assert!(!is_under_sign_in_path(&format!("{PATH}/%2e%2e/x"), PATH));
        assert!(!is_under_sign_in_path(
            &format!("{PATH}/..\\..\\status"),
            PATH
        ));
        assert!(!is_under_sign_in_path("/api/status", PATH));
        assert!(!is_under_sign_in_path(PATH, ""));
        check_sign_in_target(&format!("{PATH}/{}", "a".repeat(9000)), PATH).expect_err("long");
    }

    #[test]
    fn urls_are_the_path_or_https() {
        assert!(sign_in_url_ok(&format!("{PATH}/"), PATH));
        assert!(sign_in_url_ok("https://www.amazon.com/ap/signin?x=1", PATH));
        for bad in [
            "http://www.amazon.com/",
            "https://",
            "https://user@evil.example/",
            "https://a b/",
            "javascript:alert(1)",
            "//evil.example/",
            "/api/status",
        ] {
            assert!(!sign_in_url_ok(bad, PATH), "{bad}");
        }
    }

    #[test]
    fn request_headers_lose_credentials_and_forwarding() {
        let raw: Vec<(&str, &[u8])> = vec![
            ("Cookie", b"bookclerk_session=secret"),
            ("Authorization", b"Bearer t"),
            ("Host", b"books.example.com"),
            ("X-Forwarded-For", b"1.2.3.4"),
            ("Origin", b"null"),
            ("Accept", b"text/html"),
            ("User-Agent", b"Mozilla/5.0"),
            ("X-Bad", b"\xff"),
            ("Bad Name", b"x"),
        ];
        let kept = forwarded_request_headers(raw);
        let names: Vec<&str> = kept.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["accept", "user-agent"]);
    }

    #[test]
    fn responses_keep_only_safe_fields() {
        let served = check_sign_in_response(
            SignInResponse {
                status: 302,
                headers: vec![
                    header("Set-Cookie", "a=b"),
                    header("Content-Type", "text/html"),
                    header("Location", &format!("{PATH}/next")),
                    header("Content-Security-Policy", "default-src *"),
                ],
                body: b"<p>hi</p>".to_vec(),
                finished: true,
            },
            PATH,
        )
        .expect("served");
        assert!(served.finished);
        assert_eq!(
            served.headers,
            vec![
                header("content-type", "text/html"),
                header("location", &format!("{PATH}/next")),
            ]
        );
    }

    #[test]
    fn responses_refuse_escapes_and_oversize() {
        let answer = |status: u16, headers: Vec<OriginHeader>, body: usize| SignInResponse {
            status,
            headers,
            body: vec![b'x'; body],
            finished: false,
        };
        check_sign_in_response(answer(101, vec![], 0), PATH).expect_err("101");
        check_sign_in_response(answer(600, vec![], 0), PATH).expect_err("600");
        check_sign_in_response(
            answer(302, vec![header("location", "/api/auth/logout")], 0),
            PATH,
        )
        .expect_err("escape");
        check_sign_in_response(
            answer(
                200,
                vec![header("content-type", "a"), header("content-type", "b")],
                0,
            ),
            PATH,
        )
        .expect_err("repeat");
        check_sign_in_response(
            answer(200, vec![], MAX_SIGN_IN_RESPONSE_BODY_BYTES as usize + 1),
            PATH,
        )
        .expect_err("body");
        check_sign_in_response(answer(200, vec![header("x", "a\nb")], 0), PATH).expect_err("value");
    }
}
