//! Tests of `bookclerk_library::store`, run as an integration-test target.
//!
//! The modules below were the store's unit tests. They keep their file names
//! and their `super::*` / `crate::` paths: this module re-exports the store
//! (and the crate root re-exports the library), so those paths resolve to the
//! same items as before.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::*;

mod account_mail_tests;
mod entity_identity_tests;
mod notifications_tests;
mod notify_reports_tests;
mod oidc_grants_tests;
mod paging_tests;
mod patron_activity_tests;
mod personal_events_tests;
mod plugin_fingerprints_tests;
mod plugin_library_tests;
mod plugin_listings_tests;
mod plugin_vectors_tests;
mod recovery_codes_tests;
mod recovery_requests_tests;
/// The store's own tests, and helpers the other test modules share.
pub mod tests;

/// The library's `activity` module, re-exported with its tests beside it.
pub mod activity;
/// The library's `catalog_listings` module, re-exported with its tests beside it.
pub mod catalog_listings;
/// The library's `chapters` module, re-exported with its tests beside it.
pub mod chapters;
/// The library's `cover_fingerprints` module, re-exported with its tests beside it.
pub mod cover_fingerprints;
/// The library's `destination_objects` module, re-exported with its tests beside it.
pub mod destination_objects;
/// The library's `entity_pages` module, re-exported with its tests beside it.
pub mod entity_pages;
/// Joining rows that are one person, series or book.
pub mod entity_reconcile;
/// The library's `event_outbox` module, re-exported with its tests beside it.
pub mod event_outbox;
/// The library's `evidence_checks` module, re-exported with its tests beside it.
pub mod evidence_checks;
/// The library's `file_fingerprints` module, re-exported with its tests beside it.
pub mod file_fingerprints;
/// The library's `follows` module, re-exported with its tests beside it.
pub mod follows;
/// The library's `library_index` module, re-exported with its tests beside it.
pub mod library_index;
/// The tests of the library's `library_stats` module.
pub mod library_stats;
/// The tests of the library's `listening_history` module.
pub mod listening_history;
/// The library's `listening_stats` module, re-exported with its tests beside it.
pub mod listening_stats;
/// The tests of the library's `patron_places` module.
pub mod patron_places;
/// The library's `patron_reviews` module, re-exported with its tests beside it.
pub mod patron_reviews;
/// The library's `person_records` module, re-exported with its tests beside it.
pub mod person_records;
/// The library's `playback` module, re-exported with its tests beside it.
pub mod playback;
/// The tests of the library's `playback_queue` module.
pub mod playback_queue;
/// The library's `player_cards` module, re-exported with its tests beside it.
pub mod player_cards;
/// The library's `player_catalog` module, re-exported with its tests beside it.
pub mod player_catalog;
/// The books of a series.
pub mod series_books;
/// The library's `series_siblings` module, re-exported with its tests beside it.
pub mod series_siblings;
/// The library's `store_entities` module, re-exported with its tests beside it.
pub mod store_entities;
/// The library's `store_personal` module, re-exported with its tests beside it.
pub mod store_personal;
/// The library's `taste_choices` module, re-exported with its tests beside it.
pub mod taste_choices;
/// The library's `taste_rows` module, re-exported with its tests beside it.
pub mod taste_rows;
/// The library's `transcript_words` module, re-exported with its tests beside it.
pub mod transcript_words;
/// The library's `transcripts` module, re-exported with its tests beside it.
pub mod transcripts;
/// The library's `work_search` module, re-exported with its tests beside it.
pub mod work_search;
/// The library's `work_tags` module, re-exported with its tests beside it.
pub mod work_tags;

use crate::entities::{
    account_links, accounts, claim_tickets, encrypted_secrets, ignored_titles, library_work_rows,
    listening_progress, oidc_auth_codes, oidc_clients, oidc_refresh_tokens, oidc_rp_states,
    operator_sessions, portal_identities, portal_sessions, saved_filters, security_audit_events,
    title_request_sources, title_requests, user_invites, user_preferences, users,
    webauthn_challenges, webauthn_credentials,
};
use crate::error::{LibraryError, Result};
use crate::models::{
    user_prefs_key, AccountRecord, AcquireStatus, AcquireStatusCounts, DiscoverLayout,
    GlobalQueueEntry, LibraryLayout, ListeningProgressRecord, OidcClientRecord, PortalIdentity,
    QueueWisher, RequestStatus, StoreSearchLayout, StoredPasskey, TasteChart, TitleRequestRecord,
    TitleRequestSourceRecord, UserPreferences, UserRecord, UserRole, UserStatus,
};
use crate::store_support::{batch, Bump, LiveTopic};
use crate::AtomicTxnBackend;
use crate::EntityKind;
use chrono::Utc;
use library_model::{holding_from_book, listing_from_book, WorkEnrichment};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;
/// The library's `acquire_title` module, re-exported with its tests beside it.
pub mod acquire_title;
/// The library's `discover` module, re-exported with its tests beside it.
pub mod discover;
/// The library's `holdings` module, re-exported with its tests beside it.
pub mod holdings;
/// The library's `library_model` module, re-exported with its tests beside it.
pub mod library_model;
/// The library's `person_profiles` module, re-exported with its tests beside it.
pub mod person_profiles;
/// The library's `recording_tracks` module, re-exported with its tests beside it.
pub mod recording_tracks;
/// The library's `retention` module, re-exported with its tests beside it.
pub mod retention;
/// The library's `taste_titles` module, re-exported with its tests beside it.
pub mod taste_titles;
/// The library's `user_title_state` module, re-exported with its tests beside it.
pub mod user_title_state;
/// The library's `work_join` module, re-exported with its tests beside it.
pub mod work_join;
/// The library's `work_passages` module, re-exported with its tests beside it.
pub mod work_passages;
/// The library's `work_split` module, re-exported with its tests beside it.
pub mod work_split;
/// The library's `work_texts` module, re-exported with its tests beside it.
pub mod work_texts;
