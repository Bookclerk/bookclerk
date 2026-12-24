//! What the patrons of a library may see of each other: whether the player
//! shows how far the others are in the same book
//! (`docs/server/playback.md`), whether a book's page shows the reviews they
//! wrote, and whether the Stats page shows their listening
//! (`docs/server/stats.md`).
//!
//! The library-wide switches are the `core.patron_sharing` library document,
//! each on until an Owner or Administrator turns it off. Each patron's own
//! choice, which hides them from the others and the others from them, is a
//! row the library store keeps
//! ([`LibraryStore::set_shares`]). A thing is shown only while both allow
//! it, and what may be shown is worked out on the server
//! ([`LibraryStore::patrons_shown_to`], [`LibraryStore::patron_reviews`]).

use std::marker::PhantomData;

use bookclerk_library::config_documents::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument, PATRON_SHARING_NAMESPACE,
};
use bookclerk_library::config_documents::ConfigActor;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{LibraryError, Result};
use crate::member_controls::strict::Object;
use crate::store::LibraryStore;
use crate::LiveTopic;

/// Schema version of [`PatronSharing`] in the library document.
pub const PATRON_SHARING_SCHEMA_VERSION: i64 = 1;

/// What the library lets its patrons see of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PatronSharing {
    /// Whether the player shows where the other patrons are in a book.
    #[serde(default = "shared")]
    #[schema(example = true)]
    pub places: bool,
    /// Whether a book's page shows the reviews the other patrons wrote.
    #[serde(default = "shared")]
    #[schema(example = true)]
    pub reviews: bool,
    /// Whether the Stats page shows the patrons' listening to each other.
    #[serde(default = "shared")]
    #[schema(example = true)]
    pub stats: bool,
}

/// The value of a switch nobody has set: on.
fn shared() -> bool {
    true
}

impl Default for PatronSharing {
    fn default() -> Self {
        Self {
            places: shared(),
            reviews: shared(),
            stats: shared(),
        }
    }
}

/// `PATCH /api/sharing/library` and `PATCH /api/sharing/me` body.
// Read by a strict hand-written reader; the serde attribute here shapes the
// schema and matches what that reader takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchPatronSharing {
    /// Whether places in a book are shown; left out or `null`, it keeps
    /// its value.
    #[schema(example = false)]
    pub places: Option<bool>,
    /// Whether written reviews are shown; left out or `null`, it keeps its
    /// value.
    #[schema(example = true)]
    pub reviews: Option<bool>,
    /// Whether listening is shown on the Stats page; left out or `null`,
    /// it keeps its value.
    #[schema(example = true)]
    pub stats: Option<bool>,
}

/// [`PatchPatronSharing`] as the derived reader takes it from an object.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPatch {
    /// See [`PatchPatronSharing::places`].
    #[serde(default)]
    places: Option<bool>,
    /// See [`PatchPatronSharing::reviews`].
    #[serde(default)]
    reviews: Option<bool>,
    /// See [`PatchPatronSharing::stats`].
    #[serde(default)]
    stats: Option<bool>,
}

impl<'de> Deserialize<'de> for PatchPatronSharing {
    // A derived reader would also take the body written as an array.
    fn deserialize<D: Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        let raw: RawPatch = de.deserialize_map(Object(PhantomData))?;
        Ok(Self {
            places: raw.places,
            reviews: raw.reviews,
            stats: raw.stats,
        })
    }
}

/// Parses the body of a sharing change from its raw bytes, sans IO, the way
/// the routes read it.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// with at most the keys `places`, `reviews` and `stats`, each written once and
/// holding a boolean or `null`.
pub fn parse_patron_sharing_patch(body: &[u8]) -> Result<PatchPatronSharing> {
    serde_json::from_slice(body).map_err(|err| invalid(&err.to_string()))
}

/// What the library lets its patrons see of each other: the stored
/// document, or everything when nobody has changed it.
///
/// # Errors
///
/// Returns a read or parse error; callers show nobody then.
pub async fn patron_sharing(store: &LibraryStore) -> Result<PatronSharing> {
    load_document(store, &DocumentKey::library(PATRON_SHARING_NAMESPACE))
        .await?
        .map_or_else(
            || Ok(PatronSharing::default()),
            |stored| parse_stored(&stored),
        )
}

/// Changes what the library lets its patrons see of each other, under
/// compare-and-swap, creating the document when absent, and tells open
/// players to read again.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is writing, for authorization and the audit log.
/// * `change` - The switches to change; one left out keeps its value.
///
/// # Errors
///
/// Returns an error when the actor may not write, or
/// [`LibraryError::Conflict`] when the document keeps changing underneath.
pub async fn change_patron_sharing(
    store: &LibraryStore,
    actor: &ConfigActor,
    change: PatchPatronSharing,
) -> Result<PatronSharing> {
    let key = DocumentKey::library(PATRON_SHARING_NAMESPACE);
    for attempt in 0..4 {
        let current = match load_document(store, &key).await? {
            Some(stored) => stored,
            None => {
                import_if_absent(
                    store,
                    actor,
                    &key,
                    PATRON_SHARING_SCHEMA_VERSION,
                    &to_json(PatronSharing::default())?,
                    "core-patron-sharing-default",
                )
                .await?
            }
        };
        let was = parse_stored(&current)?;
        let next = PatronSharing {
            places: change.places.unwrap_or(was.places),
            reviews: change.reviews.unwrap_or(was.reviews),
            stats: change.stats.unwrap_or(was.stats),
        };
        if next == was {
            return Ok(was);
        }
        let operation_id = format!(
            "core-patron-sharing-{}-{attempt}-{}",
            current.revision,
            uuid::Uuid::new_v4().simple()
        );
        match replace_document(
            store,
            actor,
            &key,
            PATRON_SHARING_SCHEMA_VERSION,
            current.revision,
            &to_json(next)?,
            &operation_id,
        )
        .await?
        {
            ReplaceOutcome::Applied(stored) => {
                store.bump_live_topic(LiveTopic::Playback).await?;
                return parse_stored(&stored);
            }
            ReplaceOutcome::Conflict { .. } | ReplaceOutcome::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(
        "core.patron_sharing kept changing; retry".into(),
    ))
}

/// Parses the stored document, failing closed on an unknown schema.
fn parse_stored(stored: &StoredDocument) -> Result<PatronSharing> {
    if stored.schema_version != PATRON_SHARING_SCHEMA_VERSION {
        return Err(documents::unsupported(
            PATRON_SHARING_NAMESPACE,
            stored.schema_version,
        ));
    }
    serde_json::from_str(&stored.document_json).map_err(|err| invalid(&err.to_string()))
}

/// Serializes the switches for storage.
fn to_json(sharing: PatronSharing) -> Result<String> {
    serde_json::to_string(&sharing).map_err(|err| invalid(&err.to_string()))
}

/// Error for a body or document that does not parse.
fn invalid(detail: &str) -> LibraryError {
    LibraryError::Invalid(format!("invalid patron sharing: {detail}"))
}

#[cfg(test)]
#[path = "patron_sharing_tests.rs"]
mod tests;
