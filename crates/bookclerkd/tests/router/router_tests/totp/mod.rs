//! Router-driven tests of [`crate::totp`] (`bookclerkd_auth::totp`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::totp`.

pub(crate) use bookclerkd_auth::totp::*;

mod tests;
