//! Branches of branches: on a library, the titles its branches share with
//! it (`catalog.*` frames; the "Branches of branches" section of the join
//! design).
//!
//! A branch is a library of its own, so joins make a tree (A ← B ← C).
//! Trust stays one hop wide: A knows B only as a branch node owned by one of
//! A's users, and never learns of C. B shares the titles of its library
//! (and, unless its operator turned that off, the titles C shared with B)
//! over the node socket. Each title carries its store, product id,
//! marketplace, metadata and file manifest, never an account, token or
//! user field ([`bookclerk_node_proto::CatalogTitle`]). A resolves it into
//! its library model like a scanned listing (work, expression, edition and
//! store listing) and records it as a node holding of B (holder
//! `node:<B>`, [`branch_provenance`]), publishing `holding_added`. The
//! holding carries the share state: the title as received, its manifest
//! digest, and the digest whose files arrived.
//!
//! Every batch is checked on its own, like a host scan's results: the
//! catalog fence is the node's current one ([`begin_catalog`] bumps it),
//! the node is still a branch (kind `branch`, live credential, active owner
//! user), and the branch still shares. A title A already holds for that
//! user in its own library is skipped, so nothing B got from A comes back
//! as B's. A wanted title's files come as a copy offer, like an acquire
//! job's (`docs/adr/copy-sources.md`): [`grant_catalog_offer`] opens an
//! offer bound to the catalog fence (job id
//! [`bookclerk_node_proto::CATALOG_ITEM`]), the receiving node takes the
//! files through the library's own acquire, which names and records them
//! under the offer, and the commit records the delivered manifest in one
//! batch gated on that fence. A title whose edition already has audio here
//! from another writer (an acquire, another branch) is not asked for: the
//! library delivers each edition once.
//!
//! When a full pass ends, B's holdings it did not name are removed; when B
//! stops sharing or leaves, all of them are, each with `holding_removed`.
//! Files already delivered stay with their editions in A's outputs, and
//! the owner may forget them in bulk ([`remove_detached_branch_titles`]).

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_node_proto::{
    CatalogRef, CatalogTitle, OfferedFile, CATALOG_ITEM, MAX_CATALOG_BATCH_TITLES,
    MAX_CATALOG_CURSOR_BYTES, MAX_CATALOG_TITLE_BYTES, MAX_CATALOG_WANTED,
};
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use bookclerk_resolve as resolve;
use chrono::Utc;
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, FromQueryResult, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect,
};
use serde::Serialize;

use super::batch::{self, exec, request, text};
use super::enrollment::load_node_credential;
use super::trust::accounts_owned_by;
use super::uploads::{open_offer, OfferToOpen, UploadGrant, UploadSession};
use crate::config_documents::patron_is_limited;
use crate::entities::{
    accounts, edition_files, editions, holdings, node_upload_sessions, nodes, plugin_versions,
    store_listings, users,
};
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::store::holdings::{find_holdings, share_title_of};
use crate::store::write_batches::WriteBatches;
use crate::store::{LibraryStore, NewBook, NodeHoldingSelection};

/// Removal reason: the branch turned "Share this branch's books" off.
pub const DETACHED_STOPPED_SHARING: &str = "stopped_sharing";

/// Why a catalog session or answer is refused while the branch's owner has a
/// reading limit: what they share could describe a hidden book as their own.
pub const READING_LIMIT: &str = "reading_limit";

/// Removal reason: the branch left the library (or was revoked).
pub const DETACHED_LEFT: &str = "left";

/// Removal reason: a full pass of the branch's catalog no longer named it.
pub const DETACHED_WITHDRAWN: &str = "withdrawn";

/// The provenance text of titles shared by `node_id`: the holder key of
/// its node holdings.
#[must_use]
pub fn branch_provenance(node_id: &str) -> String {
    resolve::Holder::Node(node_id.to_string()).stored()
}

/// The `holdings.share_ref` of a title as the branch named it:
/// `store:product_id`, or `store@marketplace:product_id` when it names a
/// marketplace. Store ids and marketplaces carry neither `:` nor `@`
/// ([`bookclerk_node_proto::is_store_id`],
/// [`bookclerk_node_proto::is_marketplace`]), so the first `:` ends the
/// store part whatever the product id holds.
fn share_ref(reference: &CatalogRef) -> String {
    let CatalogRef {
        store,
        product_id,
        marketplace,
    } = reference;
    if marketplace.is_empty() {
        format!("{store}:{product_id}")
    } else {
        format!("{store}@{marketplace}:{product_id}")
    }
}

/// The catalog reference a `share_ref` names ([`share_ref`]).
fn split_share_ref(share_ref: &str) -> CatalogRef {
    let (head, product_id) = share_ref.split_once(':').unwrap_or(("", share_ref));
    let (store, marketplace) = head.split_once('@').unwrap_or((head, ""));
    CatalogRef {
        store: store.to_string(),
        product_id: product_id.to_string(),
        marketplace: marketplace.to_string(),
    }
}

/// How long a branch's catalog sync resumes incrementally before the
/// library asks for a full pass again, so titles a branch no longer has
/// (removed, or from a sub-branch that left) are withdrawn within a day.
pub const FULL_CATALOG_PASS_EVERY: chrono::Duration = chrono::Duration::hours(24);

/// How long a node holding may carry no share state before a session's
/// start removes it: longer than any catalog batch takes between linking a
/// title and writing its share state.
pub const UNSHARED_GRACE: chrono::Duration = chrono::Duration::minutes(10);

/// True when the branch's last full pass ended long enough ago (and no
/// pass is under way) that the next session starts from the beginning.
fn full_pass_due(row: &nodes::Model) -> bool {
    if row.catalog_pass_started_at.is_some() {
        return false;
    }
    row.catalog_full_pass_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_none_or(|at| Utc::now() - at.with_timezone(&Utc) >= FULL_CATALOG_PASS_EVERY)
}

/// RFC 3339 with nanoseconds, so stamps order as text.
fn stamp() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

/// The user who owns `node_id` when it is a branch this library still
/// trusts: a `host` node with a live credential and an active owner.
async fn branch_owner(store: &LibraryStore, node_id: &str) -> Result<Option<(nodes::Model, i64)>> {
    let Some(row) = nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    // A shared branch (shared node) shares this library's database: it is this
    // library, not a branch, and shares nothing over the socket.
    if row.kind != "branch" {
        return Ok(None);
    }
    let live = load_node_credential(store, node_id)
        .await?
        .is_some_and(|credential| credential.revoked_at.is_none());
    let Some(owner) = row.owner_user_id.filter(|_| live) else {
        return Ok(None);
    };
    let active = users::Entity::find_by_id(owner)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some_and(|user| UserStatus::parse(&user.status) == Some(UserStatus::Active));
    Ok(active.then_some((row, owner)))
}

/// An opened catalog session ([`begin_catalog`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSessionOpened {
    /// The new catalog fence.
    pub fence: i64,
    /// Where the branch resumes (empty: from the start).
    pub cursor: String,
    /// Titles recorded earlier whose files have not arrived.
    pub wanted: Vec<CatalogRef>,
    /// This library's "Acquire all of this branch's members' books"
    /// ([`super::set_branch_members_books`]).
    pub members_books: bool,
}

/// Outcome of [`begin_catalog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogBegin {
    /// The session is open under a new fence.
    Opened(CatalogSessionOpened),
    /// The node is not a branch this library trusts, or its owner has a
    /// reading limit (`reading_limit`).
    Refused(&'static str),
}

