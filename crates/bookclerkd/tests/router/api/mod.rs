//! The daemon's `api` module (`bookclerkd::api`) and its unit tests, which
//! build the router and so run in this target rather than in the daemon's
//! own unit tests. Under this target `crate::api` is this module.

pub(crate) use bookclerkd::api::*;

// What the tests reach through `super::` that `api.rs` only imports.
use bookclerk_control_plane::ScanRequester;

mod instance_settings_tests;
mod tests;
