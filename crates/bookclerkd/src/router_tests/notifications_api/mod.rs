//! Router-driven tests of [`crate::notifications_api`] (`bookclerkd_auth::notifications_api`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::notifications_api`.

pub(crate) use bookclerkd_auth::notifications_api::*;

#[cfg(test)]
use bookclerkd_core::route_budgets::is_deliverability_path;

mod tests;
