//! Batched intake: store work a route accepts at once and the
//! `intake_drain` job does later, in batches.
//!
//! A wish is saved with the text and identifiers its card already carries
//! and answers straight away; the store lookups and prices it needs wait
//! in `catalog_intake` until the job drains them. See
//! `docs/internals/discovery.md`, *Batched intake*.

use std::collections::{BTreeSet, HashMap};

use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use super::catalog_listings::{CatalogListingRecord, ListedProduct};
use super::keyset::{read_keyset_limit, KeyOrder};
use super::personal_events::ChangeOrigin;
use super::wish_events::WishChange;
use super::LibraryStore;
use crate::entities::{catalog_intake, store_listings, title_requests};
use crate::error::{LibraryError, Result};
use crate::{RequestStatus, WishWork};

/// Ids removed per statement: within the smallest bind cap the host
/// connects to ([`bookclerk_plugin_abi::HOST_MIN_BINDS`]).
const REMOVE_CHUNK: usize = 24;

/// What an intake item is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntakeKind {
    /// A new wish's store lookups and prices; the subject is its uuid.
    Wish,
}

impl IntakeKind {
    /// The stored `catalog_intake.kind`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wish => "wish",
        }
    }

    /// Parses a stored kind; `None` for one this build does not know.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "wish" => Some(Self::Wish),
            _ => None,
        }
    }
}

/// One waiting intake item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntakeItem {
    /// Intake id.
    pub id: String,
    /// What it waits for; `None` for a kind this build does not know, which
    /// the drain removes.
    pub kind: Option<IntakeKind>,
    /// What it is for (a wish's uuid).
    pub subject: String,
    /// The JSON the route wrote for the job.
    pub payload: String,
}

/// What an atomic fold of one wish into another did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum Fold {
    /// The wish was cancelled and the survivor took its track.
    Done,
    /// The survivor changed or closed first; nothing was written.
    SurvivorChanged,
    /// The wish changed since it was read; nothing was written.
    WishChanged,
}

/// What [`LibraryStore::repoint_title_request`] did with a wish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repointed {
    /// The wish already named that work and edition.
    Unchanged,
    /// The wish now names the work (and edition) the stores placed it on.
    Moved,
    /// The wisher already wished for that work, so this wish was cancelled
    /// in favour of the earlier one, whose uuid this is.
    Folded(String),
    /// The person changed the wish after the pass read it, so it stays as
    /// they made it and what the pass looked up is out of date.
    Changed,
    /// The wish is gone or no longer open; nothing changed.
    Closed,
}

impl LibraryStore {
    /// The widest intake payload, in bytes, that reads back as one cell
    /// under the session's `maxCellBytes` (`usize::MAX` when unbounded).
    #[must_use]
    pub fn intake_payload_room(&self) -> usize {
        super::catalog_listings::cell_room(self.db_capabilities().max_cell_bytes)
    }

    /// Appends an intake item for the `intake_drain` job.
    ///
    /// # Arguments
    ///
    /// * `kind` - What it waits for.
    /// * `subject` - What it is for (a wish's uuid).
    /// * `payload` - The JSON the job reads.
    ///
    /// # Returns
    ///
    /// The new item's id.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the payload is wider than the
    /// session's `maxCellBytes`: it could be written but never read back,
    /// and would stall every later drain. Otherwise the database error.
    pub async fn append_catalog_intake(
        &self,
        kind: IntakeKind,
        subject: &str,
        payload: &str,
    ) -> Result<String> {
        if payload.len() > self.intake_payload_room() {
            return Err(LibraryError::Invalid(format!(
                "intake payload of {} bytes is wider than a database cell",
                payload.len()
            )));
        }
        let id = Uuid::new_v4().to_string();
        catalog_intake::Entity::insert(catalog_intake::ActiveModel {
            id: Set(id.clone()),
            kind: Set(kind.as_str().to_string()),
            subject: Set(subject.to_string()),
            payload: Set(payload.to_string()),
            created_at: Set(Utc::now().to_rfc3339()),
        })
        .exec_without_returning(&self.db)
        .await
        .map_err(LibraryError::from_db_err)?;
        Ok(id)
    }

