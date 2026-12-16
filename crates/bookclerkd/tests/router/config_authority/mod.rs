//! The daemon's `config_authority` module (`bookclerkd::config_authority`)
//! and its unit tests, which build the router and so run in this target
//! rather than in the daemon's own unit tests. Under this target
//! `crate::config_authority` is this module.

pub(crate) use bookclerkd::config_authority::*;

mod tests;
