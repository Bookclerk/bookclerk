//! Follow notices as person records (`docs/adr/person-state.md`): when a
//! follow check tells a person about new titles, each title named becomes a
//! [`PersonState::Notified`] that crosses to their other libraries
//! (`person_notified_works`), whose own follow checks then skip the same
//! notice. The person hears of a title once, however many of their
//! libraries learn of it.

use std::collections::BTreeSet;

use bookclerk_node_proto::Present;
use bookclerk_plugin_abi::TypedDbStatement;
use sea_orm::Value;

use super::{now_str, orm, person_change, text_col, LibraryStore, PersonKind};
use crate::control_plane::batch;
use crate::error::Result;

#[cfg(doc)]
use bookclerk_node_proto::PersonState;

/// Most works one batch records: each takes a row and a two-statement
/// marker, inside the host's statement cap.
const NOTICE_BATCH: usize = 25;

/// Most works one lookup binds.
const NOTICE_LOOKUP: usize = 200;

/// The writes that put a notified record from another library into
/// `person_notified_works`.
///
/// # Arguments
///
/// * `user_id` - The local user.
/// * `work_id` - The local work.
/// * `notified` - Whether the notice stands (a tombstone takes it back).
/// * `now` - The write time.
pub(super) fn imported_notified(
    user_id: i64,
    work_id: &str,
    notified: bool,
    now: &str,
) -> Vec<TypedDbStatement> {
    vec![if notified {
        batch::exec(
            "INSERT OR IGNORE INTO person_notified_works (user_id, work_id, created_at) \
             VALUES (?, ?, ?)",
            vec![batch::int(user_id), batch::text(work_id), batch::text(now)],
        )
    } else {
        batch::exec(
            "DELETE FROM person_notified_works WHERE user_id = ? AND work_id = ?",
            vec![batch::int(user_id), batch::text(work_id)],
        )
    }]
}

impl LibraryStore {
    /// Whether a notice named `work_id` for `user_id`, as a notified
    /// record's state.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn notified_here(
        &self,
        user_id: i64,
        work_id: &str,
    ) -> Result<Option<Present>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT 1 AS present FROM person_notified_works WHERE user_id = ? AND work_id = ?",
            [Value::from(user_id), Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        Ok((!rows.is_empty()).then_some(Present {}))
    }

    /// Of `work_ids`, those a follow notice already named for `user_id`,
    /// here or in another of their libraries.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn notified_works(
        &self,
        user_id: i64,
        work_ids: &[String],
    ) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        for chunk in work_ids.chunks(NOTICE_LOOKUP) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut values = vec![Value::from(user_id)];
            values.extend(chunk.iter().map(|id| Value::from(id.as_str())));
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT work_id FROM person_notified_works \
                     WHERE user_id = ? AND work_id IN ({marks})"
                ),
                values,
            )
            .await
            .map_err(orm)?;
            for row in &rows {
                found.insert(text_col(row, "work_id")?);
            }
        }
        Ok(found)
    }

    /// Records that a follow notice named `work_ids` for `user_id`, each
    /// with its change marker, so the person's other libraries skip the
    /// same notice. A work recorded already is left as it was.
    ///
    /// # Errors
    ///
    /// Returns the database error; the works of batches before it stay
    /// recorded.
    pub async fn record_follow_notices(&self, user_id: i64, work_ids: &[String]) -> Result<()> {
        for chunk in work_ids.chunks(NOTICE_BATCH) {
            let now = now_str();
            let mut statements = Vec::with_capacity(chunk.len() * 3);
            for work_id in chunk {
                statements.extend(imported_notified(user_id, work_id, true, &now));
                statements.extend(person_change(user_id, PersonKind::Notified, work_id, &now));
            }
            let operation_id = format!("person-notified-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// Whether `user_id` exchanges state over any link, so another of their
    /// libraries may send the same follow notice.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_has_links(&self, user_id: i64) -> Result<bool> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT 1 AS present FROM person_links WHERE user_id = ? LIMIT 1",
            [Value::from(user_id)],
        )
        .await
        .map_err(orm)?;
        Ok(!rows.is_empty())
    }
}
