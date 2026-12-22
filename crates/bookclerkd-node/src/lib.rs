//! `bookclerkd-node`: the daemon's node API and relay ingress.
//!
//! What belongs here: the node API that branches, clerks and hosts reach
//! (enrollment, the node socket, offers, copies, uploads, the node API's
//! TLS listener) and the relay ingress. It registers its own routes
//! (`routes::route_groups`; the node API's own router is `node_api::node_routes`);
//! the daemon composes them into its router, and the tests that drive that
//! router stay there (its `router` test target). The node-to-node frames and request bodies it
//! takes are decoded by sans-IO functions in `bookclerk-node-proto` and
//! `bookclerk-library`, which the fuzz targets in `fuzz/` drive.
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth`, `bookclerkd-works`
//! and `bookclerkd-media` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it.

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

pub mod ingress;
pub mod node_api;
pub mod routes;

// The daemon modules these files name through `crate::`, now in
// `bookclerkd-core`.
#[allow(unused_imports)]
pub(crate) use bookclerkd_core::*;

// The auth modules these files name through `crate::`.
pub(crate) use bookclerkd_auth::{auth, passkeys, totp};

// The works modules these files name through `crate::`.
pub(crate) use bookclerkd_works::discover_jobs;
