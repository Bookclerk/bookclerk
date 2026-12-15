//! Tests of `bookclerk_library::store::destination_objects`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::destination_objects::*;

/// The parent module's tests, moved out of the library crate.
#[path = "destination_objects_tests.rs"]
pub mod tests;

use super::LibraryStore;
use crate::entities::{destination_feeds, destination_objects, edition_copies, edition_files};
use crate::error::{LibraryError, Result};
use crate::{AcquireStatus, CopyState, FileRole};
use bookclerk_config::MissingFileAction;
use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{ActiveValue::Set, ColumnTrait, Condition, EntityTrait, PaginatorTrait, QueryFilter};
use std::collections::HashMap;
