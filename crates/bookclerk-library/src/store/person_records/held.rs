//! What a person holds, as person records (`docs/adr/person-state.md`): a
//! work on a store account linked to them in one library crosses to their
//! other libraries as a [`PersonState::Held`], where it is taste evidence
//! (`person_held_works`) and never a holding. A library notices what its
//! accounts gained or lost once a day ([`held_change_markers`]), with the
//! daily reconcile.

use std::collections::HashSet;

use bookclerk_node_proto::Present;
use bookclerk_plugin_abi::TypedDbStatement;
use sea_orm::Value;

use super::{orm, text_col, LibraryStore, PersonKind};
use crate::control_plane::batch;
use crate::error::Result;
use crate::store::taste_inputs::{taste_input_bump, TasteInputKey};

#[cfg(doc)]
use bookclerk_node_proto::PersonState;

/// The works held on store accounts linked to the user bound as the
/// first `?`: one `work_id` column, with duplicates.
const HELD_WORKS: &str = "SELECT x.work_id FROM holdings h \
     JOIN store_listings l ON l.id = h.listing_id \
     JOIN editions e ON e.id = l.edition_id \
     JOIN expressions x ON x.id = e.expression_id \
     JOIN account_links a ON a.plugin_key = h.plugin_key AND a.account_id = h.account_id \
     JOIN portal_identities p ON p.id = a.identity_id \
     WHERE h.holder_kind = 'account' AND p.user_id = ?";

/// Change markers for every work whose held record says otherwise than
/// the user's linked accounts here: a work they hold with no record
/// saying so, and a work this library said they held that no account
/// holds any more. A record from another library that says they hold a
/// work counts as saying so: the person holds it somewhere.
///
/// # Arguments
///
/// * `user_id` - The local user.
/// * `now` - The marker time.
/// * `token` - The markers' token.
pub(super) fn held_change_markers(user_id: i64, now: &str, token: &str) -> [TypedDbStatement; 2] {
    [
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO person_changes \
                 (user_id, kind, local_ref, changed_at, token) \
                 SELECT DISTINCT ?, ?, held.work_id, ?, ? FROM ({HELD_WORKS}) held \
                 WHERE NOT EXISTS (SELECT 1 FROM person_records r \
                 WHERE r.user_id = ? AND r.kind = ? AND r.target = held.work_id \
                 AND r.tombstone = 0)"
            ),
            vec![
                batch::int(user_id),
                batch::text(PersonKind::Held.as_str()),
                batch::text(now),
                batch::text(token),
                batch::int(user_id),
                batch::int(user_id),
                batch::text(PersonKind::Held.as_str()),
            ],
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO person_changes \
                 (user_id, kind, local_ref, changed_at, token) \
                 SELECT r.user_id, r.kind, r.target, ?, ? FROM person_records r \
                 WHERE r.user_id = ? AND r.kind = ? AND r.via_link = '' \
                 AND r.tombstone = 0 AND r.target IS NOT NULL \
                 AND r.target NOT IN ({HELD_WORKS})"
            ),
            vec![
                batch::text(now),
                batch::text(token),
                batch::int(user_id),
                batch::text(PersonKind::Held.as_str()),
                batch::int(user_id),
            ],
        ),
    ]
}

/// The writes that put a held record from another library into
/// `person_held_works`, with the evidence counter moved so tastes built
/// before it read as stale.
///
/// # Arguments
///
/// * `user_id` - The local user.
/// * `work_id` - The local work.
/// * `held` - Whether the person holds it there (a tombstone says not).
/// * `now` - The write time.
pub(super) fn imported_held(
    user_id: i64,
    work_id: &str,
    held: bool,
    now: &str,
) -> Vec<TypedDbStatement> {
    let write = if held {
        batch::exec(
            "INSERT OR IGNORE INTO person_held_works (user_id, work_id, created_at) \
             VALUES (?, ?, ?)",
            vec![batch::int(user_id), batch::text(work_id), batch::text(now)],
        )
    } else {
        batch::exec(
            "DELETE FROM person_held_works WHERE user_id = ? AND work_id = ?",
            vec![batch::int(user_id), batch::text(work_id)],
        )
    };
    std::iter::once(write)
        .chain(taste_input_bump(TasteInputKey::Evidence))
        .collect()
}

impl LibraryStore {
    /// Whether store accounts linked to `user_id` here hold `work_id`, as
    /// a held record's state.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn held_here(&self, user_id: i64, work_id: &str) -> Result<Option<Present>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            &format!("{HELD_WORKS} AND x.work_id = ? LIMIT 1"),
            [Value::from(user_id), Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        Ok((!rows.is_empty()).then_some(Present {}))
    }

    /// The local works that `user_ids` hold on store accounts linked to
    /// them in their other libraries, as those libraries' held records
    /// said: taste evidence for Discover, never holdings here.
    ///
    /// # Arguments
    ///
    /// * `user_ids` - The local users; empty gives nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_held_elsewhere(&self, user_ids: &[i64]) -> Result<HashSet<String>> {
        let mut works = HashSet::new();
        for user_id in user_ids {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                "SELECT work_id FROM person_held_works WHERE user_id = ?",
                [Value::from(*user_id)],
            )
            .await
            .map_err(orm)?;
            for row in &rows {
                works.insert(text_col(row, "work_id")?);
            }
        }
        Ok(works)
    }
}
