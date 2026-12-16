//! Tests of `bookclerk_library::store::taste_choices`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::taste_choices::*;

/// The parent module's tests, moved out of the library crate.
#[path = "taste_choices_tests.rs"]
pub mod tests;

use super::discover::DiscoverSubject;
use super::person_records::subject_change;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{
    discover_taste_axis_choices, discover_taste_exclusions, discover_taste_settings,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
