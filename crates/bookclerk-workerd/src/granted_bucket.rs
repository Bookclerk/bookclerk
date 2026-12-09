//! `/bucket/<op>` on the granted reverse channel: a workerd isolate's
//! `env.<BUCKET>` calls (`[[buckets]]`), parsed over plain byte slices.
//!
//! The isolate holds a bucket-only grant token minted at `open`, one per
//! binding. `head`, `list` and `delete` are `POST` with that operation's
//! fields as JSON; `get` is `GET /bucket/get?key=…[&offset=…][&length=…]`
//! and answers with the object streamed; `put` is
//! `PUT /bucket/put?key=…` with the body streamed. Every key and list
//! prefix is checked with [`bookclerk_plugin_abi::bucket`], the rules the
//! host applies again before it joins the key to the operator's prefix, so
//! a call that would leave the bucket fails here with a typed error and
//! never reaches the host. Keeping parsing sans-IO lets the
//! `bucket_request` fuzz target drive the code the bridge runs.

use bookclerk_plugin_abi::bucket::{list_prefix, BucketKey};
use bookclerk_plugin_abi::{ByteRange, ListOptions, PluginError, MAX_LIST_PAGE};
use serde::{Deserialize, Serialize};

use crate::granted_http::query_param;

/// Largest `/bucket/*` JSON body: a key or list prefix at its longest with
/// JSON escaping, a cursor and the page size. The checks bound each field
/// once decoded; this only bounds the read.
pub const MAX_BUCKET_ROUTE_BODY_BYTES: u32 = 16 * 1024;

/// Operations served as `POST` with a JSON body, in path spelling.
pub const BUCKET_JSON_OPS: [&str; 3] = ["head", "list", "delete"];

/// Longest list cursor the route forwards, in bytes; cursors are opaque to
/// the guest and come back from the host's own replies.
pub const MAX_BUCKET_CURSOR_BYTES: usize = 4096;

/// `POST /bucket/head` and `POST /bucket/delete` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteKey {
    /// Key inside the bucket.
    pub key: String,
}

/// `POST /bucket/list` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteList {
    /// Prefix inside the bucket; empty lists everything.
    #[serde(default)]
    pub prefix: String,
    /// Cursor from the previous page.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Page size, 1 to `maxListPage`; zero or absent means the most.
    #[serde(default)]
    pub limit: u32,
}

/// One checked JSON bucket call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BucketCall {
    /// Metadata for one key.
    Head(BucketKey),
    /// One page of keys.
    List(ListOptions),
    /// Remove one key.
    Delete(BucketKey),
}

/// Parses a `POST /bucket/<op>` body.
///
/// # Arguments
///
/// * `op` - The path's operation (`head`, `list` or `delete`).
/// * `body` - The request body, at most [`MAX_BUCKET_ROUTE_BODY_BYTES`].
///
/// # Returns
///
/// The checked call.
///
/// # Errors
///
/// `invalid_params` for an unknown operation, a body that is not that
/// operation's JSON, a key or list prefix the bucket rules refuse, a cursor
/// over [`MAX_BUCKET_CURSOR_BYTES`], or a page size over `maxListPage`.
pub fn parse_bucket_call(op: &str, body: &[u8]) -> Result<BucketCall, PluginError> {
    let malformed = |err: serde_json::Error| {
        PluginError::invalid_params(format!("malformed bucket {op}: {err}"))
    };
    match op {
        "head" | "delete" => {
            let route: RouteKey = serde_json::from_slice(body).map_err(malformed)?;
            let key = BucketKey::parse(&route.key)?;
            Ok(if op == "head" {
                BucketCall::Head(key)
            } else {
                BucketCall::Delete(key)
            })
        }
        "list" => {
            let route: RouteList = serde_json::from_slice(body).map_err(malformed)?;
            let prefix = list_prefix(&route.prefix)?;
            if route
                .cursor
                .as_ref()
                .is_some_and(|cursor| cursor.len() > MAX_BUCKET_CURSOR_BYTES)
            {
                return Err(PluginError::invalid_params(format!(
                    "bucket list cursor is longer than {MAX_BUCKET_CURSOR_BYTES} bytes"
                )));
            }
            if route.limit > MAX_LIST_PAGE {
                return Err(PluginError::invalid_params(format!(
                    "bucket list limit of {} exceeds {MAX_LIST_PAGE}",
                    route.limit
                )));
            }
            Ok(BucketCall::List(ListOptions {
                prefix: prefix.as_str().to_string(),
                cursor: route.cursor.filter(|cursor| !cursor.is_empty()),
                limit: route.limit,
                ..ListOptions::default()
            }))
        }
        other => Err(PluginError::invalid_params(format!(
            "unknown bucket operation `{other}`"
        ))),
    }
}

