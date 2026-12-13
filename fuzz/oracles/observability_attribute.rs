//! Shared oracle for the `observability_attribute` fuzz target and the
//! `bookclerk-plugin-observability-store` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The store's `attribute(attributes, key)` SQL function reads one value
//! out of a JSON object. A query can hand it any text
//! (`attribute('<any text>', 'key')`), so its parser is an operator-input
//! boundary. The input is split at its first NUL byte into the object
//! text and the key (both lossily decoded). The invariants:
//!
//! - [`attribute_value`] agrees with an independent reading of the text
//!   as a `serde_json::Value`: a string value answers itself, a number,
//!   boolean, array or object its JSON spelling, and a missing key, a
//!   `null` or text that is not an object answers nothing.
//! - Run through SQL, as a constant and as a column of a `VALUES` table,
//!   the function answers the same value.
//! - Built from the input's lines as key and value pairs, a serialised
//!   object answers each pair's value, a number and an array as their
//!   JSON text, and nothing for a `null` or a key it does not hold.

use std::collections::BTreeMap;

use bookclerk_plugin_observability_store::functions::attribute_value;
use bookclerk_plugin_observability_store::query::run;
use serde_json::Value;

/// Longest object text or key the SQL round trip is tried with.
const MAX_SQL_TEXT: usize = 4096;

/// What an independent reading of `object` answers for `key`.
fn expected(object: &str, key: &str) -> Option<String> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(object) else {
        return None;
    };
    match map.get(key)? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// `text` as a SQL string literal.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The single value `sql` answers through the store's query path.
///
/// # Panics
///
/// When the query fails or answers anything but one row of one value.
fn answer(runtime: &tokio::runtime::Runtime, sql: &str) -> Option<String> {
    #[allow(clippy::expect_used)] // The invariant under test: the query runs.
    let rows = runtime
        .block_on(run(sql, BTreeMap::new(), 2))
        .expect("an attribute query runs");
    #[allow(clippy::expect_used)] // The invariant under test: the body is JSON.
    let body: Vec<Vec<Value>> = serde_json::from_slice(&rows.rows).expect("rows are JSON");
    match body.as_slice() {
        [row] => match row.as_slice() {
            [Value::String(text)] => Some(text.clone()),
            [Value::Null] => None,
            other => panic!("{sql:?} answered {other:?}"),
        },
        other => panic!("{sql:?} answered {} rows", other.len()),
    }
}

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    let (object, key) = match data.iter().position(|&byte| byte == 0) {
        Some(at) => (&data[..at], &data[at + 1..]),
        None => (data, &[][..]),
    };
    let object = String::from_utf8_lossy(object);
    let key = String::from_utf8_lossy(key);
    let value = attribute_value(&object, &key);
    assert_eq!(value, expected(&object, &key), "{object:?} at {key:?}");

    // The same reading through SQL. A literal cannot carry a NUL, and a
    // backslash would depend on the dialect's escapes.
    let plain = |text: &str| !text.contains(['\0', '\\']) && text.len() <= MAX_SQL_TEXT;
    if plain(&object) && plain(&key) {
        #[allow(clippy::expect_used)] // A current-thread runtime only fails without OS resources.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let (object, key) = (literal(&object), literal(&key));
        let scalar = format!("SELECT attribute({object}, {key}) AS v");
        assert_eq!(answer(&runtime, &scalar), value, "{scalar:?}");
        let column =
            format!("SELECT attribute(o, k) AS v FROM (VALUES ({object}, {key})) AS t(o, k)");
        assert_eq!(answer(&runtime, &column), value, "{column:?}");
    }

    // An object built from the input's lines answers what it was built of.
    let text = String::from_utf8_lossy(data);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut built = serde_json::Map::new();
    let (pairs, _odd) = lines.as_chunks::<2>();
    for [name, held] in pairs {
        built.insert((*name).to_owned(), Value::String((*held).to_owned()));
    }
    let extras = [
        ("\u{1}number", Value::from(lines.len())),
        ("\u{1}list", Value::from(vec![lines.len()])),
        ("\u{1}null", Value::Null),
    ];
    for (name, extra) in extras {
        built.entry(name).or_insert(extra);
    }
    let serialised = Value::Object(built.clone()).to_string();
    for (name, held) in &built {
        let want = match held {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        };
        assert_eq!(attribute_value(&serialised, name), want, "{name:?}");
    }
    let mut absent = String::from("\u{2}absent");
    while built.contains_key(&absent) {
        absent.push('!');
    }
    assert_eq!(attribute_value(&serialised, &absent), None);
}
