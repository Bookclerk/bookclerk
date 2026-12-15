//! Router-driven tests of [`crate::node_api`] (`bookclerkd_node::node_api`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::node_api`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::node_api::*;

use crate::api::AppState;
use crate::auth::UserCaller;
use crate::config_authority::events_error;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_library::control_plane::{
    list_enrollment_links, load_branch_enrollment, mint_enrollment_link, redeem_enrollment_link,
    revoke_enrollment_link, revoke_node_credential, set_branch_enrollment_enabled,
    verify_library_owner, ConfigActor, EnrollmentActor, EnrollmentLink, EnrollmentSecret,
    NodeCredential, RedeemRequest,
};
use bookclerk_library::LibraryError;
pub(crate) use bookclerkd_core::node_gate::check_transport;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

pub(crate) mod branch;
pub(crate) mod clerk;
pub(crate) mod clerk_socket;
pub(crate) mod tests;
pub(crate) mod tls;
mod ws_tests;
