//! Tests of `bookclerk_library::config_documents::patron_scope`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::config_documents::patron_scope::*;

use super::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument,
};
use super::{document, ConfigActor, ConfigurationDocument, VerifiedPatronAdministrator};
use crate::entities::patron_scopes;
use crate::error::{LibraryError, Result};
use crate::models::{UserRecord, UserRole, UserStatus};
use crate::store::LibraryStore;
use crate::store_support::batch::{self, int, text};
use crate::{EntityKind, WorkFacet, WorkScope};
use chrono::Utc;
use sea_orm::EntityTrait;
use serde::Serialize;
use std::collections::BTreeSet;

/// The parent module's tests, moved out of the library crate.
#[path = "patron_scope_tests.rs"]
pub mod tests;
