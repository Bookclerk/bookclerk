//! Router-driven tests of [`crate::library_link::api`] (`bookclerkd_link::library_link::api`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::api`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::api::*;

use std::collections::BTreeSet;
use std::sync::Arc;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::control_plane::{
    list_library_links, list_remote_plugin_consents, load_library_link, revoke_remote_plugin,
    LibraryLink, RemoteApprover, RemotePluginConsent,
};
use bookclerk_plugin_host::{
    approve_remote_request, remote_row_changes, remote_row_consent_state, RemoteApprovalError,
    RemoteNarrowing,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use super::consent::notify_consent_changed;
use crate::api::AppState;
use crate::config_authority::events_error;

mod tests;
