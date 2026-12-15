//! Router-driven tests of [`crate::library_link::join`] (`bookclerkd_link::library_link::join`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::join`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::join::*;

use std::sync::Arc;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use axum::Json;
use bookclerk_config::DatabasePluginKind;
use bookclerk_library::control_plane::{
    create_pending_join, finish_pending_join, list_library_links, open_pending_join, LiveTopic,
    NewPendingJoin, WindowSearch, WindowSnapshot,
};
use bookclerk_node_client::{
    apply_shared_branch_bootstrap, authorize_join, bootstrap_database_kind, inspect_library,
    install_problem, join_library, redeem_branch_code, redeem_shared_branch_code, refuse_cycle,
    refuse_loop, BranchRedeem, InspectedLibrary, JoinError,
};
use bookclerk_node_proto::{is_branch_name, ConnectionType, JOIN_CALLBACK_PATH};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;
use super::api::{link_json, shared_link_json};
use crate::api::AppState;
use crate::auth::UserCaller;
use crate::clerk_link::requests::ClerkRequestFrom;
use crate::node_api::branch::no_store;
use crate::node_api::branch::require_branch_admin;

pub(crate) mod tests;
