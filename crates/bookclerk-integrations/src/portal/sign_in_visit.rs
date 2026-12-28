//! Sans-IO rules for who may open a page of a store sign-in the library
//! serves: the page cookie, the fields that tell a page from its parts, and
//! the answers kept for forms that came without the cookie.
//!
//! They run over plain values so the `sign_in_visit` fuzz target and the
//! replay test drive the code the portal runs.

use bookclerk_library::hash_token;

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

/// `value` as text, when it is visible ASCII.
fn readable(value: &[u8]) -> Option<&str> {
    std::str::from_utf8(value).ok().filter(|text| {
        text.bytes()
            .all(|b| b == b'\t' || (b' '..=b'~').contains(&b))
    })
}

/// The first field called `name`, when its value is visible ASCII.
fn field<'a>(headers: &[(&str, &'a [u8])], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| readable(value))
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
    let wanted = hash_token(proof);
    !proof.is_empty()
        && headers
            .iter()
            .filter(|(field, _)| field.eq_ignore_ascii_case("cookie"))
            .filter_map(|(_, value)| readable(value))
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .any(|(name, value)| name == cookie && hash_token(value) == wanted)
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
