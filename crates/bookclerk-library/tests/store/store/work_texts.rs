//! Tests of `bookclerk_library::store::work_texts`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::work_texts::*;

use super::library_model::find_chunked_paged;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore};
use crate::entities::{work_text_parts, works};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump_if_any, LiveTopic};
use bookclerk_plugin_abi::TypedDbStatement;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use std::collections::BTreeMap;

/// The parent module's tests, moved out of the library crate.
#[path = "work_texts_tests.rs"]
pub mod tests;
