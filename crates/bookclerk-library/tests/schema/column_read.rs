//! Tests of `bookclerk_library::column_read`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::column_read::*;

use sea_orm::{
    ColumnTrait, DbErr, EntityTrait, QueryResult, QuerySelect, Select, SelectGetableTuple,
    Selector, TryGetable,
};

/// The parent module's tests, moved out of the library crate.
#[allow(clippy::missing_docs_in_private_items)]
#[path = "column_read_tests.rs"]
pub mod tests;