/// Opens (or reopens) `node_id`'s catalog sync with the settings the
/// branch reports: records them on its node row, bumps its catalog fence
/// (frames under an older fence are lost from now on), and answers where
/// to resume. A change of either setting restarts the pass from the start,
/// so titles the new setting excludes are withdrawn when the pass ends; so
/// does a session [`FULL_CATALOG_PASS_EVERY`] after the last full pass.
/// With sharing off, every title the branch shared is removed
/// (`stopped_sharing`). The same happens, and the session is refused, while
/// the branch's owner has a reading limit ([`patron_is_limited`]).
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn begin_catalog(
    store: &LibraryStore,
    node_id: &str,
    share_books: bool,
    include_branches: bool,
) -> Result<CatalogBegin> {
    for _ in 0..8 {
        let Some((row, owner)) = branch_owner(store, node_id).await? else {
            return Ok(CatalogBegin::Refused("not_a_branch"));
        };
        // A patron with a reading limit shares nothing: the session is
        // recorded as one that turned sharing off, which removes the titles
        // shared before the limit, and then refused.
        let limited = patron_is_limited(store, owner).await?;
        let share_books = share_books && !limited;
        let changed = row.share_books != Some(i64::from(share_books))
            || row.include_branches != Some(i64::from(include_branches));
        let cursor = if changed || !share_books || full_pass_due(&row) {
            String::new()
        } else {
            row.catalog_cursor.clone()
        };
        let pass_started_at = if cursor.is_empty() {
            Some(stamp())
        } else {
            row.catalog_pass_started_at.clone()
        };
        let fence = row.catalog_fence.saturating_add(1);
        let updated = nodes::Entity::update_many()
            .col_expr(
                nodes::Column::ShareBooks,
                Expr::value(i64::from(share_books)),
            )
            .col_expr(
                nodes::Column::IncludeBranches,
                Expr::value(i64::from(include_branches)),
            )
            .col_expr(nodes::Column::CatalogFence, Expr::value(fence))
            .col_expr(nodes::Column::CatalogCursor, Expr::value(cursor.clone()))
            .col_expr(
                nodes::Column::CatalogPassStartedAt,
                Expr::value(pass_started_at),
            )
            .filter(nodes::Column::NodeId.eq(node_id))
            .filter(nodes::Column::CatalogFence.eq(row.catalog_fence))
            .exec(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        if updated.rows_affected != 1 {
            continue;
        }
        let wanted = if share_books {
            // Holdings a batch linked under a fence that was gone by the
            // time it wrote carry no share state; once old enough that no
            // batch can still be writing them, they go.
            // `created_at` is written as `to_rfc3339`, so the cutoff is too.
            let cutoff = (Utc::now() - UNSHARED_GRACE).to_rfc3339();
            store
                .remove_node_holdings(node_id, NodeHoldingSelection::UnsharedBefore(&cutoff))
                .await?;
            pending_deliveries(store, node_id, MAX_CATALOG_WANTED).await?
        } else {
            // Guarded on this connection's fence: a newer connection that
            // shares again keeps what it links meanwhile.
            detach(
                store,
                node_id,
                NodeHoldingSelection::AllUnderFence(fence),
                DETACHED_STOPPED_SHARING,
            )
            .await?;
            Vec::new()
        };
        tracing::info!(
            node_id,
            fence,
            share_books,
            include_branches,
            resume = !cursor.is_empty(),
            limited,
            "opened a branch's catalog sync"
        );
        if limited {
            return Ok(CatalogBegin::Refused(READING_LIMIT));
        }
        return Ok(CatalogBegin::Opened(CatalogSessionOpened {
            fence,
            cursor,
            wanted,
            members_books: row.acquire_members_books == 1,
        }));
    }
    Err(LibraryError::Unavailable(
        "the branch's catalog fence kept changing".into(),
    ))
}

/// The node row and owner when `fence` is `node_id`'s live catalog fence,
/// the node is still a trusted branch, it still shares, and its owner has no
/// reading limit.
async fn live_catalog(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
) -> Result<Option<(nodes::Model, i64)>> {
    let Some((row, owner)) = branch_owner(store, node_id)
        .await?
        .filter(|(row, _)| row.catalog_fence == fence && fence > 0 && row.share_books == Some(1))
    else {
        return Ok(None);
    };
    // A limit set while the session was open ends it.
    if patron_is_limited(store, owner).await? {
        return Ok(None);
    }
    Ok(Some((row, owner)))
}

/// True while `fence` is `node_id`'s live catalog fence and it may share.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn catalog_fence_live(store: &LibraryStore, node_id: &str, fence: i64) -> Result<bool> {
    Ok(live_catalog(store, node_id, fence).await?.is_some())
}

/// Outcome of [`accept_catalog_batch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogAccept {
    /// The batch was recorded.
    Accepted {
        /// Titles recorded.
        upserted: u64,
        /// Titles skipped because this library already holds them for the
        /// branch's owner (no echo back), or because they formed no valid
        /// listing.
        skipped: u64,
        /// Titles whose files this library wants.
        wanted: Vec<CatalogRef>,
    },
    /// The fence is not live (or the branch no longer shares or is no
    /// longer trusted); nothing was recorded.
    Lost,
    /// The batch is not allowed; nothing was recorded.
    Refused(&'static str),
}

/// True for a cursor: bounded text without control characters.
fn is_cursor(cursor: &str) -> bool {
    cursor.len() <= MAX_CATALOG_CURSOR_BYTES && !cursor.chars().any(char::is_control)
}

/// The batch's shape problem, if any: the size bounds, each title's own
/// checks, and no title twice.
fn batch_problem(cursor: &str, titles: &[CatalogTitle]) -> Option<&'static str> {
    if titles.len() > MAX_CATALOG_BATCH_TITLES {
        return Some("batch_too_large");
    }
    if !is_cursor(cursor) {
        return Some("invalid_cursor");
    }
    let mut seen = BTreeSet::new();
    for title in titles {
        if serde_json::to_string(title).map_or(usize::MAX, |text| text.len())
            > MAX_CATALOG_TITLE_BYTES
        {
            return Some("title_too_large");
        }
        if let Some(problem) = title.problem() {
            return Some(problem);
        }
        if !seen.insert(title.reference()) {
            return Some("duplicate_title");
        }
    }
    None
}

/// One store listing's id, read alone.
#[derive(Debug, FromQueryResult)]
struct ListingIdRow {
    /// `store_listings.id`.
    id: String,
}

/// One store account's key, read alone.
#[derive(Debug, FromQueryResult)]
struct AccountKeyRow {
    /// The plugin the account belongs to.
    plugin_key: String,
    /// The account id on that plugin.
    account_id: String,
}

/// `pairs` (plugin key, account id) as one `OR` of exact matches on
/// `plugin` and `account`.
fn any_pair<C: ColumnTrait>(pairs: &[(String, String)], plugin: C, account: C) -> Condition {
    pairs.iter().fold(Condition::any(), |any, (p, a)| {
        any.add(
            Condition::all()
                .add(plugin.eq(p.as_str()))
                .add(account.eq(a.as_str())),
        )
    })
}

/// True when this library already holds `title` for `owned` (the store
/// accounts of the branch's owner): one of those accounts, on the store
/// the title names (the account's alias), holds a listing with the
/// title's product id. The branch got it from here.
///
/// Every read is narrow (ids or a count) and chunked within the database
/// plugin's bind limit and result page.
async fn held_here(
    store: &LibraryStore,
    owned: &BTreeSet<(String, String)>,
    title: &CatalogTitle,
) -> Result<bool> {
    if owned.is_empty() {
        return Ok(false);
    }
    // The product's listings (one per marketplace), a result page at a time.
    let page = super::trust::result_page(store).max(1);
    let mut listing_ids: Vec<String> = Vec::new();
    loop {
        let mut select = store_listings::Entity::find()
            .select_only()
            .column(store_listings::Column::Id)
            .filter(store_listings::Column::ProductId.eq(&title.product_id))
            .order_by_asc(store_listings::Column::Id)
            .limit(page);
        if let Some(last) = listing_ids.last() {
            select = select.filter(store_listings::Column::Id.gt(last.as_str()));
        }
        let rows = select
            .into_model::<ListingIdRow>()
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
        listing_ids.extend(rows.into_iter().map(|row| row.id));
        if !full {
            break;
        }
    }
    if listing_ids.is_empty() {
        return Ok(false);
    }
    // The owner's accounts on the title's store, a pair chunk at a time.
    let owned: Vec<(String, String)> = owned.iter().cloned().collect();
    let pairs_per_read = (super::catalog_lookup::in_chunk(store, 2) / 2).max(1);
    let mut on_store: Vec<(String, String)> = Vec::new();
    for part in owned.chunks(pairs_per_read) {
        on_store.extend(
            accounts::Entity::find()
                .select_only()
                .column(accounts::Column::PluginKey)
                .column(accounts::Column::AccountId)
                .filter(accounts::Column::Source.eq(&title.store))
                .filter(any_pair(
                    part,
                    accounts::Column::PluginKey,
                    accounts::Column::AccountId,
                ))
                .into_model::<AccountKeyRow>()
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)?
                .into_iter()
                .map(|row| (row.plugin_key, row.account_id)),
        );
    }
    if on_store.is_empty() {
        return Ok(false);
    }
    // Whether any of those accounts holds one of the listings.
    let listings_per_read = (super::catalog_lookup::in_chunk(store, 4) / 2).max(1);
    for listings in listing_ids.chunks(listings_per_read) {
        let pairs_per_read =
            (super::catalog_lookup::in_chunk(store, listings.len() + 2) / 2).max(1);
        for pairs in on_store.chunks(pairs_per_read) {
            let held = find_holdings()
                .filter(holdings::Column::HolderKind.eq("account"))
                .filter(holdings::Column::ListingId.is_in(listings.to_vec()))
                .filter(any_pair(
                    pairs,
                    holdings::Column::PluginKey,
                    holdings::Column::AccountId,
                ))
                .count(store.db())
                .await
                .map_err(LibraryError::Orm)?;
            if held > 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The plugin key this library files `store`'s listings under: the plugin
/// whose alias is `store` (a connected account's, else an installed
/// version's), or the store id itself when this library has no such
/// plugin. Editions still meet across plugin keys through their ASIN and
/// ISBN.
async fn listing_plugin_key(store: &LibraryStore, store_id: &str) -> Result<String> {
    if let Some(account) = accounts::Entity::find()
        .filter(accounts::Column::Source.eq(store_id))
        .order_by_asc(accounts::Column::PluginKey)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    {
        return Ok(account.plugin_key);
    }
    Ok(plugin_versions::Entity::find()
        .filter(plugin_versions::Column::ManifestId.eq(store_id))
        .order_by_asc(plugin_versions::Column::PluginKey)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map_or_else(|| store_id.to_string(), |version| version.plugin_key))
}

/// The listing a shared title describes, filed under `plugin_key`: its
/// metadata, ASIN scoped to its marketplace, ISBN, and media kind from
/// its content kind.
///
/// # Errors
///
/// Returns [`resolve::ListingError`] when the title fails listing
/// validation.
pub fn listing_from_catalog_title(
    title: &CatalogTitle,
    plugin_key: &str,
) -> std::result::Result<resolve::Listing, resolve::ListingError> {
    let meta = &title.metadata;
    let published_at = meta
        .published_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&Utc));
    let book = NewBook {
        product_id: title.product_id.clone(),
        plugin_key: plugin_key.to_string(),
        source: title.store.clone(),
        account_id: String::new(),
        asin: meta.asin.clone(),
        isbn: meta.isbn.clone(),
        marketplace: title.marketplace.clone(),
        title: meta.title.clone(),
        authors: meta.authors.clone(),
        narrators: meta.narrators.clone(),
        series: meta.series.clone(),
        series_index: meta.series_index.clone(),
        series_asin: None,
        purchased_at: None,
        publisher: meta.publisher.clone(),
        length_minutes: meta.length_minutes,
        is_abridged: false,
        content_kind: meta
            .content_kind
            .clone()
            .unwrap_or_else(|| String::from("book")),
        categories: None,
        subtitle: meta.subtitle.clone(),
        published_at,
    };
    crate::store::library_model::listing_from_book(&book)
}

