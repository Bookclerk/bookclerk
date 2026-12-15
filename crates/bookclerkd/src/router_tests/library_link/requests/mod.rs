//! Router-driven tests of [`crate::library_link::requests`] (`bookclerkd_link::library_link::requests`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::requests`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::requests::*;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use bookclerk_library::control_plane::{
    load_library_link, record_link_request, title_for_request, LibraryLink, ScanRequester,
};
use bookclerk_library::{AcquireStatus, AcquireTitle, JobTrigger, LibraryStore};
use bookclerk_node_client::{HostClientHandle, OwnerCallError};
use bookclerk_node_proto::{BranchRequest, RequestOutcome};
use tokio::sync::{broadcast, watch};
use crate::api::AppState;

mod tests;
