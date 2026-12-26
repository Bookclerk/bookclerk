//! Shared oracle for the `sign_in_visit` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one browser request for a page of a store sign-in the host
//! serves, as lines split at `\n`: the method, the target, then header
//! fields as `name:value`. The sign-in's page cookie is [`COOKIE`] with the
//! value [`PROOF`], and an answer is kept for [`KEPT_FOR`]. Each request is
//! settled both as the starter's and as somebody else's.
//!
//! The invariants, each against the restatement below:
//!
//! - deciding never panics;
//! - the page cookie counts exactly when a `cookie` field carries it whole;
//! - somebody else's browser without the cookie is never answered a request
//!   that could be shown as a page: it is refused, or, for a form from an
//!   opaque origin, its answer is withheld;
//! - only the starter's browser is given the cookie, and only when it did
//!   not carry it;
//! - a withheld answer opens for a `GET` of its own target with the cookie
//!   and for nothing else, whoever asks.

use bookclerk_plugin_abi::sign_in::{
    carries_page_cookie, opens_kept_answer, sign_in_visit, SignInAdmission,
};

/// The page cookie's name.
pub const COOKIE: &str = "bookclerk_sign_in_page";

/// The page cookie's value for the sign-in under test.
pub const PROOF: &str = "00112233445566778899aabbccddeeff";

/// The target an answer is kept for.
pub const KEPT_FOR: &str = "/api/portal/sign-in/0123456789abcdef0123456789abcdef/next?step=2";

/// Largest input worth reading.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// A request, as the host reads it: lowercase names, raw values.
struct Asked {
    /// The method.
    method: String,
    /// The request target.
    target: String,
    /// The header fields, in order.
    fields: Vec<(String, Vec<u8>)>,
}

/// Reads the input's lines.
fn read(data: &[u8]) -> Asked {
    let mut lines = data.split(|b| *b == b'\n');
    let mut text = || String::from_utf8_lossy(lines.next().unwrap_or_default()).into_owned();
    let (method, target) = (text(), text());
    let fields = lines
        .map(|line| {
            let mut halves = line.splitn(2, |b| *b == b':');
            let name = halves.next().unwrap_or_default();
            let value = halves.next().unwrap_or_default();
            (String::from_utf8_lossy(name).into_owned(), value.to_vec())
        })
        .collect();
    Asked {
        method,
        target,
        fields,
    }
}

/// Every value of `name`, as text; `None` for one that is not visible ASCII.
fn values(asked: &Asked, name: &str) -> Vec<Option<String>> {
    let mut found = Vec::new();
    for (field, value) in &asked.fields {
        if field.to_ascii_lowercase() == name {
            let visible = value.iter().all(|b| matches!(b, b'\t' | 0x20..=0x7e));
            found.push(visible.then(|| value.iter().map(|b| char::from(*b)).collect()));
        }
    }
    found
}

/// The first value of `name`, when it is readable.
fn first(asked: &Asked, name: &str) -> Option<String> {
    values(asked, name).into_iter().next().flatten()
}

/// Restated: some readable `cookie` field has the pair `COOKIE=PROOF`,
/// blanks around it aside.
fn carries(asked: &Asked) -> bool {
    let pair = format!("{COOKIE}={PROOF}");
    values(asked, "cookie")
        .into_iter()
        .flatten()
        .any(|value| value.split(';').any(|part| part.trim() == pair))
}

/// Restated: whether a browser may show the answer as a page. A browser
/// that says how it fetches is believed; one that doesn't is judged by
/// whether it wants HTML, and wants it when it says nothing.
fn may_be_shown(asked: &Asked) -> bool {
    const FRAMES: [&str; 6] = [
        "document",
        "embed",
        "fencedframe",
        "frame",
        "iframe",
        "object",
    ];
    if let Some(mode) = first(asked, "sec-fetch-mode") {
        let is_part = ["cors", "no-cors", "same-origin"].contains(&mode.as_str());
        let framed = first(asked, "sec-fetch-dest").is_some_and(|d| FRAMES.contains(&d.as_str()));
        return !is_part || framed;
    }
    match first(asked, "accept") {
        Some(accept) => accept
            .as_bytes()
            .windows(9)
            .any(|part| part.eq_ignore_ascii_case(b"text/html")),
        None => true,
    }
}

/// Runs the invariants for one input.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let asked = read(data);
    let fields: Vec<(&str, &[u8])> = asked
        .fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_slice()))
        .collect();
    let carried = carries(&asked);
    assert_eq!(
        carries_page_cookie(&fields, COOKIE, PROOF),
        carried,
        "page cookie"
    );
    assert!(
        !carries_page_cookie(&fields, COOKIE, ""),
        "an empty proof was carried"
    );

    let visit = sign_in_visit(&asked.method, &fields, COOKIE, PROOF);
    let needs_proof = may_be_shown(&asked) && !carried;
    let reads = asked.method == "GET" || asked.method == "HEAD";
    let sandboxed = first(&asked, "origin").as_deref() == Some("null");
    let stranger = if !needs_proof {
        SignInAdmission::Answer
    } else if sandboxed && !reads {
        SignInAdmission::FetchAgain
    } else {
        SignInAdmission::Refuse
    };
    assert_eq!(visit.settle(false), stranger, "somebody else's browser");
    let starter = if needs_proof {
        SignInAdmission::AnswerWithCookie
    } else {
        SignInAdmission::Answer
    };
    assert_eq!(visit.settle(true), starter, "the starter's browser");

    for target in [asked.target.as_str(), KEPT_FOR] {
        let opens = opens_kept_answer(&asked.method, target, KEPT_FOR, &fields, COOKIE, PROOF);
        let expected = carried && asked.method == "GET" && target == KEPT_FOR;
        assert_eq!(opens, expected, "kept answer at {target:?}");
    }
}