/// The gate every statement of a catalog batch carries: `node_id`'s
/// catalog fence is still the batch's, the branch still shares, and its
/// credential is live. Binds: [`live_catalog_binds`].
const LIVE_CATALOG_GATE: &str = "EXISTS (SELECT 1 FROM nodes WHERE node_id = ? \
       AND catalog_fence = ? AND share_books = 1) \
     AND EXISTS (SELECT 1 FROM node_credentials \
       WHERE node_id = ? AND revoked_at IS NULL)";

/// The binds of [`LIVE_CATALOG_GATE`].
fn live_catalog_binds(node_id: &str, fence: i64) -> Vec<DbValue> {
    vec![text(node_id), batch::int(fence), text(node_id)]
}

/// One catalog batch read and checked, ready to write in one gated
/// transaction ([`apply_catalog_batch`]).
struct PreparedCatalogBatch {
    /// The batch's operation id.
    operation_id: String,
    /// The cursor move first, then one statement per recorded title, then
    /// one per title skipped as held here (marking its holding seen).
    statements: Vec<TypedDbStatement>,
    /// Title statements in `statements` (after the cursor move).
    titles: usize,
    /// `seen_pass` statements in `statements`, after the titles'; the
    /// statements after them retire replaced holdings' share state.
    held: usize,
    /// Titles skipped because this library already holds them, or because
    /// they formed no valid listing.
    skipped: u64,
    /// Titles whose files this library wants.
    wanted: Vec<CatalogRef>,
    /// The full pass this batch ends, when it is the last batch of one.
    ends_pass: Option<String>,
    /// The branch's other holdings of titles this batch linked: a title
    /// that now resolves to another listing (its store's listings are
    /// filed under another plugin) leaves its earlier holding behind, which goes
    /// once the batch is written.
    replaced: Vec<String>,
}

/// Records one batch of `node_id`'s shared titles under `fence`, then the
/// cursor after it. Every title is checked before any is written; a title
/// this library already holds for the branch's owner is skipped. Each
/// other title is resolved into the library model and held by the branch
/// (`holding_added` when new), and the holding's share state is written
/// with the cursor (in one transaction when the database plugin's
/// statement limit allows, else in parts with the cursor last), each
/// statement gated on the fence
/// still being live, the branch still sharing and its credential live. A
/// holding is stamped with the pass under way, and with `done` (the last
/// batch of a pass) while a pass from the start is under way, the
/// branch's holdings the pass did not name are removed (`withdrawn`) and
/// the pass ends; `done` on a resumed incremental pass changes nothing
/// more.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn accept_catalog_batch(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
    cursor: &str,
    done: bool,
    titles: &[CatalogTitle],
) -> Result<CatalogAccept> {
    match prepare_catalog_batch(store, node_id, fence, cursor, done, titles).await? {
        Ok(prepared) => apply_catalog_batch(store, node_id, fence, prepared).await,
        Err(outcome) => Ok(outcome),
    }
}

/// Reads and checks one batch ([`accept_catalog_batch`]), linking each
/// recorded title's listing and node holding: the batch's statements, or
/// the outcome when nothing is to be written.
async fn prepare_catalog_batch(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
    cursor: &str,
    done: bool,
    titles: &[CatalogTitle],
) -> Result<std::result::Result<PreparedCatalogBatch, CatalogAccept>> {
    if let Some(problem) = batch_problem(cursor, titles) {
        return Ok(Err(CatalogAccept::Refused(problem)));
    }
    let Some((row, owner)) = live_catalog(store, node_id, fence).await? else {
        return Ok(Err(CatalogAccept::Lost));
    };
    let owned = accounts_owned_by(store, owner).await?;
    let holder = resolve::Holder::Node(node_id.to_string());
    let held_by_node = resolve::HoldingDraft {
        holder: holder.clone(),
        entitlement: resolve::Entitlement::Purchase,
        access: Some(resolve::HoldingAccess::Available),
        purchased_at: None,
    };
    let pass = row.catalog_pass_started_at.clone();
    let now = stamp();
    let gated = |sql: &str, mut binds: Vec<DbValue>| {
        binds.extend(live_catalog_binds(node_id, fence));
        exec(&format!("{sql} AND {LIVE_CATALOG_GATE}"), binds)
    };
    // The cursor moves only under the live fence.
    let mut statements = vec![gated(
        "UPDATE nodes SET catalog_cursor = ?, catalog_synced_at = ? WHERE node_id = ?",
        vec![text(cursor), text(&now), text(node_id)],
    )];
    // A Member's branch shares that patron's word for its titles.
    let reporter = crate::trust::node_reporter(store, node_id).await?;
    let mut skipped = 0u64;
    let mut wanted = Vec::new();
    let mut plugin_keys: BTreeMap<String, String> = BTreeMap::new();
    // A title skipped as held here is still one the branch named: a
    // holding recorded for it earlier is stamped with the pass, so the
    // pass's end does not withdraw it as gone from the branch.
    let mut held_seen = Vec::new();
    let mut linked: BTreeMap<String, String> = BTreeMap::new();
    for title in titles {
        let reference = share_ref(&title.reference());
        if held_here(store, &owned, title).await? {
            skipped += 1;
            if let Some(pass) = &pass {
                // A holding recorded before references named a marketplace
                // carries the reference without one; it is the same title.
                let unmarked = share_ref(&CatalogRef {
                    marketplace: String::new(),
                    ..title.reference()
                });
                held_seen.push(gated(
                    "UPDATE holdings SET seen_pass = ? WHERE node_id = ? AND share_ref IN (?, ?)",
                    vec![text(pass), text(node_id), text(&reference), text(&unmarked)],
                ));
            }
            continue;
        }
        let plugin_key = match plugin_keys.get(&title.store) {
            Some(key) => key.clone(),
            None => {
                let key = listing_plugin_key(store, &title.store).await?;
                plugin_keys.insert(title.store.clone(), key.clone());
                key
            }
        };
        let listing = match listing_from_catalog_title(title, &plugin_key) {
            Ok(listing) => listing.said_by(reporter),
            Err(err) => {
                tracing::warn!(
                    node_id,
                    store = %title.store,
                    product_id = %title.product_id,
                    error = %err,
                    "a shared title forms no listing; skipped"
                );
                skipped += 1;
                continue;
            }
        };
        // The link is written ahead of the gated batch (the link batch
        // checks sharing and the credential, not the catalog fence). When
        // the batch then finds its fence gone (`Lost`), a holding its link
        // created is left without share state; the next session's start
        // removes such holdings once no batch can still be writing them
        // ([`UNSHARED_GRACE`]).
        let plan = store.record_listing(&listing, &held_by_node).await?;
        let Some(holding) = find_holdings()
            .filter(holdings::Column::ListingId.eq(&plan.listing.id))
            .filter(holdings::Column::Holder.eq(holder.stored()))
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            // The branch stopped sharing, left or was revoked since the
            // read above: the link wrote no holding.
            return Ok(Err(CatalogAccept::Lost));
        };
        // `batch_problem` refused a reference twice in one batch, so this
        // reference is new here. It is recorded before the conflict check
        // below so that a holding it replaces is still retired even when
        // the reference itself is skipped.
        linked.insert(reference.clone(), holding.id.clone());
        if let Some((other, _)) = linked
            .iter()
            .find(|(other, id)| **id == holding.id && **other != reference)
        {
            // Two references in this batch resolved to one holding (#1373).
            // The holding keeps the first reference's share state rather
            // than taking the last one's, so neither title is recorded or
            // asked for under the other's digest.
            tracing::warn!(
                node_id,
                reference = %reference,
                kept = %other,
                holding = %holding.id,
                "a shared title links to a holding another title in the batch took; skipped"
            );
            skipped += 1;
            continue;
        }
        let digest = title.manifest_digest();
        let shared = serde_json::to_string(title)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("catalog title: {err}")))?;
        statements.push(gated(
            "UPDATE holdings SET share_ref = ?, share_title = ?, share_digest = ?, \
               seen_pass = COALESCE(?, seen_pass), updated_at = ? \
              WHERE id = ?",
            vec![
                text(&reference),
                text(&shared),
                text(&digest),
                batch::text_opt(pass.as_deref()),
                text(&now),
                text(&holding.id),
            ],
        ));
        if holding.delivered_digest.as_deref() != Some(digest.as_str())
            && wanted.len() < MAX_CATALOG_WANTED
            && !refusal_stands(&holding, &digest, Utc::now())
            && !edition_has_other_audio(store, node_id, &plan.listing.edition_id, &holding.id)
                .await?
        {
            wanted.push(title.reference());
        }
    }
    let recorded = statements.len() - 1;
    let held = held_seen.len();
    statements.extend(held_seen);
    let replaced = replaced_holdings(store, node_id, &linked).await?;
    // A replaced holding stops being shared in the batch that advances the
    // cursor, so it is never chosen for the title again even when its
    // removal below is skipped (a newer connection raised the fence first);
    // with no share state it is then left to the unshared sweep. The ids
    // go in as few statements as fit the backend's binds and statement
    // size (usually one), so a batch that replaces many titles adds about
    // one statement rather than one per title.
    let retire = |ids: &[String]| {
        let marks = vec!["?"; ids.len()].join(", ");
        let mut binds = vec![text(&now), text(node_id)];
        binds.extend(ids.iter().map(|id| text(id)));
        gated(
            &format!(
                "UPDATE holdings SET share_ref = NULL, share_title = NULL, share_digest = NULL, \
                   updated_at = ? \
                  WHERE node_id = ? AND id IN ({marks})"
            ),
            binds,
        )
    };
    let fits = |ids: &[String]| store.admits_read(&retire(ids));
    for chunk in crate::store::holdings::fitting_chunks(&replaced, store.wide_lookup_chunk(), fits)
    {
        statements.push(retire(chunk));
    }
    Ok(Ok(PreparedCatalogBatch {
        operation_id: format!("catalog-batch:{node_id}:{fence}:{now}"),
        statements,
        titles: recorded,
        held,
        skipped,
        wanted,
        ends_pass: pass.filter(|_| done),
        replaced,
    }))
}

