//! Generated Cap'n Proto code and wire DTO codecs of the Bookclerk plugin
//! ABI.
//!
//! This crate holds the code that changes only when
//! `bookclerk-plugin-abi/schema/*.capnp` changes: the `capnpc` output
//! ([`plugin_capnp`], and `plugin_host_capnp` with feature `host`), the
//! [`generated`] DTOs and codecs that `scripts/gen-plugin-abi.py` writes, and
//! the few hand-written types and helpers those codecs name ([`error`],
//! [`json_bytes`], [`extensible_config`], [`genre_labels`] and the codec
//! helpers in `rpc`). Keeping it apart lets an edit to a hand-written ABI
//! type recompile without recompiling about 210k lines of generated code.
//!
//! The schemas themselves live in `crates/bookclerk-plugin-abi/schema/`,
//! where the SDK generators, docs and CI look for them; `build.rs` reads
//! them from there.
//!
//! Depend on `bookclerk-plugin-abi` instead of this crate: it re-exports
//! every module here at the same path. This crate depends on no other
//! Bookclerk crate.

pub mod account_permission;
pub mod error;
pub mod extensible_config;
pub mod generated;
pub mod genre_labels;
pub mod json_bytes;
#[doc(hidden)]
pub mod rpc;

/// Generated Cap'n Proto RPC interfaces (`schema/plugin.capnp`).
///
/// Included at crate root because `capnpc` emits `crate::plugin_capnp` paths.
#[allow(
    dead_code,
    missing_docs,
    unused_imports,
    unused_parens,
    clippy::all,
    clippy::pedantic,
    clippy::restriction,
    rustdoc::all,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::missing_docs_in_private_items
)]
pub mod plugin_capnp {
    include!(concat!(env!("OUT_DIR"), "/plugin_capnp.rs"));
}

/// Host-private Cap'n Proto RPC interfaces (`schema/plugin_host.capnp`).
#[cfg(feature = "host")]
#[allow(
    dead_code,
    missing_docs,
    unused_imports,
    unused_parens,
    clippy::all,
    clippy::pedantic,
    clippy::restriction,
    rustdoc::all,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::missing_docs_in_private_items
)]
pub mod plugin_host_capnp {
    include!(concat!(env!("OUT_DIR"), "/plugin_host_capnp.rs"));
}

pub use account_permission::{AccountPermission, PermissionKey, ServiceName};
pub use error::{
    LimitExceeded, PluginError, PluginErrorCode, Result, ACCOUNT_PERMISSION_NEEDED,
    REFRESH_KEPT_ELSEWHERE,
};
pub use extensible_config::{ExtensibleConfig, JSON_MEDIA_TYPE};

/// Largest scalar (text or data) field, in bytes; the moved modules name it
/// at the crate root, as they did in `bookclerk-plugin-abi`.
pub(crate) use plugin_capnp::MAX_SCALAR_BYTES;

/// Schema limits the moved modules name as `crate::limits::*`.
mod limits {
    pub(crate) use crate::plugin_capnp::{
        MAX_GENRE_LABELS, MAX_GENRE_LABEL_PIECES, MAX_GENRE_LABEL_PIECE_BYTES,
    };
}
