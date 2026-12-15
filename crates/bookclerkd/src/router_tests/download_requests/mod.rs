//! Router-driven tests of [`crate::download_requests`] (`bookclerkd_link::download_requests`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::download_requests`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::download_requests::*;

use std::sync::Arc;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::control_plane::{
    plan_download_request, DownloadRequestBody, MemberControl, ScanRequester,
};
use bookclerk_library::{JobTrigger, LibraryError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use crate::api::AppState;
use crate::jobs::{enqueue_acquire, AcquireAsk, AdmitJob, JobUnroutable};

pub(crate) mod tests;
