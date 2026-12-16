//! Tests of `bookclerk_library::store::work_passages`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::work_passages::*;

use super::keyset::{read_keyset_limit, KeyOrder};
use super::library_model::find_chunked;
use super::vectors::{VectorSpace, VECTOR_KIND_NARRATIVE};
use super::LibraryStore;
use crate::entities::{expressions, work_passages, works};
use crate::error::Result;
use crate::store_support::{batch, identifiers_of};
use bookclerk_node_proto::LookupIdentifier;
use bookclerk_plugin_abi::TypedDbStatement;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The parent module's tests, moved out of the library crate.
#[path = "work_passages_tests.rs"]
pub mod tests;
