//! Tests of `bookclerk_library::store::library_model`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::library_model::*;

use super::listing_reads::{
    edition_identifier_key, work_identifier_key, ListingPage, ListingPool, SnapshotReader,
};
use super::work_texts::WorkTexts;
use super::{now_str, parse_dt, LibraryStore, NewBook};
use crate::atomic_status;
use crate::entities::{
    credits, edition_identifiers, editions, expressions, series_entries, store_listings,
    work_identifiers, works,
};
use crate::error::{LibraryError, Result};
use crate::library_link::{
    ContributorRow, CreditBatchParams, CreditRow, EntityStoreIdRow, LinkConflictRow,
    LinkEditionFill, LinkEditionRow, LinkEvent, LinkExpressionFill, LinkExpressionRow,
    LinkHoldingRow, LinkIdentifierRow, LinkWorkIdentifierRow, LinkWorkMatchKey, LinkWorkParent,
    LinkWorkRow, ListingLinkParams, SeriesEntryRow, SeriesRow,
};
use crate::models::WorkRecord;
use crate::AtomicTxnBackend as _;
use crate::EntityKind;
use bookclerk_resolve as resolve;
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

/// The parent module's tests, moved out of the library crate.
#[path = "library_model_tests.rs"]
pub mod store_tests;

/// Tests of whose word a listing is (the `vouched` columns).
#[path = "reporters_tests.rs"]
pub mod reporters_tests;
