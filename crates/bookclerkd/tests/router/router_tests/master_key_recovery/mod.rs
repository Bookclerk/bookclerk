//! Router-driven tests of [`crate::master_key_recovery`] (`bookclerkd_auth::master_key_recovery`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::master_key_recovery`.

pub(crate) use bookclerkd_auth::master_key_recovery::*;

mod tests;
