//! Router-driven tests of [`crate::node_api::clerk`] (`bookclerkd_node::node_api::clerk`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::node_api::clerk`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::node_api::clerk::*;

use std::sync::Arc;
use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine as _;
use bookclerk_library::hash_token;
pub(crate) use bookclerk_node_proto::clerk_request_problem;
use bookclerk_node_proto::{
    canonical_origin, is_clerk_name, ClerkAuthorizeParams, ClerkScope, ClerkTokenAnswer,
    ClerkTokenRequest, ClerkUser, CLERK_CLIENT_ID, CLERK_CODE_TTL_SECS, CLERK_IDLE_DAYS,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;
use super::branch::{
    consent_error, consenting_user, no_store, owner_info, redirect_with, ConsentRedirect,
    ConsentingUser,
};
use super::check_transport;
use crate::api::AppState;
use crate::auth::UserCaller;

mod tests;
