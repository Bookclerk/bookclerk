//! Holdings a holder loses: titles a scan no longer lists, accounts that
//! are revoked, account ids that are remapped, and titles a branch no
//! longer shares.
//!
//! A holding is added by the library model's link batch
//! ([`super::library_model`]) with a `holding_added` event. This module is
//! the other half: every removal deletes the row and publishes
//! `holding_removed` in the same atomic batch, so the search index and
//! other consumers hear about each one exactly once.
//!
//! Scans mark what they list: each written page stamps the pass id
//! (`account_scan_state.pass_id`) on the account's holdings of the page's
//! products ([`LibraryStore::mark_holdings_seen`]). When a complete full
//! pass ends, the account's holdings that no page stamped are the titles it
//! no longer holds ([`HoldingSelection::UnseenBy`]). A delta pass instead
//! names the products that left the account
//! ([`HoldingSelection::Products`]). A branch's titles are node holdings,
//! removed the same way when its catalog pass no longer names them or it
//! stops sharing ([`LibraryStore::remove_node_holdings`]).
//!
//! Removals read the matching holdings in keyset pages and then delete
//! each one under a guard that repeats the selection, so a holding that a
//! concurrent pass stamped, or another writer already removed, is left
//! alone and its event is not published.

use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

use super::listing_ids::ListingIds;
use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::column_read::SelectColumnExt as _;
use crate::entities::{account_links, holdings, portal_identities, store_listings};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, LiveTopic};
use crate::{HOLDING_ADDED, HOLDING_REMOVED};

/// Most holdings one keyset page of a removal reads.
const REMOVAL_PAGE: u64 = 200;

/// `product_ids` in the spelling `store_listings.product_id` keeps, so a
/// guest's padded id meets its listing.
fn stored_ids(product_ids: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = product_ids
        .iter()
        .map(|id| bookclerk_resolve::stored_product_id(id))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Splits `ids` into chunks of at most `width`, halving a chunk until
/// `fits` admits its statement, so long ids or wide rows stay under the
/// backend's `maxPayloadBytes` where a bind count alone would not.
#[doc(hidden)]
pub fn fitting_chunks<T>(ids: &[T], width: usize, fits: impl Fn(&[T]) -> bool) -> Vec<&[T]> {
    let mut out = Vec::new();
    let mut width = width.max(1);
    let mut rest = ids;
    while !rest.is_empty() {
        let mut n = width.min(rest.len());
        while n > 1 && !fits(&rest[..n]) {
            n /= 2;
        }
        let (part, tail) = rest.split_at(n);
        out.push(part);
        width = n;
        rest = tail;
    }
    out
}

/// Who read a scan page from the store, which decides whether the account's
/// holdings on it count as confirmed ownership (`holdings.vouched`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanReporter {
    /// This library, or a node it trusts with every patron's work.
    Library,
    /// A branch trusted only with its owner's work: the page is that
    /// patron's word for what they own, also for a holding the library
    /// listed before.
    MemberBranch,
}