/// The node's holdings that share a reference with a holding this batch
/// linked (`linked` maps each reference to the holding kept for it) but
/// are not that holding: ones a title's newer listing replaced. A holding
/// this batch keeps for any reference is never one of them, even when it
/// still carries a reference the batch skipped (#1373). The
/// references are read in chunks that fit the backend's binds and
/// statement size, and each chunk in keyset pages of at most one result
/// page.
///
/// # Errors
///
/// Returns the read error.
async fn replaced_holdings(
    store: &LibraryStore,
    node_id: &str,
    linked: &BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let page_rows = super::trust::result_page(store);
    let query = |refs: &[String], after: &str| {
        holdings::Entity::find()
            .select_only()
            .column(holdings::Column::Id)
            .column(holdings::Column::ShareRef)
            .filter(holdings::Column::HolderKind.eq("node"))
            .filter(holdings::Column::NodeId.eq(node_id))
            .filter(holdings::Column::ShareRef.is_in(refs.iter().cloned()))
            .filter(holdings::Column::Id.gt(after.to_string()))
            .order_by_asc(holdings::Column::Id)
            .limit(page_rows)
    };
    let refs: Vec<String> = linked.keys().cloned().collect();
    let fits = |part: &[String]| {
        super::sea_exec(&query(part, "")).map_or(true, |stmt| store.admits_read(&stmt))
    };
    let kept_here: std::collections::BTreeSet<&String> = linked.values().collect();
    let mut replaced = Vec::new();
    for chunk in crate::store::holdings::fitting_chunks(&refs, store.wide_lookup_chunk(), fits) {
        let mut after = String::new();
        loop {
            let page = query(chunk, &after)
                .into_model::<RefRow>()
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)?;
            let Some(last) = page.last() else {
                break;
            };
            after.clone_from(&last.id);
            let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= page_rows;
            for row in page {
                let kept = row.share_ref.as_ref().and_then(|r| linked.get(r));
                if kept.is_some_and(|kept| *kept != row.id) && !kept_here.contains(&row.id) {
                    replaced.push(row.id);
                }
            }
            if !full {
                break;
            }
        }
    }
    Ok(replaced)
}

/// Writes a prepared batch's statements: titles recorded, or `None` when
/// the batch's gate no longer holds.
///
/// A batch that fits one transaction under the database plugin's
/// `maxStatements` and request size is written as one. A larger one (a
/// full batch from the branch is about one statement per title, more than
/// the host minimum's 40) goes in several: first the title and `seen_pass`
/// statements, each part ending with a gated probe that shows whether the
/// gate still held, then the cursor move with the share-state retirements,
/// so the cursor only moves once every title before it is written. A part
/// written before the gate failed leaves the cursor where it was, and the
/// branch sends those titles again; each statement sets the same values
/// again, so writing it twice changes nothing.
///
/// # Errors
///
/// Returns the write error, or an error when a statement alone is larger
/// than one request may carry.
async fn write_catalog_statements(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
    prepared: &PreparedCatalogBatch,
) -> Result<Option<u64>> {
    let caps = store.db_capabilities();
    let statements = &prepared.statements;
    let mut whole = WriteBatches::new(caps, "catalog batch");
    let mut parts = 0usize;
    for stmt in statements {
        if whole.push(stmt.clone())?.is_some() {
            parts += 1;
        }
    }
    if parts == 0 {
        let reply =
            batch::execute_host_batch(store, request(&prepared.operation_id, statements.clone()))
                .await?;
        return Ok((batch::rows_affected(&reply, 0) == 1).then(|| {
            (1..=prepared.titles)
                .map(|index| batch::rows_affected(&reply, index))
                .sum()
        }));
    }
    let body_end = 1 + prepared.titles + prepared.held;
    let mut binds = vec![text(&stamp()), text(node_id)];
    binds.extend(live_catalog_binds(node_id, fence));
    let probe = exec(
        &format!(
            "UPDATE nodes SET catalog_synced_at = ? WHERE node_id = ? AND {LIVE_CATALOG_GATE}"
        ),
        binds,
    );
    let mut cut = WriteBatches::new(caps, "catalog batch").with_trailer(probe)?;
    // Each part with how many of its statements (from its start) record
    // titles: the titles come before the `seen_pass` stamps.
    let mut parts = Vec::new();
    for stmt in &statements[1..body_end] {
        parts.extend(cut.push(stmt.clone())?);
    }
    parts.extend(cut.finish());
    let mut titles_left = prepared.titles;
    let body: Vec<(Vec<TypedDbStatement>, usize)> = parts
        .into_iter()
        .map(|part| {
            let titles = titles_left.min(part.len().saturating_sub(1));
            titles_left -= titles;
            (part, titles)
        })
        .collect();
    let mut upserted = 0u64;
    for (index, (part, titles)) in body.into_iter().enumerate() {
        let probe_at = part.len() - 1;
        let reply = batch::execute_host_batch(
            store,
            request(&format!("{}:part-{index}", prepared.operation_id), part),
        )
        .await?;
        if batch::rows_affected(&reply, probe_at) != 1 {
            return Ok(None);
        }
        upserted += (0..titles)
            .map(|at| batch::rows_affected(&reply, at))
            .sum::<u64>();
    }
    let mut last = vec![statements[0].clone()];
    last.extend(statements[body_end..].iter().cloned());
    let reply = batch::execute_host_batch(store, request(&prepared.operation_id, last)).await?;
    Ok((batch::rows_affected(&reply, 0) == 1).then_some(upserted))
}

/// Writes a prepared batch ([`write_catalog_statements`];
/// [`CatalogAccept::Lost`] when its gate no longer holds), then, when it ends a
/// full pass, removes the branch's holdings the pass did not name and
/// ends the pass.
async fn apply_catalog_batch(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
    prepared: PreparedCatalogBatch,
) -> Result<CatalogAccept> {
    let Some(upserted) = write_catalog_statements(store, node_id, fence, &prepared).await? else {
        return Ok(CatalogAccept::Lost);
    };
    if !prepared.replaced.is_empty() {
        store
            .remove_node_holdings(
                node_id,
                NodeHoldingSelection::Replaced {
                    ids: &prepared.replaced,
                    fence,
                },
            )
            .await?;
    }
    // Ending the pass follows the batch rather than joining it: the
    // removal is paged and may take several batches. When a step fails
    // the pass stays under way and the branch's next sync, which ends
    // with another `done` batch, ends it again.
    if let Some(pass) = prepared.ends_pass {
        // Each removal is guarded on this pass still being the node's under
        // this batch's fence: a pass started over keeps what it stamps, and
        // a newer connection resuming the pass keeps what it links (its own
        // `done` batch ends the pass).
        let selected = store
            .remove_node_holdings(
                node_id,
                NodeHoldingSelection::UnseenBy { pass: &pass, fence },
            )
            .await?;
        if selected > 0 {
            tracing::info!(
                node_id,
                selected,
                reason = DETACHED_WITHDRAWN,
                "a branch's full catalog pass withdrew titles it no longer names"
            );
        }
        let now = stamp();
        let mut binds = vec![text(&now), text(node_id), text(&pass)];
        binds.extend(live_catalog_binds(node_id, fence));
        batch::execute_host_batch(
            store,
            request(
                &format!("catalog-pass-end:{node_id}:{fence}:{now}"),
                vec![exec(
                    &format!(
                        "UPDATE nodes SET catalog_pass_started_at = NULL, \
                           catalog_full_pass_at = ? \
                          WHERE node_id = ? AND catalog_pass_started_at = ? \
                            AND {LIVE_CATALOG_GATE}"
                    ),
                    binds,
                )],
            ),
        )
        .await?;
    }
    Ok(CatalogAccept::Accepted {
        upserted,
        skipped: prepared.skipped,
        wanted: prepared.wanted,
    })
}

