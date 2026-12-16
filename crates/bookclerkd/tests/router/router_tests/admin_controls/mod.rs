//! Router-driven tests of [`crate::admin_controls`] (`bookclerkd_auth::admin_controls`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::admin_controls`.

pub(crate) use bookclerkd_auth::admin_controls::*;

mod tests;
