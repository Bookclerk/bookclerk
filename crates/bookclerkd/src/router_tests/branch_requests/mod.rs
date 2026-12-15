//! Router-driven tests of [`crate::branch_requests`] (`bookclerkd_link::branch_requests`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::branch_requests`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::branch_requests::*;

use std::sync::Arc;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::control_plane::{
    notify_requests_queued, plan_branch_request, BranchRequestBody, MemberControl,
};
use bookclerk_library::{EnqueueJobSpec, JobKind, JobTrigger, LibraryError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use crate::api::AppState;
use crate::jobs::{admit, queue_limits, AdmitJob};

pub(crate) mod tests;
