//! [`ExtensibleConfig`]: versioned plugin-specific config.
//!
//! Moved here from `bookclerk-plugin-abi`'s `rpc_types` because the
//! generated codecs read and write it; that module re-exports it.

use serde::{Deserialize, Serialize};

/// Versioned plugin-specific config (not a substitute for typed ABI fields).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensibleConfig {
    /// Payload schema version.
    pub schema_version: u32,
    /// IANA media type or `application/json`.
    #[serde(default)]
    pub media_type: String,
    /// Bounded payload bytes.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub payload: Vec<u8>,
}

/// Media type of a JSON [`ExtensibleConfig`] payload.
pub const JSON_MEDIA_TYPE: &str = "application/json";

impl ExtensibleConfig {
    /// Wraps a JSON document as an `application/json` payload (schema version 1).
    #[must_use]
    pub fn json(value: &serde_json::Value) -> Self {
        Self {
            schema_version: 1,
            media_type: JSON_MEDIA_TYPE.into(),
            payload: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    /// Serializes `value` as an `application/json` payload (schema version 1).
    ///
    /// # Errors
    ///
    /// Returns [`crate::PluginErrorCode::Internal`] when `value` cannot be
    /// serialized.
    pub fn json_from<T: Serialize>(value: &T) -> crate::Result<Self> {
        let payload = serde_json::to_vec(value).map_err(|err| {
            crate::PluginError::internal(format!("config payload encode failed: {err}"))
        })?;
        Ok(Self {
            schema_version: 1,
            media_type: JSON_MEDIA_TYPE.into(),
            payload,
        })
    }

    /// True when no payload was supplied.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.payload.is_empty()
    }

    /// Decodes the payload as a JSON document; an empty payload is `{}`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::PluginErrorCode::InvalidParams`] when the media type is
    /// not JSON or the bytes are not valid JSON.
    pub fn json_value(&self) -> crate::Result<serde_json::Value> {
        if self.payload.is_empty() {
            return Ok(serde_json::Value::Object(serde_json::Map::new()));
        }
        if !self.media_type.is_empty() && !is_json_media_type(&self.media_type) {
            return Err(crate::PluginError::invalid_params(format!(
                "config media type `{}` is not JSON",
                self.media_type
            )));
        }
        serde_json::from_slice(&self.payload).map_err(|err| {
            crate::PluginError::invalid_params(format!("config payload is not JSON: {err}"))
        })
    }

    /// Decodes the JSON payload into `T`; an empty payload decodes `{}`.
    ///
    /// # Errors
    ///
    /// Same as [`Self::json_value`], plus a deserialization failure into `T`.
    pub fn json_into<T: serde::de::DeserializeOwned>(&self) -> crate::Result<T> {
        let value = self.json_value()?;
        serde_json::from_value(value).map_err(|err| {
            crate::PluginError::invalid_params(format!("config payload decode failed: {err}"))
        })
    }
}

/// `application/json` and `application/*+json` structured-syntax suffixes.
fn is_json_media_type(media_type: &str) -> bool {
    // Strip any `; charset=...` parameters to compare the type/subtype essence.
    let essence = media_type
        .split_once(';')
        .map_or(media_type, |(essence, _params)| essence)
        .trim()
        .to_ascii_lowercase();
    essence == JSON_MEDIA_TYPE
        || (essence.starts_with("application/") && essence.ends_with("+json"))
}