    /// The oldest waiting intake items, at most `limit` of them, oldest
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn catalog_intake_page(&self, limit: u64) -> Result<Vec<IntakeItem>> {
        let rows = read_keyset_limit(
            self,
            catalog_intake::Entity::find(),
            &[
                catalog_intake::Column::CreatedAt,
                catalog_intake::Column::Id,
            ],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| IntakeItem {
                kind: IntakeKind::parse(&row.kind),
                id: row.id,
                subject: row.subject,
                payload: row.payload,
            })
            .collect())
    }

    /// Removes drained intake items.
    ///
    /// # Returns
    ///
    /// How many were removed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn remove_catalog_intake(&self, ids: &[String]) -> Result<u64> {
        let mut removed = 0;
        for part in ids.chunks(REMOVE_CHUNK) {
            removed += catalog_intake::Entity::delete_many()
                .filter(catalog_intake::Column::Id.is_in(part.iter().cloned()))
                .exec(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .rows_affected;
        }
        Ok(removed)
    }

    /// The shared pool's listing of each of `products`, read from the pool
    /// alone (no store is asked): the listing in the product's own
    /// marketplace when the pool has one, else any marketplace's.
    ///
    /// # Returns
    ///
    /// The listing of each product the pool knows; products it does not
    /// know are absent.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn pooled_products(
        &self,
        products: &[ListedProduct],
    ) -> Result<HashMap<ListedProduct, CatalogListingRecord>> {
        let ids: Vec<String> = products
            .iter()
            .map(|p| bookclerk_resolve::stored_product_id(&p.product_id))
            .filter(|p| !p.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = super::library_model::find_chunked_paged::<store_listings::Entity, _>(
            self,
            &ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut chosen: HashMap<ListedProduct, String> = HashMap::new();
        for product in products {
            let stored = bookclerk_resolve::stored_product_id(&product.product_id);
            let mut of_product = rows
                .iter()
                .filter(|row| row.plugin_key == product.plugin_key && row.product_id == stored);
            let wanted = product.marketplace.trim();
            let in_market = rows.iter().find(|row| {
                row.plugin_key == product.plugin_key
                    && row.product_id == stored
                    && !wanted.is_empty()
                    && row.marketplace.eq_ignore_ascii_case(wanted)
            });
            if let Some(row) = in_market.or_else(|| of_product.next()) {
                chosen.insert(product.clone(), row.id.clone());
            }
        }
        let listing_ids: Vec<String> = chosen
            .values()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let records = self.catalog_listings(&listing_ids).await?;
        Ok(chosen
            .into_iter()
            .filter_map(|(product, id)| {
                let record = records.iter().find(|r| r.id == id)?.clone();
                Some((product, record))
            })
            .collect())
    }

    /// Points an open wish at the work (and edition) the stores placed it
    /// on, once its store lookups are done.
    ///
    /// When the wisher already has another open wish for that work in the
    /// same kind of recording, or one for any recording (which then takes
    /// this wish's track), this wish is cancelled instead, since wishing
    /// twice for one work in one recording is one wish. That holds when
    /// only the edition changes, too.
    /// A change publishes `wishlist_updated` for the wish. When the person
    /// changed the wish while the lookups ran, their change stands and this
    /// returns [`Repointed::Changed`].
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn repoint_title_request(&self, uuid: &str, work: &WishWork) -> Result<Repointed> {
        let Some(row) = title_requests::Entity::find()
            .filter(title_requests::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(Repointed::Closed);
        };
        self.repoint_read_wish(row, work).await
    }

    /// [`LibraryStore::repoint_title_request`] for a pass that read the
    /// wish before its store lookups: `read` is the work and edition it
    /// named then. When the wish names another now, the person changed it
    /// while the lookups ran, so it is left as they made it.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The wish.
    /// * `read` - Its work and edition as the pass read them.
    /// * `work` - The work (and edition) the stores placed it on.
    ///
    /// # Returns
    ///
    /// The outcome; [`Repointed::Changed`] when the wish changed since
    /// `read`. Passing `read` as `work` only asks whether it did.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn repoint_title_request_as_read(
        &self,
        uuid: &str,
        read: &WishWork,
        work: &WishWork,
    ) -> Result<Repointed> {
        let Some(row) = title_requests::Entity::find()
            .filter(title_requests::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(Repointed::Closed);
        };
        if row.status == RequestStatus::Open.as_str()
            && (row.work_id != read.work_id || row.edition_id != read.edition_id)
        {
            return Ok(Repointed::Changed);
        }
        self.repoint_read_wish(row, work).await
    }

    /// [`LibraryStore::repoint_title_request`] over the wish as read.
    ///
    /// Both writes (the fold's cancel and the move) are guarded on the work
    /// and edition in `row`. When the person changed the wish after it was
    /// read (named a track, say), the guard misses and the wish is left as
    /// the person made it: their change is newer than this pass's lookup.
    ///
    /// # Arguments
    ///
    /// * `row` - The wish as read before the lookups.
    /// * `work` - The work (and edition) the stores placed it on.
    ///
    /// # Returns
    ///
    /// The outcome; [`Repointed::Changed`] when a guard missed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn repoint_read_wish(
        &self,
        row: title_requests::Model,
        work: &WishWork,
    ) -> Result<Repointed> {
        let uuid = row.uuid.as_str();
        if row.status != RequestStatus::Open.as_str() {
            return Ok(Repointed::Closed);
        }
        if row.work_id == work.work_id
            && (work.edition_id.is_none() || row.edition_id == work.edition_id)
        {
            return Ok(Repointed::Unchanged);
        }
        let edition_id = work.edition_id.clone().or(row.edition_id.clone());
        // A new work or a new edition (so perhaps a new track) can meet
        // another wish of the person's. The wish itself is passed over in
        // the lookup: a drain that read it before another moved it would
        // otherwise cancel it in favor of itself, and it must not hide a
        // sibling that matches.
        // A survivor another request refined first is read again: if it now
        // names this wish's track this wish still folds into it, and if it
        // names another track this wish keeps its own.
        for _ in 0..3 {
            let Some(existing) = self
                .find_open_wishlist_except(
                    row.identity_id,
                    &work.work_id,
                    edition_id.as_deref(),
                    Some(uuid),
                )
                .await?
            else {
                break;
            };
            // A surviving wish for any recording takes the track this one
            // resolved to, so the fold keeps what the person asked for. The
            // cancel and that refinement are one atomic batch.
            let refine_to = self
                .fold_refinement(&existing, edition_id.as_deref())
                .await?;
            match self
                .fold_into_survivor(&row, &existing, refine_to.as_deref())
                .await?
            {
                Fold::Done => {
                    self.after_wish_change(
                        uuid,
                        row.identity_id,
                        Some(WishChange::Removed),
                        ChangeOrigin::Host,
                    )
                    .await;
                    // The survivor stands for the folded wish too, which a
                    // store's want-to-read list has to hear.
                    let change = if row.work_id != existing.work_id {
                        Some(WishChange::Moved {
                            from: row.work_id.clone(),
                        })
                    } else {
                        refine_to.is_some().then_some(WishChange::Updated)
                    };
                    if change.is_some() {
                        self.after_wish_change(
                            &existing.uuid,
                            existing.identity_id,
                            change,
                            ChangeOrigin::Host,
                        )
                        .await;
                    }
                    return Ok(Repointed::Folded(existing.uuid));
                }
                // The survivor changed or closed first: look it up again.
                Fold::SurvivorChanged => continue,
                Fold::WishChanged => return Ok(Repointed::Changed),
            }
        }
        let now = Utc::now().to_rfc3339();
        let update = title_requests::Entity::update_many()
            .col_expr(
                title_requests::Column::WorkId,
                sea_orm::sea_query::Expr::value(work.work_id.clone()),
            )
            .col_expr(
                title_requests::Column::EditionId,
                sea_orm::sea_query::Expr::value(edition_id),
            )
            .col_expr(
                title_requests::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            );
        if !self.exec_on_read_wish(update, &row).await? {
            return Ok(Repointed::Changed);
        }
        let change = if row.work_id == work.work_id {
            WishChange::Updated
        } else {
            WishChange::Moved {
                from: row.work_id.clone(),
            }
        };
        self.after_wish_change(uuid, row.identity_id, Some(change), ChangeOrigin::Host)
            .await;
        Ok(Repointed::Moved)
    }

    /// The edition a surviving wish for any recording takes when `wish`
    /// folds into it: `edition_id` when it names a track the survivor
    /// does not have yet, as [`LibraryStore::refine_title_request`] decides.
    ///
    /// # Errors
    ///
    /// Returns the database error of the track lookup.
    async fn fold_refinement(
        &self,
        survivor: &crate::TitleRequestRecord,
        edition_id: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(new_edition) = edition_id else {
            return Ok(None);
        };
        if survivor.recording.is_some() || survivor.edition_id.as_deref() == Some(new_edition) {
            return Ok(None);
        }
        let tracks = self.wish_tracks(&[new_edition.to_string()]).await?;
        Ok(tracks
            .contains_key(new_edition)
            .then(|| new_edition.to_string()))
    }

    /// Folds the wish `row` into `survivor` in one atomic batch: the wish
    /// is cancelled while it still names what `row` read and the survivor
    /// is still open on the work and edition it was read with, and the
    /// survivor takes `refine_to` under the same guard. When the survivor's guard
    /// misses, the batch opens the wish again, so a fold either happens
    /// whole or leaves both wishes as they were.
    ///
    /// # Returns
    ///
    /// Which of those happened.
    ///
    /// # Errors
    ///
    /// Returns the database error; the batch then wrote nothing.
    #[doc(hidden)]
    pub async fn fold_into_survivor(
        &self,
        row: &title_requests::Model,
        survivor: &crate::TitleRequestRecord,
        refine_to: Option<&str>,
    ) -> Result<Fold> {
        use crate::store_support::batch;
        let open = RequestStatus::Open.as_str();
        let cancelled = RequestStatus::Cancelled.as_str();
        // The cancel's own stamp ties the later statements to it, so a
        // cancel the person makes meanwhile is never reopened.
        let stamp = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let now = Utc::now().to_rfc3339();
        let mut cancel_args = vec![
            batch::text(cancelled),
            batch::text(&stamp),
            batch::text(&row.uuid),
            batch::text(open),
            batch::text(&row.work_id),
        ];
        let read_edition = match row.edition_id.as_deref() {
            Some(read) => {
                cancel_args.push(batch::text(read));
                "edition_id = ?"
            }
            None => "edition_id IS NULL",
        };
        cancel_args.push(batch::int(survivor.id));
        cancel_args.push(batch::text(open));
        cancel_args.push(batch::text(&survivor.work_id));
        let survivor_read = match survivor.edition_id.as_deref() {
            Some(old) => {
                cancel_args.push(batch::text(old));
                "s.edition_id = ?"
            }
            None => "s.edition_id IS NULL",
        };
        // The survivor must still be open and name the work and edition it
        // was read with, or the fold would join (or retrack) another wish.
        let mut statements = vec![batch::exec(
            &format!(
                "UPDATE title_requests SET status = ?, updated_at = ? \
                 WHERE uuid = ? AND status = ? AND work_id = ? AND {read_edition} \
                 AND EXISTS (SELECT 1 FROM title_requests AS s WHERE s.id = ? \
                 AND s.status = ? AND s.work_id = ? AND {survivor_read})"
            ),
            cancel_args,
        )];
        if let Some(refine_to) = refine_to {
            let mut refine_args = vec![
                batch::text(refine_to),
                batch::text(&now),
                batch::int(survivor.id),
                batch::text(open),
                batch::text(&survivor.work_id),
            ];
            let survivor_edition = match survivor.edition_id.as_deref() {
                Some(old) => {
                    refine_args.push(batch::text(old));
                    "edition_id = ?"
                }
                None => "edition_id IS NULL",
            };
            refine_args.extend([
                batch::text(&row.uuid),
                batch::text(cancelled),
                batch::text(&stamp),
            ]);
            statements.push(batch::exec(
                &format!(
                    "UPDATE title_requests SET edition_id = ?, updated_at = ? \
                     WHERE id = ? AND status = ? AND work_id = ? AND {survivor_edition} \
                     AND EXISTS (SELECT 1 FROM title_requests AS w \
                     WHERE w.uuid = ? AND w.status = ? AND w.updated_at = ?)"
                ),
                refine_args,
            ));
            statements.push(batch::exec(
                "UPDATE title_requests SET status = ?, updated_at = ? \
                 WHERE uuid = ? AND status = ? AND updated_at = ? \
                 AND NOT EXISTS (SELECT 1 FROM title_requests AS s \
                 WHERE s.id = ? AND s.status = ? AND s.edition_id = ?)",
                vec![
                    batch::text(open),
                    batch::text(&now),
                    batch::text(&row.uuid),
                    batch::text(cancelled),
                    batch::text(&stamp),
                    batch::int(survivor.id),
                    batch::text(open),
                    batch::text(refine_to),
                ],
            ));
        }
        // The price the folded wish waited for goes on with the survivor,
        // which keeps its own when it has one.
        statements.push(batch::exec(
            "UPDATE title_requests SET \
             target_price_cents = (SELECT w.target_price_cents FROM title_requests AS w \
             WHERE w.uuid = ?), \
             target_price_currency = (SELECT w.target_price_currency FROM title_requests AS w \
             WHERE w.uuid = ?) \
             WHERE id = ? AND target_price_cents IS NULL \
             AND EXISTS (SELECT 1 FROM title_requests AS w \
             WHERE w.uuid = ? AND w.status = ? AND w.updated_at = ? \
             AND w.target_price_cents IS NOT NULL)",
            vec![
                batch::text(&row.uuid),
                batch::text(&row.uuid),
                batch::int(survivor.id),
                batch::text(&row.uuid),
                batch::text(cancelled),
                batch::text(&stamp),
            ],
        ));
        // A store's want-to-read entry for the folded wish follows the
        // survivor, or its sync would read the fold as the patron's cancel.
        statements.push(batch::exec(
            "UPDATE store_wanted_titles SET wish_uuid = ? WHERE wish_uuid = ? \
             AND EXISTS (SELECT 1 FROM title_requests AS w \
             WHERE w.uuid = ? AND w.status = ? AND w.updated_at = ?)",
            vec![
                batch::text(&survivor.uuid),
                batch::text(&row.uuid),
                batch::text(&row.uuid),
                batch::text(cancelled),
                batch::text(&stamp),
            ],
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("wish-fold-{}-{}", row.uuid, Uuid::new_v4()),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            // Either this wish changed (the person's change stands) or the
            // survivor closed (look again).
            let now_row = title_requests::Entity::find()
                .filter(title_requests::Column::Uuid.eq(row.uuid.clone()))
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            let unchanged = now_row.is_some_and(|r| {
                r.status == open && r.work_id == row.work_id && r.edition_id == row.edition_id
            });
            return Ok(if unchanged {
                Fold::SurvivorChanged
            } else {
                Fold::WishChanged
            });
        }
        if refine_to.is_some() && batch::rows_affected(&reply, 2) > 0 {
            return Ok(Fold::SurvivorChanged);
        }
        Ok(Fold::Done)
    }

    /// Runs `update` on the wish `row` only while it is still open and
    /// still names the work and edition it had when read.
    ///
    /// # Returns
    ///
    /// Whether the wish was written; `false` when it closed or changed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn exec_on_read_wish(
        &self,
        update: sea_orm::UpdateMany<title_requests::Entity>,
        row: &title_requests::Model,
    ) -> Result<bool> {
        let update = update
            .filter(title_requests::Column::Uuid.eq(row.uuid.clone()))
            .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            .filter(title_requests::Column::WorkId.eq(row.work_id.clone()));
        let update = match row.edition_id.as_deref() {
            Some(read) => update.filter(title_requests::Column::EditionId.eq(read)),
            None => update.filter(title_requests::Column::EditionId.is_null()),
        };
        Ok(update
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .rows_affected
            > 0)
    }
}

