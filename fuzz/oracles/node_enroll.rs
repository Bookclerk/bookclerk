//! Shared oracle for the `node_enroll` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a library and a joining install send each other
//! before either knows the other. The first byte picks the input and the
//! rest is the text:
//!
//! - `t`: an invite token or link somebody pasted ([`parse_invite_token`]).
//! - `i`: the body of `POST /api/node/v1/enroll` ([`parse_invite_enroll`]).
//! - `o`: the body of `POST /api/node/v1/enroll/oauth`
//!   ([`parse_oauth_enroll`]).
//! - `l`: the library's `GET /api/node/v1/info` ([`OwnerInfo`]).
//! - anything else: the library's answer to a sign-in join
//!   ([`OAuthEnrollAnswer`]), signed for one fixed library and node.
//!
//! The invariants, each checked against a reading of the text of its own:
//!
//! - a token is accepted exactly when its parts are the version tag, a link
//!   id, a secret, a library key and at most one certificate pin, and
//!   writing it again gives the same text;
//! - a request body is accepted exactly when it is one object in which no
//!   key is written twice at any depth, with only its own keys, each of its
//!   own type;
//! - an accepted library key is the 43 characters the text holds;
//! - an answer verifies only with the signature the library itself makes
//!   for exactly what the answer says;
//! - no `Debug` text shows a secret, a code or a verifier.

use bookclerk_node_proto::{
    parse_invite_enroll, parse_invite_token, parse_oauth_enroll, sign_enroll_answer,
    ConnectionType, EnrollAnswerContext, LibraryKey, OAuthEnrollAnswer, OwnerInfo,
    MAX_INVITE_TOKEN_BYTES,
};
use serde_json::{Map, Value};

use crate::plain_object::plain_object;

/// Seed of the library that signs the answers.
const LIBRARY_SEED: [u8; 32] = [7; 32];

/// The signing key the library recorded for the node.
const SIGN_KEY: [u8; 32] = [3; 32];

/// The box key the library recorded for the node.
const BOX_KEY: [u8; 32] = [4; 32];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The byte that picks the input, then its text.
///
/// # Returns
///
/// True when the text was accepted (for an answer: when its signature
/// verified too).
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Some((pick, text)) = data.split_first() else {
        return false;
    };
    match pick {
        b't' => std::str::from_utf8(text).is_ok_and(token),
        b'i' => invite_request(text),
        b'o' => oauth_request(text),
        b'l' => info(text),
        _ => answer(text),
    }
}

/// Checks an invite token.
fn token(raw: &str) -> bool {
    let trimmed = raw.trim();
    let written = trimmed.rfind('#').map_or(trimmed, |at| &trimmed[at + 1..]);
    let parts: Vec<&str> = written.split('.').collect();
    let url_safe = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    };
    let expected = written.len() <= MAX_INVITE_TOKEN_BYTES
        && (parts.len() == 4 || parts.len() == 5)
        && parts[0] == "bcn1"
        && parts[1].len() == 32
        && parts[1].chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        && url_safe(parts[2])
        && LibraryKey::parse(parts[3]).is_ok()
        && parts.get(4).is_none_or(|pin| url_safe(pin));
    let got = parse_invite_token(raw);
    assert_eq!(got.is_some(), expected, "{raw:?}: {got:?}");
    let Some(got) = got else {
        return false;
    };
    assert_eq!(got.to_text().as_str(), written);
    assert_eq!(got.link_id, parts[1]);
    assert_eq!(got.secret.as_str(), parts[2]);
    library_key_is(&got.library_key, parts[3]);
    assert_eq!(got.spki_pin.as_deref(), parts.get(4).copied());
    assert_eq!(
        format!("{got:?}"),
        format!(
            "InviteToken {{ link_id: {:?}, library_key: LibraryKey({}), spki_pin: {:?}, .. }}",
            parts[1], parts[3], got.spki_pin
        )
    );
    true
}

/// Checks the body that redeems an invite.
fn invite_request(body: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(body);
    let expected = plain_object(body).and_then(|fields| {
        only(
            &fields,
            &["link_id", "sig", "sign_pk", "box_pk", "software_version"],
        )?;
        Some([
            required(&fields, "link_id")?,
            required(&fields, "sig")?,
            required(&fields, "sign_pk")?,
            required(&fields, "box_pk")?,
            optional(&fields, "software_version")?,
        ])
    });
    let got = parse_invite_enroll(body);
    assert_eq!(got.is_ok(), expected.is_some(), "{shown}: {got:?}");
    let (Ok(got), Some(expected)) = (got, expected) else {
        return false;
    };
    let got = [
        got.link_id,
        got.sig,
        got.sign_pk,
        got.box_pk,
        got.software_version,
    ];
    assert_eq!(got, expected, "{shown}");
    true
}

