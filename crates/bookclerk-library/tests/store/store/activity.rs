//! Tests of `bookclerk_library::store::activity`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::activity::*;

/// The parent module's tests, moved out of the library crate.
#[path = "activity_tests.rs"]
pub mod tests;
