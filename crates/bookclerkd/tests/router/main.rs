//! Router-driven tests of the daemon's feature modules.
//!
//! Each folder under `router_tests` holds the tests of one module that
//! lives in a `bookclerkd-*` crate below the daemon but whose handlers the
//! daemon's router mounts, so the tests build that router. They are their
//! own test target, not part of the daemon's unit tests, so that no single
//! compiler process holds both (see `docs/contributing/ci.md`).
//!
//! The unit tests of the daemon's own `api` and `config_authority` modules
//! build the router too, so they run here as well, under the module paths
//! they had (`api::tests`, `config_authority::tests`).
//!
//! `websocket_trace_logs` checks the daemon's production log setup. It
//! needs a process without other tests' loggers, so it runs its body in a
//! child process; it lives here rather than in a test target of its own so
//! the test build links one daemon binary fewer.
//!
//! The crate root names every module the tests reach through `crate::` by
//! the path the daemon's own files use: the daemon's modules come from
//! `bookclerkd` (built with its `test-support` feature, which keeps the
//! OpenAPI contract check on the router), the feature modules from their
//! crates, and a module with tests here through its folder, which
//! re-exports the module and adds its `tests`.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]
// The same grandfathered sites as the daemon's own crate root, which these
// tests were compiled under before: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
// Axum `Response` as handler `Err` exceeds Clippy's 128-byte `result_large_err` cap.
#![allow(clippy::result_large_err)]

// Each module folder re-exports the module it tests, which is what
// `crate::<module>` names; a folder whose module no other test names leaves
// that re-export unused.
#[allow(unused_imports)]
mod router_tests;

mod api;
mod config_authority;
mod cover_routes;
mod route_access;
mod websocket_trace_logs;

pub(crate) use bookclerkd::{
    daemon_hooks, embedded, event_worker, job_handler, jobs, observability_fanout, openapi,
    plugin_installs,
};

pub(crate) use bookclerkd_core::{
    clerk_token, covers, cross_origin, http_error, live, node_queue, origin, patron_scopes,
    registry, request_queue_job,
};

pub(crate) use bookclerkd_media::{
    chapter_align, edition_match, intake, library_chapters, playback, player, samples, uploads,
};

pub(crate) use bookclerkd_works::{discover_jobs, follows, library_works, shows, wish_intake};

pub(crate) use bookclerkd_auth::oidc_verify;

pub(crate) use router_tests::{
    account_mail, auth, branch_requests, clerk_link, download_requests, library_link, node_api,
    oidc, recovery, recovery_codes, totp,
};
