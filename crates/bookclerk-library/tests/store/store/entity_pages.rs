//! Tests of `bookclerk_library::store::entity_pages`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::entity_pages::*;

/// The parent module's tests, moved out of the library crate.
#[path = "entity_pages_tests.rs"]
pub mod tests;

use super::keyset::after_key;
use super::library_index::held_works_in_scope;
use super::library_model::find_chunked_paged;
use super::store_entities::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
use super::LibraryStore;
use crate::entities::{
    contributor_identifiers, contributors, credits, editions, entity_merges, expressions, series,
    series_entries, series_identifiers, store_entities, store_listings, title_requests,
};
use crate::error::{LibraryError, Result};
use crate::{RequestStatus, WorkPageQuery, WorkScope};
use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, OnConflict, Query, SelectStatement};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set};
use std::collections::{BTreeMap, BTreeSet};
