//! Fetching a registry's answer, apart from reading it.
//!
//! The adapters read answers in functions over bytes, which the unit tests
//! and the `package_registry` fuzz target drive; this is the only part that
//! touches the network.

use bookclerk_tls::ureq;
use serde::Deserialize;

use crate::error::{CatalogError, Result};

/// User-Agent identifying this Bookclerk catalog client to a registry.
const UA: &str = concat!(
    "bookclerk/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Bookclerk/bookclerk; plugin-catalog)"
);

/// Largest JSON answer read from a registry, in bytes.
pub(super) const MAX_JSON_BYTES: u64 = 10 * 1024 * 1024;

/// GETs `url`. An encrypted request is never redirected to a plain one.
///
/// # Arguments
///
/// * `registry` - The registry's name, for the error message.
/// * `url` - The address to request.
/// * `max_bytes` - Largest answer to read.
///
/// # Errors
///
/// Returns an error when the request fails, the status is not a success, or
/// the answer is larger than `max_bytes`.
pub(super) fn get(registry: &str, url: &str, max_bytes: u64) -> Result<Vec<u8>> {
    let https = url
        .get(..6)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https:"));
    let mut response = ureq::get(url)
        .header("User-Agent", UA)
        .header("Accept", "application/json, */*;q=0.1")
        .config()
        .https_only(https)
        .build()
        .call()
        .map_err(|e| CatalogError::message(format!("{registry} request failed: {e}")))?;
    if !response.status().is_success() {
        return Err(CatalogError::message(format!(
            "{registry} HTTP {} for {url}",
            response.status()
        )));
    }
    response
        .body_mut()
        .with_config()
        .limit(max_bytes)
        .read_to_vec()
        .map_err(|e| CatalogError::message(format!("{registry} answer failed: {e}")))
}

/// Reads a registry's JSON answer.
///
/// # Errors
///
/// Returns an error when `answer` is not JSON of the expected shape.
pub(super) fn read_json<'a, T: Deserialize<'a>>(registry: &str, answer: &'a [u8]) -> Result<T> {
    serde_json::from_slice(answer)
        .map_err(|e| CatalogError::message(format!("{registry} JSON decode failed: {e}")))
}