/// True when `edition_id` already has audio in this library's outputs
/// that this holding did not deliver: an acquire's, another account's
/// upload, another branch's delivery, or this branch's delivery for
/// another title it still shares (two listings of one edition are
/// delivered once). Such a title's files are not asked for again. The
/// holding's own uploads never count against it, nor do the branch's
/// uploads for a holding that is gone (an earlier holding of the same
/// title, removed when the branch stopped sharing and held again since
/// under a new id). A key claimed by an upload that was aborted, or left
/// open past its token's life, holds no audio and does not count either.
pub(super) async fn edition_has_other_audio(
    store: &LibraryStore,
    node_id: &str,
    edition_id: &str,
    holding_id: &str,
) -> Result<bool> {
    let found = edition_files::Entity::find()
        .filter(edition_files::Column::OwnerKind.eq("edition"))
        .filter(edition_files::Column::OwnerId.eq(edition_id))
        .filter(edition_files::Column::Role.eq(crate::store::FileRole::Audio.as_str()))
        .filter(
            edition_files::Column::Writer.not_in_subquery(
                Query::select()
                    .column(node_upload_sessions::Column::UploadId)
                    .from(node_upload_sessions::Entity)
                    .cond_where(
                        Condition::any()
                            .add(
                                node_upload_sessions::Column::State
                                    .is_in(["aborted", "discarding"]),
                            )
                            .add(
                                Condition::all()
                                    .add(node_upload_sessions::Column::State.eq("open"))
                                    .add(node_upload_sessions::Column::ExpiresAt.lt(stamp())),
                            ),
                    )
                    .to_owned(),
            ),
        )
        .filter(
            edition_files::Column::Writer.not_in_subquery(
                Query::select()
                    .column(node_upload_sessions::Column::UploadId)
                    .from(node_upload_sessions::Entity)
                    .and_where(node_upload_sessions::Column::HoldingId.eq(holding_id))
                    .to_owned(),
            ),
        )
        .filter(
            edition_files::Column::Writer.not_in_subquery(
                catalog_uploads_of(node_id)
                    .and_where(
                        node_upload_sessions::Column::HoldingId.not_in_subquery(
                            Query::select()
                                .column(holdings::Column::Id)
                                .from(holdings::Entity)
                                .and_where(holdings::Column::NodeId.eq(node_id))
                                .and_where(holdings::Column::Id.ne(holding_id))
                                .to_owned(),
                        ),
                    )
                    .to_owned(),
            ),
        )
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(found > 0)
}

/// Most node holdings one page of [`pending_deliveries`] reads.
const PENDING_PAGE: u64 = 200;

/// Up to `limit` of `node_id`'s shared titles whose files have not
/// arrived (or changed since), leaving out titles whose edition already
/// has audio here from another writer, and titles whose current manifest's
/// copy this library could not take less than a day ago
/// ([`refuse_catalog_title`]).
///
/// A left-out title whose edition's audio on record was all left behind by
/// a branch that no longer holds the title, while no node holding of that
/// edition is delivered, is recorded as delivered by those files, so it
/// can still be passed on after that branch left.
///
/// # Errors
///
/// Returns the read error.
pub async fn pending_deliveries(
    store: &LibraryStore,
    node_id: &str,
    limit: usize,
) -> Result<Vec<CatalogRef>> {
    let mut out = Vec::new();
    let mut after = String::new();
    let now = Utc::now();
    let page_rows = PENDING_PAGE.min(super::trust::result_page(store));
    while out.len() < limit {
        let page = find_holdings()
            .filter(holdings::Column::HolderKind.eq("node"))
            .filter(holdings::Column::NodeId.eq(node_id))
            .filter(holdings::Column::ShareDigest.is_not_null())
            .filter(holdings::Column::Id.gt(after.clone()))
            .order_by_asc(holdings::Column::Id)
            .limit(page_rows)
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let Some(last) = page.last() else {
            break;
        };
        after.clone_from(&last.id);
        let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= page_rows;
        for row in page {
            if out.len() >= limit || row.delivered_digest == row.share_digest {
                continue;
            }
            let Some(reference) = row.share_ref.as_deref() else {
                continue;
            };
            let edition = store_listings::Entity::find_by_id(row.listing_id.clone())
                .one(store.db())
                .await
                .map_err(LibraryError::Orm)?;
            if let Some(listing) = edition {
                if edition_has_other_audio(store, node_id, &listing.edition_id, &row.id).await? {
                    // Suppressed: another writer's files are here. When no
                    // holding of the edition is delivered any more (its
                    // writer stopped sharing) and those files are this
                    // title's manifest, this holding is delivered by them.
                    adopt_left_behind_files(store, &row, &listing.edition_id).await?;
                    continue;
                }
            }
            // A standing refusal only stops the title being asked for; it
            // doesn't keep it from adopting left-behind files above.
            if row
                .share_digest
                .as_deref()
                .is_some_and(|digest| refusal_stands(&row, digest, now))
            {
                continue;
            }
            out.push(split_share_ref(reference));
        }
        if !full {
            break;
        }
    }
    Ok(out)
}

/// How long a title whose copy this library could not take is left out of
/// the files asked for ([`refuse_catalog_title`]): what was in the way (a
/// full destination, a failing probe) may be fixed meanwhile, so it is
/// asked for again after this.
const REFUSAL_RETRY_AFTER: chrono::Duration = chrono::Duration::days(1);

/// True when node holding `row` had manifest `digest` refused for good
/// less than [`REFUSAL_RETRY_AFTER`] before `now`.
fn refusal_stands(row: &holdings::Model, digest: &str, now: chrono::DateTime<Utc>) -> bool {
    row.refused_digest.as_deref() == Some(digest)
        && row
            .refused_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| now - at.with_timezone(&Utc) < REFUSAL_RETRY_AFTER)
}

/// Records that this library could not take the copy a branch offered of
/// node holding `holding_id`'s title (its probe failed, a destination
/// refused it, or the acquire failed), against `digest`, the manifest
/// digest the failed offer was granted for, so the title is not asked for
/// again on every session (#321). A changed manifest, or a day, lifts it:
/// nothing is recorded once the holding has moved on to another manifest,
/// which this library has not tried. A holding that is gone records
/// nothing, and neither does one with an open offer of an unexpired token
/// (checked in the same write): that offer may still commit, and a
/// refusal recorded beside it would only hide its title.
///
/// # Errors
///
/// Returns the write error.
pub async fn refuse_catalog_title(
    store: &LibraryStore,
    holding_id: &str,
    digest: &str,
) -> Result<()> {
    let now = stamp();
    let statements = vec![exec(
        "UPDATE holdings SET refused_digest = ?, refused_at = ?, updated_at = ? \
          WHERE id = ? AND holder_kind = 'node' AND share_digest = ? \
            AND NOT EXISTS (SELECT 1 FROM node_upload_sessions AS upload \
                 WHERE upload.holding_id = holdings.id AND upload.state = 'open' \
                   AND upload.expires_at > ?)",
        vec![
            text(digest),
            text(&now),
            text(&now),
            text(holding_id),
            text(digest),
            text(&now),
        ],
    )];
    batch::execute_host_batch(
        store,
        request(
            &format!("catalog-offer-refused:{holding_id}:{now}"),
            statements,
        ),
    )
    .await?;
    Ok(())
}

