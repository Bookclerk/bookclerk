//! Tests of `bookclerk_library::config_documents::documents`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::config_documents::documents::*;

use super::batch::{self, exec, int, query, request, text};
use crate::entities::{bookclerk_receipts, configuration_document_parts, configuration_documents};
use crate::error::{LibraryError, Result};
use crate::models::{UserRole, UserStatus};
use crate::store::LibraryStore;
use crate::EntityKind;
use bookclerk_plugin_abi::TypedDbStatement;
use chrono::{Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The parent module's tests, moved out of the library crate.
#[path = "documents_tests.rs"]
pub mod tests;
