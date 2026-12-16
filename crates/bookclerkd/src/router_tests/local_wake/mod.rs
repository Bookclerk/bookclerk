//! Router-driven tests of [`crate::local_wake`] (`bookclerkd_auth::local_wake`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::local_wake`.

pub(crate) use bookclerkd_auth::local_wake::*;

mod tests;
