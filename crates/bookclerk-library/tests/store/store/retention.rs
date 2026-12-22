//! Tests of `bookclerk_library::store::retention`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::retention::*;

use super::LibraryStore;
use crate::entities::{
    bookclerk_receipts, claim_tickets, configuration_audit, configuration_changes, copy_grants,
    edition_files, node_enrollment_links, node_upload_sessions, nodes, oidc_auth_codes,
    oidc_refresh_tokens, portal_sessions, security_audit_events, user_invites,
};
use crate::error::{LibraryError, Result};
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};

/// The parent module's tests, moved out of the library crate.
#[path = "retention_tests.rs"]
pub mod tests;
