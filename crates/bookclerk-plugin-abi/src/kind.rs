//! Output-plugin configuration DTOs carried as `application/json` inside
//! [`crate::ExtensibleConfig`] (`Bindings.config` for the `storage` entrypoint).
//!
//! Field names serialize as **camelCase** on the wire. Every method payload
//! is a typed Cap'n Proto struct generated into [`crate::generated`]; only the
//! operator-configured destination knobs remain JSON because they are
//! plugin-private configuration, not ABI method parameters.

use serde::{Deserialize, Serialize};

/// Local filesystem destination knobs the host grants through
/// `Bindings.config`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutputLocalContextDto {
    /// Scoped writable directory for this plugin only (`…/plugin-state/<PluginKey fs-id>/data`,
    /// wire `pluginDataDir`). Empty on the logical ABI (jail layout is
    /// transport-private).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin_data_dir: String,
    /// Library output root (`[output.local].root`). Empty on the logical
    /// ABI; native guests read `BOOKCLERK_OUTPUT_LOCAL_ROOT` instead.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    /// Key prefix under `root` (`[output.local].prefix`).
    pub prefix: String,
}
