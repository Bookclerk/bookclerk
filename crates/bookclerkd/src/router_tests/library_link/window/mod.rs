//! Router-driven tests of [`crate::library_link::window`] (`bookclerkd_link::library_link::window`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::window`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::window::*;

use std::time::Duration;
use bookclerk_library::control_plane::{
    clear_window_books, discard_window_read, finish_window_read, load_library_link,
    record_window_page, window_read_stamp,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_client::HostClientHandle;
use tokio::sync::watch;

mod tests;
