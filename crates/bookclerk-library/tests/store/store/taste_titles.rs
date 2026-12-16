//! Tests of `bookclerk_library::store::taste_titles`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::taste_titles::*;

use super::library_model::{find_chunked, find_chunked_paged};
use super::{parse_dt, LibraryStore};
use crate::entities::{
    accounts, credits, edition_files, edition_identifiers, editions, expressions, holdings, series,
    series_entries, store_listings, user_title_state,
};
use crate::error::{LibraryError, Result};
use crate::models::{TasteHolder, TasteTitle, UserTitleState};
use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
