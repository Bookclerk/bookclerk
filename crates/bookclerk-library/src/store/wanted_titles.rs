//! The titles on a store account's want-to-read list, turned into wishes of
//! the account's linked patron (`docs/adr/store-personal-state.md`).
//!
//! A title is matched by its identifiers. One none of them names is placed
//! by the library's own work identity, as a wish made in Bookclerk is. Each
//! entry of the list is tied to its wish (`store_wanted_titles`), which is
//! how a sync tells a title added on one side from one removed on the other.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_plugin_abi::{Identifier, WantedTitle};
use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Value};

use super::library_model::find_chunked_by;
use super::personal_events::ChangeOrigin;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore, NewTitleRequest, WishWork};
use crate::entities::{
    edition_identifiers, editions, expressions, title_requests, work_identifiers,
};
use crate::error::{LibraryError, Result};
use crate::models::RequestStatus;
use crate::store_support::batch;

/// Entries or wishes read per page.
const LINK_PAGE: u32 = 500;

/// Plugin key of the synthetic listing a wanted title is resolved as. It
/// names no plugin, so it never matches a stored listing.
const WANTED_PLUGIN: &str = "bookclerk-wanted";

/// Most work-level identifiers a wanted title's listing carries: a listing
/// takes [`resolve::listing::MAX_IDENTIFIERS`], two of them for the ISBN and
/// the ASIN.
const MAX_WORK_IDS: usize = resolve::listing::MAX_IDENTIFIERS - 2;

/// What became of one want-to-read title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WantedTitleOutcome {
    /// A new wish, with this uuid, was made for the patron.
    Wished(String),
    /// The library holds the title, so nothing was wished for.
    Held,
    /// The patron already wishes for the title, with this wish's uuid.
    AlreadyWished(String),
    /// The patron has no portal identity for a wish to belong to.
    NoIdentity,
}

/// The wish an entry of a want-to-read list stands for, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkedWish {
    /// The patron wishes for it.
    Open {
        /// The wish's uuid.
        uuid: String,
    },
    /// The patron's wish was cancelled, and they made no other for its work.
    Cancelled {
        /// The wish's uuid.
        uuid: String,
        /// The work it was for (`works.id`).
        work_id: String,
        /// When it was cancelled, unix milliseconds, when readable.
        at_ms: Option<u64>,
    },
    /// The entry made no wish, or the wish's row is gone.
    None,
}

/// One entry of an account's want-to-read list the sync knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedLink {
    /// The wish it stands for.
    pub wish: LinkedWish,
    /// Whether the store's list had it when last synced.
    pub listed: bool,
}

/// A wish to put on an account's want-to-read list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WishToList {
    /// The wish's uuid.
    pub uuid: String,
    /// The work it is for (`works.id`).
    pub work_id: String,
    /// The identifiers of the work and its editions, best first; never
    /// empty.
    pub identifiers: Vec<Identifier>,
}

/// `at` (RFC 3339) as unix milliseconds, `None` when it does not parse.
fn unix_ms(at: &str) -> Option<u64> {
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    u64::try_from(at.timestamp_millis()).ok()
}

/// The stored scheme of a plugin's identifier scheme.
pub(super) fn stored_scheme(scheme: bookclerk_plugin_abi::IdentifierScheme) -> resolve::IdentifierScheme {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    use bookclerk_resolve::IdentifierScheme as Stored;
    match scheme {
        Abi::Isbn => Stored::Isbn,
        Abi::Asin => Stored::Asin,
        Abi::OpenLibraryEdition => Stored::OpenLibraryEdition,
        Abi::OpenLibraryWork => Stored::OpenLibraryWork,
        Abi::HardcoverBook => Stored::HardcoverBook,
        Abi::HardcoverEdition => Stored::HardcoverEdition,
        Abi::CatalogEdition => Stored::CatalogEdition,
        Abi::CatalogWork => Stored::CatalogWork,
        Abi::SourceEdition => Stored::SourceEdition,
        Abi::SourceWork => Stored::SourceWork,
    }
}

