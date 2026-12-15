//! Tests of `bookclerk_library::store::catalog_listings`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::catalog_listings::*;

/// The parent module's tests, moved out of the library crate.
#[path = "catalog_listings_page_tests.rs"]
pub mod page_tests;

use super::listing_reads::ListingPage;
use super::taste_rows::{mark_time, taste_mark_of_listing};
use super::write_batches::WriteBatches;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{edition_identifiers, listing_offers, store_listings};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_plugin_abi::TypedDbStatement;
use bookclerk_resolve as resolve;
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The parent module's tests, moved out of the library crate.
#[path = "catalog_listings_tests.rs"]
pub mod tests;
