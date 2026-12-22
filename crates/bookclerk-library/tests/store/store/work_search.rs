//! Tests of `bookclerk_library::store::work_search`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::work_search::*;

/// The parent module's tests, moved out of the library crate.
#[path = "work_search_tests.rs"]
pub mod tests;

use super::library_model::find_chunked_paged;
use super::work_batch::WorkModel;
use super::LibraryStore;
use crate::entities::edition_identifiers;
use crate::error::Result;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use std::collections::{BTreeSet, HashMap, HashSet};