/// Records node holding `row` (shared, not delivered) as delivered by the
/// files edition `edition_id` already has here, when another branch's
/// offer left them and that branch no longer delivers the edition (#942).
///
/// Only files a branch left behind are adopted: the edition must have
/// audio on record, and every audio file on record must have been written
/// by a committed catalog offer whose holding is gone (its branch stopped
/// sharing the title). Audio of an acquire, of a job's offer, of an
/// aborted or open offer, of a branch that was removed (its upload
/// sessions go with it), or of a holding still held (its branch still
/// shares the title, under any digest) is never adopted. A holding
/// delivered before under another digest is not either: its own earlier
/// files are not the left-behind ones. The files are the library's own,
/// named by its acquire, so a title passed on from here lists them as they
/// are stored, not as the branch named them.
///
/// The edition's audio is enough, whatever companion files the manifest
/// lists: as for an offer of a title this library already holds, the
/// library keeps its own copy, and a companion it lacks comes from its own
/// later acquire, not from the branch.
///
/// The write is one guarded statement: it lands only while
/// the holding still shares the digest read here and no node holding of
/// the edition has its current digest delivered, so a branch delivering
/// meanwhile keeps the proof to itself.
///
/// # Errors
///
/// Returns an error when a read or the write fails.
async fn adopt_left_behind_files(
    store: &LibraryStore,
    row: &holdings::Model,
    edition_id: &str,
) -> Result<()> {
    let Some(digest) = row.share_digest.as_deref() else {
        return Ok(());
    };
    if row.delivered_digest.is_some() || edition_delivered_elsewhere(store, row, edition_id).await?
    {
        return Ok(());
    }
    let audio = crate::store::FileRole::Audio.as_str();
    let recorded = edition_files::Entity::find()
        .filter(edition_files::Column::OwnerKind.eq("edition"))
        .filter(edition_files::Column::OwnerId.eq(edition_id))
        .filter(edition_files::Column::Role.eq(audio))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    if recorded.is_empty() || !left_behind(store, &recorded).await? {
        return Ok(());
    }
    let now = stamp();
    let statements = vec![exec(
        "UPDATE holdings SET delivered_digest = share_digest, delivered_at = ?, updated_at = ? \
          WHERE id = ? AND holder_kind = 'node' AND share_digest = ? \
            AND (delivered_digest IS NULL OR delivered_digest <> share_digest) \
            AND NOT EXISTS (SELECT 1 FROM holdings AS other \
                 WHERE other.holder_kind = 'node' AND other.id <> ? \
                   AND other.delivered_digest = other.share_digest \
                   AND other.listing_id IN \
                       (SELECT id FROM store_listings WHERE edition_id = ?))",
        vec![
            text(&now),
            text(&now),
            text(&row.id),
            text(digest),
            text(&row.id),
            text(edition_id),
        ],
    )];
    let reply = batch::execute_host_batch(
        store,
        request(&format!("catalog-adopt-files:{}:{now}", row.id), statements),
    )
    .await?;
    if batch::rows_affected(&reply, 0) == 1 {
        tracing::info!(
            holding_id = %row.id,
            edition_id,
            "a shared title is delivered by the files another branch left for its edition"
        );
    }
    Ok(())
}

/// True when another node holding of `edition_id` than `row` has its
/// current manifest delivered: such a holding keeps the edition's delivered
/// proof, so [`adopt_left_behind_files`] has nothing to adopt and sends no
/// write.
///
/// # Errors
///
/// Returns the read error.
async fn edition_delivered_elsewhere(
    store: &LibraryStore,
    row: &holdings::Model,
    edition_id: &str,
) -> Result<bool> {
    let found = find_holdings()
        .filter(holdings::Column::HolderKind.eq("node"))
        .filter(holdings::Column::Id.ne(row.id.as_str()))
        .filter(sea_orm::sea_query::ExprTrait::equals(
            Expr::col(holdings::Column::DeliveredDigest),
            holdings::Column::ShareDigest,
        ))
        .filter(
            holdings::Column::ListingId.in_subquery(
                Query::select()
                    .column(store_listings::Column::Id)
                    .from(store_listings::Entity)
                    .and_where(store_listings::Column::EditionId.eq(edition_id))
                    .to_owned(),
            ),
        )
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(found > 0)
}

/// True when every audio file in `recorded` is one a branch left behind,
/// as [`adopt_left_behind_files`] requires: its writer is a committed
/// catalog offer whose holding no longer exists. A writer with no upload
/// session on record (an acquire, a pruned job offer, an offer of a
/// removed node) never is.
///
/// # Errors
///
/// Returns the read error.
async fn left_behind(store: &LibraryStore, recorded: &[edition_files::Model]) -> Result<bool> {
    let audio = crate::store::FileRole::Audio.as_str();
    let writers: BTreeSet<&str> = recorded
        .iter()
        .filter(|file| file.role == audio)
        .map(|file| file.writer.as_str())
        .collect();
    if writers
        .iter()
        .any(|writer| crate::store::AcquireWriter::is_acquire(writer))
    {
        return Ok(false);
    }
    let sessions = node_upload_sessions::Entity::find()
        .filter(node_upload_sessions::Column::UploadId.is_in(writers.iter().copied()))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    // A writer with no session can't be shown to be a catalog offer: a
    // job's offer session is pruned while its files stay, and a removed
    // node takes its sessions with it.
    if sessions.len() != writers.len() {
        return Ok(false);
    }
    for session in &sessions {
        if session.job_id != CATALOG_ITEM || session.state != "committed" {
            return Ok(false);
        }
    }
    let held = holdings::Entity::find()
        .filter(
            holdings::Column::Id.is_in(sessions.iter().map(|session| session.holding_id.as_str())),
        )
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(held == 0)
}

/// The node holding through which `node_id` shares the title it names
/// `reference`, with its edition and the title as shared.
async fn shared_holding(
    store: &LibraryStore,
    node_id: &str,
    reference: &CatalogRef,
) -> Result<Option<(holdings::Model, String, CatalogTitle)>> {
    let Some(row) = find_holdings()
        .filter(holdings::Column::HolderKind.eq("node"))
        .filter(holdings::Column::NodeId.eq(node_id))
        .filter(holdings::Column::ShareRef.eq(share_ref(reference)))
        .filter(holdings::Column::ShareDigest.is_not_null())
        .order_by_asc(holdings::Column::Id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    let Some(title) = share_title_of(
        store,
        &row.id,
        row.share_digest.as_deref().unwrap_or_default(),
    )
    .await?
    .and_then(|text| serde_json::from_str::<CatalogTitle>(&text).ok()) else {
        return Ok(None);
    };
    let Some(listing) = store_listings::Entity::find_by_id(row.listing_id.clone())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    Ok(Some((row, listing.edition_id, title)))
}

/// Opens the upload of the copy `node_id` offers of one title it shares
/// (`catalog.offer`), bound to its catalog `fence` and received by
/// `receiving_node_id`, for the receiving node to take through the
/// library's own acquire ([`super::commit_copy_offer`]).
///
/// Granted only while the fence is live, for a title the branch shares
/// here, with well-formed files (`catalog_offer_problem`) read as the
/// manifest `digest` the holding shares (`manifest_changed` otherwise),
/// when the title's edition has no audio here from another writer
/// (`edition_has_files`). The offer names no storage key: the library's
/// acquire names every file itself, so a branch never chooses where a
/// file goes. The newest offer of a title from the branch wins, as for a
/// job's offers.
///
/// # Errors
///
/// Returns an error when a read or the insert fails.
pub async fn grant_catalog_offer(
    store: &LibraryStore,
    node_id: &str,
    fence: i64,
    receiving_node_id: &str,
    reference: &CatalogRef,
    digest: &str,
    files: &[OfferedFile],
) -> Result<UploadGrant> {
    if live_catalog(store, node_id, fence).await?.is_none() {
        return Ok(UploadGrant::Lost);
    }
    if let Some(problem) = bookclerk_node_proto::catalog_offer_problem(reference, files) {
        return Ok(UploadGrant::Refused(problem));
    }
    let Some((row, edition_id, _)) = shared_holding(store, node_id, reference).await? else {
        return Ok(UploadGrant::Refused("unknown_title"));
    };
    // The branch read the offered files as manifest `digest`: files it
    // changed since it last listed the title are not this manifest's, and
    // wait until it lists the title again.
    if row.share_digest.as_deref() != Some(digest) {
        return Ok(UploadGrant::Refused("manifest_changed"));
    }
    if edition_has_other_audio(store, node_id, &edition_id, &row.id).await? {
        return Ok(UploadGrant::Refused("edition_has_files"));
    }
    open_offer(
        store,
        &OfferToOpen {
            node_id,
            job_id: CATALOG_ITEM,
            generation: fence,
            receiving_node_id,
            holding_id: &row.id,
            files,
            catalog_digest: Some(digest),
            catalog_edition: Some(&edition_id),
        },
    )
    .await
}

/// The upload ids of `node_id`'s catalog offers.
fn catalog_uploads_of(node_id: &str) -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(node_upload_sessions::Column::UploadId)
        .from(node_upload_sessions::Entity)
        .and_where(node_upload_sessions::Column::NodeId.eq(node_id))
        .and_where(node_upload_sessions::Column::JobId.eq(CATALOG_ITEM))
        .to_owned()
}

