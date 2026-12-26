//! What a signed-in caller sends to let a branch in: the second factor that
//! confirms it ([`StepUp`]), the body that mints an invite
//! ([`PostNodeInvite`]) and the one that confirms a branch that already
//! joined ([`PostBranchConfirm`]).
//!
//! Each reads one JSON object with no unknown key and no key written twice
//! at any depth, so what one reader of a request sees is what every other
//! reader sees. The routes' JSON extractor and [`parse_node_invite`] /
//! [`parse_branch_confirm`] / [`parse_step_up`], which the
//! `branch_confirm_request` fuzz target and its replay test drive, read the same types.

use std::fmt;

use serde::de::{Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::passkey_assertion::PasskeyAssertion;

/// The fresh proof that confirms a branch. `Debug` prints no code.
#[derive(Clone, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(
    remote = "Self",
    tag = "method",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum StepUp {
    /// A current authenticator code.
    Totp {
        /// Six digits.
        #[schema(example = "492817")]
        code: String,
    },
    /// A user-verified passkey assertion for a challenge from
    /// `POST /api/auth/branch-consent/step-up`.
    Passkey {
        /// The challenge id.
        #[schema(example = "6d2f0c1e-8a4b-4f3d-9e7c-5b1a2c3d4e5f")]
        challenge_id: String,
        /// The browser's `PublicKeyCredential`, read into WebAuthn's own type.
        #[schema(schema_with = credential_schema)]
        credential: PasskeyAssertion,
    },
}

impl fmt::Debug for StepUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Totp { .. } => f.write_str("StepUp::Totp"),
            Self::Passkey { challenge_id, .. } => f
                .debug_struct("StepUp::Passkey")
                .field("challenge_id", challenge_id)
                .finish_non_exhaustive(),
        }
    }
}

impl<'de> Deserialize<'de> for StepUp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // The derived reader, over an object already known to be plain.
        Self::deserialize(strict_object(deserializer)?).map_err(D::Error::custom)
    }
}

/// `POST /api/config/node-invites` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
#[doc(hidden)]
pub struct PostNodeInvite {
    /// User who will own the node. Defaults to the caller; the operator
    /// must name one.
    #[serde(default)]
    #[schema(example = 7)]
    pub user_id: Option<i64>,
    /// Link lifetime in seconds (default 24 h, 5 min to 7 days).
    #[serde(default)]
    #[schema(example = 86400)]
    pub ttl_secs: Option<u64>,
    /// Label shown in listings.
    #[serde(default)]
    #[schema(example = "Study Mac mini")]
    pub label: String,
    /// The fresh second factor an Owner or Administrator confirms with.
    #[serde(default)]
    pub step_up: Option<StepUp>,
}

impl<'de> Deserialize<'de> for PostNodeInvite {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(strict_object(deserializer)?).map_err(D::Error::custom)
    }
}

/// `POST /api/config/branches/confirm` body.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
#[doc(hidden)]
pub struct PostBranchConfirm {
    /// The branch to confirm.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub node_id: String,
    /// The fresh second factor its owner confirms with; not needed by the
    /// operator.
    #[serde(default)]
    pub step_up: Option<StepUp>,
}

impl<'de> Deserialize<'de> for PostBranchConfirm {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(strict_object(deserializer)?).map_err(D::Error::custom)
    }
}

/// Reads the body of `POST /api/config/node-invites` as the route does.
///
/// # Arguments
///
/// * `body` - The request body.
///
/// # Errors
///
/// Returns the reason when `body` is not one JSON object of the known
/// fields, each written once and of its own type.
#[doc(hidden)]
pub fn parse_node_invite(body: &[u8]) -> serde_json::Result<PostNodeInvite> {
    serde_json::from_slice(body)
}

/// Reads the body of `POST /api/config/branches/confirm` as the route does.
///
/// # Arguments
///
/// * `body` - The request body.
///
/// # Errors
///
/// Returns the reason when `body` is not one JSON object naming a branch,
/// with only the known fields, each written once and of its own type.
#[doc(hidden)]
pub fn parse_branch_confirm(body: &[u8]) -> serde_json::Result<PostBranchConfirm> {
    serde_json::from_slice(body)
}

/// Reads one [`StepUp`] as the branch routes do.
///
/// # Arguments
///
/// * `body` - The `step_up` object's JSON.
///
/// # Errors
///
/// Returns the reason when `body` is not one JSON object naming a known
/// `method` with exactly that method's fields, each written once.
pub fn parse_step_up(body: &[u8]) -> serde_json::Result<StepUp> {
    serde_json::from_slice(body)
}

/// Reads one JSON object whose objects, at any depth, write no key twice.
///
/// # Errors
///
/// Returns the deserializer's error for another shape or a repeated key.
pub(crate) fn strict_object<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    match Strict::deserialize(deserializer)?.0 {
        object @ Value::Object(_) => Ok(object),
        _ => Err(D::Error::custom("expected an object")),
    }
}

/// A JSON value in which no object writes a key twice (a plain [`Value`]
/// keeps the last one).
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Self)
    }
}

/// Builds a [`Strict`] value.
struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with no repeated key")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut fields = Map::new();
        while let Some((key, Strict(value))) = map.next_entry::<String, Strict>()? {
            if fields.insert(key, value).is_some() {
                return Err(A::Error::custom("an object writes a key twice"));
            }
        }
        Ok(Value::Object(fields))
    }
}

