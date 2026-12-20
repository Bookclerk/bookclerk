//! Tests of `bookclerk_library::store::cover_fingerprints`, kept out of the
//! library's unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::cover_fingerprints::*;

/// The parent module's tests, kept out of the library crate.
#[path = "cover_fingerprints_tests.rs"]
pub mod tests;

use super::LibraryStore;
use crate::error::LibraryError;
