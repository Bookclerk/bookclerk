//! A person's wishes as person records (`docs/adr/person-state.md`): an
//! open wish for a work crosses as a [`PersonState::Wish`], a cancel as its
//! tombstone. A wish fulfilled here stays open as a record, so nothing is
//! cancelled behind the person's back on another library.

use bookclerk_node_proto::{ItemRef, LookupScheme, WishState, MAX_WISH_AUTHORS};
use sea_orm::Value;

use super::{
    int_col, orm, text_col, wire_text, AfterWrite, ImportedWrite, LibraryStore, PersonKind,
};
use crate::error::Result;
use crate::store::personal_events::ChangeOrigin;
use crate::store::wish_events::WishChange;
use crate::store_support::batch;
use bookclerk_node_proto::{MAX_WISH_AUTHOR_BYTES, MAX_WISH_TITLE_BYTES};

/// Open wishes of `user_id`'s identities for one work: any status but a
/// cancel (a fulfilled or approved wish is still the person's wish).
const OPEN_WISH: &str = "SELECT 1 FROM title_requests r \
     JOIN portal_identities p ON p.id = r.identity_id \
     WHERE p.user_id = ? AND r.work_id = ? AND r.status <> 'cancelled'";

/// What follows a wish that came over a link, once it landed.
pub(super) struct WishLanded {
    /// Index of the statement whose affected rows say the wish changed.
    pub(super) statement: usize,
    /// The wishes that changed: uuid, identity and what happened.
    pub(super) changed: Vec<(String, Option<i64>, WishChange)>,
    /// For a new wish, the store lookups to queue: its uuid and the
    /// intake payload.
    pub(super) intake: Option<(String, String)>,
}

