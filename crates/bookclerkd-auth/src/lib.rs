//! `bookclerkd-auth`: the daemon's sign-in, sessions and accounts.
//!
//! What belongs here: who signs in and how: operator and portal login, passkeys and TOTP, OIDC (as provider and relying party), recovery, password reset, profiles, account mail, unsubscribe, master-key recovery, admin controls and notification settings. It registers its own
//! routes (`routes::route_groups`); the router that mounts them is the
//! daemon's (`bookclerkd`), so the tests that drive a request through it
//! live there too.
//!
//! It may depend on `bookclerkd-core` (the daemon crates before it in the order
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

pub mod account_mail;
pub mod admin_controls;
pub mod auth;
pub mod branch_authorize;
pub mod connected_services;
pub mod local_identity;
pub mod local_wake;
pub mod master_key_recovery;
pub mod notifications_api;
pub mod notify_jobs;
pub mod oidc;
pub mod oidc_rp;
pub mod oidc_signing;
pub mod oidc_verify;
pub mod passkeys;
pub mod password_reset;
#[cfg(target_os = "linux")]
mod peer_user;
pub mod portal_gate;
pub mod profile;
pub mod recovery;
pub mod recovery_codes;
pub mod routes;
pub mod totp;
pub mod unsubscribe;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// The daemon paths the moved modules still name, kept so they read as they
// did in `bookclerkd`.
#[cfg(any(test, feature = "test-support"))]
use bookclerkd_core::samples;
use bookclerkd_core::{
    api, clerk_token, covers, http_error, job_handler, jobs, openapi, origin, patron_scopes,
};

/// See the `use` above: the daemon path of the capacity shares.
#[cfg(any(test, feature = "test-support"))]
mod library_link {
    pub(crate) use bookclerkd_core::capacity;
}

/// See the `use` above: the node API's request checks the OIDC provider
/// runs before forwarding a branch or clerk authorization.
mod node_api {
    /// See [`super::node_api`].
    pub(crate) mod branch {
        pub(crate) use crate::branch_authorize::{branch_request_problem, parse_branch_query};
    }

    /// See [`super::node_api`].
    pub(crate) mod clerk {
        pub(crate) use bookclerk_node_proto::{clerk_request_problem, parse_clerk_query};
    }
}
