//! Tests of `bookclerk_library::store::library_index`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::library_index::*;

/// The parent module's tests, moved out of the library crate.
#[path = "library_index_tests.rs"]
pub mod store_tests;

use super::library_model::find_chunked_paged;
use super::work_search::WorkNames;
use super::write_batches::{CountedBatches, WriteBatches};
use super::LibraryStore;
use crate::entities::{
    account_links, contributors, credits, edition_acquisitions, editions, expressions, holdings,
    library_index_builds, library_work_facets, library_work_rows, patron_scope_keys,
    portal_identities, series, series_entries, store_listings, user_title_state, user_work_tags,
    works,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use crate::store_support::batch;
use bookclerk_resolve::{MediaKind, WorkKind};
use chrono::Utc;
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

/// The parent module's tests, moved out of the library crate.
#[path = "library_index_unit_tests.rs"]
pub mod tests;