/// The plugin's name of a stored identifier scheme.
pub(super) fn wire_scheme(scheme: resolve::IdentifierScheme) -> bookclerk_plugin_abi::IdentifierScheme {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    use bookclerk_resolve::IdentifierScheme as Stored;
    match scheme {
        Stored::Isbn => Abi::Isbn,
        Stored::Asin => Abi::Asin,
        Stored::OpenLibraryEdition => Abi::OpenLibraryEdition,
        Stored::OpenLibraryWork => Abi::OpenLibraryWork,
        Stored::HardcoverBook => Abi::HardcoverBook,
        Stored::HardcoverEdition => Abi::HardcoverEdition,
        Stored::CatalogEdition => Abi::CatalogEdition,
        Stored::CatalogWork => Abi::CatalogWork,
        Stored::SourceEdition => Abi::SourceEdition,
        Stored::SourceWork => Abi::SourceWork,
    }
}

/// `ids` as `(scheme, normalised value)`, duplicates and blanks removed, in
/// the given order.
fn normalised<'a>(
    ids: impl Iterator<Item = &'a Identifier>,
) -> Vec<(resolve::IdentifierScheme, String)> {
    let mut out = Vec::new();
    for id in ids {
        let scheme = stored_scheme(id.scheme);
        let Some(value) = resolve::normalize_identifier(scheme, &id.value) else {
            continue;
        };
        if !out.contains(&(scheme, value.clone())) {
            out.push((scheme, value));
        }
    }
    out
}

/// The first of `title`'s own identifiers with `scheme`: the ISBN or ASIN a
/// wish for it names.
fn first_value(
    title: &WantedTitle,
    scheme: bookclerk_plugin_abi::IdentifierScheme,
) -> Option<String> {
    title
        .identifiers
        .iter()
        .find(|id| id.scheme == scheme)
        .map(|id| id.value.clone())
}