/// Parses the query of `GET /bucket/get` or `PUT /bucket/put`.
///
/// # Arguments
///
/// * `query` - The text after `?`, percent-encoded.
/// * `ranged` - Whether `offset` and `length` may appear (`get` only).
///
/// # Returns
///
/// The checked key, and the byte range when one was asked for.
///
/// # Errors
///
/// `invalid_params` when `key` is missing or refused by the bucket rules,
/// when `offset` or `length` is not a whole number (or appears on `put`),
/// or when `length` is zero.
pub fn parse_bucket_query(
    query: &str,
    ranged: bool,
) -> Result<(BucketKey, Option<ByteRange>), PluginError> {
    let key = query_param(query, "key")
        .ok_or_else(|| PluginError::invalid_params("bucket call names no key"))?;
    let key = BucketKey::parse(&key)?;
    let number = |name: &str| -> Result<Option<u64>, PluginError> {
        query_param(query, name)
            .map(|text| {
                text.parse::<u64>().map_err(|_| {
                    PluginError::invalid_params(format!("bucket {name} must be a whole number"))
                })
            })
            .transpose()
    };
    let offset = number("offset")?;
    let length = number("length")?;
    if !ranged && (offset.is_some() || length.is_some()) {
        return Err(PluginError::invalid_params("a bucket put takes no range"));
    }
    if length == Some(0) {
        return Err(PluginError::invalid_params(
            "bucket range length must not be zero",
        ));
    }
    let range = match (offset, length) {
        (None, None) => None,
        (offset, length) => Some(ByteRange {
            offset: offset.unwrap_or(0),
            length,
        }),
    };
    Ok((key, range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_calls_are_checked() {
        assert_eq!(
            parse_bucket_call("head", br#"{"key":"logs/a"}"#).unwrap(),
            BucketCall::Head(BucketKey::parse("logs/a").unwrap())
        );
        assert!(matches!(
            parse_bucket_call("delete", br#"{"key":"a"}"#).unwrap(),
            BucketCall::Delete(_)
        ));
        let BucketCall::List(options) =
            parse_bucket_call("list", br#"{"prefix":"logs/2","cursor":"","limit":5}"#).unwrap()
        else {
            panic!("list");
        };
        assert_eq!(
            (options.prefix.as_str(), options.cursor, options.limit),
            ("logs/2", None, 5)
        );
        for (op, body) in [
            ("head", r#"{"key":"../a"}"#),
            ("head", r#"{"key":"a","extra":1}"#),
            ("delete", r#"{"key":""}"#),
            ("list", r#"{"prefix":"/a"}"#),
            ("list", r#"{"limit":100000}"#),
            ("copy", r#"{"key":"a"}"#),
            ("head", "not json"),
        ] {
            let err = parse_bucket_call(op, body.as_bytes()).unwrap_err();
            assert_eq!(
                err.code,
                bookclerk_plugin_abi::PluginErrorCode::InvalidParams,
                "{op} {body}"
            );
        }
    }

    #[test]
    fn get_and_put_queries_are_checked() {
        let (key, range) = parse_bucket_query("key=logs%2Fa&offset=4&length=8", true).unwrap();
        assert_eq!(key.as_str(), "logs/a");
        assert_eq!(
            range,
            Some(ByteRange {
                offset: 4,
                length: Some(8)
            })
        );
        let (_, open) = parse_bucket_query("key=a&offset=3", true).unwrap();
        assert_eq!(
            open,
            Some(ByteRange {
                offset: 3,
                length: None
            })
        );
        assert_eq!(parse_bucket_query("key=a", false).unwrap().1, None);
        for (query, ranged) in [
            ("", true),
            ("key=..%2Fa", true),
            ("key=a&offset=x", true),
            ("key=a&length=0", true),
            ("key=a&offset=1", false),
        ] {
            assert!(parse_bucket_query(query, ranged).is_err(), "{query}");
        }
    }
}
