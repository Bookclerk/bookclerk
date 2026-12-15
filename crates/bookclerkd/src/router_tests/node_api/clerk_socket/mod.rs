//! Router-driven tests of [`crate::node_api::clerk_socket`] (`bookclerkd_node::node_api::clerk_socket`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::node_api::clerk_socket`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::node_api::clerk_socket::*;

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tracing::Instrument as _;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_library::control_plane::{
    changed_topics, person_books_page, CopyListing, LiveTopic, OpenedCopy,
};
use bookclerk_node_proto::{
    parse_clerk_frame, ClerkFrame, ClerkScope, ClerkSocketError, ClerkTopic, LibraryFrame,
    CLERK_CONNECT_PATH, CLERK_SUBPROTOCOL, MAX_CLERK_FRAME_BYTES,
};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::json;
use tokio::sync::{broadcast, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;
use crate::api::AppState;
use crate::auth::{resolve_card, resolve_card_in, CardLookup};
use crate::clerk_token::{clerk_token_from_headers, HeldClerkToken};
use crate::live::{
    read_revisions, subscribe_pokes, CLOSE_UNAUTHORIZED, IDLE_TIMEOUT, PING_INTERVAL,
    POLL_INTERVAL, REAUTH_INTERVAL, REAUTH_RETRY_DELAY,
};

mod tests;
