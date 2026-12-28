//! `bookclerkd-core`: what every part of the daemon builds on.
//!
//! The daemon is split into crates in one dependency order (see
//! `docs/internals/architecture.md`, *Daemon crates*):
//! `bookclerkd-core` < `bookclerkd-auth` < `bookclerkd-works` <
//! `bookclerkd-media` < `bookclerkd-node` < `bookclerkd-link` < `bookclerkd`.
//! A crate may use only those before it. This one is first, so it names no
//! other daemon crate.
//!
//! What belongs here: the shared daemon state ([`api::AppState`]) and the
//! types of its fields, who a request's caller is and how a session is
//! resolved ([`auth`]), admitting work to the durable job queue
//! ([`jobs`]) and the context a job handler runs under
//! ([`job_handler::JobExecCtx`]), the HTTP error, origin and cache helpers
//! every handler uses, the OpenAPI pieces handlers name ([`openapi`]), and
//! shared test support (`test_support`, behind the `test-support`
//! feature). Route handlers, workers and the job executors live in the
//! crates above.
//!
//! Where code here must reach behavior that lives above it, the daemon
//! registers it on the state as [`hooks::DaemonHooks`] instead.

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

pub mod account_throttle;
pub mod api;
pub mod auth;
pub mod avatars;
pub mod cache_policy;
pub mod capacity;
pub mod catalog_lookup;
pub mod clerk_token;
pub mod config_authority;
pub mod consent_scopes;
pub mod covers;
pub mod cross_origin;
pub mod csrf;
pub mod cut_off;
pub mod discover_options;
pub mod embedded;
pub mod event_worker;
pub mod hooks;
pub mod http_error;
pub mod idle_wait;
pub mod job_alerts;
pub mod job_handler;
pub mod job_worker;
pub mod jobs;
pub mod live;
pub mod media_capabilities;
pub mod node_gate;
pub mod node_queue;
pub mod node_sessions;
pub mod node_transport;
pub mod openapi;
pub mod origin;
pub mod patron_scopes;
pub mod patron_sharing;
pub mod personal_sync;
pub mod plugin_names;
pub mod registry;
pub mod remote_bindings;
pub mod request_queue_job;
pub mod restart;
pub mod route_budgets;
pub mod routes;
pub mod samples;
pub mod second_factor;
pub mod single_flight;
pub mod store_sync;
pub mod taste_jobs;
pub mod taste_profiles;
pub mod work_vectors;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// The daemon paths that code moved here still names, kept so the moved
/// files read as they did in `bookclerkd`.
mod library_link {
    pub(crate) use crate::{capacity, remote_bindings};
}

/// See [`library_link`].
mod discover_jobs {
    pub(crate) use crate::discover_options::discover_options;
}

/// See [`library_link`].
mod node_api {
    pub(crate) use crate::node_gate::check_transport;

    /// See [`super::library_link`].
    #[cfg(test)]
    pub(crate) mod tests {
        pub(crate) use crate::test_support::test_state;
    }

    /// See [`super::library_link`].
    pub(crate) mod ws {
        pub(crate) use crate::node_sessions::close_node_sessions;
    }
}

/// See [`library_link`].
mod totp {
    pub(crate) use crate::second_factor::enrollment_blocks;
}

/// See [`library_link`].
mod profile {
    pub(crate) use crate::avatars::{avatar_source_wire, gravatar_hash_for};
}

/// See [`library_link`].
mod taste_radar {
    pub(crate) use crate::taste_profiles::ProfileCache;
}
