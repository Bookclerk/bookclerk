//! Router-driven tests of the samples routes ([`crate::samples`]).

#![allow(unused_imports)]

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::read_failed;
use crate::node_api::uploads::owner_destinations;
use crate::playback::{edition_in_scope, listener, playable_here};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_cover::token::is_coverable;
use bookclerk_integrations::MediaBodyEvent;
use bookclerk_library::control_plane::plan_playback;
use bookclerk_media::SampleCodec;
use bookclerk_node_proto::{parse_copy_range, CopyRange};
use bookclerk_storage::StorageBackend;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::samples::*;

mod tests;
