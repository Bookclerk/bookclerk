//! Router-driven tests of [`crate::library_link::linked_feed`] (`bookclerkd_link::library_link::linked_feed`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::linked_feed`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::linked_feed::*;

use super::person_sync::library_link;
use crate::api::AppState;
use crate::node_api::host_linked_feed::{link_labels, queue_rank};
use crate::node_api::host_person::origin;
use anyhow::Context as _;
use bookclerk_library::control_plane::load_library_link;
use bookclerk_library::LibraryStore;
#[cfg(doc)]
use bookclerk_library::LINKED_FEED_EVERY;
use bookclerk_node_client::HostClientHandle;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

mod tests;