impl LibraryStore {
    /// Whether `user_id` has a wish for `work_id` that is not cancelled, on
    /// any of their identities.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn has_open_wish(&self, user_id: i64, work_id: &str) -> Result<bool> {
        let open = bookclerk_db_exec::query_canonical(
            self.db(),
            OPEN_WISH,
            [Value::from(user_id), Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        Ok(!open.is_empty())
    }

    /// The person's open wish for `work_id`, as a record's state: the
    /// work's title and authors; `None` when they have none.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn open_wish(&self, user_id: i64, work_id: &str) -> Result<Option<WishState>> {
        if !self.has_open_wish(user_id, work_id).await? {
            return Ok(None);
        }
        let titles = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT title FROM works WHERE id = ?",
            [Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        let title = match titles.first() {
            Some(row) => wire_text(&text_col(row, "title")?, MAX_WISH_TITLE_BYTES),
            None => return Ok(None),
        };
        let people = bookclerk_db_exec::query_canonical(
            self.db(),
            &format!(
                "SELECT c.name FROM credits cr JOIN contributors c ON c.id = cr.contributor_id \
                 WHERE cr.target_kind = 'work' AND cr.target_id = ? AND cr.role = 'author' \
                 ORDER BY cr.position, c.name LIMIT {MAX_WISH_AUTHORS}"
            ),
            [Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        let mut authors = Vec::new();
        for row in &people {
            let name = wire_text(&text_col(row, "name")?, MAX_WISH_AUTHOR_BYTES);
            if !name.is_empty() && !authors.contains(&name) {
                authors.push(name);
            }
        }
        Ok(Some(WishState { title, authors }))
    }

    /// The local work for a wish whose work is not known here: found or
    /// made from its title, people and identifiers, as a wish made here
    /// is.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn work_for_imported_wish(
        &self,
        work: &ItemRef,
        wish: &WishState,
    ) -> Result<String> {
        let authors = wish.authors.join(", ");
        let id = |scheme: LookupScheme| {
            work.ids
                .iter()
                .find(|id| id.scheme == scheme)
                .map(|id| id.value.as_str())
        };
        let (work_id, _) = self
            .work_for_wish(&crate::TitleQuery {
                title: &wish.title,
                authors: (!authors.is_empty()).then_some(authors.as_str()),
                asin: id(LookupScheme::Asin),
                isbn: id(LookupScheme::Isbn),
                series: None,
                series_index: None,
            })
            .await?;
        Ok(work_id)
    }

    /// The writes for a wish (or its cancel) that came over a link, for
    /// the work `work_id` here.
    ///
    /// A wish is added for the person's first portal identity unless they
    /// already wish for the work; without an identity it waits. A cancel
    /// cancels the person's open wishes for the work and leaves fulfilled
    /// ones as they are.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn imported_wish(
        &self,
        user_id: i64,
        work_id: &str,
        work: &ItemRef,
        state: Option<&WishState>,
        now: &str,
    ) -> Result<ImportedWrite> {
        let landed_open = || {
            (
                format!("EXISTS ({OPEN_WISH})"),
                vec![batch::int(user_id), batch::text(work_id)],
            )
        };
        match state {
            Some(wish) => {
                let Some(identity) = self.first_portal_identity_for_user(user_id).await? else {
                    return Ok(ImportedWrite {
                        statements: Vec::new(),
                        landed: ("1 = 0".to_string(), Vec::new()),
                        after: AfterWrite::Nothing,
                    });
                };
                let uuid = uuid::Uuid::new_v4().to_string();
                let statements = vec![batch::exec(
                    &format!(
                        "INSERT INTO title_requests \
                         (uuid, identity_id, work_id, status, created_at, updated_at) \
                         SELECT ?, ?, ?, 'open', ?, ? WHERE NOT EXISTS ({OPEN_WISH})"
                    ),
                    vec![
                        batch::text(&uuid),
                        batch::int(identity.id),
                        batch::text(work_id),
                        batch::text(now),
                        batch::text(now),
                        batch::int(user_id),
                        batch::text(work_id),
                    ],
                )];
                let id = |scheme: LookupScheme| {
                    work.ids
                        .iter()
                        .find(|id| id.scheme == scheme)
                        .map(|id| id.value.clone())
                };
                // The intake drain's payload (`wish_intake` in the daemon):
                // the wish's body, of which only the title is required.
                let payload = serde_json::json!({
                    "body": {
                        "title": wish.title,
                        "authors": (!wish.authors.is_empty()).then(|| wish.authors.join(", ")),
                        "asin": id(LookupScheme::Asin),
                        "isbn": id(LookupScheme::Isbn),
                    }
                })
                .to_string();
                Ok(ImportedWrite {
                    statements,
                    landed: landed_open(),
                    after: AfterWrite::Wish(WishLanded {
                        statement: 0,
                        changed: vec![(uuid.clone(), Some(identity.id), WishChange::Added)],
                        intake: Some((uuid, payload)),
                    }),
                })
            }
            None => {
                let open = bookclerk_db_exec::query_canonical(
                    self.db(),
                    "SELECT r.uuid, r.identity_id FROM title_requests r \
                     JOIN portal_identities p ON p.id = r.identity_id \
                     WHERE p.user_id = ? AND r.work_id = ? AND r.status = 'open'",
                    [Value::from(user_id), Value::from(work_id)],
                )
                .await
                .map_err(orm)?;
                let mut changed = Vec::new();
                for row in &open {
                    let identity: Option<i64> = row.try_get("", "identity_id").map_err(orm)?;
                    changed.push((text_col(row, "uuid")?, identity, WishChange::Removed));
                }
                Ok(ImportedWrite {
                    statements: vec![batch::exec(
                        "UPDATE title_requests SET status = 'cancelled', updated_at = ? \
                         WHERE work_id = ? AND status = 'open' AND identity_id IN (\
                         SELECT id FROM portal_identities WHERE user_id = ?)",
                        vec![batch::text(now), batch::text(work_id), batch::int(user_id)],
                    )],
                    landed: ("1 = 1".to_string(), Vec::new()),
                    after: AfterWrite::Wish(WishLanded {
                        statement: 0,
                        changed,
                        intake: None,
                    }),
                })
            }
        }
    }

    /// Announces a wish that came over a link and landed, and queues the
    /// store lookups of a new one.
    pub(super) async fn after_imported_wish(
        &self,
        reply: &bookclerk_plugin_abi::ExecuteReply,
        landed: WishLanded,
    ) {
        if batch::rows_affected(reply, landed.statement) == 0 {
            return;
        }
        for (uuid, identity, change) in &landed.changed {
            self.after_wish_change(uuid, *identity, Some(change.clone()), ChangeOrigin::Library)
                .await;
        }
        if let Some((uuid, payload)) = landed.intake {
            if let Err(err) = self
                .append_catalog_intake(crate::IntakeKind::Wish, &uuid, &payload)
                .await
            {
                tracing::warn!(request = %uuid, error = %err, "wish from a link saved without its store lookups");
            }
        }
    }

    /// Marks the person's wish for the work of wish `uuid` as changed, so
    /// it crosses their links: for a wish of a portal identity that
    /// belongs to a user. Best effort, after the wish's own write.
    pub(crate) async fn note_wish_change(&self, uuid: &str) {
        let rows = match bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT p.user_id, r.work_id FROM title_requests r \
             JOIN portal_identities p ON p.id = r.identity_id \
             WHERE r.uuid = ? AND p.user_id IS NOT NULL",
            [Value::from(uuid)],
        )
        .await
        {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(request = %uuid, error = %err, "could not mark a wish as changed");
                return;
            }
        };
        let Some(row) = rows.first() else {
            return;
        };
        let (Ok(user_id), Ok(work_id)) = (int_col(row, "user_id"), text_col(row, "work_id")) else {
            return;
        };
        let marker = super::person_change(user_id, PersonKind::Wish, &work_id, &super::now_str());
        if let Err(err) = self.note_person_change(marker.into()).await {
            tracing::warn!(request = %uuid, error = %err, "could not mark a wish as changed");
        }
    }
}
