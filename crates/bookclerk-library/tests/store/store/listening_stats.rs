//! Tests of `bookclerk_library::store::listening_stats`, moved out of the
//! library's unit-test build so its test compile stays small.

pub use bookclerk_library::store::listening_stats::*;

/// The parent module's tests, moved out of the library crate.
#[path = "listening_stats_tests.rs"]
pub mod tests;
