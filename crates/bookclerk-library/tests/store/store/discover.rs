//! Tests of `bookclerk_library::store::discover`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::discover::*;

use super::catalog_listings::CatalogListingRecord;
use super::write_batches::WriteBatches;
use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    discover_candidates, discover_feed_parts, discover_feeds, discover_fetches,
    discover_store_call_hits, discover_store_calls, discover_taste_generations,
    discover_taste_parts, discover_tastes, portal_identities, store_listings, users,
};
use crate::error::{LibraryError, Result};
use crate::models::{portal_prefs_key, user_prefs_key, OPERATOR_PREFS_KEY};
use crate::store_support::{batch, sea_probe, Bump, LiveTopic};
use bookclerk_plugin_abi::TypedDbStatement;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveModelTrait, ActiveValue::NotSet, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use std::collections::{BTreeSet, HashMap};

/// The parent module's tests, moved out of the library crate.
#[path = "discover_tests.rs"]
pub mod tests;
