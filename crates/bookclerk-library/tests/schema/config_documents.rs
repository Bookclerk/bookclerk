//! Tests of `bookclerk_library::config_documents`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::config_documents::*;

use crate::store_support::json::cut as cut_text;
use crate::store_support::json::from_object;
use crate::store_support::{batch, bump_if_any, chunk_bytes, node_queue, LiveTopic};

/// The library's `documents` module, re-exported with its tests beside it.
pub mod documents;
/// The library's `patron_scope` module, re-exported with its tests beside it.
pub mod patron_scope;
