//! Bodies a signed-in patron sends a branch's patron link routes:
//! `POST /api/me/linked-libraries/start`, `/callback` and `/unlink`
//! (`docs/adr/person-state.md`).
//!
//! The callback body carries what the library put on the browser's
//! address, so none of it is trusted. Each body is read here, sans IO,
//! by the route and by the `patron_link_request` fuzz target alike.

use serde::Deserialize;

use crate::is_library_id;

/// Largest patron link body a branch reads.
pub const MAX_PATRON_LINK_BODY_BYTES: usize = 4 * 1024;

/// A `POST /api/me/linked-libraries/start` or `/unlink` body, as sent.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryBody {
    /// The library the patron names.
    library_id: String,
}

/// A `POST /api/me/linked-libraries/callback` body: what the library sent
/// back on the browser's address.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatronLinkCallback {
    /// The code the library issued; empty when it sent none.
    #[serde(default)]
    pub code: String,
    /// The `state` the browser came back with; empty when it had none.
    #[serde(default)]
    pub state: String,
    /// The library's `error` (such as `access_denied`), when it sent one.
    #[serde(default)]
    pub error: Option<String>,
}

/// True when `body` starts, after JSON whitespace, with `{`: a derived
/// struct also reads from a JSON array, and these bodies are objects.
fn is_object(body: &[u8]) -> bool {
    body.iter()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        == Some(&b'{')
}

/// Reads a `POST /api/me/linked-libraries/start` or `/unlink` body.
///
/// # Arguments
///
/// * `body` - The request body bytes.
///
/// # Returns
///
/// The trimmed library id when the body is at most
/// [`MAX_PATRON_LINK_BODY_BYTES`], one JSON object whose only key is
/// `library_id`, written once, and that id is a library id
/// ([`is_library_id`]) once trimmed; otherwise `None`.
#[must_use]
pub fn parse_patron_link_library(body: &[u8]) -> Option<String> {
    if body.len() > MAX_PATRON_LINK_BODY_BYTES || !is_object(body) {
        return None;
    }
    let body: LibraryBody = serde_json::from_slice(body).ok()?;
    let id = body.library_id.trim();
    is_library_id(id).then(|| id.to_owned())
}

/// Reads a `POST /api/me/linked-libraries/callback` body.
///
/// # Arguments
///
/// * `body` - The request body bytes.
///
/// # Returns
///
/// The callback when the body is at most [`MAX_PATRON_LINK_BODY_BYTES`]
/// and one JSON object with no keys besides `code` and `state` (strings)
/// and `error` (a string or `null`), each written once; otherwise
/// `None`. The values are kept as sent: the route decides what a blank
/// code or an unknown `state` means.
#[must_use]
pub fn parse_patron_link_callback(body: &[u8]) -> Option<PatronLinkCallback> {
    if body.len() > MAX_PATRON_LINK_BODY_BYTES || !is_object(body) {
        return None;
    }
    serde_json::from_slice(body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_body_names_one_library() {
        assert_eq!(
            parse_patron_link_library(br#" {"library_id":" lib-1 "}"#).as_deref(),
            Some("lib-1")
        );
        for refused in [
            &b""[..],
            b"[\"lib-1\"]",
            b"{}",
            br#"{"library_id":""}"#,
            br#"{"library_id":"   "}"#,
            br#"{"library_id":"a b"}"#,
            br#"{"library_id":1}"#,
            br#"{"library_id":"a","library_id":"b"}"#,
            br#"{"library_id":"a","x":1}"#,
        ] {
            assert_eq!(
                parse_patron_link_library(refused),
                None,
                "{}",
                String::from_utf8_lossy(refused)
            );
        }
        let long = format!(
            r#"{{"library_id":"a"{}}}"#,
            " ".repeat(MAX_PATRON_LINK_BODY_BYTES)
        );
        assert_eq!(parse_patron_link_library(long.as_bytes()), None);
    }

    #[test]
    fn a_callback_body_keeps_what_the_library_sent() {
        assert_eq!(
            parse_patron_link_callback(br#"{"code":"c","state":"s"}"#),
            Some(PatronLinkCallback {
                code: "c".into(),
                state: "s".into(),
                error: None,
            })
        );
        assert_eq!(
            parse_patron_link_callback(br#"{"state":"s","error":"access_denied"}"#),
            Some(PatronLinkCallback {
                code: String::new(),
                state: "s".into(),
                error: Some("access_denied".into()),
            })
        );
        assert_eq!(
            parse_patron_link_callback(b"{}").map(|body| body.error),
            Some(None)
        );
        for refused in [
            &b""[..],
            b"[\"c\",\"s\",null]",
            br#"{"code":null}"#,
            br#"{"code":"a","code":"b"}"#,
            br#"{"code":"a","scope":"x"}"#,
        ] {
            assert_eq!(
                parse_patron_link_callback(refused),
                None,
                "{}",
                String::from_utf8_lossy(refused)
            );
        }
    }
}
