//! Tests of `bookclerk_library::store::follows`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::follows::*;

/// The parent module's tests, moved out of the library crate.
#[path = "follows_tests.rs"]
pub mod tests;

use super::entity_pages::{EntityRef, PersonRole};
use super::library_model::find_chunked_paged;
use super::person_records::{follow_ref, subject_change};
use super::store_entities::StoreEntityKey;
use super::{DiscoverSubject, LibraryStore};
use crate::entities::{entity_merges, patron_follows, store_listings, works};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
