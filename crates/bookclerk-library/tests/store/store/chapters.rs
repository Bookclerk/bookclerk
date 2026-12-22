//! Tests of `bookclerk_library::store::chapters`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::chapters::*;

/// The parent module's tests, moved out of the library crate.
#[path = "chapters_tests.rs"]
pub mod tests;

use super::{now_str, LibraryStore};
use crate::entities::{
    chapter_list_entries, chapter_lists, edition_chapters, edition_identifiers, metadata_claims,
};
use crate::error::{EntityKind, LibraryError, Result};
use crate::store::write_batches::WriteBatches;
use crate::store_support::{batch, read_paged};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use sha2::{Digest as _, Sha256};
use std::fmt;
