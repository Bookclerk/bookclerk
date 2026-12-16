//! Router-driven tests of [`crate::profile`] (`bookclerkd_auth::profile`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::profile`.

pub(crate) use bookclerkd_auth::profile::*;

mod tests;
