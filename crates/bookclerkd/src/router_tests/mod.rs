//! Tests that drive the daemon's router for code that lives in the
//! `bookclerkd-*` crates below it. The router is built here, so a test that
//! sends requests through it stays in `bookclerkd` while the code it covers
//! moves down; each area's folder names the module it tests.

mod live;
mod patron_scopes;
mod request_queue;
