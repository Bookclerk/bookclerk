//! Tests of `bookclerk_library::store::recording_tracks`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::recording_tracks::*;

use super::library_model::find_chunked_paged;
use super::LibraryStore;
use crate::entities::{editions, expressions, holdings, store_listings};
use crate::error::Result;
use bookclerk_resolve::{Abridgement, ExpressionKind};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The parent module's tests, moved out of the library crate.
#[path = "recording_tracks_tests.rs"]
pub mod tests;
