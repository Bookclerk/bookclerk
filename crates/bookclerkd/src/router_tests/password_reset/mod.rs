//! Router-driven tests of [`crate::password_reset`] (`bookclerkd_auth::password_reset`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::password_reset`.

pub(crate) use bookclerkd_auth::password_reset::*;

mod tests;
