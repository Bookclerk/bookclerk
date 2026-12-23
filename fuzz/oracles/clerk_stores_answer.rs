//! Shared oracle for the `clerk_stores_answer` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is a library's answers to a clerk that connects store
//! accounts, read on the clerk: the list of stores and accounts it shows
//! (`parse_clerk_stores`), and the path it opens in the system browser
//! (`parse_clerk_sign_in_page`). Both parsers read every input.
//!
//! The invariant, checked against this file's own reading of the bytes as a
//! JSON tree that keeps repeated keys: a body parses exactly when it is at
//! most 128 KiB and one object whose known fields are each written once
//! (`label` may be left out) with a value of their kind, and
//!
//! - **stores**: at most 64 stores with distinct ids of 1 to 64 bytes of
//!   `a-z`, `0-9`, `_`, `-` and `.`, and at most 128 accounts; every store
//!   name, account id and label is 1 to 256 bytes with no control
//!   character, and `auth` is `browser` or `password`;
//! - **sign-in page**: `path` is `/api/portal/sign-in/` and 32 lowercase
//!   hexadecimal digits, so joined to the library's origin it stays there.
//!
//! Other keys are ignored. Every field read is the value sent.

use bookclerk_node_proto::{
    parse_clerk_sign_in_page, parse_clerk_stores, ClerkStoreAuth, ClerkStores,
};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// Largest input worth checking: one byte past the answer limit.
pub const MAX_INPUT_BYTES: usize = 128 * 1024 + 1;

/// A JSON value that keeps an object's repeated keys.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// Any number; no field is one.
    Number,
    /// A string.
    Text(String),
    /// An array.
    List(Vec<Json>),
    /// An object's keys and values, in order.
    Object(Vec<(String, Json)>),
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        /// Builds a [`Json`].
        struct Tree;
        impl<'de> Visitor<'de> for Tree {
            type Value = Json;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any value")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
                Ok(Json::Bool(value))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Json, E> {
                Ok(Json::Number)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Json, E> {
                Ok(Json::Number)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Json, E> {
                Ok(Json::Number)
            }
            fn visit_str<E>(self, value: &str) -> Result<Json, E> {
                Ok(Json::Text(value.to_owned()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::List(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Json::Object(entries))
            }
        }
        de.deserialize_any(Tree)
    }
}

impl Json {
    /// The value of `name` in an object that writes it once; `Null` when it
    /// is not written, `None` when it is written twice or this is no object.
    fn field(&self, name: &str) -> Option<&Json> {
        let Json::Object(entries) = self else {
            return None;
        };
        let mut values = entries.iter().filter(|(key, _)| key == name);
        let value = values.next().map_or(&Json::Null, |(_, value)| value);
        values.next().is_none().then_some(value)
    }

    /// The string at `name`.
    fn text(&self, name: &str) -> Option<&str> {
        match self.field(name)? {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The boolean at `name`.
    fn bool(&self, name: &str) -> Option<bool> {
        match self.field(name)? {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The array at `name`.
    fn list(&self, name: &str) -> Option<&[Json]> {
        match self.field(name)? {
            Json::List(items) => Some(items),
            _ => None,
        }
    }
}

/// Checks one input against the invariant.
///
/// # Arguments
///
/// * `data` - The answer body.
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
    let tree = (data.len() <= 128 * 1024)
        .then(|| serde_json::from_slice::<Json>(data).ok())
        .flatten();
    let text = String::from_utf8_lossy(data);

    let stores = parse_clerk_stores(data);
    let want = tree.as_ref().and_then(expected_stores);
    assert_eq!(stores.as_ref().map(rows), want, "stores of {text:?}");

    let page = parse_clerk_sign_in_page(data).map(|page| page.path);
    let want = tree
        .as_ref()
        .and_then(|tree| tree.text("path"))
        .filter(|path| {
            path.len() == 52
                && path.starts_with("/api/portal/sign-in/")
                && path[20..].chars().all(|c| "0123456789abcdef".contains(c))
        });
    assert_eq!(page.as_deref(), want, "page of {text:?}");
    stores.is_some() || page.is_some()
}

/// The stores and accounts as plain rows: whether the person may connect,
/// then id, name, whether the sign-in is in the browser and whether one is
/// open, then store, account, label and whether it is active.
type Rows = (
    bool,
    Vec<(String, String, bool, bool)>,
    Vec<(String, String, Option<String>, bool)>,
);

/// What the parser read, as rows.
fn rows(answer: &ClerkStores) -> Rows {
    let stores = answer.stores.iter().map(|store| {
        let browser = match store.auth {
            ClerkStoreAuth::Browser => true,
            ClerkStoreAuth::Password => false,
        };
        (
            store.id.clone(),
            store.name.clone(),
            browser,
            store.signing_in,
        )
    });
    let accounts = answer.accounts.iter().map(|account| {
        (
            account.store.clone(),
            account.account_id.clone(),
            account.label.clone(),
            account.active,
        )
    });
    (answer.may_connect, stores.collect(), accounts.collect())
}

/// What `tree` should parse as, worked out here.
fn expected_stores(tree: &Json) -> Option<Rows> {
    let shown = |text: &str| {
        ((1..=256).contains(&text.len()) && !text.chars().any(char::is_control))
            .then(|| text.to_owned())
    };
    let id = |text: &str| {
        ((1..=64).contains(&text.len())
            && text
                .chars()
                .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_-.".contains(c)))
        .then(|| text.to_owned())
    };
    let may_connect = tree.bool("may_connect")?;
    let mut stores = Vec::new();
    for store in tree.list("stores")? {
        let browser = match store.text("auth")? {
            "browser" => true,
            "password" => false,
            _ => return None,
        };
        stores.push((
            id(store.text("id")?)?,
            shown(store.text("name")?)?,
            browser,
            store.bool("signing_in")?,
        ));
    }
    let mut accounts = Vec::new();
    for account in tree.list("accounts")? {
        let label = match account.field("label")? {
            Json::Null => None,
            Json::Text(label) => Some(shown(label)?),
            _ => return None,
        };
        accounts.push((
            id(account.text("store")?)?,
            shown(account.text("account_id")?)?,
            label,
            account.bool("active")?,
        ));
    }
    let distinct = stores
        .iter()
        .enumerate()
        .all(|(at, store)| stores[..at].iter().all(|other| other.0 != store.0));
    (stores.len() <= 64 && accounts.len() <= 128 && distinct).then_some((
        may_connect,
        stores,
        accounts,
    ))
}
