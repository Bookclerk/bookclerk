//! Router-driven tests of [`crate::oidc`] (`bookclerkd_auth::oidc`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::oidc`.

pub(crate) use bookclerkd_auth::oidc::*;

use crate::api::AppState;
use crate::auth::PORTAL_SESSION_COOKIE;
use axum::http::{header, StatusCode};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bookclerk_library::hash_token;
use chrono::{Duration as ChronoDuration, Utc};
use std::sync::Arc;
use uuid::Uuid;

mod grant_tests;
mod tests;
