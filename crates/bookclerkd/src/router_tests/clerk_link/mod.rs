//! Router-driven tests of [`crate::clerk_link`] (`bookclerkd_link::clerk_link`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::clerk_link`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::clerk_link::*;

use self::copies::GrantAsk;
use self::person::{PersonAsk, PersonPass, Step, PERSON_GAP, PERSON_POLL};
use crate::api::AppState;
use crate::live::CLOSE_UNAUTHORIZED;
use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_library::control_plane::{
    clerk_card_person_link, discard_window_read, finish_signed_out_patron_links,
    finish_window_read, list_clerk_links, list_patron_links, load_clerk_card, load_clerk_link,
    load_library_link, load_patron_card, load_patron_link, patron_person_link, record_window_page,
    sign_out_clerk_link, sign_out_patron_link, window_read_stamp, LibraryCard, LiveTopic,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_client::{DialError, OwnerEndpoint, OwnerSocket, SocketMessage as Message};
use bookclerk_node_proto::{
    parse_library_frame, ClerkFrame, ClerkTopic, LibraryFrame, WindowCursor, MAX_FRAME_BYTES,
};
use futures::{SinkExt as _, StreamExt as _};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

mod tests;
