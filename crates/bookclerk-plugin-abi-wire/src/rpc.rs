//! Codec helpers that `generated.rs` calls as `crate::rpc::*`.
//!
//! They moved here from `bookclerk-plugin-abi`'s `rpc` module with the
//! generated code; that module re-imports them, so its callers are unchanged.

use crate::plugin_capnp::plugin_error;
use crate::PluginError;

pub fn text_of(r: capnp::text::Reader<'_>) -> String {
    r.to_string().unwrap_or_default()
}

pub fn read_extensible_config(
    r: crate::plugin_capnp::extensible_config::Reader<'_>,
) -> crate::ExtensibleConfig {
    crate::ExtensibleConfig {
        schema_version: r.get_schema_version(),
        media_type: r.get_media_type().ok().map(text_of).unwrap_or_default(),
        payload: r.get_payload().ok().map(|d| d.to_vec()).unwrap_or_default(),
    }
}

pub fn write_extensible_config(
    mut b: crate::plugin_capnp::extensible_config::Builder<'_>,
    cfg: &crate::ExtensibleConfig,
) {
    b.set_schema_version(cfg.schema_version);
    b.set_media_type(&cfg.media_type);
    b.set_payload(&cfg.payload);
}

pub fn write_error(mut b: plugin_error::Builder<'_>, err: &PluginError) {
    b.set_code(err.wire_str());
    b.set_message(&err.message);
    if let Some(details) = &err.details {
        b.set_details(serde_json::Value::Object(details.clone()).to_string());
    }
}

/// Parses the `details` text of a wire `PluginError`: one JSON object, else
/// `None` (a guest may send anything; malformed details are dropped, never
/// fatal).
#[must_use]
pub fn read_error_details(text: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    if text.is_empty() || text.len() > crate::MAX_SCALAR_BYTES as usize {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(text).ok()? {
        serde_json::Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Decodes a guest's [`PluginError`] leniently: unreadable text becomes
/// empty, an unknown code maps through [`PluginError::from_wire`], and
/// `details` that are not one JSON object within the scalar ceiling are
/// dropped.
///
/// # Arguments
///
/// * `r` - The wire error, as the guest sent it.
///
/// # Returns
///
/// The error the host acts on; decoding never fails.
pub fn read_error(r: plugin_error::Reader<'_>) -> PluginError {
    let code = r.get_code().ok().map(text_of).unwrap_or_default();
    let message = r.get_message().ok().map(text_of).unwrap_or_default();
    let mut err = PluginError::from_wire(&code, message);
    err.details = r
        .get_details()
        .ok()
        .map(text_of)
        .and_then(|text| read_error_details(&text));
    err
}
