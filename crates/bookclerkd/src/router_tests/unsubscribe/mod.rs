//! Router-driven tests of [`crate::unsubscribe`] (`bookclerkd_auth::unsubscribe`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::unsubscribe`.

pub(crate) use bookclerkd_auth::unsubscribe::*;

mod tests;
