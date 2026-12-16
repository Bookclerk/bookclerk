//! Tests of `bookclerk_library::store::player_catalog`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::player_catalog::*;

/// The parent module's tests, moved out of the library crate.
#[path = "player_catalog_tests.rs"]
pub mod tests;

use super::library_index::{facet_key, filtered_rows, FacetValue, WorkFacet, WorkPageQuery};
use super::library_model::find_chunked_paged;
use super::playback::{Bookmark, PlaybackSession};
use super::{parse_dt, LibraryStore};
use crate::entities::{
    bookmarks, edition_acquisitions, edition_identifiers, editions, expressions,
    library_work_facets, library_work_rows, playback_sessions, works,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use bookclerk_resolve::MediaKind;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ColumnTrait, EntityTrait, PaginatorTrait as _, QueryFilter, QueryOrder, QuerySelect, QueryTrait,
};
use std::collections::{BTreeMap, HashMap};
