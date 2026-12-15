//! Router-driven tests of [`crate::recovery_codes`] (`bookclerkd_auth::recovery_codes`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::recovery_codes`.

pub(crate) use bookclerkd_auth::recovery_codes::*;

mod tests;
