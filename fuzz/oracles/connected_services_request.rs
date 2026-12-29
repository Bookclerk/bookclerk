//! Shared oracle for the `connected_services_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron's browser sends the connected
//! services routes: a one-time link address's token
//! (`POST /api/me/connected-services/pending` and `/confirm`,
//! [`parse_patron_link_body`]), which decides whether an outside account is
//! linked to the patron, the link to end
//! (`POST /api/me/connected-services/remove`,
//! [`parse_patron_link_removal`]), and the plugin to make a link code for
//! (`POST /api/me/connected-services/code`, and an Administrator's
//! `POST /api/plugins/link-codes`; [`parse_link_code_request`]). An input's first byte picks the body:
//!
//! - `t`: the rest is a token body. Accepted exactly when it is one JSON
//!   object with no key written twice whose only key is `token`, a string of
//!   exactly 43 base64url characters. The token read is the one sent, and
//!   its `Debug` text does not show it.
//! - `r`: the rest is a removal body. Accepted exactly when it is one JSON
//!   object with no key written twice whose only keys are `plugin_key`, any
//!   string, and `external_id`, a string of 1 to 256 bytes without control
//!   characters. Both are kept as sent.
//! - `c`: the rest is a code body. Accepted exactly when it is one JSON
//!   object with no key written twice whose only key is `plugin_key`, any
//!   string, which is kept as sent.
//!
//! The bodies are checked against this file's own reading of the bytes as an
//! untyped JSON value. Any other first byte is not checked. That an accepted
//! token opens nothing once it was used, replaced or has expired is a rule
//! of the database statements, which the library's store tests check under
//! every database profile.

use bookclerk_library::{
    parse_link_code_request, parse_patron_link_body, parse_patron_link_removal,
};
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::{Map, Value};

/// Largest input worth checking; a real body is under 1 KiB.
const MAX_INPUT_BYTES: usize = 4096;

/// Longest outside account id the routes document, in bytes.
const DOCUMENTED_EXTERNAL_ID_BYTES: usize = 256;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body.
///
/// # Returns
///
/// True when the parser accepted the body.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    match data.split_first() {
        Some((b't', body)) => check_token(body),
        Some((b'r', body)) => check_removal(body),
        Some((b'c', body)) => check_code(body),
        _ => false,
    }
}

/// Checks one token body.
fn check_token(body: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(body);
    let got = parse_patron_link_body(body);
    let want = object_of(body, &["token"])
        .and_then(|fields| Some(fields.get("token")?.as_str()?.to_owned()))
        .filter(|token| {
            token.chars().count() == 43
                && token
                    .chars()
                    .all(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_'))
        });
    assert_eq!(
        got.as_ref().map(|token| token.expose()),
        want.as_deref(),
        "{shown:?}"
    );
    if let (Some(token), Some(want)) = (&got, &want) {
        assert!(!format!("{token:?}").contains(want.as_str()), "{shown:?}");
    }
    want.is_some()
}

/// Checks one removal body.
fn check_removal(body: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(body);
    let got = parse_patron_link_removal(body);
    let want = object_of(body, &["plugin_key", "external_id"]).and_then(|fields| {
        let plugin_key = fields.get("plugin_key")?.as_str()?;
        let external_id = fields.get("external_id")?.as_str()?;
        let known = (1..=DOCUMENTED_EXTERNAL_ID_BYTES).contains(&external_id.len())
            && !external_id
                .chars()
                .any(|c| matches!(c, '\0'..='\x1f' | '\x7f'..='\u{9f}'));
        known.then(|| (plugin_key.to_owned(), external_id.to_owned()))
    });
    assert_eq!(got, want, "{shown:?}");
    want.is_some()
}

/// Checks one code body.
fn check_code(body: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(body);
    let got = parse_link_code_request(body);
    let want = object_of(body, &["plugin_key"])
        .and_then(|fields| Some(fields.get("plugin_key")?.as_str()?.to_owned()));
    assert_eq!(got, want, "{shown:?}");
    want.is_some()
}

/// The fields of a body that is one JSON object with no repeated keys and
/// no keys outside `allowed`; `None` otherwise.
fn object_of(body: &[u8], allowed: &[&str]) -> Option<Map<String, Value>> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return None;
    };
    if has_repeated_top_level_key(body) || fields.keys().any(|k| !allowed.contains(&k.as_str())) {
        return None;
    }
    Some(fields)
}

/// Whether the JSON object in `data` writes a key twice, also when one of
/// them is written with escapes.
fn has_repeated_top_level_key(data: &[u8]) -> bool {
    /// Reads the keys of an object, in order.
    struct Keys;

    impl<'de> Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            while let Some(key) = map.next_key::<String>()? {
                map.next_value::<IgnoredAny>()?;
                keys.push(key);
            }
            Ok(keys)
        }
    }

    serde_json::Deserializer::from_slice(data)
        .deserialize_map(Keys)
        .is_ok_and(|mut keys| {
            let written = keys.len();
            keys.sort();
            keys.dedup();
            keys.len() < written
        })
}
