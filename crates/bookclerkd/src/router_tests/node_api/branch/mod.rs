//! Router-driven tests of [`crate::node_api::branch`] (`bookclerkd_node::node_api::branch`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::node_api::branch`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::node_api::branch::*;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_config::DatabasePluginKind;
use bookclerk_config::NodeApiMode;
use bookclerk_library::control_plane::{
    accounts_to_carry_where, authorized_enrollment_link, branch_title_counts, check_redeem_request,
    enrollment_link_brings_accounts, library_ancestry, list_nodes, load_branch_enrollment,
    load_library_row, load_node_credential, member_accounts, record_accounts_sent,
    record_authorized_enrollment_link, redeem_enrollment_link_as, remove_detached_branch_titles,
    set_branch_enrollment_enabled, set_branch_members_books, verify_library_owner, ConfigActor,
    EnrolledNode, NodeKind, RedeemRequest,
};
use bookclerk_library::{hash_token, LibraryError, UserStatus};
use bookclerk_node_proto::{
    canonical_origin, is_branch_name, pkce_challenge, seal_account_bundle,
    seal_shared_branch_bootstrap, AccountBundle, ConnectionType, OAuthEnrollAnswer,
    OAuthEnrollRequest, OwnerInfo, SecretValue, SharedBranchBootstrap, SharedBranchDatabase,
    ACCOUNT_BUNDLE_VERSION, BRANCH_CLIENT_ID, BRANCH_CODE_TTL_SECS,
    SHARED_BRANCH_BOOTSTRAP_VERSION,
};
use bookclerk_plugin_host::CredentialSharing;
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;
use super::{check_transport, decode_key, enroll_error, redeem_answer};
use crate::api::AppState;
use crate::auth::{constant_time_eq, UserCaller};
pub(crate) use bookclerkd_auth::branch_authorize::{branch_request_problem, BranchAuthorizeParams};

pub(crate) mod tests;
pub(crate) mod shared_branch_tests;
