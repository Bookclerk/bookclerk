//! Tests of `bookclerk_library::store::holdings`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::holdings::*;

use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::entities::{holdings, store_listings};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, LiveTopic};
use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

/// The parent module's tests, moved out of the library crate.
#[path = "holdings_tests.rs"]
pub mod tests;
