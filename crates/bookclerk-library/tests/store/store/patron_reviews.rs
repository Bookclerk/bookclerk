//! Tests of `bookclerk_library::store::patron_reviews`, kept out of the
//! library's unit-test build so its test compile stays small.

pub use bookclerk_library::store::patron_reviews::*;

/// The tests.
#[path = "patron_reviews_tests.rs"]
pub mod tests;
