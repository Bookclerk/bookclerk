//! Tests of `bookclerk_library::sql_plan::guest_stream`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::sql_plan::guest_stream::*;

use super::guest_receipt::{
    check_read_only_prior, guest_request_is_read_only, unwrap_guest_typed_reply,
    wrap_guest_typed_request, WRAP_PREFIX,
};
use super::reply::{db_value_cell_len, effective_row_cap};
use bookclerk_plugin_abi::{
    DbCapabilities, DbColumn, DbResultSelection, DbRow, DbTiming, ExecuteFrames, ExecuteRequest,
    ExecuteStream, ExecuteStreamFrame, ExecuteStreamWriter, GuestSqlPolicy, LimitExceeded,
    PluginError,
};

/// The parent module's tests, moved out of the library crate.
#[path = "guest_stream_tests.rs"]
pub mod tests;
