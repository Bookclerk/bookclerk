//! The library's schema, SQL-plan, backup and config-document tests, run as one
//! integration-test target.
//!
//! These were unit tests inside `bookclerk-library`. They moved here so the
//! crate's unit-test compile stays under the workspace's per-rustc memory
//! budget (see `docs/contributing/ci.md`). Each moved file keeps its name and
//! module path: the crate root re-exports the library, so `crate::models`,
//! `crate::store::...` and `super::*` resolve as they did inside the crate.
//! What the tests reach beyond the public API is exposed only with the
//! library's `test-support` feature.

// Test code: a failed assertion is the test failing, not a documented panic.
#![allow(
    clippy::missing_panics_doc,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

#[allow(unused_imports)]
pub use bookclerk_library::*;

/// The library's `backup` module, re-exported with its tests beside it.
pub mod backup;
/// The library's `column_read` module, re-exported with its tests beside it.
pub mod column_read;
/// The library's `config_documents` module, re-exported with its tests beside it.
pub mod config_documents;
/// The library's `host_schema` module, re-exported with its tests beside it.
pub mod host_schema;
/// The library's `migrations` module, re-exported with its tests beside it.
pub mod migrations;
/// The library's `sql_plan` module, re-exported with its tests beside it.
pub mod sql_plan;
/// The library's `test_support` module, re-exported with its tests beside it.
pub mod test_support;
