//! Router-driven tests of [`crate::library_link::catalog_lookup`] (`bookclerkd_link::library_link::catalog_lookup`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::catalog_lookup`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::catalog_lookup::*;

use anyhow::Context as _;
use bookclerk_library::control_plane::{answer_questions, load_library_link};
use bookclerk_library::LibraryStore;
use bookclerk_node_client::HostClientHandle;
use bookclerk_node_proto::{LookupAnswer, MAX_FRAME_BYTES};
use std::time::Duration;
use tokio::sync::{broadcast, watch};

mod tests;
