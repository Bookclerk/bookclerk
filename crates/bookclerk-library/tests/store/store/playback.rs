//! Tests of `bookclerk_library::store::playback`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::playback::*;

/// The parent module's tests, moved out of the library crate.
#[path = "playback_tests.rs"]
pub mod tests;

use super::person_records::{person_change, person_change_if};
use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::{bookmarks, editions, expressions, playback_progress, playback_sessions};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump, bump_if_any, read_paged, LiveTopic};
use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbType, DbValue, TypedDbStatement};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder};
