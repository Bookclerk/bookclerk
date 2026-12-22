//! `bookclerkd-link`: the daemon's links between libraries.
//!
//! What belongs here: library links (joining, consent, the catalog and
//! person syncs, interlibrary requests, the window mode, the copies a
//! branch takes from its libraries), clerk links, and branch and download
//! requests. It registers its own routes (`routes::route_groups`); the
//! daemon composes them into its router, and the tests that drive that
//! router stay there (its `router` test target).
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth`, `bookclerkd-works`,
//! `bookclerkd-media` and `bookclerkd-node` (the daemon crates before it in
//! the order `docs/internals/architecture.md` gives under *Daemon crates*),
//! never on a crate after it.

// Axum `Response` as handler `Err` exceeds Clippy's 128-byte `result_large_err` cap.
#![allow(clippy::result_large_err)]
// Pre-existing sites moved from `bookclerkd`, grandfathered until fixed:
// https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

pub mod branch_requests;
pub mod clerk_link;
pub mod download_requests;
pub mod library_link;
pub mod routes;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// The daemon modules these files name through `crate::`, now in
// `bookclerkd-core`.
#[allow(unused_imports)]
pub(crate) use bookclerkd_core::*;

// The auth modules these files name through `crate::`.
pub(crate) use bookclerkd_auth::auth;

// The works modules these files name through `crate::`.
pub(crate) use bookclerkd_works::library_works;

// The node modules these files name through `crate::`.
pub(crate) use bookclerkd_node::node_api;