impl LibraryStore {
    /// Publishes `wishlist_updated` for an open wish whose store lookups
    /// were just drained, so the wishlist and Discover read its new sources
    /// and prices. A wish that is gone or closed publishes nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error of the read.
    pub async fn announce_drained_wish(&self, uuid: &str) -> Result<()> {
        let Some(row) = title_requests::Entity::find()
            .filter(title_requests::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(());
        };
        if row.status == RequestStatus::Open.as_str() {
            self.after_wish_change(
                uuid,
                row.identity_id,
                Some(WishChange::Updated),
                ChangeOrigin::Host,
            )
            .await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{IntakeKind, Repointed};
    use crate::error::LibraryError;
    use crate::test_support::Profile;
    use crate::{LibraryStore, NewTitleRequest, RequestStatus, TitleRequestRecord, WishWork};

    /// A store over a fresh in-memory library under `profile`.
    async fn store_under(profile: Profile) -> LibraryStore {
        crate::test_support::sqlite::memory(profile)
            .await
            .into_store()
    }

    /// An open wish for `title` by Frank Herbert, on the work its text
    /// resolves to.
    async fn wish(store: &LibraryStore, title: &str) -> TitleRequestRecord {
        store
            .create_title_request_for(
                &NewTitleRequest {
                    uuid: None,
                    identity_id: None,
                    title: title.into(),
                    authors: Some("Frank Herbert".into()),
                    asin: None,
                    isbn: None,
                    notes: None,
                    status: RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                },
                None,
                super::ChangeOrigin::Patron,
            )
            .await
            .expect("wish")
    }

    /// Intake items come back oldest first, a page at a time, and leave
    /// once removed, under every database profile.
    #[tokio::test]
    async fn intake_pages_oldest_first_and_removes() {
        for profile in Profile::ALL {
            let store = store_under(profile).await;
            let mut ids = Vec::new();
            for n in 0..3 {
                let id = store
                    .append_catalog_intake(IntakeKind::Wish, &format!("w{n}"), "{}")
                    .await
                    .expect("append");
                ids.push(id);
                // created_at is the key's first part; keep it ordered.
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            let page = store.catalog_intake_page(2).await.expect("page");
            let subjects: Vec<&str> = page.iter().map(|i| i.subject.as_str()).collect();
            assert_eq!(subjects, ["w0", "w1"], "{profile:?}");
            assert!(page.iter().all(|i| i.kind == Some(IntakeKind::Wish)));
            assert_eq!(store.remove_catalog_intake(&ids[..2]).await.expect("rm"), 2);
            let rest = store.catalog_intake_page(64).await.expect("rest");
            assert_eq!(rest.len(), 1, "{profile:?}");
            assert_eq!(rest[0].subject, "w2");
        }
    }

    /// A payload wider than a cell is refused rather than stored where no
    /// drain could read it, and one that fits reads back, under every
    /// database profile.
    #[tokio::test]
    async fn an_intake_payload_wider_than_a_cell_is_refused() {
        for profile in Profile::ALL {
            let store = store_under(profile).await;
            let room = store.intake_payload_room();
            if room < 1 << 20 {
                let wide = format!("\"{}\"", "x".repeat(room));
                let refused = store
                    .append_catalog_intake(IntakeKind::Wish, "wide", &wide)
                    .await;
                assert!(
                    matches!(refused, Err(LibraryError::Invalid(_))),
                    "{profile:?}: {refused:?}"
                );
            }
            let fits = format!("\"{}\"", "x".repeat(room.min(1 << 16) - 2));
            store
                .append_catalog_intake(IntakeKind::Wish, "fits", &fits)
                .await
                .expect("append");
            let page = store.catalog_intake_page(8).await.expect("page");
            assert_eq!(page.len(), 1, "{profile:?}");
            assert_eq!(page[0].payload, fits, "{profile:?}");
        }
    }

    /// A drained wish moves to the work the stores placed it on, folds into
    /// the wisher's earlier wish for that work, and leaves a closed wish be.
    #[tokio::test]
    async fn a_drained_wish_moves_or_folds_into_an_earlier_wish() {
        let store = store_under(Profile::FirstParty).await;
        let dune = wish(&store, "Dune").await;
        let messiah = wish(&store, "Dune Messiah").await;
        let children = wish(&store, "Children of Dune").await;
        assert_ne!(dune.work_id, messiah.work_id);

        let same = WishWork {
            work_id: dune.work_id.clone(),
            edition_id: None,
        };
        assert_eq!(
            store
                .repoint_title_request(&dune.uuid, &same)
                .await
                .unwrap(),
            Repointed::Unchanged
        );
        // Messiah was placed on Dune's work: one wish for one work.
        assert_eq!(
            store
                .repoint_title_request(&messiah.uuid, &same)
                .await
                .unwrap(),
            Repointed::Folded(dune.uuid.clone())
        );
        let folded = store
            .get_title_request_by_uuid(&messiah.uuid)
            .await
            .unwrap()
            .expect("kept");
        assert_eq!(folded.status, RequestStatus::Cancelled);
        assert_eq!(
            store
                .repoint_title_request(&messiah.uuid, &same)
                .await
                .unwrap(),
            Repointed::Closed
        );
        // Children moves to Messiah's work, now free of an open wish.
        let elsewhere = WishWork {
            work_id: messiah.work_id.clone(),
            edition_id: None,
        };
        assert_eq!(
            store
                .repoint_title_request(&children.uuid, &elsewhere)
                .await
                .unwrap(),
            Repointed::Moved
        );
        let moved = store
            .get_title_request_by_uuid(&children.uuid)
            .await
            .unwrap()
            .expect("kept");
        assert_eq!(moved.work_id, messiah.work_id);
        assert_eq!(
            store.repoint_title_request("gone", &same).await.unwrap(),
            Repointed::Closed
        );
    }
}
