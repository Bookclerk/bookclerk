//! Tests of `bookclerk_library::store::work_split`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::work_split::*;

use super::{now_str, LibraryStore};
use crate::entities::{editions, expressions, store_listings, works};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::Deserialize;
use std::collections::BTreeSet;
use uuid::Uuid;

/// The parent module's tests, moved out of the library crate.
#[path = "work_split_tests.rs"]
pub mod tests;
