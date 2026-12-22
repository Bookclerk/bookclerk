//! The titles on a store account's want-to-read list, turned into wishes of
//! the account's linked patron (`docs/adr/store-personal-state.md`).
//!
//! A title is matched by its identifiers. One none of them names is placed
//! by the library's own work identity, as a wish made in Bookclerk is. Each
//! entry of the list is considered once while it stays there
//! (`store_wanted_titles`), so a wish the patron removes does not come back.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::{Identifier, WantedTitle};
use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Value};

use super::library_model::find_chunked_by;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore, NewTitleRequest, WishWork};
use crate::entities::{edition_identifiers, editions, expressions, work_identifiers};
use crate::error::{LibraryError, Result};
use crate::models::RequestStatus;
use crate::store_support::batch;

/// Seen entries read per page.
const SEEN_PAGE: u32 = 500;

/// Plugin key of the synthetic listing a wanted title is resolved as. It
/// names no plugin, so it never matches a stored listing.
const WANTED_PLUGIN: &str = "bookclerk-wanted";

/// Most work-level identifiers a wanted title's listing carries: a listing
/// takes [`resolve::listing::MAX_IDENTIFIERS`], two of them for the ISBN and
/// the ASIN.
const MAX_WORK_IDS: usize = resolve::listing::MAX_IDENTIFIERS - 2;

/// What became of one want-to-read title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantedTitleOutcome {
    /// A new wish was made for the patron.
    Wished,
    /// The library holds the title, so nothing was wished for.
    Held,
    /// The patron already wishes for the title.
    AlreadyWished,
    /// The patron has no portal identity for a wish to belong to.
    NoIdentity,
}

/// The stored scheme of a plugin's identifier scheme.
fn stored_scheme(scheme: bookclerk_plugin_abi::IdentifierScheme) -> resolve::IdentifierScheme {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    use bookclerk_resolve::IdentifierScheme as Stored;
    match scheme {
        Abi::Isbn => Stored::Isbn,
        Abi::Asin => Stored::Asin,
        Abi::OpenLibraryEdition => Stored::OpenLibraryEdition,
        Abi::OpenLibraryWork => Stored::OpenLibraryWork,
        Abi::HardcoverBook => Stored::HardcoverBook,
        Abi::HardcoverEdition => Stored::HardcoverEdition,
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
    /// The entries of an account's want-to-read list already considered for
    /// its patron's wishlist, by the store's own reference.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn seen_wanted_titles(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<BTreeSet<String>> {
        let mut seen = BTreeSet::new();
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT store_ref FROM store_wanted_titles \
                     WHERE plugin_key = ? AND account_id = ? AND store_ref > ? \
                     ORDER BY store_ref LIMIT {SEEN_PAGE}"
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
                let store_ref: String = row.try_get("", "store_ref").map_err(LibraryError::Orm)?;
                after.clone_from(&store_ref);
                seen.insert(store_ref);
            }
            if count < usize::try_from(SEEN_PAGE).unwrap_or(usize::MAX) {
                return Ok(seen);
            }
        }
    }

    /// Records that entry `store_ref` of an account's want-to-read list was
    /// considered. An entry already recorded, or an account since removed,
    /// changes nothing.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    /// * `store_ref` - The store's own reference for the entry.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_wanted_title(
        &self,
        plugin_key: &str,
        account_id: &str,
        store_ref: &str,
    ) -> Result<()> {
        let statement = batch::exec(
            "INSERT OR IGNORE INTO store_wanted_titles \
             (plugin_key, account_id, store_ref, seen_at) \
             SELECT ?, ?, ?, ? FROM accounts WHERE plugin_key = ? AND account_id = ?",
            vec![
                batch::text(plugin_key),
                batch::text(account_id),
                batch::text(store_ref),
                batch::text(&now_str()),
                batch::text(plugin_key),
                batch::text(account_id),
            ],
        );
        let operation_id = format!("store-wanted-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, vec![statement]))
            .await?;
        Ok(())
    }

    /// Forgets entries that left an account's want-to-read list, so putting
    /// one back later wishes for it again.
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
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the title cannot form a
    /// listing, or the database error.
    pub async fn wish_for_wanted_title(
        &self,
        user_id: i64,
        title: &WantedTitle,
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
        Ok(WantedTitleOutcome::Wished)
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
            if self.has_open_wish(user_id, work_id).await? {
                return Ok(Some(WantedTitleOutcome::AlreadyWished));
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
