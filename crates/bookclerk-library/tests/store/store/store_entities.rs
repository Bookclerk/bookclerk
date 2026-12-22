//! Tests of `bookclerk_library::store::store_entities`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::store_entities::*;

/// The parent module's tests, moved out of the library crate.
#[path = "store_entities_tests.rs"]
pub mod tests;

use super::catalog_listings::cell_room;
use super::keyset::{read_keyset_limit, KeyOrder};
use super::library_model::{find_chunked, find_chunked_paged, find_chunked_paged_by};
use super::LibraryStore;
use crate::entities::{
    catalog_fill_calls, contributor_identifiers, contributors, credits, editions, expressions,
    holdings, listing_relations, series, series_entries, series_identifiers, store_entities,
    store_listings, title_request_sources, title_requests,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use crate::RequestStatus;
use bookclerk_storefront::EntityKind;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, Set};
use std::collections::{BTreeMap, BTreeSet};