/// Commits a catalog offer the receiving node's acquire took: records the
/// shared manifest as delivered on the node holding. One batch, each
/// statement gated on the offer being open, the catalog fence still being
/// the node's with its sharing on, and its credential live; the delivered
/// digest is written only while the holding still shares the digest the
/// offer was granted for and its listing still sells the edition it sold
/// at grant (refused `edition_changed` otherwise). A concurrent identical
/// commit that landed first answers committed.
///
/// The acquire already recorded the title, so a fence lost meanwhile does
/// not undo it: the library holds the copy, and the branch's next pass
/// finds the title delivered by those files or offers it again.
///
/// # Errors
///
/// Returns an error when a read or the batch fails.
pub(super) async fn commit_catalog_offer(
    store: &LibraryStore,
    session: &UploadSession,
) -> Result<super::uploads::UploadCommit> {
    use super::uploads::UploadCommit;
    if session.state == super::uploads::STATE_COMMITTED {
        return Ok(UploadCommit::Committed);
    }
    if live_catalog(store, &session.node_id, session.generation)
        .await?
        .is_none()
    {
        return Ok(UploadCommit::Lost);
    }
    let (Some(digest), Some(edition)) = (
        session.catalog_digest.as_deref(),
        session.catalog_edition.as_deref(),
    ) else {
        return Ok(UploadCommit::Refused("unknown_title"));
    };
    // The take stored the files of the edition the holding's listing sold
    // at grant; once the listing sells another (an Administrator pinned
    // it elsewhere meanwhile), those files do not deliver the title.
    if !holding_sells_edition(store, &session.holding_id, edition).await? {
        return Ok(UploadCommit::Refused("edition_changed"));
    }
    let now = stamp();
    let statements = vec![
        exec(
            "UPDATE node_upload_sessions SET state = 'committed', committed_at = ? \
              WHERE upload_id = ? AND state = 'open' \
                AND EXISTS (SELECT 1 FROM nodes WHERE node_id = ? AND catalog_fence = ? \
                             AND share_books = 1) \
                AND EXISTS (SELECT 1 FROM node_credentials \
                             WHERE node_id = ? AND revoked_at IS NULL) \
                AND EXISTS (SELECT 1 FROM holdings WHERE holdings.id = ? \
                               AND holdings.listing_id IN \
                                   (SELECT id FROM store_listings WHERE edition_id = ?))",
            vec![
                text(&now),
                text(&session.upload_id),
                text(&session.node_id),
                batch::int(session.generation),
                text(&session.node_id),
                text(&session.holding_id),
                text(edition),
            ],
        ),
        exec(
            "UPDATE holdings SET delivered_digest = ?, delivered_at = ?, updated_at = ? \
              WHERE id = ? AND share_digest = ? \
                AND listing_id IN (SELECT id FROM store_listings WHERE edition_id = ?) \
                AND EXISTS (\
                SELECT 1 FROM node_upload_sessions \
                 WHERE upload_id = ? AND state = 'committed' AND committed_at = ?)",
            vec![
                text(digest),
                text(&now),
                text(&now),
                text(&session.holding_id),
                text(digest),
                text(edition),
                text(&session.upload_id),
                text(&now),
            ],
        ),
    ];
    let reply = batch::execute_host_batch(
        store,
        request(
            &format!("catalog-offer-commit:{}:{now}", session.upload_id),
            statements,
        ),
    )
    .await?;
    if batch::rows_affected(&reply, 0) != 1 {
        // A concurrent identical commit may have landed in between.
        // Or the listing moved to another edition since the check above.
        let again = super::uploads::load_upload(store, &session.upload_id).await?;
        return Ok(match again {
            Some(row) if row.state == super::uploads::STATE_COMMITTED => UploadCommit::Committed,
            Some(row)
                if row.state == "open"
                    && !holding_sells_edition(store, &session.holding_id, edition).await? =>
            {
                UploadCommit::Refused("edition_changed")
            }
            Some(row) if row.state == "open" => UploadCommit::Lost,
            _ => UploadCommit::Refused("upload_aborted"),
        });
    }
    tracing::info!(
        node_id = %session.node_id,
        fence = session.generation,
        upload_id = %session.upload_id,
        delivered = batch::rows_affected(&reply, 1) == 1,
        "took a branch's shared title into the library"
    );
    Ok(UploadCommit::Committed)
}

/// True while holding `holding_id`'s listing sells edition `edition_id`.
///
/// # Errors
///
/// Returns the read error.
async fn holding_sells_edition(
    store: &LibraryStore,
    holding_id: &str,
    edition_id: &str,
) -> Result<bool> {
    Ok(matches!(
        store.file_owner_of_holding(holding_id).await?,
        Some(crate::FileOwner::Edition(owner)) if owner == edition_id
    ))
}

/// Removes every holding of `node_id` (it stopped sharing, left or was
/// revoked; `reason` is logged), each with `holding_removed`; answers how
/// many went. Files already delivered stay with their editions.
///
/// # Errors
///
/// Returns the read or write error.
pub async fn detach_branch_titles(
    store: &LibraryStore,
    node_id: &str,
    reason: &str,
) -> Result<u64> {
    detach(store, node_id, NodeHoldingSelection::All, reason).await
}

/// Removes the holdings of `node_id` that `selection` names, logging
/// `reason`; answers how many were selected.
///
/// # Errors
///
/// Returns the read or write error.
async fn detach(
    store: &LibraryStore,
    node_id: &str,
    selection: NodeHoldingSelection<'_>,
    reason: &str,
) -> Result<u64> {
    let removed = store.remove_node_holdings(node_id, selection).await?;
    if removed > 0 {
        tracing::info!(node_id, removed, reason, "removed a branch's titles");
    }
    Ok(u64::try_from(removed).unwrap_or(u64::MAX))
}

/// The condition that a file record is one `node_id`'s (or, with `None`,
/// any branch's) catalog offers delivered for an edition nothing here holds any more: an entry left by
/// a branch that stopped sharing, withdrew the title or left. An edition
/// an account or another branch still holds keeps the records, since its
/// files are still that edition's.
fn left_behind_by(node_id: Option<&str>) -> Condition {
    let writers = match node_id {
        Some(node_id) => catalog_uploads_of(node_id),
        None => Query::select()
            .column(node_upload_sessions::Column::UploadId)
            .from(node_upload_sessions::Entity)
            .and_where(node_upload_sessions::Column::JobId.eq(CATALOG_ITEM))
            .to_owned(),
    };
    Condition::all()
        .add(edition_files::Column::OwnerKind.eq("edition"))
        .add(edition_files::Column::Writer.in_subquery(writers))
        .add(
            edition_files::Column::OwnerId.not_in_subquery(
                Query::select()
                    .column(store_listings::Column::EditionId)
                    .from(store_listings::Entity)
                    .and_where(
                        store_listings::Column::Id.in_subquery(
                            Query::select()
                                .column(holdings::Column::ListingId)
                                .from(holdings::Entity)
                                .to_owned(),
                        ),
                    )
                    .to_owned(),
            ),
        )
}

/// How many editions `node_id` (or any branch) left entries for
/// ([`left_behind_by`]), counted in the database so the answer never
/// depends on how many rows one read may return.
async fn editions_left_behind(store: &LibraryStore, node_id: Option<&str>) -> Result<u64> {
    editions::Entity::find()
        .filter(
            editions::Column::Id.in_subquery(
                Query::select()
                    .column(edition_files::Column::OwnerId)
                    .from(edition_files::Entity)
                    .cond_where(left_behind_by(node_id))
                    .to_owned(),
            ),
        )
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)
}

/// Forgets the files branches left behind (entries "from a branch that
/// left" and the like), of one branch or of every one: the
/// `edition_files` records its catalog offers wrote for editions nothing
/// here holds any more. Answers how many editions' entries went. The files
/// themselves stay in this library's outputs.
///
/// An edition left with no file on record also loses its acquire state in
/// the same batch: the library no longer knows a copy of it, so a branch
/// that shares the title again is asked for its files and its take
/// acquires them, rather than finding the edition acquired and recording
/// a delivery with no files behind it. An edition that keeps files of
/// another writer (an acquire, another branch's offer) keeps its state.
///
/// # Errors
///
/// Returns the read or write error.
pub async fn remove_detached_branch_titles(
    store: &LibraryStore,
    node_id: Option<&str>,
) -> Result<u64> {
    let removed = editions_left_behind(store, node_id).await?;
    if removed == 0 {
        return Ok(0);
    }
    // The catalog offers whose files are forgotten: the branch's, or every
    // branch's.
    let (writers, writer_params) = match node_id {
        Some(node_id) => (
            "SELECT upload_id FROM node_upload_sessions WHERE node_id = ? AND job_id = ?",
            vec![text(node_id), text(CATALOG_ITEM)],
        ),
        None => (
            "SELECT upload_id FROM node_upload_sessions WHERE job_id = ?",
            vec![text(CATALOG_ITEM)],
        ),
    };
    let held = "SELECT edition_id FROM store_listings \
                WHERE id IN (SELECT listing_id FROM holdings)";
    let left_behind =
        format!("owner_kind = 'edition' AND writer IN ({writers}) AND owner_id NOT IN ({held})");
    let reset_params: Vec<DbValue> = writer_params
        .iter()
        .chain(writer_params.iter())
        .cloned()
        .collect();
    let statements = vec![
        exec(
            &format!(
                "DELETE FROM edition_acquisitions \
                 WHERE edition_id IN (SELECT owner_id FROM edition_files WHERE {left_behind}) \
                   AND edition_id NOT IN (SELECT owner_id FROM edition_files \
                     WHERE owner_kind = 'edition' AND writer NOT IN ({writers}))"
            ),
            reset_params,
        ),
        exec(
            &format!("DELETE FROM edition_files WHERE {left_behind}"),
            writer_params,
        ),
    ];
    batch::execute_host_batch(
        store,
        request(
            &format!(
                "branch-titles-forgotten:{}:{}",
                node_id.unwrap_or("*"),
                stamp()
            ),
            statements,
        ),
    )
    .await?;
    Ok(removed)
}

