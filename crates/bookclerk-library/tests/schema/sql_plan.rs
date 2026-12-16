//! Tests of `bookclerk_library::sql_plan`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::*;

use bookclerk_plugin_abi::{
    encoded_execute_request_bytes, DbCapabilities, ExecuteRequest, LimitExceeded, TypedDbStatement,
};
use exec::{execute_sql_on, execute_typed_on_open};
use guest_receipt::{unwrap_guest_typed_reply, wrap_guest_typed_request};

/// The library's `named` module, re-exported with its tests beside it.
pub mod named;

/// The library's `guest_receipt` module, re-exported with its tests beside it.
pub mod guest_receipt;
/// The library's `guest_stream` module, re-exported with its tests beside it.
pub mod guest_stream;
/// The parent module's tests, moved out of the library crate.
#[path = "sql_plan_limits_tests.rs"]
pub mod limits_tests;

/// The library's `conformance` module, re-exported with its tests beside it.
pub mod conformance;
