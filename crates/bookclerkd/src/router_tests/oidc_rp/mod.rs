//! Router-driven tests of [`crate::oidc_rp`] (`bookclerkd_auth::oidc_rp`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::oidc_rp`.

pub(crate) use bookclerkd_auth::oidc_rp::*;

use crate::api::AppState;
use bookclerk_config::oidc_secret_store_name;
use serde_json::Value;

mod http_tests;
