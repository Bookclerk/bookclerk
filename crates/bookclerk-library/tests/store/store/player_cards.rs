//! Tests of `bookclerk_library::store::player_cards`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::player_cards::*;

/// The parent module's tests, moved out of the library crate.
#[path = "player_cards_tests.rs"]
pub mod tests;

use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::{player_card_tokens, player_passwords, portal_sessions};
use crate::error::{LibraryError, Result};
use crate::models::{PortalIdentity, PortalSessionKind};
use crate::store_support::{batch, read_paged};
use bookclerk_plugin_abi::TypedDbStatement;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
