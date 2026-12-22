//! Tests of `bookclerk_library::store::acquire_title`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::acquire_title::*;

use super::keyset::read_keyset;
use super::LibraryStore;
use crate::entities::{
    accounts, edition_acquisitions, edition_identifiers, editions, expressions, holdings,
    store_listings, works,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The parent module's tests, moved out of the library crate.
#[path = "acquire_title_tests.rs"]
pub mod tests;
