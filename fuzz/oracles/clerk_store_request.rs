//! Shared oracle for the `clerk_store_request` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a clerk sends its library to connect a store
//! account: the body that starts a browser sign-in
//! (`parse_clerk_store_sign_in`) and the one with an email and a password
//! (`parse_clerk_store_password`). Both parsers read every input.
//!
//! The invariant, checked against this file's own reading of the bytes as a
//! list of keys and values: a body parses exactly when it is at most 16 KiB
//! and one object with exactly the request's fields, each written once,
//! where `store` is 1 to 64 bytes of `a-z`, `0-9`, `_`, `-` and `.`, `app` is
//! a boolean, and `email` and `password` are strings of 1 to 1024 bytes.
//! Every field read is the value sent.

use bookclerk_node_proto::{parse_clerk_store_password, parse_clerk_store_sign_in};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking: one byte past the body limit.
pub const MAX_INPUT_BYTES: usize = 16 * 1024 + 1;

/// An object's keys and values, in order, repeated keys kept.
struct Entries(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        /// Builds an [`Entries`].
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = Entries;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }
        de.deserialize_map(List)
    }
}

impl Entries {
    /// The values of `names`, in that order, when those are exactly the
    /// keys written, each once.
    fn exactly<const N: usize>(&self, names: [&str; N]) -> Option<[&Value; N]> {
        let mut values = [&Value::Null; N];
        for (value, name) in values.iter_mut().zip(names) {
            *value = &self.0.iter().find(|(key, _)| key == name)?.1;
        }
        (self.0.len() == N).then_some(values)
    }
}

/// Checks one input against the invariant.
///
/// # Arguments
///
/// * `data` - The request body.
///
/// # Returns
///
/// True when either parser read it.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let entries = (data.len() <= 16 * 1024)
        .then(|| serde_json::from_slice::<Entries>(data).ok())
        .flatten();
    let text = String::from_utf8_lossy(data);

    let sign_in = parse_clerk_store_sign_in(data).map(|request| (request.store, request.app));
    let want = entries.as_ref().and_then(|entries| {
        let [store, app] = entries.exactly(["store", "app"])?;
        Some((store_id(store)?, app.as_bool()?))
    });
    assert_eq!(sign_in, want, "sign-in of {text:?}");

    let password = parse_clerk_store_password(data).map(|request| {
        (
            request.store.clone(),
            request.email.clone(),
            request.password.to_string(),
        )
    });
    let want = entries.as_ref().and_then(|entries| {
        let [store, email, password] = entries.exactly(["store", "email", "password"])?;
        Some((store_id(store)?, credential(email)?, credential(password)?))
    });
    assert_eq!(password, want, "password of {text:?}");
    sign_in.is_some() || password.is_some()
}

/// `value` as a store id.
fn store_id(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    let plain = id
        .chars()
        .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_-.".contains(c));
    (plain && (1..=64).contains(&id.len())).then(|| id.to_owned())
}

/// `value` as an email or a password.
fn credential(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (1..=1024).contains(&text.len()).then(|| text.to_owned())
}
