//! Tests of `bookclerk_library::store::work_tags`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::work_tags::*;

/// The parent module's tests, moved out of the library crate.
#[path = "work_tags_tests.rs"]
pub mod tests;

use super::library_index::facet_key;
use super::LibraryStore;
use crate::entities::{work_tags, works};
use crate::error::{EntityKind, LibraryError, Result};
use crate::store_support::batch;
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