/// One title a branch shares, as the owner's Settings → Branches lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BranchTitle {
    /// The node holding's id (a catalog offer's `holding_id`).
    pub uuid: String,
    /// `node:<node_id>`.
    pub provenance: String,
    /// The branch's node id.
    pub node_id: String,
    /// The user it belongs to here (the branch's owner).
    pub owner_user_id: Option<i64>,
    /// Store id.
    pub store: String,
    /// Product id.
    pub product_id: String,
    /// Display title.
    pub title: String,
    /// Authors.
    pub authors: Option<String>,
    /// Storage key of the primary audio file.
    pub primary_key: String,
    /// True once the current manifest's files arrived.
    pub delivered: bool,
    /// RFC 3339 last change.
    pub updated_at: String,
}

/// Titles branches share, of one branch or all, by holding id, at most
/// `limit`.
///
/// # Errors
///
/// Returns the read error.
pub async fn list_branch_titles(
    store: &LibraryStore,
    node_id: Option<&str>,
    limit: u64,
) -> Result<Vec<BranchTitle>> {
    let mut find = find_holdings()
        .filter(holdings::Column::HolderKind.eq("node"))
        .filter(holdings::Column::ShareDigest.is_not_null())
        .order_by_asc(holdings::Column::Id);
    if let Some(node_id) = node_id {
        find = find.filter(holdings::Column::NodeId.eq(node_id));
    }
    let rows = find
        .limit(limit.min(super::trust::result_page(store)))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut owners: BTreeMap<String, Option<i64>> = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let node = row.node_id.clone().unwrap_or_default();
        let owner = match owners.get(&node) {
            Some(owner) => *owner,
            None => {
                let owner = nodes::Entity::find_by_id(node.clone())
                    .one(store.db())
                    .await
                    .map_err(LibraryError::Orm)?
                    .and_then(|n| n.owner_user_id);
                owners.insert(node.clone(), owner);
                owner
            }
        };
        let shared: Option<CatalogTitle> = match row.share_digest.as_deref() {
            Some(digest) => share_title_of(store, &row.id, digest).await?,
            None => None,
        }
        .and_then(|text| serde_json::from_str(&text).ok());
        let reference = split_share_ref(row.share_ref.as_deref().unwrap_or_default());
        out.push(BranchTitle {
            delivered: row.delivered_digest.is_some() && row.delivered_digest == row.share_digest,
            uuid: row.id,
            provenance: row.holder,
            node_id: node,
            owner_user_id: owner,
            store: reference.store,
            product_id: reference.product_id,
            title: shared
                .as_ref()
                .map(|t| t.metadata.title.clone())
                .unwrap_or_default(),
            authors: shared.as_ref().and_then(|t| t.metadata.authors.clone()),
            primary_key: shared.map(|t| t.primary_key).unwrap_or_default(),
            updated_at: row.updated_at,
        });
    }
    Ok(out)
}

/// Counts of one branch's shared titles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct BranchTitleCounts {
    /// Titles it shares now.
    #[schema(example = 128)]
    pub shared: u64,
    /// Of those, titles whose files arrived.
    #[schema(example = 120)]
    pub delivered: u64,
    /// Editions whose files it delivered that nothing in this library holds
    /// any more (it stopped sharing, left, or withdrew them, and no store
    /// account or other branch here holds them).
    #[schema(example = 3)]
    pub detached: u64,
}

/// A node holding's share and delivered digests, read by column name
/// One node holding's id and share reference, read by name.
#[derive(Debug, FromQueryResult)]
struct RefRow {
    /// `holdings.id`.
    id: String,
    /// `holdings.share_ref`: the title as the branch named it ([`share_ref`]).
    share_ref: Option<String>,
}

/// [`BranchTitleCounts`] of `node_id`.
///
/// # Errors
///
/// Returns the read error.
pub async fn branch_title_counts(store: &LibraryStore, node_id: &str) -> Result<BranchTitleCounts> {
    let shared_rows = || {
        holdings::Entity::find()
            .filter(holdings::Column::HolderKind.eq("node"))
            .filter(holdings::Column::NodeId.eq(node_id))
            .filter(holdings::Column::ShareDigest.is_not_null())
    };
    let shared = shared_rows()
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let delivered = shared_rows()
        .filter(sea_orm::sea_query::ExprTrait::equals(
            Expr::col(holdings::Column::DeliveredDigest),
            holdings::Column::ShareDigest,
        ))
        .count(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let detached = editions_left_behind(store, Some(node_id)).await?;
    Ok(BranchTitleCounts {
        shared,
        delivered,
        detached,
    })
}

/// Upper clamp for one [`forwardable_branch_title_keys_page`] read.
///
/// A key row is a handful of short columns, so this many stay far below the
/// 256 KiB inline result cap of an adapter that does not stream.
pub const FORWARDABLE_KEYS_MAX_PAGE: u64 = 256;

/// The identity of one title a branch shares with this install, without
/// its metadata or file manifest.
///
/// Read in keyset pages by [`forwardable_branch_title_keys_page`]; the full
/// title is loaded only when it is needed, by [`forwardable_branch_title`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardableBranchKey {
    /// The node holding's id; the keyset cursor of the page reader.
    pub id: String,
    /// The title as the branch named it: store id (`audible`, `libro`,
    /// ...), product id and marketplace.
    pub reference: CatalogRef,
    /// RFC 3339 last change, as stored.
    pub updated_at: String,
    /// The files of the current manifest arrived here, so the title may be
    /// passed on. Rows without it are returned so a page's length still
    /// tells the caller whether more rows follow.
    pub delivered: bool,
}

/// One narrow node holding row as read; columns are matched by name.
///
/// Positional tuples are not used: the database proxy hands rows over as
/// maps ordered by column name, so a tuple would bind columns out of order.
#[derive(Debug, sea_orm::FromQueryResult)]
struct BranchKeyRow {
    /// Holding id.
    id: String,
    /// The title as the branch named it ([`share_ref`]).
    share_ref: Option<String>,
    /// RFC 3339 last change.
    updated_at: String,
    /// Digest of the shared manifest.
    share_digest: Option<String>,
    /// Digest of the manifest whose files were delivered.
    delivered_digest: Option<String>,
}

/// On a branch: one keyset page of the titles its own branches share with
/// it, identity columns only, by holding id.
///
/// Only keys with [`ForwardableBranchKey::delivered`] set may be passed on.
///
/// # Arguments
///
/// * `store` - This install's library.
/// * `after_id` - The last [`ForwardableBranchKey::id`] of the previous
///   page, or `None` for the first page.
/// * `limit` - Rows wanted, clamped to 1..=[`FORWARDABLE_KEYS_MAX_PAGE`].
///
/// # Returns
///
/// Up to `limit` keys in ascending id order; fewer than `limit` means the
/// last page.
///
/// # Errors
///
/// Returns the read error.
pub async fn forwardable_branch_title_keys_page(
    store: &LibraryStore,
    after_id: Option<&str>,
    limit: u64,
) -> Result<Vec<ForwardableBranchKey>> {
    let mut query = holdings::Entity::find()
        .select_only()
        .column(holdings::Column::Id)
        .column(holdings::Column::ShareRef)
        .column(holdings::Column::UpdatedAt)
        .column(holdings::Column::ShareDigest)
        .column(holdings::Column::DeliveredDigest)
        .filter(holdings::Column::HolderKind.eq("node"))
        .filter(holdings::Column::ShareDigest.is_not_null())
        .order_by_asc(holdings::Column::Id);
    if let Some(after_id) = after_id {
        query = query.filter(holdings::Column::Id.gt(after_id));
    }
    let rows = query
        .limit(limit.clamp(1, FORWARDABLE_KEYS_MAX_PAGE))
        .into_model::<BranchKeyRow>()
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(rows
        .into_iter()
        .map(|row| ForwardableBranchKey {
            delivered: row.delivered_digest.is_some() && row.delivered_digest == row.share_digest,
            id: row.id,
            reference: split_share_ref(row.share_ref.as_deref().unwrap_or_default()),
            updated_at: row.updated_at,
        })
        .collect())
}

/// A title one of this install's branches shares, ready to pass on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardableBranchTitle {
    /// The node holding's id.
    pub id: String,
    /// The title as the branch shared it.
    pub title: CatalogTitle,
    /// RFC 3339 last change.
    pub updated_at: String,
}

/// On a branch: the title shared through node holding `id` when it may
/// still be passed on (still held, files of its current manifest
/// delivered).
///
/// # Arguments
///
/// * `store` - This install's library.
/// * `id` - The holding id, from a [`ForwardableBranchKey`].
///
/// # Returns
///
/// The title, or `None` when the holding is gone or not delivered.
///
/// # Errors
///
/// Returns the read error.
pub async fn forwardable_branch_title(
    store: &LibraryStore,
    id: &str,
) -> Result<Option<ForwardableBranchTitle>> {
    let Some(row) = find_holdings()
        .filter(holdings::Column::Id.eq(id))
        .filter(holdings::Column::HolderKind.eq("node"))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    let Some(digest) = row.share_digest.as_deref() else {
        return Ok(None);
    };
    if row.delivered_digest.as_deref() != Some(digest) {
        return Ok(None);
    }
    Ok(share_title_of(store, &row.id, digest)
        .await?
        .and_then(|text| serde_json::from_str::<CatalogTitle>(&text).ok())
        .map(|title| ForwardableBranchTitle {
            id: row.id,
            title,
            updated_at: row.updated_at,
        }))
}

#[cfg(test)]
#[path = "branch_catalog_tests.rs"]
mod tests;
