//! Tests of `bookclerk_library::store::person_records`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::person_records::*;

/// The parent module's tests, moved out of the library crate.
#[path = "person_records_tests.rs"]
pub mod tests;

use super::playback::{PlaybackMs, PlaybackProgressEdit, MAX_BOOKMARKS_PER_EDITION};
use super::user_title_state::{FieldEdit, UserStateEdit};
use super::{now_str, DiscoverSubject, FollowKind, LibraryStore, TasteWorkId};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump, LiveTopic};
use bookclerk_node_proto::{
    BookmarkState, EntityIdentifier, EntityKind, EntityRef, FollowState, Hlc, ItemRef,
    LookupIdentifier, LookupScheme, PersonKind, PersonRecord, PersonState, Present, ProgressState,
    TitleState, MAX_BOOKMARK_TITLE_BYTES, MAX_PERSON_BATCH_BYTES, MAX_PERSON_RECORDS,
    MAX_RATING_TENTHS, MAX_REF_IDENTIFIERS,
};
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{QueryResult, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
