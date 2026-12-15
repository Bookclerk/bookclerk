//! Router-driven tests of the `/api/live` socket and the operator feed
//! ([`crate::live`]).

use std::collections::BTreeSet;

use bookclerk_library::control_plane::LiveTopic;
use futures::{SinkExt as _, StreamExt as _};

use crate::api::AppState;
use crate::live::*;

mod tests;
