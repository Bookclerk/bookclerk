//! Router-driven tests of [`crate::auth`] (`bookclerkd_auth::auth`): the
//! daemon's router mounts its handlers, so the tests that send requests
//! through it stay here. Under `cfg(test)` this module is `crate::auth`.

pub(crate) use bookclerkd_auth::auth::*;

use axum::extract::connect_info::ConnectInfo;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bookclerk_library::{hash_token, UserRole, UserStatus};
use chrono::{Duration as ChronoDuration, Utc};
use std::net::SocketAddr;
use std::sync::Arc;

pub(crate) mod tests;
