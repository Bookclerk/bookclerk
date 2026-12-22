//! Tests of `bookclerk_library::store::user_title_state`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::user_title_state::*;

use super::person_records::person_change;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{account_links, portal_identities, user_title_state};
use crate::error::Result;
use crate::models::UserTitleState;
use crate::store::library_index::facet_key;
use crate::store::UserBookFields;
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbType, DbValue, TypedDbStatement};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use std::collections::BTreeSet;

/// The parent module's tests, moved out of the library crate.
#[path = "user_title_state_tests.rs"]
pub mod tests;
