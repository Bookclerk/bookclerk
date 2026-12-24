//! What the library's patrons aim to listen to together in a year: the
//! `core.listening_goal` library document.
//!
//! The page that shows it adds up only the patrons who share their stats,
//! so the goal is a number of hours and names nobody.

use serde::{Deserialize, Serialize};

use super::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument,
};
use super::ConfigActor;
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

pub use bookclerk_library::config_documents::documents::LISTENING_GOAL_NAMESPACE;

/// Schema version of the document.
const SCHEMA_VERSION: i64 = 1;

/// The document's body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SharedGoal {
    /// Hours of listening in a calendar year; `None` for no goal.
    #[serde(default)]
    hours_per_year: Option<u32>,
}

/// The hours the library aims for together in a year; `None` when nobody
/// set a goal.
///
/// # Errors
///
/// Returns the read error, or an error when the stored document is invalid
/// or of an unknown schema.
pub async fn shared_listening_goal(store: &LibraryStore) -> Result<Option<u32>> {
    let stored = load_document(store, &DocumentKey::library(LISTENING_GOAL_NAMESPACE)).await?;
    Ok(match stored {
        Some(stored) => parse(&stored)?.hours_per_year,
        None => None,
    })
}

/// Sets the hours the library aims for together in a year, or clears them.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is writing, for authorization and the audit log.
/// * `hours` - The goal; `None` for no goal.
///
/// # Returns
///
/// Whether the goal changed.
///
/// # Errors
///
/// Returns an error when the actor may not write, or
/// [`LibraryError::Conflict`] when the document keeps changing underneath.
pub async fn set_shared_listening_goal(
    store: &LibraryStore,
    actor: &ConfigActor,
    hours: Option<u32>,
) -> Result<bool> {
    let key = DocumentKey::library(LISTENING_GOAL_NAMESPACE);
    let goal = SharedGoal {
        hours_per_year: hours,
    };
    for attempt in 0..4 {
        let current = match load_document(store, &key).await? {
            Some(stored) => stored,
            None => {
                import_if_absent(
                    store,
                    actor,
                    &key,
                    SCHEMA_VERSION,
                    &to_json(&SharedGoal::default())?,
                    "core-listening-goal-default",
                )
                .await?
            }
        };
        if parse(&current)? == goal {
            return Ok(false);
        }
        let operation_id = format!(
            "core-listening-goal-{}-{attempt}-{}",
            current.revision,
            uuid::Uuid::new_v4().simple()
        );
        match replace_document(
            store,
            actor,
            &key,
            SCHEMA_VERSION,
            current.revision,
            &to_json(&goal)?,
            &operation_id,
        )
        .await?
        {
            ReplaceOutcome::Applied(_) => return Ok(true),
            ReplaceOutcome::Conflict { .. } | ReplaceOutcome::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(
        "core.listening_goal kept changing; retry".into(),
    ))
}

/// Reads a stored document, failing closed on an unknown schema.
fn parse(stored: &StoredDocument) -> Result<SharedGoal> {
    if stored.schema_version != SCHEMA_VERSION {
        return Err(documents::unsupported(
            LISTENING_GOAL_NAMESPACE,
            stored.schema_version,
        ));
    }
    serde_json::from_str(&stored.document_json).map_err(|err| invalid(&err))
}

/// Serializes the goal for storage.
fn to_json(goal: &SharedGoal) -> Result<String> {
    serde_json::to_string(goal).map_err(|err| invalid(&err))
}

/// Error for a document that does not parse.
fn invalid(err: &serde_json::Error) -> LibraryError {
    LibraryError::Invalid(format!("invalid listening goal: {err}"))
}

#[cfg(test)]
// Test code: a failed unwrap is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A goal is kept until it is cleared, setting the same one again
    /// writes nothing, and a patron without the right to may not set it.
    #[tokio::test]
    async fn the_library_goal_is_set_and_cleared() {
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let operator = ConfigActor::Operator {
                id: "operator".into(),
            };
            let set = |hours| set_shared_listening_goal(store, &operator, hours);
            assert_eq!(shared_listening_goal(store).await.unwrap(), None);
            assert!(set(Some(500)).await.unwrap());
            assert!(!set(Some(500)).await.unwrap());
            assert_eq!(shared_listening_goal(store).await.unwrap(), Some(500));
            let refused = set_shared_listening_goal(store, &ConfigActor::Scheduler, Some(1)).await;
            assert!(refused.is_err());
            assert!(set(None).await.unwrap());
            assert_eq!(shared_listening_goal(store).await.unwrap(), None);
        }
    }
}