/// Schema for the `credential` member of a passkey registration or
/// assertion body, [`StepUp::Passkey`] included: the browser's
/// `PublicKeyCredential` serialized to JSON, an attestation after
/// `navigator.credentials.create()` or an assertion after
/// `navigator.credentials.get()`, binary fields base64url-encoded.
#[doc(hidden)]
pub fn credential_schema() -> utoipa::openapi::schema::Schema {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::schema::SchemaType::AnyValue)
        .description(Some(
            "W3C PublicKeyCredential as the browser serializes it: a registration attestation (`response.attestationObject`) or an authentication assertion (`response.authenticatorData`, `signature`, `userHandle`), binary fields base64url-encoded.",
        ))
        .examples([
            serde_json::json!({
                "id": "pQECAyYgASFYIE",
                "rawId": "pQECAyYgASFYIE",
                "type": "public-key",
                "response": {
                    "attestationObject": "o2NmbXRkbm9uZWdhdHRTdG10oGhhdXRoRGF0YViU",
                    "clientDataJSON": "eyJ0eXBlIjoid2ViYXV0aG4uY3JlYXRlIiwiY2hhbGxlbmdlIjoiazl1MlhvM2NaMVFwN21UNHZXOHlBMmJDNWRFNmZHN2hJOGpLOWxNMG5PMSIsIm9yaWdpbiI6Imh0dHBzOi8vYm9va3MuZXhhbXBsZS5jb20ifQ"
                },
                "extensions": {}
            }),
            serde_json::json!({
                "id": "pQECAyYgASFYIE",
                "rawId": "pQECAyYgASFYIE",
                "type": "public-key",
                "response": {
                    "authenticatorData": "SZYN5YgOjGh0NBcPZHZgW4_krrmihjLHmVzzuoMdl2MFAAAAAQ",
                    "clientDataJSON": "eyJ0eXBlIjoid2ViYXV0aG4uZ2V0IiwiY2hhbGxlbmdlIjoiazl1MlhvM2NaMVFwN21UNHZXOHlBMmJDNWRFNmZHN2hJOGpLOWxNMG5PMSIsIm9yaWdpbiI6Imh0dHBzOi8vYm9va3MuZXhhbXBsZS5jb20ifQ",
                    "signature": "MEUCIQDx8n2Y3kP1qT7vW9zA4bC6dE8fG0hJ2kL4mN6oP8qR0wIgS2tU4vW6xY8zA0bC2dE4fG6hJ8kL0mN2oP4qR6sT8uY",
                    "userHandle": "AAAAAAAAAAAAAAAAAAAABw"
                },
                "extensions": {}
            }),
        ])
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_up_is_one_known_method_with_its_own_fields() {
        let totp = parse_step_up(br#"{"method":"totp","code":"492817"}"#).unwrap();
        assert_eq!(
            totp,
            StepUp::Totp {
                code: "492817".into()
            }
        );
        assert_eq!(format!("{totp:?}"), "StepUp::Totp", "never the code");
        let passkey = parse_step_up(
            br#"{"credential":{"id":"pQEC","rawId":"pQEC","type":"public-key","response":{"authenticatorData":"AQ","clientDataJSON":"Ag","signature":"Aw"}},"challenge_id":"c","method":"passkey"}"#,
        );
        assert!(matches!(passkey, Ok(StepUp::Passkey { .. })), "{passkey:?}");
        for refused in [
            r#"{"code":"492817"}"#,
            r#"{"method":"password","code":"492817"}"#,
            r#"{"method":"totp","code":"1","challenge_id":"c"}"#,
            r#"{"method":"totp","method":"passkey","code":"1"}"#,
            r#"{"method":"passkey","challenge_id":"c","credential":{"id":1,"id":2}}"#,
            r#"{"method":"passkey","challenge_id":"c","credential":{"id":"a"}}"#,
            r#"{"method":"passkey","challenge_id":"c","credential":null}"#,
            r#"["totp",{"code":"1"}]"#,
        ] {
            assert!(parse_step_up(refused.as_bytes()).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_invite_reads_its_step_up_and_refuses_a_second_one() {
        let body = br#"{"user_id":7,"label":"Den","step_up":{"method":"totp","code":"1"}}"#;
        let invite = parse_node_invite(body).unwrap();
        assert_eq!(
            (invite.user_id, invite.label.as_str(), invite.ttl_secs),
            (Some(7), "Den", None)
        );
        assert!(matches!(invite.step_up, Some(StepUp::Totp { .. })));
        assert_eq!(parse_node_invite(b"{}").unwrap(), PostNodeInvite::default());
        for refused in [
            r#"{"step_up":null,"step_up":{"method":"totp","code":"1"}}"#,
            r#"{"owner":7}"#,
            r#"[7,86400,"Den",null]"#,
            r#"{"user_id":7} {}"#,
        ] {
            assert!(parse_node_invite(refused.as_bytes()).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_confirmation_names_one_branch() {
        let body = br#"{"node_id":"n1","step_up":{"method":"totp","code":"1"}}"#;
        let confirm = parse_branch_confirm(body).unwrap();
        assert_eq!(confirm.node_id, "n1");
        assert!(matches!(confirm.step_up, Some(StepUp::Totp { .. })));
        for refused in [
            "{}",
            r#"{"node_id":"n1","node_id":"n2"}"#,
            r#"{"node_id":"n1","trusted":true}"#,
            r#"["n1",null]"#,
        ] {
            assert!(
                parse_branch_confirm(refused.as_bytes()).is_err(),
                "{refused}"
            );
        }
    }
}
