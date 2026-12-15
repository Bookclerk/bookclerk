//! Router-driven tests of [`crate::library_link::catalog_sync`] (`bookclerkd_link::library_link::catalog_sync`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::library_link::catalog_sync`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_link::library_link::catalog_sync::*;

use crate::api::AppState;
use anyhow::Context as _;
use bookclerk_library::control_plane::{
    forwardable_branch_title, forwardable_branch_title_keys_page, load_library_link,
    set_library_link_ancestry, ForwardableBranchKey, ForwardableBranchTitle, OwnerShareFilter,
    FORWARDABLE_KEYS_MAX_PAGE,
};
use bookclerk_library::{
    AcquireStatus, AcquireTitle, AcquiredTitleKey, LibraryStore, ACQUIRED_KEYS_MAX_PAGE,
};
use bookclerk_node_client::{
    CatalogSession, HostClientHandle, OfferCommit, OwnerCallError, UploadSource,
};
use bookclerk_node_proto::{
    is_storage_key, CatalogFile, CatalogMetadata, CatalogRef, CatalogTitle, OfferedFile,
    UploadProbe, MAX_CATALOG_BATCH_TITLES, MAX_UPLOAD_FILES,
};
use bookclerk_storage::StorageBackend;
use chrono::{DateTime, Utc};
use sha2::Digest as _;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::AsyncReadExt as _;
use tokio::sync::watch;

mod tests;
