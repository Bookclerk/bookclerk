//! Tests of `bookclerk_library::store::series_siblings`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::series_siblings::*;

/// The parent module's tests, moved out of the library crate.
#[path = "series_siblings_tests.rs"]
pub mod tests;

use super::library_model::find_chunked_paged;
use super::LibraryStore;
use crate::entities::{editions, expressions, series_entries, store_listings};
use crate::error::Result;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use std::collections::{BTreeMap, BTreeSet};
