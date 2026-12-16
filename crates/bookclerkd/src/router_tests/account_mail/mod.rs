//! Router-driven tests of [`crate::account_mail`] (`bookclerkd_auth::account_mail`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::account_mail`.

pub(crate) use bookclerkd_auth::account_mail::*;

pub(crate) mod tests;
