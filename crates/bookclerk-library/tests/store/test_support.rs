//! The library's test helpers, plus the SQLite stores its unit tests open.

pub use bookclerk_library::test_support::*;

/// The library's `sqlite` module, re-exported with its tests beside it.
#[path = "../../src/test_support/sqlite.rs"]
#[allow(dead_code)]
pub mod sqlite;
