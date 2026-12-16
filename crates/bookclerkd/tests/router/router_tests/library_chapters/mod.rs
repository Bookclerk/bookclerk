//! Router-driven tests of the library chapters routes ([`crate::library_chapters`]).

#![allow(unused_imports)]

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, require_in_scope};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{
    parse_chapter_edit_request, parse_chapter_pin_request, resolve_chapters, Chapter, ChapterClaim,
    ChapterClaimWrite, ChapterEditBody, ChapterPinBody, ChapterSource, ChapterSourceKind,
    EditionChapters, EntityKind, LibraryError, LibraryStore, MAX_CHAPTER_EDIT_BYTES,
    MAX_CHAPTER_PIN_BYTES,
};
use serde::Serialize;
use std::sync::Arc;

use crate::library_chapters::*;

mod tests;
