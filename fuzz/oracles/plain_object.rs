//! An untyped reading of a JSON body, shared by the oracles of request
//! bodies that must be one object with no key written twice
//! (`docs/adr/untrusted-input-fuzzing.md`).

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

/// `body` as one JSON object that writes no key twice at any depth: an
/// untyped [`Value`] keeps one entry of a repeated key, so it then holds
/// fewer keys than the text writes.
pub fn plain_object(body: &[u8]) -> Option<Map<String, Value>> {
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