/// Which holdings of one account a removal takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldingSelection<'a> {
    /// The account's holdings of these products of its plugin (a scan page's
    /// `removed` ids).
    Products(&'a [String]),
    /// The account's holdings that the scan pass `pass_id` did not list.
    UnseenBy(&'a str),
    /// Every holding of the account (it was revoked).
    All,
}

/// Which holdings of one branch (node) a removal takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeHoldingSelection<'a> {
    /// The node's holdings its catalog pass `pass` (the node's
    /// `catalog_pass_started_at`) did not name, while that pass is still
    /// the node's and `fence` still its catalog fence: a connection that
    /// resumes the pass keeps what it links, and ends the pass itself.
    UnseenBy {
        /// The catalog pass id.
        pass: &'a str,
        /// The catalog fence of the batch that ended the pass.
        fence: i64,
    },
    /// Every holding of the node (it left or was revoked).
    All,
    /// Every holding of the node while `fence` is still the node's catalog
    /// fence (it stopped sharing under that fence): a newer connection that
    /// shares again keeps what it links.
    AllUnderFence(i64),
    /// These holdings of the node, by id (ones a title's newer holding
    /// replaced), while `fence` is still the node's catalog fence: a newer
    /// connection may have taken them up again.
    Replaced {
        /// The holdings' ids.
        ids: &'a [String],
        /// The catalog fence the replacing batch was written under.
        fence: i64,
    },
    /// The node's holdings created before this stamp that still carry no
    /// share state: ones a catalog batch linked before finding its fence
    /// gone. A holding a live batch has given its share state since stays,
    /// and one newer than the stamp may belong to a batch still in flight.
    UnsharedBefore(&'a str),
}

/// What each delete of a removal repeats, so a holding that changed since
/// it was read is kept.
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub enum DeleteGuard<'a> {
    /// Only the holding's id.
    Id,
    /// The holding is still unseen by this account scan.
    UnseenBy(&'a str),
    /// The holding is still unseen by this catalog pass, which is still
    /// the node's, under this catalog fence.
    UnseenUnder {
        /// The catalog pass id.
        pass: &'a str,
        /// The node's expected catalog fence.
        fence: i64,
    },
    /// The holding still carries no share state.
    Unshared,
    /// The node's catalog fence is still this one.
    LiveFence(i64),
}

/// A read of `holdings` rows that leaves `share_title` out (read as
/// `NULL`): a branch's shared title may be larger than one cell a database
/// plugin may return (`maxCellBytes`), so it is read only on its own, in
/// pieces ([`share_title_of`]).
#[doc(hidden)]
pub fn find_holdings() -> sea_orm::Select<holdings::Entity> {
    use sea_orm::sea_query::Expr;
    use sea_orm::Iterable as _;
    let mut select = holdings::Entity::find().select_only();
    for column in holdings::Column::iter().filter(|c| !matches!(c, holdings::Column::ShareTitle)) {
        select = select.column(column);
    }
    select.column_as(Expr::cust("NULL"), "share_title")
}

impl LibraryStore {
    /// How many titles one store account holds.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn count_account_holdings(&self, plugin_key: &str, account_id: &str) -> Result<u64> {
        use sea_orm::PaginatorTrait as _;
        holdings::Entity::find()
            .filter(holdings::Column::PluginKey.eq(plugin_key))
            .filter(holdings::Column::AccountId.eq(account_id))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// How many titles one account came to hold at or after `since`.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn count_account_holdings_since(
        &self,
        plugin_key: &str,
        account_id: &str,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64> {
        use sea_orm::PaginatorTrait as _;
        holdings::Entity::find()
            .filter(holdings::Column::PluginKey.eq(plugin_key))
            .filter(holdings::Column::AccountId.eq(account_id))
            .filter(holdings::Column::CreatedAt.gte(since.to_rfc3339()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }
}

/// One piece of a holding's `share_title`.
#[derive(Debug, sea_orm::FromQueryResult)]
struct SharePiece {
    /// The piece's text; `None` when the holding or its title is gone.
    piece: Option<String>,
    /// The holding's `updated_at` when the piece was read, which every
    /// share-state rewrite advances (nanosecond RFC 3339 text).
    updated_at: String,
}

/// Reads holding `holding_id`'s `share_title` in pieces that each fit one
/// cell the database plugin may return, so a title of any accepted size is
/// readable under every profile. Every piece is read only while the
/// holding's `share_digest` is still `digest`, the one the caller checked,
/// and its `updated_at` is still the one the first piece was read with.
///
/// # Returns
///
/// The title as the branch shared it, or `None` when the holding or its
/// title is gone, or the holding was rewritten while it was read.
///
/// # Errors
///
/// Returns the read error.
#[doc(hidden)]
pub async fn share_title_of(
    store: &LibraryStore,
    holding_id: &str,
    digest: &str,
) -> Result<Option<String>> {
    use sea_orm::sea_query::Expr;
    // `substr` counts characters; a character is at most four bytes.
    let cell = match store.db_capabilities().max_cell_bytes {
        0 => 64 * 1024,
        cap => usize::try_from(cap).unwrap_or(usize::MAX),
    };
    let chars = i64::try_from((cell.saturating_sub(64) / 4).max(1)).unwrap_or(i64::MAX);
    let mut out: Option<String> = None;
    let mut version: Option<String> = None;
    let mut start: i64 = 1;
    loop {
        let mut query = holdings::Entity::find()
            .select_only()
            .column_as(
                Expr::cust_with_values("substr(share_title, ?, ?)", [start, chars]),
                "piece",
            )
            .column(holdings::Column::UpdatedAt)
            .filter(holdings::Column::Id.eq(holding_id))
            .filter(holdings::Column::ShareDigest.eq(digest));
        if let Some(version) = &version {
            query = query.filter(holdings::Column::UpdatedAt.eq(version.as_str()));
        }
        let row = query
            .into_model::<SharePiece>()
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        // Every piece requires the digest the caller read and the
        // `updated_at` of the first piece. The digest leaves metadata out,
        // so a rewrite with the same digest still advances `updated_at`:
        // a title rewritten (or removed) part way is never stitched from
        // two versions.
        let Some(SharePiece {
            piece: Some(piece),
            updated_at,
        }) = row
        else {
            return Ok(None);
        };
        version.get_or_insert(updated_at);
        let read = i64::try_from(piece.chars().count()).unwrap_or(i64::MAX);
        out.get_or_insert_with(String::new).push_str(&piece);
        if read < chars {
            return Ok(out);
        }
        start = start.saturating_add(read);
    }
}

/// Whose holdings a removal reads: one account, or one branch node.
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub enum Scope<'a> {
    /// A store account, by plugin key and account id.
    Account {
        /// The account's plugin.
        plugin_key: &'a str,
        /// The account id.
        account_id: &'a str,
    },
    /// A branch library, by node id.
    Node(&'a str),
}

impl Scope<'_> {
    /// The condition that a holding is this scope's.
    fn condition(self) -> Condition {
        match self {
            Self::Account {
                plugin_key,
                account_id,
            } => Condition::all()
                .add(holdings::Column::PluginKey.eq(plugin_key))
                .add(holdings::Column::AccountId.eq(account_id)),
            Self::Node(node_id) => Condition::all()
                .add(holdings::Column::HolderKind.eq("node"))
                .add(holdings::Column::NodeId.eq(node_id)),
        }
    }
}

/// One holding read for removal.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct Doomed {
    /// `holdings.id`.
    pub id: String,
    /// The listing held.
    pub listing_id: String,
    /// Stored holder key.
    pub holder: String,
    /// The event's `account_id` (empty for a node holding).
    pub account_id: String,
    /// The event's `source`: the listing's plugin key.
    pub source: String,
    /// What names the book held.
    pub ids: ListingIds,
}

impl LibraryStore {
    /// Stamps scan pass `pass_id` on the account's holdings of `product_ids`.
    ///
    /// A holding is stamped whether or not its listing resolved on this
    /// page, so a title the library model could not settle is never taken
    /// for one that left the account.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin (and the listings').
    /// * `account_id` - The scanned account.
    /// * `pass_id` - The pass in progress (`account_scan_state.pass_id`).
    /// * `product_ids` - The product ids the page listed.
    /// * `reporter` - Who read the page from the store.
    ///
    /// # Errors
    ///
    /// Returns an error when a batch fails.
    pub async fn mark_holdings_seen(
        &self,
        plugin_key: &str,
        account_id: &str,
        pass_id: &str,
        product_ids: &[String],
        reporter: ScanReporter,
    ) -> Result<()> {
        if product_ids.is_empty() || pass_id.is_empty() {
            return Ok(());
        }
        // Whoever listed a holding last decides whether it is confirmed: a
        // Member's branch may just have rewritten the listing behind one the
        // library saw itself. No reading limit applies to a patron whose
        // branch may report (`trust.rs`), so no Library page changes then.
        let (vouch, vouching) = match reporter {
            ScanReporter::Library => (
                ", vouched = 1",
                self.account_has_unvouched_holdings(plugin_key, account_id)
                    .await?,
            ),
            ScanReporter::MemberBranch => (", vouched = 0", false),
        };
        let product_ids = stored_ids(product_ids);
        let stamp = |chunk: &[String]| {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut params = vec![
                batch::text(pass_id),
                batch::text(plugin_key),
                batch::text(account_id),
                batch::text(plugin_key),
            ];
            params.extend(chunk.iter().map(|id| batch::text(id)));
            batch::exec(
                &format!(
                    "UPDATE holdings SET seen_pass = ?{vouch} \
                     WHERE plugin_key = ? AND account_id = ? AND listing_id IN \
                     (SELECT id FROM store_listings WHERE plugin_key = ? AND product_id IN ({marks}))"
                ),
                params,
            )
        };
        let mut batches = WriteBatches::new(self.db_capabilities(), "holding stamp");
        if vouching {
            // A holding that starts to count opens its book to a patron
            // with a reading limit, so conditional Library reads start over.
            batches = batches.with_trailer(crate::store_support::bump(LiveTopic::Library))?;
        }
        for chunk in fitting_chunks(&product_ids, self.wide_lookup_chunk(), |part| {
            self.admits_statement(&stamp(part))
        }) {
            if let Some(full) = batches.push(stamp(chunk))? {
                self.run_holdings_batch("holdings-seen", full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_holdings_batch("holdings-seen", last).await?;
        }
        Ok(())
    }

    /// True when a holding of the account was not last listed by a scan the
    /// library trusts for everyone (`holdings.vouched`).
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    async fn account_has_unvouched_holdings(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<bool> {
        Ok(holdings::Entity::find()
            .filter(holdings::Column::PluginKey.eq(plugin_key))
            .filter(holdings::Column::AccountId.eq(account_id))
            .filter(holdings::Column::Vouched.eq(0))
            .limit(1)
            .into_column::<String, _>(holdings::Column::Id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some())
    }

    /// True when the account's next scan must read it whole, whatever sync
    /// token is stored: it belongs to a patron with a reading limit, and some
    /// of its holdings were last listed by that patron's own branch
    /// ([`ScanReporter::MemberBranch`]), so they do not open their books yet.
    /// A delta would never list them again.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn account_needs_full_scan(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<bool> {
        if !self
            .account_has_unvouched_holdings(plugin_key, account_id)
            .await?
        {
            return Ok(false);
        }
        let owners: Vec<Option<i64>> = portal_identities::Entity::find()
            .filter(
                portal_identities::Column::Id.in_subquery(
                    Query::select()
                        .column(account_links::Column::IdentityId)
                        .from(account_links::Entity)
                        .and_where(account_links::Column::PluginKey.eq(plugin_key))
                        .and_where(account_links::Column::AccountId.eq(account_id))
                        .to_owned(),
                ),
            )
            .distinct()
            .into_column(portal_identities::Column::UserId)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        for owner in owners.into_iter().flatten() {
            if crate::config_documents::patron_is_limited(self, owner).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes the account's holdings that `selection` names, publishing
    /// `holding_removed` for each in the batch that deletes it.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    /// * `selection` - Which of its holdings go.
    ///
    /// # Returns
    ///
    /// How many holdings were selected for removal (a concurrent writer may
    /// have kept or removed some of them first).
    ///
    /// # Errors
    ///
    /// Returns an error when a read or a batch fails; holdings removed by
    /// earlier batches stay removed.
    pub async fn remove_account_holdings(
        &self,
        plugin_key: &str,
        account_id: &str,
        selection: HoldingSelection<'_>,
    ) -> Result<usize> {
        let mut total = 0;
        match selection {
            HoldingSelection::Products(ids) => {
                let ids = stored_ids(ids);
                let of_products = |chunk: &[String]| {
                    let listings = Query::select()
                        .column(store_listings::Column::Id)
                        .from(store_listings::Entity)
                        .and_where(store_listings::Column::PluginKey.eq(plugin_key))
                        .and_where(store_listings::Column::ProductId.is_in(chunk.iter().cloned()))
                        .to_owned();
                    Condition::all().add(holdings::Column::ListingId.in_subquery(listings))
                };
                let scope = Scope::Account {
                    plugin_key,
                    account_id,
                };
                let fits = |part: &[String]| {
                    crate::store_support::sea_exec(&self.selected_page(
                        scope,
                        "",
                        of_products(part),
                    ))
                    .map(|stmt| self.admits_read(&stmt))
                    .unwrap_or(true)
                };
                for chunk in fitting_chunks(&ids, self.wide_lookup_chunk(), fits) {
                    total += self
                        .remove_selected(scope, of_products(chunk), DeleteGuard::Id)
                        .await?;
                }
            }
            HoldingSelection::UnseenBy(pass_id) => {
                let cond = Condition::any()
                    .add(holdings::Column::SeenPass.is_null())
                    .add(holdings::Column::SeenPass.ne(pass_id));
                total += self
                    .remove_selected(
                        Scope::Account {
                            plugin_key,
                            account_id,
                        },
                        cond,
                        DeleteGuard::UnseenBy(pass_id),
                    )
                    .await?;
            }
            HoldingSelection::All => {
                total += self
                    .remove_selected(
                        Scope::Account {
                            plugin_key,
                            account_id,
                        },
                        Condition::all(),
                        DeleteGuard::Id,
                    )
                    .await?;
            }
        }
        Ok(total)
    }

    /// Removes the holdings of branch `node_id` that `selection` names,
    /// publishing `holding_removed` for each in the batch that deletes it.
    /// Files already delivered for them stay with their editions.
    ///
    /// # Returns
    ///
    /// How many holdings were selected for removal.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or a batch fails; holdings removed by
    /// earlier batches stay removed.
    pub async fn remove_node_holdings(
        &self,
        node_id: &str,
        selection: NodeHoldingSelection<'_>,
    ) -> Result<usize> {
        match selection {
            NodeHoldingSelection::UnseenBy { pass, fence } => {
                let cond = Condition::any()
                    .add(holdings::Column::SeenPass.is_null())
                    .add(holdings::Column::SeenPass.ne(pass));
                self.remove_selected(
                    Scope::Node(node_id),
                    cond,
                    DeleteGuard::UnseenUnder { pass, fence },
                )
                .await
            }
            NodeHoldingSelection::All => {
                self.remove_selected(Scope::Node(node_id), Condition::all(), DeleteGuard::Id)
                    .await
            }
            NodeHoldingSelection::AllUnderFence(fence) => {
                self.remove_selected(
                    Scope::Node(node_id),
                    Condition::all(),
                    DeleteGuard::LiveFence(fence),
                )
                .await
            }
            NodeHoldingSelection::Replaced { ids, fence } => {
                let of_ids = |part: &[String]| {
                    Condition::all().add(holdings::Column::Id.is_in(part.iter().cloned()))
                };
                let fits = |part: &[String]| {
                    crate::store_support::sea_exec(&self.selected_page(
                        Scope::Node(node_id),
                        "",
                        of_ids(part),
                    ))
                    .map(|stmt| self.admits_read(&stmt))
                    .unwrap_or(true)
                };
                let mut total = 0;
                for chunk in fitting_chunks(ids, self.wide_lookup_chunk(), fits) {
                    total += self
                        .remove_selected(
                            Scope::Node(node_id),
                            of_ids(chunk),
                            DeleteGuard::LiveFence(fence),
                        )
                        .await?;
                }
                Ok(total)
            }
            NodeHoldingSelection::UnsharedBefore(stamp) => {
                let cond = Condition::all()
                    .add(holdings::Column::ShareDigest.is_null())
                    .add(holdings::Column::CreatedAt.lt(stamp));
                self.remove_selected(Scope::Node(node_id), cond, DeleteGuard::Unshared)
                    .await
            }
        }
    }

    /// Reads the scope's holdings matching `cond` in keyset pages and
    /// removes each; `guard` is repeated in each delete.
    async fn remove_selected(
        &self,
        scope: Scope<'_>,
        cond: Condition,
        guard: DeleteGuard<'_>,
    ) -> Result<usize> {
        let mut after = String::new();
        let mut total = 0;
        loop {
            let rows = self
                .selected_page(scope, &after, cond.clone())
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let Some(last) = rows.last() else {
                return Ok(total);
            };
            after.clone_from(&last.id);
            total += rows.len();
            let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= self.removal_page();
            let page = self.doomed(scope, rows).await?;
            self.delete_holdings(scope, &page, guard).await?;
            if !full {
                return Ok(total);
            }
        }
    }

    /// The removal records of `rows`: an account holding's event names its
    /// account and plugin; a node holding's names no account and its
    /// listing's plugin, as the link batch's `holding_added` does.
    async fn doomed(&self, scope: Scope<'_>, rows: Vec<holdings::Model>) -> Result<Vec<Doomed>> {
        let listing_ids: Vec<String> = rows.iter().map(|m| m.listing_id.clone()).collect();
        let mut listings = self.listing_ids(&listing_ids).await?;
        Ok(rows
            .into_iter()
            .map(|m| {
                // A holder has one holding of a listing.
                let ids = listings.remove(&m.listing_id).unwrap_or_default();
                let (account_id, source) = match scope {
                    Scope::Account {
                        plugin_key,
                        account_id,
                    } => (account_id.to_string(), plugin_key.to_string()),
                    Scope::Node(_) => (String::new(), ids.plugin_key.clone()),
                };
                Doomed {
                    id: m.id,
                    listing_id: m.listing_id,
                    holder: m.holder,
                    account_id,
                    source,
                    ids,
                }
            })
            .collect())
    }

    /// The read of one keyset page of the scope's holdings matching
    /// `cond`, after holding id `after`.
    fn selected_page(
        &self,
        scope: Scope<'_>,
        after: &str,
        cond: Condition,
    ) -> sea_orm::Select<holdings::Entity> {
        find_holdings()
            .filter(scope.condition())
            .filter(holdings::Column::Id.gt(after.to_string()))
            .filter(cond)
            .order_by_asc(holdings::Column::Id)
            .limit(self.removal_page())
    }

    /// Deletes `doomed`, each with its `holding_removed` event, in batches
    /// sized from the database plugin's limits. Each delete repeats
    /// `guard`: a pass guard for a node's catalog pass also requires the
    /// pass to still be the node's, so a pass started over meanwhile keeps
    /// what it stamps.
    #[doc(hidden)]
    pub async fn delete_holdings(
        &self,
        scope: Scope<'_>,
        doomed: &[Doomed],
        guard: DeleteGuard<'_>,
    ) -> Result<()> {
        let now = super::now_str();
        let mut batches = WriteBatches::new(self.db_capabilities(), "holding removal")
            .with_trailer(crate::store_support::bump(LiveTopic::Library))?;
        for holding in doomed {
            let (guard, guard_binds) = match (guard, scope) {
                (
                    DeleteGuard::UnseenBy(pass) | DeleteGuard::UnseenUnder { pass, .. },
                    Scope::Account { .. },
                )
                | (DeleteGuard::UnseenBy(pass), Scope::Node(_)) => (
                    "id = ? AND (seen_pass IS NULL OR seen_pass <> ?)",
                    vec![batch::text(&holding.id), batch::text(pass)],
                ),
                (DeleteGuard::UnseenUnder { pass, fence }, Scope::Node(node_id)) => (
                    "id = ? AND (seen_pass IS NULL OR seen_pass <> ?) AND EXISTS \
                     (SELECT 1 FROM nodes WHERE node_id = ? AND catalog_pass_started_at = ? \
                       AND catalog_fence = ?)",
                    vec![
                        batch::text(&holding.id),
                        batch::text(pass),
                        batch::text(node_id),
                        batch::text(pass),
                        bookclerk_plugin_abi::DbValue::Int64(fence),
                    ],
                ),
                (DeleteGuard::Unshared, _) => (
                    "id = ? AND share_digest IS NULL",
                    vec![batch::text(&holding.id)],
                ),
                (DeleteGuard::LiveFence(fence), Scope::Node(node_id)) => (
                    "id = ? AND EXISTS \
                     (SELECT 1 FROM nodes WHERE node_id = ? AND catalog_fence = ?)",
                    vec![
                        batch::text(&holding.id),
                        batch::text(node_id),
                        bookclerk_plugin_abi::DbValue::Int64(fence),
                    ],
                ),
                (DeleteGuard::Id | DeleteGuard::LiveFence(_), _) => {
                    ("id = ?", vec![batch::text(&holding.id)])
                }
            };
            let event = holding_event(HOLDING_REMOVED, holding, &now, guard, guard_binds.clone());
            let delete = batch::exec(&format!("DELETE FROM holdings WHERE {guard}"), guard_binds);
            if let Some(full) = batches.push_group(vec![event, delete])? {
                self.run_holdings_batch("holdings-removed", full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_holdings_batch("holdings-removed", last).await?;
        }
        Ok(())
    }

    /// Moves account `from`'s holdings to account `to` of the same plugin
    /// (an account id remap): each moves under a new id with
    /// `holding_removed` for the old holder and `holding_added` for the new
    /// one, and a holding `to` already has of the same listing is kept
    /// instead (the old one is removed).
    ///
    /// `to` must already be an account row, since the holding's foreign key
    /// names it.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or a batch fails; holdings moved by
    /// earlier batches stay moved.
    pub(crate) async fn move_account_holdings(
        &self,
        plugin_key: &str,
        from: &str,
        to: &str,
    ) -> Result<usize> {
        let to_holder = format!("account:{to}");
        let mut total = 0;
        loop {
            let page = holdings::Entity::find()
                .filter(holdings::Column::PluginKey.eq(plugin_key))
                .filter(holdings::Column::AccountId.eq(from))
                .order_by_asc(holdings::Column::Id)
                .limit(self.removal_page())
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            if page.is_empty() {
                return Ok(total);
            }
            total += page.len();
            let now = super::now_str();
            let mut batches = WriteBatches::new(self.db_capabilities(), "holding move")
                .with_trailer(crate::store_support::bump(LiveTopic::Library))?;
            let listings: Vec<String> = page.iter().map(|m| m.listing_id.clone()).collect();
            let mut listings = self.listing_ids(&listings).await?;
            for old in page {
                let ids = listings.remove(&old.listing_id).unwrap_or_default();
                let doomed = Doomed {
                    id: old.id.clone(),
                    listing_id: old.listing_id.clone(),
                    holder: old.holder.clone(),
                    account_id: from.to_string(),
                    source: plugin_key.to_string(),
                    ids: ids.clone(),
                };
                let new_id = Uuid::new_v4().to_string();
                let mut group = vec![holding_event(
                    HOLDING_REMOVED,
                    &doomed,
                    &now,
                    "id = ?",
                    vec![batch::text(&old.id)],
                )];
                group.push(batch::exec(
                    "UPDATE holdings SET id = ?, holder = ?, account_id = ?, updated_at = ? \
                     WHERE id = ? AND NOT EXISTS \
                     (SELECT 1 FROM holdings WHERE listing_id = ? AND holder = ?)",
                    vec![
                        batch::text(&new_id),
                        batch::text(&to_holder),
                        batch::text(to),
                        batch::text(&now),
                        batch::text(&old.id),
                        batch::text(&old.listing_id),
                        batch::text(&to_holder),
                    ],
                ));
                let moved = Doomed {
                    id: new_id.clone(),
                    listing_id: old.listing_id.clone(),
                    holder: to_holder.clone(),
                    account_id: to.to_string(),
                    source: plugin_key.to_string(),
                    ids,
                };
                group.push(holding_event(
                    HOLDING_ADDED,
                    &moved,
                    &now,
                    "id = ?",
                    vec![batch::text(&new_id)],
                ));
                group.push(batch::exec(
                    "DELETE FROM holdings WHERE id = ?",
                    vec![batch::text(&old.id)],
                ));
                if let Some(full) = batches.push_group(group)? {
                    self.run_holdings_batch("holdings-moved", full).await?;
                }
            }
            if let Some(last) = batches.finish() {
                self.run_holdings_batch("holdings-moved", last).await?;
            }
        }
    }

    /// Holdings one keyset page reads: [`REMOVAL_PAGE`], or fewer when the
    /// backend returns fewer rows per statement.
    fn removal_page(&self) -> u64 {
        u64::from(self.max_result_rows).clamp(1, REMOVAL_PAGE)
    }

    /// Sends one batch of holding writes.
    async fn run_holdings_batch(
        &self,
        prefix: &str,
        statements: Vec<bookclerk_plugin_abi::TypedDbStatement>,
    ) -> Result<()> {
        let operation_id = format!("{prefix}-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }
}

/// The outbox insert of a holding event for `holding`, published only while
/// a holding matches `guard` (so a holding already gone, or kept by a
/// concurrent writer, announces nothing). The dedup key names the holding
/// id, which a holding never shares with an earlier one.
fn holding_event(
    event_type: &str,
    holding: &Doomed,
    now: &str,
    guard: &str,
    guard_binds: Vec<bookclerk_plugin_abi::DbValue>,
) -> bookclerk_plugin_abi::TypedDbStatement {
    let dedup_key = format!("{event_type}:{}", holding.id);
    let mut payload = serde_json::Map::new();
    payload.insert("listingId".into(), holding.listing_id.as_str().into());
    payload.insert("holder".into(), holding.holder.as_str().into());
    payload.insert("holdingId".into(), holding.id.as_str().into());
    holding.ids.add_to(&mut payload);
    let payload = serde_json::Value::Object(payload).to_string();
    let mut binds = vec![
        batch::text(&Uuid::new_v4().to_string()),
        batch::text(event_type),
        batch::text(now),
        batch::text(&holding.account_id),
        batch::text(&holding.source),
        batch::text(&holding.listing_id),
        batch::text(&dedup_key),
        batch::text(&payload),
        batch::text(&holding.listing_id),
        batch::text(now),
        batch::text(&crate::store::current_trace_parent()),
        batch::text(&holding.account_id),
        batch::text(&holding.source),
        batch::text(event_type),
        batch::text(&dedup_key),
    ];
    binds.extend(guard_binds);
    batch::exec(
        &format!(
            "INSERT OR IGNORE INTO domain_events (\
                id, event_type, schema_version, occurred_at, account_id, source, \
                correlation_id, causation_id, dedup_key, payload, ordering_key, \
                dispatch_state, created_at, wake_pending, trace_parent\
             ) SELECT ?, ?, 1, ?, ?, ?, ?, '', ?, ?, ?, 'pending', ?, 1, ? \
             WHERE NOT EXISTS (\
                SELECT 1 FROM domain_events \
                WHERE queue_name = 'core.events' AND account_id = ? AND source = ? \
                  AND event_type = ? AND dedup_key = ?\
             ) AND EXISTS (SELECT 1 FROM holdings WHERE {guard})"
        ),
        binds,
    )
}
