//! Router-driven tests of [`crate::recovery`] (`bookclerkd_auth::recovery`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::recovery`.

pub(crate) use bookclerkd_auth::recovery::*;

mod tests;
