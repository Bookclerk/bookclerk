//! Tests of `bookclerk_library::sql_plan` that need the store's test helpers.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::*;

/// The library's `guest_receipt` module, re-exported with its tests beside it.
pub mod guest_receipt;

use bookclerk_plugin_abi::{
    encoded_execute_request_bytes, DbCapabilities, ExecuteRequest, LimitExceeded, TypedDbStatement,
};
use exec::execute_sql_on;
use guest_receipt::{unwrap_guest_typed_reply, wrap_guest_typed_request};