/// The listing a wanted title is resolved as: a narrated audio book with
/// its authors, the work ids the store gave and the ISBN and ASIN its wish
/// names. Language and abridgement stay unknown.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when the title cannot form a listing.
fn listing_for(title: &WantedTitle) -> Result<resolve::Listing> {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    let mut identifiers: Vec<_> = title
        .identifiers
        .iter()
        .map(|id| (stored_scheme(id.scheme), id))
        .filter(|(scheme, _)| scheme.level() == resolve::Level::Work)
        .take(MAX_WORK_IDS)
        .map(|(scheme, id)| (scheme, id.value.clone(), id.marketplace.clone()))
        .collect();
    for scheme in [Abi::Isbn, Abi::Asin] {
        if let Some(id) = title.identifiers.iter().find(|id| id.scheme == scheme) {
            identifiers.push((
                stored_scheme(scheme),
                id.value.clone(),
                id.marketplace.clone(),
            ));
        }
    }
    let draft = resolve::ListingDraft {
        // A patron's own list elsewhere, so a work it makes waits for the
        // library's own word.
        reported_by: resolve::Reporter::Outside,
        plugin_key: WANTED_PLUGIN.to_string(),
        product_id: title.store_ref.clone(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        title: title.title.clone(),
        identifiers,
        credits: title
            .authors
            .iter()
            .map(|name| (name.clone(), resolve::CreditRole::Author, None))
            .collect(),
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).map_err(|err| LibraryError::Invalid(err.to_string()))
}

impl LibraryStore {
    /// The entries of an account's want-to-read list the sync knows, each
    /// with the wish it stands for as it is now, by the store's own
    /// reference.
    ///
    /// When an entry's wish was cancelled and `user_id` wished for the same
    /// work again, the entry is tied to the new wish.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    /// * `user_id` - The account's linked patron.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wanted_links(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
    ) -> Result<BTreeMap<String, WantedLink>> {
        let mut links = BTreeMap::new();
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT w.store_ref AS store_ref, w.wish_uuid AS wish_uuid, \
                     w.listed AS listed, r.status AS status, r.work_id AS work_id, \
                     r.updated_at AS updated_at \
                     FROM store_wanted_titles w \
                     LEFT JOIN title_requests r ON r.uuid = w.wish_uuid \
                     WHERE w.plugin_key = ? AND w.account_id = ? AND w.store_ref > ? \
                     ORDER BY w.store_ref LIMIT {LINK_PAGE}"
                ),
                [
                    Value::from(plugin_key),
                    Value::from(account_id),
                    Value::from(after.as_str()),
                ],
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                let text = |column: &str| -> Result<Option<String>> {
                    row.try_get("", column).map_err(LibraryError::Orm)
                };
                let store_ref: String = row.try_get("", "store_ref").map_err(LibraryError::Orm)?;
                let listed: i64 = row.try_get("", "listed").map_err(LibraryError::Orm)?;
                let listed = listed != 0;
                let wish = match (text("wish_uuid")?, text("work_id")?, text("status")?) {
                    (Some(uuid), Some(_), Some(status))
                        if status != RequestStatus::Cancelled.as_str() =>
                    {
                        LinkedWish::Open { uuid }
                    }
                    (Some(uuid), Some(work_id), Some(_)) => {
                        match self.open_wish_uuid(user_id, &work_id).await? {
                            Some(again) => {
                                self.record_wanted_link(
                                    plugin_key,
                                    account_id,
                                    &store_ref,
                                    Some(&again),
                                    listed,
                                )
                                .await?;
                                LinkedWish::Open { uuid: again }
                            }
                            None => LinkedWish::Cancelled {
                                uuid,
                                work_id,
                                at_ms: text("updated_at")?.and_then(|at| unix_ms(&at)),
                            },
                        }
                    }
                    // No wish, or one whose row is gone with its identity:
                    // nobody took it back.
                    _ => LinkedWish::None,
                };
                after.clone_from(&store_ref);
                links.insert(store_ref, WantedLink { wish, listed });
            }
            if count < usize::try_from(LINK_PAGE).unwrap_or(usize::MAX) {
                return Ok(links);
            }
        }
    }

    /// Records what entry `store_ref` of an account's want-to-read list
    /// stands for, replacing what was recorded. An account since removed
    /// records nothing.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    /// * `store_ref` - The store's own reference for the entry.
    /// * `wish` - The wish it stands for (`title_requests.uuid`), when any.
    /// * `listed` - Whether the store's list has the entry.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_wanted_link(
        &self,
        plugin_key: &str,
        account_id: &str,
        store_ref: &str,
        wish: Option<&str>,
        listed: bool,
    ) -> Result<()> {
        let wish = || batch::text_opt(wish);
        let listed = || batch::int(i64::from(listed));
        let statements = vec![
            batch::exec(
                "UPDATE store_wanted_titles SET wish_uuid = ?, listed = ? \
                 WHERE plugin_key = ? AND account_id = ? AND store_ref = ?",
                vec![
                    wish(),
                    listed(),
                    batch::text(plugin_key),
                    batch::text(account_id),
                    batch::text(store_ref),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO store_wanted_titles \
                 (plugin_key, account_id, store_ref, wish_uuid, listed, seen_at) \
                 SELECT ?, ?, ?, ?, ?, ? FROM accounts WHERE plugin_key = ? AND account_id = ?",
                vec![
                    batch::text(plugin_key),
                    batch::text(account_id),
                    batch::text(store_ref),
                    wish(),
                    listed(),
                    batch::text(&now_str()),
                    batch::text(plugin_key),
                    batch::text(account_id),
                ],
            ),
        ];
        let operation_id = format!("store-wanted-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The patron's open wishes an account's want-to-read list does not know
    /// yet, one per work, with the identifiers the store can find each by.
    ///
    /// Left out are wishes for a work the library holds, and for a work
    /// without any identifier.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    /// * `user_id` - The account's linked patron.
    /// * `work_id` - Only this work's wish; `None` for all.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wishes_to_list(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
        work_id: Option<&str>,
    ) -> Result<Vec<WishToList>> {
        let only = if work_id.is_some() {
            "AND r.work_id = ? "
        } else {
            ""
        };
        let mut wishes: BTreeMap<String, String> = BTreeMap::new();
        let mut after = String::new();
        loop {
            let mut args = vec![Value::from(user_id), Value::from(after.as_str())];
            args.extend(work_id.map(Value::from));
            args.extend([Value::from(plugin_key), Value::from(account_id)]);
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT r.uuid AS uuid, r.work_id AS work_id FROM title_requests r \
                     JOIN portal_identities p ON p.id = r.identity_id \
                     WHERE p.user_id = ? AND r.status = 'open' AND r.uuid > ? {only}\
                     AND NOT EXISTS (SELECT 1 FROM store_wanted_titles w \
                     JOIN title_requests l ON l.uuid = w.wish_uuid \
                     WHERE w.plugin_key = ? AND w.account_id = ? \
                     AND l.status = 'open' AND l.work_id = r.work_id) \
                     ORDER BY r.uuid LIMIT {LINK_PAGE}"
                ),
                args,
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                let uuid: String = row.try_get("", "uuid").map_err(LibraryError::Orm)?;
                let work_id: String = row.try_get("", "work_id").map_err(LibraryError::Orm)?;
                after.clone_from(&uuid);
                wishes.entry(work_id).or_insert(uuid);
            }
            if count < usize::try_from(LINK_PAGE).unwrap_or(usize::MAX) {
                break;
            }
        }
        let works: Vec<String> = wishes.keys().cloned().collect();
        let held = self.held_works(&works).await?;
        let mut identifiers = self.patron_identifiers(&works).await?;
        Ok(wishes
            .into_iter()
            .filter(|(work_id, _)| !held.contains(work_id))
            .filter_map(|(work_id, uuid)| {
                Some(WishToList {
                    identifiers: identifiers.remove(&work_id)?,
                    uuid,
                    work_id,
                })
            })
            .collect())
    }

    /// Cancels `user_id`'s wishes for the work of wish `uuid`, after the
    /// title left their want-to-read list. A wish for a work the library
    /// holds is left as it is, and so is one not among `seen`: the patron made
    /// it while the store was being read.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron (`users.id`).
    /// * `uuid` - The wish the title stood for.
    /// * `seen` - The patron's wishes when the sync began
    ///   ([`Self::open_wish_uuids`]).
    /// * `plugin_key` - The store whose list the title left.
    ///
    /// # Returns
    ///
    /// Whether a wish was cancelled.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn unwish_wanted_title(
        &self,
        user_id: i64,
        uuid: &str,
        seen: &BTreeSet<String>,
        plugin_key: &str,
    ) -> Result<bool> {
        let Some(wish) = self.get_title_request_by_uuid(uuid).await? else {
            return Ok(false);
        };
        let work = [wish.work_id.clone()];
        if !self.held_works(&work).await?.is_empty() {
            return Ok(false);
        }
        let mut cancelled = false;
        for open in self.open_wishes(user_id, &wish.work_id).await? {
            if !seen.contains(&open) {
                continue;
            }
            self.update_title_request_status(
                &open,
                RequestStatus::Cancelled,
                None,
                ChangeOrigin::Store(plugin_key),
            )
                .await?;
            cancelled = true;
        }
        Ok(cancelled)
    }

    /// The uuid of `user_id`'s oldest wish for `work_id` that is not
    /// cancelled, on any of their identities.
    async fn open_wish_uuid(&self, user_id: i64, work_id: &str) -> Result<Option<String>> {
        let open = self.open_wishes(user_id, work_id).await?;
        Ok(open.into_iter().next())
    }

    /// `user_id`'s wishes for `work_id` that are not cancelled, on any of
    /// their identities, oldest first, by uuid. There is at most one per identity and recording.
    async fn open_wishes(&self, user_id: i64, work_id: &str) -> Result<Vec<String>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT r.uuid AS uuid FROM title_requests r \
             JOIN portal_identities p ON p.id = r.identity_id \
             WHERE p.user_id = ? AND r.work_id = ? AND r.status <> 'cancelled' \
             ORDER BY r.id",
            [Value::from(user_id), Value::from(work_id)],
        )
        .await
        .map_err(LibraryError::Orm)?;
        rows.iter()
            .map(|row| row.try_get("", "uuid").map_err(LibraryError::Orm))
            .collect()
    }

    /// The uuids of all of `user_id`'s wishes that are not cancelled, on any
    /// of their identities: what a sync knows of when it begins.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron (`users.id`).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn open_wish_uuids(&self, user_id: i64) -> Result<BTreeSet<String>> {
        let mut uuids = BTreeSet::new();
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT r.uuid AS uuid FROM title_requests r \
                     JOIN portal_identities p ON p.id = r.identity_id \
                     WHERE p.user_id = ? AND r.status <> 'cancelled' AND r.uuid > ? \
                     ORDER BY r.uuid LIMIT {LINK_PAGE}"
                ),
                [Value::from(user_id), Value::from(after.as_str())],
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                after = row.try_get("", "uuid").map_err(LibraryError::Orm)?;
                uuids.insert(after.clone());
            }
            if count < usize::try_from(LINK_PAGE).unwrap_or(usize::MAX) {
                return Ok(uuids);
            }
        }
    }

    /// Which of these wishes are cancelled, or gone, now.
    ///
    /// # Arguments
    ///
    /// * `uuids` - The wishes (`title_requests.uuid`).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn cancelled_wishes(&self, uuids: &[String]) -> Result<BTreeSet<String>> {
        let rows = find_chunked_by::<_, title_requests::Entity, _>(self, uuids, 1, |part| {
            title_requests::Entity::find()
                .filter(title_requests::Column::Uuid.is_in(part.iter().cloned()))
        })
        .await?;
        let mut cancelled: BTreeSet<String> = uuids.iter().cloned().collect();
        for row in rows {
            if row.status != RequestStatus::Cancelled.as_str() {
                cancelled.remove(&row.uuid);
            }
        }
        Ok(cancelled)
    }

    /// Forgets entries that are off an account's want-to-read list and off
    /// the wishlist, so either side can add the title anew.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    /// * `store_refs` - The store's own references of the entries that left.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn forget_wanted_titles(
        &self,
        plugin_key: &str,
        account_id: &str,
        store_refs: &[String],
    ) -> Result<()> {
        let mut batches = WriteBatches::new(self.db_capabilities(), "store wanted titles");
        let mut full = Vec::new();
        for store_ref in store_refs {
            let group = vec![batch::exec(
                "DELETE FROM store_wanted_titles \
                 WHERE plugin_key = ? AND account_id = ? AND store_ref = ?",
                vec![
                    batch::text(plugin_key),
                    batch::text(account_id),
                    batch::text(store_ref),
                ],
            )];
            full.extend(batches.push_group(group)?);
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("store-wanted-forget-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// Wishes for one want-to-read title on behalf of `user_id`, unless the
    /// library holds it or they already wish for it.
    ///
    /// The work is the one any of the title's identifiers names (one the
    /// library holds first). When none names a work, it is the one the
    /// library's own work identity gives, made as a catalog work when it is
    /// new. The wish belongs to the patron's first portal identity, and its
    /// store lookups are queued for the intake drain as for any wish.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron (`users.id`).
    /// * `title` - The title, already validated
    ///   ([`bookclerk_plugin_abi::validate_wanted_titles`]).
    /// * `plugin_key` - The store whose list has the title.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the title cannot form a
    /// listing, or the database error.
    pub async fn wish_for_wanted_title(
        &self,
        user_id: i64,
        title: &WantedTitle,
        plugin_key: &str,
    ) -> Result<WantedTitleOutcome> {
        use bookclerk_plugin_abi::IdentifierScheme as Abi;
        let Some(identity) = self.first_portal_identity_for_user(user_id).await? else {
            return Ok(WantedTitleOutcome::NoIdentity);
        };
        let named = self.works_named_by(title).await?;
        if let Some(outcome) = self.settled_already(user_id, &named).await? {
            return Ok(outcome);
        }
        let work = match named.into_iter().next() {
            Some(work_id) => WishWork {
                work_id,
                edition_id: None,
            },
            None => {
                let (work_id, edition_id) =
                    self.catalog_work_for_listing(&listing_for(title)?).await?;
                // The work identity (title and authors) may reach a work no
                // identifier named.
                let reached = [work_id.clone()];
                if let Some(outcome) = self.settled_already(user_id, &reached).await? {
                    return Ok(outcome);
                }
                WishWork {
                    work_id,
                    edition_id,
                }
            }
        };
        let authors = (!title.authors.is_empty()).then(|| title.authors.join(", "));
        let asin = first_value(title, Abi::Asin);
        let isbn = first_value(title, Abi::Isbn);
        let wish = self
            .create_title_request_for(
                &NewTitleRequest {
                    uuid: None,
                    identity_id: Some(identity.id),
                    title: title.title.clone(),
                    authors: authors.clone(),
                    asin: asin.clone(),
                    isbn: isbn.clone(),
                    notes: None,
                    status: RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: title.cover_url.clone(),
                },
                Some(&work),
                ChangeOrigin::Store(plugin_key),
            )
            .await?;
        // The intake drain's payload (`wish_intake` in the daemon): the
        // wish's body, of which only the title is required.
        let payload = serde_json::json!({
            "body": {
                "title": title.title,
                "authors": authors,
                "asin": asin,
                "isbn": isbn,
            }
        })
        .to_string();
        if let Err(err) = self
            .append_catalog_intake(crate::IntakeKind::Wish, &wish.uuid, &payload)
            .await
        {
            tracing::warn!(request = %wish.uuid, error = %err, "wish from a store's want-to-read list saved without its store lookups");
        }
        Ok(WantedTitleOutcome::Wished(wish.uuid))
    }

    /// Whether one of `works` already settles a wanted title: the library
    /// holds it, or `user_id` has a wish for it that is not cancelled.
    async fn settled_already(
        &self,
        user_id: i64,
        works: &[String],
    ) -> Result<Option<WantedTitleOutcome>> {
        if works.is_empty() {
            return Ok(None);
        }
        if !self.held_works(works).await?.is_empty() {
            return Ok(Some(WantedTitleOutcome::Held));
        }
        for work_id in works {
            if let Some(uuid) = self.open_wish_uuid(user_id, work_id).await? {
                return Ok(Some(WantedTitleOutcome::AlreadyWished(uuid)));
            }
        }
        Ok(None)
    }

    /// The works `title`'s identifiers name, of its own editions and of its
    /// other carriers, in identifier order: work ids first, then edition
    /// ids. An ASIN matches in any marketplace.
    async fn works_named_by(&self, title: &WantedTitle) -> Result<Vec<String>> {
        let ids = normalised(title.identifiers.iter().chain(&title.other_identifiers));
        let (work_ids, edition_ids): (Vec<_>, Vec<_>) = ids
            .into_iter()
            .partition(|(scheme, _)| scheme.level() == resolve::Level::Work);
        let mut works: Vec<String> = Vec::new();
        for (scheme, value) in &work_ids {
            let row =
                work_identifiers::Entity::find_by_id((scheme.as_str().to_string(), value.clone()))
                    .one(self.db())
                    .await
                    .map_err(LibraryError::Orm)?;
            if let Some(row) = row {
                if !works.contains(&row.work_id) {
                    works.push(row.work_id);
                }
            }
        }
        for work_id in self.works_of_edition_ids(&edition_ids).await? {
            if !works.contains(&work_id) {
                works.push(work_id);
            }
        }
        Ok(works)
    }

    /// The works of the editions that carry any of `ids` (edition-level,
    /// normalised), in the identifiers' order.
    async fn works_of_edition_ids(
        &self,
        ids: &[(resolve::IdentifierScheme, String)],
    ) -> Result<Vec<String>> {
        let mut rows = Vec::new();
        let schemes: BTreeSet<&str> = ids.iter().map(|(scheme, _)| scheme.as_str()).collect();
        for scheme in schemes {
            let values: Vec<String> = ids
                .iter()
                .filter(|(of, _)| of.as_str() == scheme)
                .map(|(_, value)| value.clone())
                .collect();
            rows.extend(
                find_chunked_by::<_, edition_identifiers::Entity, _>(self, &values, 1, |part| {
                    edition_identifiers::Entity::find()
                        .filter(edition_identifiers::Column::Scheme.eq(scheme))
                        .filter(edition_identifiers::Column::Value.is_in(part.iter().cloned()))
                })
                .await?,
            );
        }
        let mut found: Vec<(usize, String)> = rows
            .into_iter()
            .filter_map(|row| {
                let at = ids
                    .iter()
                    .position(|(scheme, value)| scheme.as_str() == row.scheme && *value == row.value)?;
                Some((at, row.edition_id))
            })
            .collect();
        found.sort();
        let edition_ids: Vec<String> = found.iter().map(|(_, id)| id.clone()).collect();
        let expression_of: std::collections::HashMap<String, String> =
            find_chunked_by::<_, editions::Entity, _>(self, &edition_ids, 1, |part| {
                editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id, row.expression_id))
            .collect();
        let expression_ids: Vec<String> = expression_of.values().cloned().collect();
        let work_of: std::collections::HashMap<String, String> =
            find_chunked_by::<_, expressions::Entity, _>(self, &expression_ids, 1, |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id, row.work_id))
            .collect();
        Ok(edition_ids
            .iter()
            .filter_map(|edition| work_of.get(expression_of.get(edition)?).cloned())
            .collect())
    }
}
