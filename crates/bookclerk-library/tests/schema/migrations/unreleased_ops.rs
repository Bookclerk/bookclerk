//! Tests of `bookclerk_library::migrations::unreleased_ops`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::migrations::unreleased_ops::*;

use super::MigrationOp;

/// The parent module's tests, moved out of the library crate.
#[allow(clippy::missing_docs_in_private_items)]
#[path = "unreleased_ops_tests.rs"]
pub mod tests;
