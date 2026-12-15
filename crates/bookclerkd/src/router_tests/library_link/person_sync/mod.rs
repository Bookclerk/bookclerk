//! Router-driven tests of [`crate::library_link::person_sync`] (`bookclerkd_link::library_link::person_sync`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::person_sync`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::person_sync::*;

use crate::node_api::host_person::{now_ms, origin};
use anyhow::Context as _;
use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_library::control_plane::load_library_link;
use bookclerk_library::LibraryStore;
use bookclerk_node_client::HostClientHandle;
use std::time::Duration;
use tokio::sync::{broadcast, watch};

mod tests;
