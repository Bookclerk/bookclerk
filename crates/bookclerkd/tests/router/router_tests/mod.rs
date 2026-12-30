//! Tests that drive the daemon's router for code that lives in the
//! `bookclerkd-*` crates below it. The router is built here, so a test that
//! sends requests through it stays in `bookclerkd` while the code it covers
//! moves down; each area's folder names the module it tests.

pub(crate) mod account_mail;
pub(crate) mod admin_controls;
pub(crate) mod auth;
mod book_pages;
pub(crate) mod branch_requests;
pub(crate) mod clerk_link;
mod collections;
mod connected_services;
mod discover_jobs;
pub(crate) mod download_requests;
mod engagement;
mod entity_pages;
mod follows;
mod free_titles;
pub(crate) mod ingress;
mod library_chapters;
mod library_evidence;
pub(crate) mod library_link;
mod library_overrides;
mod library_transcripts;
mod library_works;
mod live;
pub(crate) mod local_identity;
pub(crate) mod local_wake;
pub(crate) mod master_key_recovery;
pub(crate) mod node_api;
pub(crate) mod notifications_api;
pub(crate) mod oidc;
pub(crate) mod oidc_rp;
pub(crate) mod passkeys;
pub(crate) mod password_reset;
mod patron_scopes;
mod playback;
mod player;
mod plugin_names;
pub(crate) mod profile;
pub(crate) mod recovery;
pub(crate) mod recovery_codes;
mod request_queue;
mod samples;
mod sign_in_throttle;
mod store_connect;
mod theme;
pub(crate) mod totp;
pub(crate) mod unsubscribe;
mod uploads;
mod work_copies;
mod work_tags;
