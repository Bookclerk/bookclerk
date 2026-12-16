//! Router-driven tests of the player routes ([`crate::player`]).

#![allow(unused_imports)]

use crate::api::AppState;
use crate::openapi::{Access, RouteGroup};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bookclerk_library::{hash_token, LibraryStore, UserRecord, UserStatus, WorkScope};
use bookclerk_player_api::request::{parse_bearer, parse_card_token};
use std::sync::Arc;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use zeroize::Zeroizing;

use crate::player::*;

mod tests;
