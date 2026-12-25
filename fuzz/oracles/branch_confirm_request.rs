//! Shared oracle for the `branch_confirm_request` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in caller sends to let a branch in. The
//! first byte picks the body and the rest is the JSON:
//!
//! - `i`: the body of `POST /api/config/node-invites` ([`parse_node_invite`]).
//! - `c`: the body of `POST /api/config/branches/confirm`
//!   ([`parse_branch_confirm`]).
//! - anything else: one `step_up` object ([`parse_step_up`]), as those
//!   bodies and the one of `POST /api/auth/branch-consent` carry it.
//!
//! The invariant, checked against an untyped reading of the JSON: a body is
//! accepted exactly when it is one object in which no key is written twice
//! at any depth, with only its own keys, each of its own type. The parsed
//! values are the ones written, and no `Debug` text shows a code or a
//! credential.

use bookclerk_node_proto::{parse_branch_confirm, parse_node_invite, parse_step_up, StepUp};
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The byte that picks the body, then the body.
///
/// # Returns
///
/// True when the parser accepted the body.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Some((pick, body)) = data.split_first() else {
        return false;
    };
    let shown = String::from_utf8_lossy(body);
    let object = plain_object(body);
    if *pick == b'i' {
        let got = parse_node_invite(body);
        let expected = object.as_ref().and_then(invite);
        assert_eq!(got.is_ok(), expected.is_some(), "{shown}: {got:?}");
        let (Ok(got), Some((user_id, ttl_secs, label, step_up))) = (got, expected) else {
            return false;
        };
        assert_eq!(got.user_id, user_id, "{shown}");
        assert_eq!(got.ttl_secs, ttl_secs, "{shown}");
        assert_eq!(got.label, label, "{shown}");
        assert_eq!(got.step_up, step_up, "{shown}");
        return true;
    }
    if *pick == b'c' {
        let got = parse_branch_confirm(body);
        let expected = object.as_ref().and_then(confirm);
        assert_eq!(got.is_ok(), expected.is_some(), "{shown}: {got:?}");
        let (Ok(got), Some((node_id, step_up))) = (got, expected) else {
            return false;
        };
        assert_eq!(got.node_id, node_id, "{shown}");
        assert_eq!(got.step_up, step_up, "{shown}");
        return true;
    }
    let got = parse_step_up(body);
    let expected = object.as_ref().and_then(step_up);
    assert_eq!(got.is_ok(), expected.is_some(), "{shown}: {got:?}");
    let (Ok(got), Some(expected)) = (got, expected) else {
        return false;
    };
    assert_eq!(got, expected, "{shown}");
    let debug = format!("{got:?}");
    match &got {
        StepUp::Totp { .. } => assert_eq!(debug, "StepUp::Totp"),
        StepUp::Passkey { challenge_id, .. } => assert_eq!(
            debug,
            format!("StepUp::Passkey {{ challenge_id: {challenge_id:?}, .. }}")
        ),
    }
    true
}

/// The invite `fields` describe: user, lifetime, label and second factor;
/// `None` when it must be refused.
#[allow(clippy::type_complexity)]
fn invite(
    fields: &Map<String, Value>,
) -> Option<(Option<i64>, Option<u64>, String, Option<StepUp>)> {
    let known = ["user_id", "ttl_secs", "label", "step_up"];
    if fields.keys().any(|key| !known.contains(&key.as_str())) {
        return None;
    }
    let user_id = match fields.get("user_id") {
        None | Some(Value::Null) => None,
        Some(id) => Some(id.as_i64()?),
    };
    let ttl_secs = match fields.get("ttl_secs") {
        None | Some(Value::Null) => None,
        Some(ttl) => Some(ttl.as_u64()?),
    };
    let label = match fields.get("label") {
        None => String::new(),
        Some(label) => label.as_str()?.to_owned(),
    };
    Some((user_id, ttl_secs, label, optional_step_up(fields)?))
}

/// The confirmation `fields` describe: branch and second factor; `None`
/// when it must be refused.
fn confirm(fields: &Map<String, Value>) -> Option<(String, Option<StepUp>)> {
    let known = ["node_id", "step_up"];
    if fields.keys().any(|key| !known.contains(&key.as_str())) {
        return None;
    }
    let node_id = fields.get("node_id")?.as_str()?.to_owned();
    Some((node_id, optional_step_up(fields)?))
}

/// The `step_up` member of `fields`, which may be missing or `null`; the
/// outer `None` when the body must be refused.
#[allow(clippy::option_option)]
fn optional_step_up(fields: &Map<String, Value>) -> Option<Option<StepUp>> {
    match fields.get("step_up") {
        None | Some(Value::Null) => Some(None),
        Some(proof) => Some(Some(step_up(proof.as_object()?)?)),
    }
}

/// The second factor `fields` describe; `None` when it must be refused.
fn step_up(fields: &Map<String, Value>) -> Option<StepUp> {
    let text = |key: &str| Some(fields.get(key)?.as_str()?.to_owned());
    match (fields.get("method")?.as_str()?, fields.len()) {
        ("totp", 2) => Some(StepUp::Totp {
            code: text("code")?,
        }),
        ("passkey", 3) => Some(StepUp::Passkey {
            challenge_id: text("challenge_id")?,
            credential: fields.get("credential")?.clone(),
        }),
        _ => None,
    }
}

/// `body` as one JSON object that writes no key twice at any depth: an
/// untyped [`Value`] keeps one entry of a repeated key, so it then holds
/// fewer keys than the text writes.
fn plain_object(body: &[u8]) -> Option<Map<String, Value>> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let mut written = 0;
    CountKeys(&mut written)
        .deserialize(&mut serde_json::Deserializer::from_slice(body))
        .ok()?;
    if written != kept_keys(&value) {
        return None;
    }
    match value {
        Value::Object(fields) => Some(fields),
        _ => None,
    }
}

/// How many keys the objects of `value` hold, at every depth.
fn kept_keys(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(kept_keys).sum(),
        Value::Object(fields) => fields.values().map(|v| 1 + kept_keys(v)).sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => 0,
    }
}

/// Counts every key a JSON text writes, repeats included.
struct CountKeys<'a>(&'a mut usize);

impl<'de> DeserializeSeed<'de> for CountKeys<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for CountKeys<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any JSON")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(CountKeys(self.0))?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_key::<IgnoredAny>()?.is_some() {
            *self.0 += 1;
            map.next_value_seed(CountKeys(self.0))?;
        }
        Ok(())
    }
}
