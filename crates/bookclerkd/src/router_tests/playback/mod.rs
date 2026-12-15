//! Router-driven tests of the playback routes ([`crate::playback`]).

#![allow(unused_imports)]

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, caller_user_id, read_failed, require_in_scope};
use crate::node_api::copies::serve_file;
use crate::node_api::uploads::{owner_destinations, OwnerDestination};
use axum::extract::{FromRequest, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::control_plane::{
    authorize_playback, load_or_create_node_identity, plan_playback, PlaybackPlan, PlaybackTrack,
};
use bookclerk_library::{
    parse_progress_cursor, parse_track_path, progress_cursor_token, Bookmark, BookmarkEditBody,
    EntityKind, LibraryError, LibraryStore, NewBookmarkBody, NewPlaybackSession, OpenSessionBody,
    PlaybackChange, PlaybackEdition, PlaybackEvent, PlaybackMs, PlaybackProgress, PlaybackSession,
    PlaybackSyncBody, ProgressEditBody, MAX_PLAYBACK_BODY_BYTES, MAX_PLAYBACK_SYNC_BYTES,
    MAX_PLAYBACK_TRACKS,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::playback::*;

mod tests;
