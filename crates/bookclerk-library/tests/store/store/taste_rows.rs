//! Tests of `bookclerk_library::store::taste_rows`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::taste_rows::*;

/// The parent module's tests, moved out of the library crate.
#[path = "taste_rows_tests.rs"]
pub mod tests;

use super::library_model::{find_chunked, find_chunked_paged};
use super::taste_inputs::{taste_input_bump_when, TasteInputKey};
use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::entities::{
    editions, expressions, store_listings, taste_row_marks, taste_work_row_parts, taste_work_rows,
};
use crate::error::Result;
use crate::models::TasteTitle;
use crate::store_support::batch;
use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
