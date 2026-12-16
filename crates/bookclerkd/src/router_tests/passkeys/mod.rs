//! Router-driven tests of [`crate::passkeys`] (`bookclerkd_auth::passkeys`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::passkeys`.

pub(crate) use bookclerkd_auth::passkeys::*;

use axum::http::StatusCode;
use serde_json::Value;
use url::Url;
use webauthn_rs::prelude::{CreationChallengeResponse, RequestChallengeResponse};

mod tests;
