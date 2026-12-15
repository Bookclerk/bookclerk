//! Router-driven tests of [`crate::library_link`] (`bookclerkd_link::library_link`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::*;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use bookclerk_library::control_plane::{
    acquire_lease, current_process_incarnation, leave_library_link, list_library_links,
    load_library_link, load_library_link_keys, load_or_create_node_identity,
    mark_library_link_revoked, release_lease, remote_job_fence, renew_lease, LibraryLease,
    LibraryLink, NodeSampler,
};
use bookclerk_library::{JobKind, JobPayload, LibraryStore};
use bookclerk_node_client::{
    ClientExit, ClientTiming, HostClient, HostClientConfig, HostClientHandle, HostJobCtx,
    HostJobError, HostJobRunner,
};
use bookclerk_node_proto::Body;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use crate::api::AppState;
use crate::job_handler::{JobCommand, JobExecCtx, JobTransport};
use self::remote_bindings::{host_job_bindings, RemoteCatalog};

mod tests;
pub(crate) mod api;
pub(crate) mod catalog_lookup;
pub(crate) mod catalog_sync;
pub(crate) mod join;
pub(crate) mod linked_feed;
pub(crate) mod person_sync;
pub(crate) mod requests;
pub(crate) mod window;
