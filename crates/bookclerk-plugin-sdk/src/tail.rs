//! Helpers for tail consumers: destinations the library's `tail_consumers`
//! name, which receive every finished request, job, event delivery,
//! service pass and plugin call with the logs and exceptions recorded while
//! it ran, after redaction.
//!
//! A `tail` batch body is a JSON array of [`TailItem`]; [`parse_tail_items`]
//! reads and checks it. The shapes follow Cloudflare's `TailItem` and match
//! the TypeScript (`parseTailItems`) and Python
//! (`bookclerk_plugin_sdk.workerd.parse_tail_items`) SDKs, which the shared
//! fixture `tail-items.json` checks.

pub use bookclerk_plugin_abi::tail::{
    TailEvent, TailEventKind, TailException, TailItem, TailLog, TailOutcome, MAX_TAIL_ITEM_LOGS,
    TAIL_HOST_SCRIPT_NAME,
};
use bookclerk_plugin_abi::MAX_OBSERVABILITY_BATCH_BYTES;
use serde_json::Value;

/// Why a tail body was refused; the message starts with `tail:` as in the
/// other SDKs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("tail: {0}")]
pub struct TailError(pub String);

/// Reads and checks a `tail` batch body.
///
/// # Arguments
///
/// * `body` - The batch body: a UTF-8 JSON array of tail items.
///
/// # Returns
///
/// The items, in order, with `logs`, `exceptions`, `fields` and
/// `truncated` filled in when the host left them out.
///
/// # Errors
///
/// [`TailError`] when the body is larger than a batch, is not a JSON array,
/// or an item lacks a field or has one of the wrong type.
pub fn parse_tail_items(body: &[u8]) -> Result<Vec<TailItem>, TailError> {
    let cap = usize::try_from(MAX_OBSERVABILITY_BATCH_BYTES).unwrap_or(usize::MAX);
    if body.len() > cap {
        return Err(TailError("the body is larger than a batch may be".into()));
    }
    let text = String::from_utf8_lossy(body);
    let top: Value =
        serde_json::from_str(&text).map_err(|_| TailError("the body is not JSON".into()))?;
    let Value::Array(items) = top else {
        return Err(TailError("the body is not an array".into()));
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value(item)
                .map_err(|error| TailError(format!("item {index} is not a tail item: {error}")))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    /// The shared cases every SDK checks.
    fn fixture() -> Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../bookclerk-plugin-abi/fixtures/observability/tail-items.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
    }

    #[test]
    fn shared_bodies_parse_alike() {
        let fixture = fixture();
        for case in fixture["valid"].as_array().expect("valid") {
            let body = serde_json::to_vec(&case["body"]).expect("body");
            let items = parse_tail_items(&body).expect("parses");
            assert_eq!(
                serde_json::to_value(&items).expect("encodes"),
                normalized(&case["items"]),
                "{}",
                case["name"]
            );
        }
        for case in fixture["invalid"].as_array().expect("invalid") {
            let body = serde_json::to_vec(&case["body"]).expect("body");
            let error = parse_tail_items(&body).expect_err("refused");
            assert!(error.to_string().starts_with("tail: "), "{}", case["name"]);
        }
    }

    /// `items` as the Rust types encode them: empty `fields` and a `false`
    /// `truncated` are left out.
    fn normalized(items: &Value) -> Value {
        let mut items = items.clone();
        for item in items.as_array_mut().expect("items") {
            let item = item.as_object_mut().expect("item");
            if item.get("truncated") == Some(&Value::Bool(false)) {
                item.remove("truncated");
            }
            for line in item["logs"].as_array_mut().expect("logs") {
                let line = line.as_object_mut().expect("log");
                if line
                    .get("fields")
                    .and_then(Value::as_object)
                    .is_some_and(|f| f.is_empty())
                {
                    line.remove("fields");
                }
            }
        }
        items
    }

    #[test]
    fn broken_and_oversized_bodies_are_refused() {
        assert_eq!(
            parse_tail_items(b"[").expect_err("broken"),
            TailError("the body is not JSON".into())
        );
        assert_eq!(
            parse_tail_items(b"{}").expect_err("object"),
            TailError("the body is not an array".into())
        );
        let cap = usize::try_from(MAX_OBSERVABILITY_BATCH_BYTES).expect("fits");
        assert_eq!(
            parse_tail_items(&vec![b' '; cap + 1]).expect_err("large"),
            TailError("the body is larger than a batch may be".into())
        );
    }
}
