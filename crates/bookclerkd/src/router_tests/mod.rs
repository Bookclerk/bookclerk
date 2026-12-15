//! Tests that drive the daemon's router for code that lives in the
//! `bookclerkd-*` crates below it. The router is built here, so a test that
//! sends requests through it stays in `bookclerkd` while the code it covers
//! moves down; each area's folder names the module it tests.

mod collections;
mod discover_jobs;
mod entity_pages;
mod follows;
mod library_chapters;
mod library_overrides;
mod library_works;
mod live;
mod patron_scopes;
mod playback;
mod player;
mod request_queue;
mod samples;
mod uploads;
mod work_tags;
