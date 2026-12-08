//! The library's `core.observability` document: which signals are recorded
//! and which observability destinations receive them.
//!
//! The document type and its checks live in `bookclerk-observability`; this
//! module stores it like every other library document, under
//! compare-and-swap. Nobody has to write it: while it is absent, the
//! defaults apply and nothing is sent anywhere.

use bookclerk_observability::settings::{
    ObservabilitySettingsV1, OBSERVABILITY_NAMESPACE, OBSERVABILITY_SCHEMA_VERSION,
};

use super::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument,
};
use super::{document, ConfigActor, ConfigurationDocument};
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

/// Loads the library observability document.
///
/// # Returns
///
/// The stored document, or `None` when nobody has written one yet: the
/// defaults of [`ObservabilitySettingsV1::default`] then apply.
///
/// # Errors
///
/// Returns an error when the database read fails or the stored document is
/// unsupported or invalid.
pub async fn load_observability_settings(
    store: &LibraryStore,
) -> Result<Option<ConfigurationDocument<ObservabilitySettingsV1>>> {
    load_document(store, &DocumentKey::library(OBSERVABILITY_NAMESPACE))
        .await?
        .map(parse_observability)
        .transpose()
}

/// Outcome of [`replace_observability_settings`].
#[derive(Debug, Clone, PartialEq)]
pub enum ObservabilityReplace {
    /// The new document is committed.
    Applied(Box<ConfigurationDocument<ObservabilitySettingsV1>>),
    /// `expected_revision` was not current. The stored document is unchanged.
    Conflict {
        /// Revision currently stored; 0 when there is no document.
        current_revision: i64,
    },
    /// This operation id already committed at `revision`.
    Replayed {
        /// Revision of the original commit.
        revision: i64,
    },
}

/// Replaces the library observability document.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is writing, for authorization and the audit log.
/// * `expected_revision` - The revision the caller read; 0 when it read
///   the defaults of an absent document.
/// * `body` - The replacement.
/// * `operation_id` - Idempotency key of this write.
///
/// # Errors
///
/// Returns an error when `body` is invalid, the actor may not write, or the
/// database fails.
pub async fn replace_observability_settings(
    store: &LibraryStore,
    actor: &ConfigActor,
    expected_revision: i64,
    body: &ObservabilitySettingsV1,
    operation_id: &str,
) -> Result<ObservabilityReplace> {
    body.validate()
        .map_err(|err| LibraryError::Invalid(err.to_string()))?;
    let json = serde_json::to_string(body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    let key = DocumentKey::library(OBSERVABILITY_NAMESPACE);
    if expected_revision == 0 {
        if let Some(existing) = load_document(store, &key).await? {
            return Ok(ObservabilityReplace::Conflict {
                current_revision: existing.revision,
            });
        }
        let stored = parse_observability(
            import_if_absent(
                store,
                actor,
                &key,
                OBSERVABILITY_SCHEMA_VERSION,
                &json,
                operation_id,
            )
            .await?,
        )?;
        // Another writer may have created the document first; its body
        // stands and this write is a conflict.
        return Ok(if stored.revision == 1 && &stored.body == body {
            ObservabilityReplace::Applied(Box::new(stored))
        } else {
            ObservabilityReplace::Conflict {
                current_revision: stored.revision,
            }
        });
    }
    match replace_document(
        store,
        actor,
        &key,
        OBSERVABILITY_SCHEMA_VERSION,
        expected_revision,
        &json,
        operation_id,
    )
    .await?
    {
        ReplaceOutcome::Applied(stored) => Ok(ObservabilityReplace::Applied(Box::new(
            parse_observability(stored)?,
        ))),
        ReplaceOutcome::Conflict { current_revision } => {
            Ok(ObservabilityReplace::Conflict { current_revision })
        }
        ReplaceOutcome::Replayed { revision } => Ok(ObservabilityReplace::Replayed { revision }),
    }
}

/// Parses a stored `core.observability` row, failing closed on an unknown
/// schema.
fn parse_observability(
    stored: StoredDocument,
) -> Result<ConfigurationDocument<ObservabilitySettingsV1>> {
    if stored.schema_version != OBSERVABILITY_SCHEMA_VERSION {
        return Err(documents::unsupported(
            OBSERVABILITY_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: ObservabilitySettingsV1 = serde_json::from_str(&stored.document_json)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    body.validate()
        .map_err(|err| LibraryError::Invalid(err.to_string()))?;
    Ok(document(stored, body))
}
