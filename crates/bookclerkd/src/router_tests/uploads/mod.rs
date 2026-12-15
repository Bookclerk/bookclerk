//! Router-driven tests of the uploads routes ([`crate::uploads`]).

#![allow(unused_imports)]

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::jobs::{admit, queue_limits, AdmitJob};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::control_plane::{
    batch_exists, batch_members, cancel_batch, create_upload_batch, delete_finished_before,
    final_batches_on, first_active_owner, idle_upload_batches, load_batch,
    load_or_create_node_identity, mark_committed, parse_upload_manifest, parse_upload_offset,
    record_received, review_items, user_batches, CreateRefusal, IngestBatch, IngestBatchId,
    IngestMember, IngestSource, IngestState, ManifestError, UploadQuota,
};
use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, LibraryStore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;
use tracing::Instrument as _;

use crate::uploads::*;

mod tests;