/// Checks the body that redeems a sign-in.
fn oauth_request(body: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(body);
    let expected = plain_object(body).and_then(|fields| {
        only(
            &fields,
            &[
                "code",
                "code_verifier",
                "redirect_uri",
                "sign_pk",
                "box_pk",
                "branch_name",
                "software_version",
                "connection",
            ],
        )?;
        let text = [
            required(&fields, "code")?,
            required(&fields, "code_verifier")?,
            required(&fields, "redirect_uri")?,
            required(&fields, "sign_pk")?,
            required(&fields, "box_pk")?,
            optional(&fields, "branch_name")?,
            optional(&fields, "software_version")?,
        ];
        Some((text, connection(fields.get("connection"))?))
    });
    let got = parse_oauth_enroll(body);
    assert_eq!(got.is_ok(), expected.is_some(), "{shown}: {got:?}");
    let (Ok(got), Some((text, connection))) = (got, expected) else {
        return false;
    };
    assert_eq!(
        format!("{got:?}"),
        format!(
            "OAuthEnrollRequest {{ redirect_uri: {:?}, branch_name: {:?}, connection: {:?}, .. }}",
            got.redirect_uri, got.branch_name, got.connection
        )
    );
    assert_eq!(got.connection, connection, "{shown}");
    let got = [
        got.code,
        got.code_verifier,
        got.redirect_uri,
        got.sign_pk,
        got.box_pk,
        got.branch_name,
        got.software_version,
    ];
    assert_eq!(got, text, "{shown}");
    true
}

/// Checks what a library says about itself.
fn info(body: &[u8]) -> bool {
    let Ok(got) = serde_json::from_slice::<OwnerInfo>(body) else {
        return false;
    };
    // An array of the fields in order reads too; its text is not looked at.
    if let Ok(Value::Object(fields)) = serde_json::from_slice(body) {
        let written = fields.get("library_key").and_then(Value::as_str);
        assert!(written.is_some(), "the key is text");
        library_key_is(&got.library_key, written.unwrap_or_default());
        let library_id = fields.get("library_id").and_then(Value::as_str);
        assert_eq!(Some(got.library_id.as_str()), library_id);
    }
    let again = serde_json::to_vec(&got)
        .ok()
        .and_then(|text| serde_json::from_slice::<OwnerInfo>(&text).ok());
    assert_eq!(again, Some(got));
    true
}

/// Checks a library's answer to a sign-in join.
fn answer(body: &[u8]) -> bool {
    let Ok(got) = serde_json::from_slice::<OAuthEnrollAnswer>(body) else {
        return false;
    };
    let ctx = EnrollAnswerContext {
        library_id: &got.library_id,
        node_id: &got.node_id,
        sign_public_key: &SIGN_KEY,
        box_public_key: &BOX_KEY,
        connection: got.connection,
        bootstrap: got.bootstrap.as_deref(),
        accounts: got.accounts.as_deref(),
    };
    let library = LibraryKey::of_seed(&LIBRARY_SEED);
    let verified = library.verify_enroll_answer(&ctx, &got.sig).is_ok();
    // Ed25519 signatures are deterministic, so nobody without the seed has
    // another one that verifies.
    assert_eq!(verified, got.sig == sign_enroll_answer(&LIBRARY_SEED, &ctx));
    if verified {
        let swapped = EnrollAnswerContext {
            box_public_key: &SIGN_KEY,
            ..ctx
        };
        assert!(library.verify_enroll_answer(&swapped, &got.sig).is_err());
    }
    verified
}

/// Asserts that `key` is the one `written` spells: 43 base64url characters.
fn library_key_is(key: &LibraryKey, written: &str) {
    assert_eq!(written.len(), 43, "{written}");
    assert_eq!(key.to_string(), written);
}

/// `None` when `fields` holds a key that is not in `known`.
fn only(fields: &Map<String, Value>, known: &[&str]) -> Option<()> {
    fields
        .keys()
        .all(|key| known.contains(&key.as_str()))
        .then_some(())
}

/// The text of a field that must be there.
fn required(fields: &Map<String, Value>, key: &str) -> Option<String> {
    Some(fields.get(key)?.as_str()?.to_owned())
}

/// The text of a field that may be missing, but not `null`.
fn optional(fields: &Map<String, Value>, key: &str) -> Option<String> {
    match fields.get(key) {
        None => Some(String::new()),
        Some(value) => Some(value.as_str()?.to_owned()),
    }
}

/// The connection type `value` names; a branch when it is missing. The JSON
/// reader also takes the enum as an object of its name and `null`.
fn connection(value: Option<&Value>) -> Option<ConnectionType> {
    let name = match value {
        None => return Some(ConnectionType::Branch),
        Some(Value::String(name)) => name,
        Some(Value::Object(tagged)) if tagged.len() == 1 => {
            let (name, value) = tagged.iter().next()?;
            value.is_null().then_some(name)?
        }
        Some(_) => return None,
    };
    match name.as_str() {
        "branch" => Some(ConnectionType::Branch),
        "shared_branch" => Some(ConnectionType::SharedBranch),
        _ => None,
    }
}
