//! Catalog lookup between libraries: a library asks the branches that
//! joined it whether they can supply works it knows, and records their
//! answers in its shared listing pool.
//!
//! Work ids are local to each library, so a question names the work by its
//! strong identifiers ([`bookclerk_node_proto::LookupWork`]): the edition
//! ASINs, ISBNs and OpenLibrary ids of the library's editions of it, and
//! its OpenLibrary work id. Titles are never compared on either side.
//!
//! On the library:
//!
//! 1. [`ask_branches`] stores one `catalog_lookups` row per trusted branch
//!    and work (a new question, or one whose answer is older than
//!    [`LOOKUP_ANSWER_TTL`]) and wakes each branch with a
//!    `catalog.asked` node message. The message is a hint; the rows are
//!    the state.
//! 2. The branch pulls them ([`pending_questions`], the `catalog.questions`
//!    frame), at most [`bookclerk_node_proto::MAX_LOOKUP_WORKS`] at a time.
//!    A question sent and not answered within [`LOOKUP_RESEND`] goes out
//!    again.
//! 3. [`record_answers`] (the `catalog.found` frame) stores each edition
//!    the branch can supply as a catalog listing from source
//!    `branch:<node>` ([`branch_listing_key`]): plugin key `branch:<node>`,
//!    product id `<store>:<product id>`. An edition is kept only when the
//!    resolver places it, through a shared identifier, on an edition this
//!    library already has of the asked work; anything else is dropped, so
//!    a branch cannot add works or editions here. Listings the branch named
//!    earlier for the same work and no longer names are expired. Search
//!    and Discover read them like any listing; [`branch_listings_for_works`]
//!    returns the current ones.
//!
//! On the branch, [`answer_questions`] maps each question to a work of its
//! own library by identifier (a strong identifier first; a weak ISBN only
//! when it names one work) and lists the books of that work its people
//! hold: the owner's always, and the members' while the link's "List my
//! members' books" setting is on and the member has not opted out
//! ([`set_catalog_listing_opt_out`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_node_proto::{
    found_problem, Availability, BranchRequest, CatalogMetadata, LookupAnswer, LookupEdition,
    LookupFormat, LookupIdentifier, LookupScheme, LookupWork, MAX_LOOKUP_EDITIONS,
    MAX_LOOKUP_IDENTIFIERS, MAX_LOOKUP_WORKS,
};
use bookclerk_plugin_abi::TypedDbStatement;
use bookclerk_resolve as resolve;
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::batch::{exec, request, rows_affected, text};
use super::enrollment::load_node_credential;
use super::node_queue::{notify_node, NodeMessage};
use crate::entities::{
    account_links, catalog_listing_optouts, catalog_lookups, edition_identifiers, editions,
    expressions, nodes, portal_identities, store_listings, users, work_identifiers,
};
use crate::error::{LibraryError, Result};
use crate::models::{AcquireStatus, UserStatus};
use crate::store::catalog_listings::{CatalogListing, ListingDetail};
use crate::store::{AcquireTitle, LibraryStore};

/// How long a branch's answer stands: a question answered longer ago is
/// asked again the next time [`ask_branches`] names its work.
pub const LOOKUP_ANSWER_TTL: chrono::Duration = chrono::Duration::days(1);

/// How long a sent question waits for its answer before it is sent again.
pub const LOOKUP_RESEND: chrono::Duration = chrono::Duration::minutes(10);

/// How long a `branch:<node>` listing counts as current after the branch
/// last named it: a day of answer life plus a day for the next question to
/// be asked and answered.
pub const BRANCH_LISTING_TTL: chrono::Duration = chrono::Duration::days(2);

/// Plugin key prefix of the listings branches answer with.
pub const BRANCH_LISTING_PREFIX: &str = "branch:";

/// Binds an `IN (...)` read here may add besides the list (its other
/// filters), so a chunk plus them stays within the adapter's bind limit.
const READ_FIXED_BINDS: usize = 4;

/// Binds of an [`ask_branches`] statement besides its `IN (...)` list.
const ASK_FIXED_BINDS: usize = 3;

/// Most ids per `IN (...)` list, whatever the adapter allows.
const MAX_IN_LIST: usize = 200;

/// Ids per `IN (...)` list on `store`'s database plugin: its advertised
/// bind limit less `fixed` binds the statement also carries, at least 1
/// and at most [`MAX_IN_LIST`].
pub(crate) fn in_chunk(store: &LibraryStore, fixed: usize) -> usize {
    usize::try_from(store.db_capabilities().max_binds)
        .unwrap_or(usize::MAX)
        .saturating_sub(fixed)
        .clamp(1, MAX_IN_LIST)
        .min(result_page(store))
}

/// Rows per read on `store`'s database plugin: its advertised
/// `maxResultRows` (at least 1; [`MAX_IN_LIST`] when it sets none).
pub(crate) fn result_page(store: &LibraryStore) -> usize {
    match store.db_capabilities().max_result_rows {
        0 => MAX_IN_LIST,
        rows => usize::try_from(rows).unwrap_or(MAX_IN_LIST).max(1),
    }
}

/// Every row `select` reads (at most `cap`), in pages of
/// [`result_page`] rows so no reply exceeds the plugin's `maxResultRows`.
/// The primary key is appended to `select`'s order, so pages don't overlap.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn read_paged<E>(
    store: &LibraryStore,
    select: sea_orm::Select<E>,
    cap: Option<u64>,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
{
    read_paged_by(store, select, cap, result_page(store)).await
}

/// [`read_paged`] in pages of at most `page` rows (at least 1), for rows
/// wide enough that [`result_page`] of them could pass the plugin's byte
/// limits.
///
/// A page the plugin refuses for its result bytes is read again at half
/// the rows (see [`read_shrinking`]), so a page of rows wider than the
/// caller estimated still reads.
///
/// # Errors
///
/// Returns the read error, including a byte-limit refusal of a single row.
pub(crate) async fn read_paged_by<E>(
    store: &LibraryStore,
    select: sea_orm::Select<E>,
    cap: Option<u64>,
    page: usize,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
{
    use sea_orm::{Iterable as _, PrimaryKeyToColumn as _};
    let mut select = select;
    for key in E::PrimaryKey::iter() {
        select = select.order_by_asc(key.into_column());
    }
    let page = u64::try_from(page.max(1)).unwrap_or(1);
    read_shrinking(page, cap, |offset, limit| {
        let select = select.clone();
        async move {
            select
                .offset(offset)
                .limit(limit)
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)
        }
    })
    .await
}

/// Whether `err` is the plugin refusing a reply for its size in bytes, which
/// fewer rows can fix.
pub(crate) fn is_result_bytes_limit(err: &LibraryError) -> bool {
    err.limit().is_some_and(|limit| {
        matches!(
            limit.limit.as_str(),
            "maxResultBytes"
                | "maxAtomicResultBytes"
                | "maxStreamedResultBytes"
                | "maxPayloadBytes"
        )
    })
}

/// Whether `err` is the plugin refusing a reply because rows are too wide:
/// for its bytes ([`is_result_bytes_limit`]) or because one stored cell is
/// wider than `maxCellBytes` (a value written before a smaller cap). Reading
/// fewer rows can narrow the first; the second only leaves the row out.
pub(crate) fn is_too_wide_to_read(err: &LibraryError) -> bool {
    is_result_bytes_limit(err)
        || err
            .limit()
            .is_some_and(|limit| limit.limit.as_str() == "maxCellBytes")
}

/// Every row `fetch(offset, limit)` returns (at most `cap`), in pages of at
/// most `page` rows.
///
/// A page refused for its result bytes is asked again at half the rows; the
/// smaller page then holds for the rest of the read. A single row refused
/// for its bytes is returned as the error.
///
/// # Errors
///
/// Returns the first error `fetch` returns that fewer rows cannot fix.
pub(crate) async fn read_shrinking<T, F, Fut>(
    page: u64,
    cap: Option<u64>,
    mut fetch: F,
) -> Result<Vec<T>>
where
    F: FnMut(u64, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<T>>>,
{
    read_shrinking_with_tail(page, cap, |offset, _, size| fetch(offset, size)).await
}

/// Reads bounded pages as in [`read_shrinking`], passing the last returned
/// row to the next query so grouped or projected reads can seek by key.
///
/// # Errors
///
/// Returns the first read error that reducing the requested page size cannot fix.
pub(crate) async fn read_shrinking_with_tail<T, F, Fut>(
    page: u64,
    cap: Option<u64>,
    mut fetch: F,
) -> Result<Vec<T>>
where
    F: FnMut(u64, Option<&T>, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<T>>>,
{
    let mut page = page.max(1);
    let mut out = Vec::new();
    loop {
        let read = u64::try_from(out.len()).unwrap_or(u64::MAX);
        let want = cap.map_or(page, |cap| page.min(cap.saturating_sub(read)));
        if want == 0 {
            return Ok(out);
        }
        match fetch(read, out.last(), want).await {
            Ok(rows) => {
                let got = rows.len();
                out.extend(rows);
                if u64::try_from(got).unwrap_or(0) < want {
                    return Ok(out);
                }
            }
            Err(err) if want > 1 && is_result_bytes_limit(&err) => page = want / 2,
            Err(err) => return Err(err),
        }
    }
}

/// Rows read per [`pending_questions`] call, so works with no identifiers
/// skipped along the way do not starve the batch.
const PENDING_SCAN: u64 = 400;

/// The plugin key of listings answered by branch `node_id`.
#[must_use]
pub fn branch_listing_key(node_id: &str) -> String {
    format!("{BRANCH_LISTING_PREFIX}{node_id}")
}

/// RFC 3339 now, with microseconds so stamps order as text.
pub(crate) fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// Parses a stored RFC 3339 stamp.
fn parse(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// True when `node_id` is a branch this library trusts: a `host` node with
/// a live credential and an active owner user.
pub(crate) async fn is_trusted_branch(store: &LibraryStore, row: &nodes::Model) -> Result<bool> {
    if row.kind != "branch" {
        return Ok(false);
    }
    let Some(owner) = row.owner_user_id else {
        return Ok(false);
    };
    let live = load_node_credential(store, &row.node_id)
        .await?
        .is_some_and(|credential| credential.revoked_at.is_none());
    if !live {
        return Ok(false);
    }
    Ok(users::Entity::find_by_id(owner)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some_and(|user| UserStatus::parse(&user.status) == Some(UserStatus::Active)))
}

/// The person a trusted branch acts for: the user who owns its node row,
/// or `None` when `node_id` is not a branch this library trusts
/// ([`is_trusted_branch`]).
///
/// # Errors
///
/// Returns the read error.
pub async fn trusted_branch_owner(store: &LibraryStore, node_id: &str) -> Result<Option<i64>> {
    let Some(node) = nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if !is_trusted_branch(store, &node).await? {
        return Ok(None);
    }
    Ok(node.owner_user_id)
}

/// The branches this library trusts, by node id.
///
/// # Errors
///
/// Returns the read error.
pub async fn trusted_branches(store: &LibraryStore) -> Result<Vec<String>> {
    let rows = read_paged(
        store,
        nodes::Entity::find()
            .filter(nodes::Column::Kind.eq("branch"))
            .filter(nodes::Column::OwnerUserId.is_not_null())
            .order_by_asc(nodes::Column::NodeId),
        None,
    )
    .await?;
    let mut out = Vec::new();
    for row in rows {
        if is_trusted_branch(store, &row).await? {
            out.push(row.node_id);
        }
    }
    Ok(out)
}

/// True when `node_id` is a branch this library trusts.
pub(super) async fn trusts(store: &LibraryStore, node_id: &str) -> Result<bool> {
    match nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    {
        Some(row) => is_trusted_branch(store, &row).await,
        None => Ok(false),
    }
}

/// Runs `statements` as atomic batches sized to the database plugin.
///
/// # Returns
///
/// The rows the statements changed, summed.
pub(crate) async fn run_batches(
    store: &LibraryStore,
    what: &'static str,
    statements: Vec<TypedDbStatement>,
) -> Result<u64> {
    let mut batches = crate::store::write_batches::WriteBatches::new(store.db_capabilities(), what);
    let mut full = Vec::new();
    for statement in statements {
        if let Some(batch) = batches.push(statement)? {
            full.push(batch);
        }
    }
    full.extend(batches.finish());
    let mut changed = 0;
    for batch in full {
        let count = batch.len();
        let operation_id = format!("catalog-lookup-{}", uuid::Uuid::new_v4());
        let reply = store
            .execute_host_batch(request(&operation_id, batch))
            .await?;
        changed += (0..count).map(|i| rows_affected(&reply, i)).sum::<u64>();
    }
    Ok(changed)
}

/// What [`ask_branches`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskReport {
    /// Branches asked.
    pub branches: usize,
    /// Questions added or asked again, over every branch.
    pub asked: u64,
}

/// Asks every trusted branch about `work_ids`.
///
/// A work a branch was never asked about gets a new question; one whose
/// answer is older than [`LOOKUP_ANSWER_TTL`] is asked again; one waiting
/// for its answer, or answered recently, is left alone. A work id this
/// library does not have is skipped. Each branch with a new question gets a
/// `catalog.asked` wakeup.
///
/// # Arguments
///
/// * `work_ids` - Works of this library to ask about.
///
/// # Errors
///
/// Returns a read or write error.
pub async fn ask_branches(store: &LibraryStore, work_ids: &[String]) -> Result<AskReport> {
    let works: BTreeSet<&String> = work_ids.iter().collect();
    let branches = trusted_branches(store).await?;
    let mut report = AskReport {
        branches: branches.len(),
        asked: 0,
    };
    if works.is_empty() {
        return Ok(report);
    }
    let now = Utc::now();
    let now_text = stamp(now);
    let stale = stamp(now - LOOKUP_ANSWER_TTL);
    let works: Vec<&String> = works.into_iter().collect();
    for node_id in &branches {
        let mut statements = fitting_statements(store, &works, |part| {
            let marks = vec!["?"; part.len()].join(", ");
            exec(
                &format!(
                    "UPDATE catalog_lookups SET asked_at = ?, sent_at = NULL, answered_at = NULL \
                     WHERE node_id = ? AND answered_at IS NOT NULL AND answered_at < ? \
                     AND work_id IN ({marks})"
                ),
                [text(&now_text), text(node_id), text(&stale)]
                    .into_iter()
                    .chain(part.iter().map(|id| text(id)))
                    .collect(),
            )
        });
        statements.extend(fitting_statements(store, &works, |part| {
            let marks = vec!["?"; part.len()].join(", ");
            exec(
                &format!(
                    "INSERT OR IGNORE INTO catalog_lookups (node_id, work_id, asked_at) \
                     SELECT ?, id, ? FROM works WHERE id IN ({marks})"
                ),
                [text(node_id), text(&now_text)]
                    .into_iter()
                    .chain(part.iter().map(|id| text(id)))
                    .collect(),
            )
        }));
        let asked = run_batches(store, "catalog question", statements).await?;
        if asked > 0 {
            notify_node(store, node_id, NodeMessage::CatalogAsked {}).await;
        }
        report.asked += asked;
    }
    Ok(report)
}

/// Reads `ids` in chunks with `query`, each statement narrowed until it
/// fits the database plugin's limits (`maxBinds`, `maxPayloadBytes`,
/// `maxRequestBytes`); see [`crate::store::library_model::find_chunked`].
pub(crate) async fn read_chunked<E, F>(
    store: &LibraryStore,
    ids: &[String],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(Vec<String>) -> sea_orm::Select<E>,
{
    crate::store::library_model::find_chunked::<E, _>(store, ids, |part| query(part.to_vec())).await
}

/// Binds a [`read_chunked_all`] statement may carry besides its `ids`: the
/// query's other filters and the page's limit and offset.
pub(crate) const PAGED_FIXED_BINDS: usize = 8;

/// [`read_chunked`] for a key that can match several rows (a work's
/// expressions, an edition's identifiers, a product's listings): each chunk
/// is read a database result page at a time, so one key with more rows
/// than `maxResultRows` is still read in full.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn read_chunked_all<E, F>(
    store: &LibraryStore,
    ids: &[String],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(Vec<String>) -> sea_orm::Select<E>,
{
    let fits = |part: &[String]| {
        super::sea_exec(&query(part.to_vec()))
            .map(|statement| store.admits_read(&statement))
            .unwrap_or(true)
    };
    let mut out = Vec::new();
    let mut rest = ids;
    while !rest.is_empty() {
        let mut width = in_chunk(store, PAGED_FIXED_BINDS).min(rest.len());
        while width > 1 && !fits(&rest[..width]) {
            width /= 2;
        }
        let (part, tail) = rest.split_at(width);
        out.extend(read_paged(store, query(part.to_vec()), None).await?);
        rest = tail;
    }
    Ok(out)
}

/// [`read_chunked_all`] reading only the columns `query` selects, into `M`
/// (a [`sea_orm::FromQueryResult`] projection), for callers that need a
/// few narrow columns of wide rows.
///
/// Each chunk of `ids` is as wide as the statement still fits the
/// plugin's per-statement limits, and is read a result page at a time in
/// primary key order (a page refused for its bytes is read again at half
/// the rows, see [`read_shrinking`]).
///
/// # Errors
///
/// Returns the read error, including a byte-limit refusal of a single row.
pub(crate) async fn read_chunked_all_as<E, M, F>(
    store: &LibraryStore,
    ids: &[String],
    query: F,
) -> Result<Vec<M>>
where
    E: EntityTrait,
    M: sea_orm::FromQueryResult + Send + Sync,
    F: Fn(Vec<String>) -> sea_orm::Select<E>,
{
    use sea_orm::{Iterable as _, PrimaryKeyToColumn as _};
    let fits = |part: &[String]| {
        super::sea_exec(&query(part.to_vec()))
            .map(|statement| store.admits_read(&statement))
            .unwrap_or(true)
    };
    let page = u64::try_from(result_page(store).max(1)).unwrap_or(1);
    let mut out = Vec::new();
    let mut rest = ids;
    while !rest.is_empty() {
        let mut width = in_chunk(store, PAGED_FIXED_BINDS).min(rest.len());
        while width > 1 && !fits(&rest[..width]) {
            width /= 2;
        }
        let (part, tail) = rest.split_at(width);
        let mut select = query(part.to_vec());
        for key in E::PrimaryKey::iter() {
            select = select.order_by_asc(key.into_column());
        }
        out.extend(
            read_shrinking(page, None, |offset, limit| {
                let select = select.clone();
                async move {
                    select
                        .offset(offset)
                        .limit(limit)
                        .into_model::<M>()
                        .all(store.db())
                        .await
                        .map_err(LibraryError::Orm)
                }
            })
            .await?,
        );
        rest = tail;
    }
    Ok(out)
}

/// One statement per run of `ids`, each run as long as `build`'s
/// statement still fits the database plugin's per-statement limits (binds
/// and payload), starting from [`in_chunk`] ids and halving.
fn fitting_statements<F>(store: &LibraryStore, ids: &[&String], build: F) -> Vec<TypedDbStatement>
where
    F: Fn(&[&String]) -> TypedDbStatement,
{
    let mut out = Vec::new();
    let mut rest = ids;
    while !rest.is_empty() {
        let mut width = in_chunk(store, ASK_FIXED_BINDS).min(rest.len());
        let mut statement = build(&rest[..width]);
        while width > 1 && !store.admits_statement(&statement) {
            width /= 2;
            statement = build(&rest[..width]);
        }
        out.push(statement);
        rest = &rest[width..];
    }
    out
}

/// The identifiers each of `work_ids` is asked about by: its editions'
/// ASINs, ISBNs and OpenLibrary edition ids and its OpenLibrary work id,
/// strong ones first, at most [`MAX_LOOKUP_IDENTIFIERS`] per work.
pub(crate) async fn identifiers_of(
    store: &LibraryStore,
    work_ids: &[String],
) -> Result<BTreeMap<String, Vec<LookupIdentifier>>> {
    let expressions = read_chunked_all(store, work_ids, |part| {
        expressions::Entity::find().filter(expressions::Column::WorkId.is_in(part))
    })
    .await?;
    let work_of_expression: HashMap<String, String> =
        expressions.into_iter().map(|x| (x.id, x.work_id)).collect();
    let expression_ids: Vec<String> = work_of_expression.keys().cloned().collect();
    let editions = read_chunked_all(store, &expression_ids, |part| {
        editions::Entity::find().filter(editions::Column::ExpressionId.is_in(part))
    })
    .await?;
    let work_of_edition: HashMap<String, String> = editions
        .into_iter()
        .filter_map(|e| {
            work_of_expression
                .get(&e.expression_id)
                .map(|w| (e.id, w.clone()))
        })
        .collect();
    let edition_ids: Vec<String> = work_of_edition.keys().cloned().collect();
    let mut found: BTreeMap<String, BTreeSet<(u8, LookupIdentifier)>> = BTreeMap::new();
    for row in read_chunked_all(store, &edition_ids, |part| {
        edition_identifiers::Entity::find()
            .filter(edition_identifiers::Column::EditionId.is_in(part))
    })
    .await?
    {
        let Some(scheme) = LookupScheme::parse(&row.scheme) else {
            continue;
        };
        let Some(work) = work_of_edition.get(&row.edition_id) else {
            continue;
        };
        let identifier = LookupIdentifier {
            scheme,
            value: row.value,
            marketplace: if scheme.is_scoped() {
                row.marketplace
            } else {
                String::new()
            },
        };
        let rank = u8::from(row.strength != "strong");
        found
            .entry(work.clone())
            .or_default()
            .insert((rank, identifier));
    }
    for row in read_chunked_all(store, work_ids, |part| {
        work_identifiers::Entity::find().filter(work_identifiers::Column::WorkId.is_in(part))
    })
    .await?
    {
        let Some(scheme) = LookupScheme::parse(&row.scheme) else {
            continue;
        };
        if scheme != LookupScheme::OpenlibraryWork {
            continue;
        }
        let identifier = LookupIdentifier {
            scheme,
            value: row.value,
            marketplace: String::new(),
        };
        found
            .entry(row.work_id)
            .or_default()
            .insert((0, identifier));
    }
    Ok(found
        .into_iter()
        .map(|(work, ids)| {
            let ids: Vec<LookupIdentifier> = ids
                .into_iter()
                .map(|(_, id)| id)
                .filter(LookupIdentifier::is_well_formed)
                .take(MAX_LOOKUP_IDENTIFIERS)
                .collect();
            (work, ids)
        })
        .filter(|(_, ids)| !ids.is_empty())
        .collect())
}

/// The questions waiting for branch `node_id`, marked sent.
///
/// A question is waiting while it has no answer and was never sent or was
/// sent more than [`LOOKUP_RESEND`] ago. A work with no identifier to ask
/// by is marked answered (there is nothing to ask), so it does not come
/// back until it is asked again.
///
/// # Returns
///
/// `None` when `node_id` is not a branch this library trusts; otherwise at
/// most [`MAX_LOOKUP_WORKS`] questions, oldest first.
///
/// # Errors
///
/// Returns a read or write error.
pub async fn pending_questions(
    store: &LibraryStore,
    node_id: &str,
) -> Result<Option<Vec<LookupWork>>> {
    if !trusts(store, node_id).await? {
        return Ok(None);
    }
    let now = Utc::now();
    let resend_before = now - LOOKUP_RESEND;
    let due = catalog_lookups::Entity::find()
        .filter(catalog_lookups::Column::NodeId.eq(node_id))
        .filter(catalog_lookups::Column::AnsweredAt.is_null())
        .filter(
            Condition::any()
                .add(catalog_lookups::Column::SentAt.is_null())
                .add(catalog_lookups::Column::SentAt.lt(stamp(resend_before))),
        )
        .order_by_asc(catalog_lookups::Column::AskedAt)
        .order_by_asc(catalog_lookups::Column::WorkId);
    let due: Vec<String> = read_paged(store, due, Some(PENDING_SCAN))
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
    if due.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let identifiers = identifiers_of(store, &due).await?;
    let mut questions = Vec::new();
    let mut nothing_to_ask = Vec::new();
    for work_id in due {
        match identifiers.get(&work_id) {
            Some(ids) if bookclerk_node_proto::is_work_ref(&work_id) => {
                if questions.len() < MAX_LOOKUP_WORKS {
                    questions.push(LookupWork {
                        work: work_id,
                        identifiers: ids.clone(),
                    });
                }
            }
            _ => nothing_to_ask.push(work_id),
        }
    }
    let now_text = stamp(now);
    let mut statements = Vec::new();
    for question in &questions {
        statements.push(exec(
            "UPDATE catalog_lookups SET sent_at = ? WHERE node_id = ? AND work_id = ? \
             AND answered_at IS NULL",
            vec![text(&now_text), text(node_id), text(&question.work)],
        ));
    }
    for work_id in &nothing_to_ask {
        statements.push(exec(
            "UPDATE catalog_lookups SET answered_at = ? WHERE node_id = ? AND work_id = ? \
             AND answered_at IS NULL",
            vec![text(&now_text), text(node_id), text(work_id)],
        ));
    }
    run_batches(store, "catalog question", statements).await?;
    Ok(Some(questions))
}

/// Outcome of [`record_answers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswersRecorded {
    /// The answers were applied.
    Recorded(AnswerReport),
    /// The node is not a branch this library trusts.
    Refused(&'static str),
}

/// What [`record_answers`] stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerReport {
    /// Works the answer settled (answered or "not here").
    pub works: u64,
    /// Branch listings stored or refreshed.
    pub listings: u64,
    /// Editions dropped: for a work not asked of this branch, or one the
    /// resolver did not place on a stored edition of the asked work.
    pub dropped: u64,
    /// Earlier branch listings the answer no longer names, now expired.
    pub expired: u64,
}

/// The catalog listing an answered edition is stored as.
fn edition_listing(node_id: &str, edition: &LookupEdition) -> CatalogListing {
    let meta = &edition.metadata;
    let marketplace = (!edition.marketplace.is_empty()).then(|| edition.marketplace.clone());
    let mut identifiers = Vec::new();
    if let Some(asin) = meta.asin.as_deref().filter(|a| !a.trim().is_empty()) {
        identifiers.push((
            resolve::IdentifierScheme::Asin,
            asin.to_string(),
            marketplace.clone(),
        ));
    }
    if let Some(isbn) = meta.isbn.as_deref().filter(|i| !i.trim().is_empty()) {
        identifiers.push((resolve::IdentifierScheme::Isbn, isbn.to_string(), None));
    }
    let mut credits = Vec::new();
    for (names, role) in [
        (&meta.authors, resolve::CreditRole::Author),
        (&meta.narrators, resolve::CreditRole::Narrator),
    ] {
        if let Some(names) = names.as_deref() {
            credits.extend(
                resolve::names::split_display_names(names)
                    .into_iter()
                    .map(|name| (name, role, None)),
            );
        }
    }
    let episode = meta
        .content_kind
        .as_deref()
        .is_some_and(crate::models::is_episode);
    // Branch answers name no parent show, so an episode reads as a podcast
    // without one. Its ASIN still finds the asked episode's edition (a
    // strong identifier links whatever the level), and an answer that lands
    // anywhere else is dropped.
    let (work_kind, expression_kind) = if episode {
        (
            resolve::WorkKind::Podcast,
            resolve::ExpressionKind::OriginalAudio,
        )
    } else {
        (resolve::WorkKind::Book, resolve::ExpressionKind::Narration)
    };
    let media_kind = resolve::MediaKind::Audio;
    CatalogListing {
        draft: resolve::ListingDraft {
            plugin_key: branch_listing_key(node_id),
            marketplace,
            product_id: format!("{}:{}", edition.store, edition.product_id),
            work_kind: Some(work_kind),
            expression_kind: Some(expression_kind),
            media_kind: Some(media_kind),
            language: meta.language.clone(),
            abridgement: None,
            title: meta.title.clone(),
            subtitle: meta.subtitle.clone(),
            published_at: meta.published_at.clone(),
            duration_minutes: meta.length_minutes,
            categories: None,
            identifiers,
            credits,
            series: meta
                .series
                .iter()
                .filter(|s| !s.trim().is_empty())
                .map(|s| (s.clone(), meta.series_index.clone()))
                .collect(),
            parent_product_id: None,
            store_ids: Vec::new(),
        },
        detail: ListingDetail {
            subtitle: meta.subtitle.clone(),
            authors: meta.authors.clone(),
            narrators: meta.narrators.clone(),
            series: meta.series.clone(),
            series_index: meta.series_index.clone(),
            publisher: meta.publisher.clone(),
            published_at: meta.published_at.clone(),
            length_minutes: meta.length_minutes,
            language: meta.language.clone(),
            ..ListingDetail::default()
        },
        offers: Vec::new(),
    }
}

/// Records branch `node_id`'s answers to the questions it was sent.
///
/// Only works with a question waiting for this branch are settled; an
/// answer for any other work is dropped. Each answered edition is stored
/// as a `branch:<node>` catalog listing when the resolver places it on a
/// stored edition of the asked work (through a shared identifier, never a
/// title); other editions are dropped. Branch listings of a settled work
/// the answer no longer names are expired, and the settled questions are
/// marked answered.
///
/// # Arguments
///
/// * `answers` - Works the branch can supply.
/// * `missing` - Works it looked up and cannot supply.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a malformed answer, and a read or
/// write error.
pub async fn record_answers(
    store: &LibraryStore,
    node_id: &str,
    answers: &[LookupAnswer],
    missing: &[String],
) -> Result<AnswersRecorded> {
    if let Some(problem) = found_problem(answers, missing) {
        return Err(LibraryError::Invalid(format!("catalog answer: {problem}")));
    }
    if !trusts(store, node_id).await? {
        return Ok(AnswersRecorded::Refused("not_a_branch"));
    }
    let named: Vec<String> = answers
        .iter()
        .map(|a| a.work.clone())
        .chain(missing.iter().cloned())
        .collect();
    let waiting: BTreeSet<String> = read_chunked(store, &named, |part| {
        catalog_lookups::Entity::find()
            .filter(catalog_lookups::Column::NodeId.eq(node_id))
            .filter(catalog_lookups::Column::WorkId.is_in(part))
            .filter(catalog_lookups::Column::SentAt.is_not_null())
            .filter(catalog_lookups::Column::AnsweredAt.is_null())
    })
    .await?
    .into_iter()
    .map(|row| row.work_id)
    .collect();
    let mut report = AnswerReport::default();
    let mut listings = Vec::new();
    let mut listing_work = Vec::new();
    // Listings kept by ISBN on an edition this library named, per work.
    let mut pinned: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for answer in answers {
        if !waiting.contains(&answer.work) {
            report.dropped += u64::try_from(answer.editions.len()).unwrap_or(u64::MAX);
            continue;
        }
        for edition in answer.editions.iter().take(MAX_LOOKUP_EDITIONS) {
            let listing = edition_listing(node_id, edition);
            let placed = match resolve::Listing::from_draft(&listing.draft) {
                Ok(parsed) => store.existing_edition_work(&parsed).await?,
                Err(_) => None,
            };
            if placed.as_deref() == Some(answer.work.as_str()) {
                listings.push(listing);
                listing_work.push(answer.work.clone());
                continue;
            }
            // An edition named by ISBN alone never reaches the resolver's
            // placement (a weak identifier needs a known language and
            // abridgement on both sides). It is kept on the one edition of
            // the asked work that carries that ISBN, the one this library
            // named in its question, without creating anything (#926).
            if placed.is_none() {
                if let Some(target) = isbn_only_edition(store, &answer.work, edition).await? {
                    if let Some(id) = store
                        .record_catalog_listing_on_edition(&listing, &target)
                        .await?
                    {
                        report.listings += 1;
                        pinned.entry(answer.work.clone()).or_default().insert(id);
                        continue;
                    }
                }
            }
            report.dropped += 1;
        }
    }
    let recorded = store.record_catalog_listings(&listings).await?;
    let mut kept: BTreeMap<String, BTreeSet<String>> = pinned;
    // A work with an edition the pool could not place this time keeps its
    // listings: the branch still named it, so none of them is expired.
    let mut unsure: BTreeSet<&String> = BTreeSet::new();
    for (id, work) in recorded.ids.iter().zip(&listing_work) {
        match id {
            Some(id) => {
                report.listings += 1;
                kept.entry(work.clone()).or_default().insert(id.clone());
            }
            None => {
                unsure.insert(work);
            }
        }
    }
    let settled: Vec<String> = waiting.iter().cloned().collect();
    let now_text = stamp(Utc::now());
    let mut statements = Vec::new();
    for listing in branch_listings_of_works(store, node_id, &settled).await? {
        if unsure.contains(&listing.work_id) {
            continue;
        }
        let still = kept
            .get(&listing.work_id)
            .is_some_and(|ids| ids.contains(&listing.listing_id));
        if !still {
            statements.push(exec(
                "UPDATE store_listings SET observed_at = ? WHERE id = ?",
                vec![text(EXPIRED_STAMP), text(&listing.listing_id)],
            ));
            report.expired += 1;
        }
    }
    for work_id in &settled {
        statements.push(exec(
            "UPDATE catalog_lookups SET answered_at = ? WHERE node_id = ? AND work_id = ? \
             AND answered_at IS NULL",
            vec![text(&now_text), text(node_id), text(work_id)],
        ));
    }
    run_batches(store, "catalog answer", statements).await?;
    report.works = u64::try_from(settled.len()).unwrap_or(u64::MAX);
    Ok(AnswersRecorded::Recorded(report))
}

/// The edition of `work_id` a branch's answered `edition` lands on by ISBN
/// alone: `Some` only when the answer names an ISBN and no ASIN, and
/// exactly one edition of the work carries that ISBN here.
///
/// An answer with an ASIN that the resolver did not place is a
/// contradiction, and an ISBN on several editions of the work (or none) is
/// ambiguous; both are dropped as before.
///
/// # Errors
///
/// Returns the read error.
async fn isbn_only_edition(
    store: &LibraryStore,
    work_id: &str,
    edition: &LookupEdition,
) -> Result<Option<String>> {
    let meta = &edition.metadata;
    if meta.asin.as_deref().is_some_and(|a| !a.trim().is_empty()) {
        return Ok(None);
    }
    let Some(isbn) = meta
        .isbn
        .as_deref()
        .and_then(|raw| resolve::normalize_identifier(resolve::IdentifierScheme::Isbn, raw))
    else {
        return Ok(None);
    };
    // Only editions of the asked work are read, and two are enough to tell
    // one from several, read in pages within the plugin's row limit, so a
    // widely shared ISBN never makes a large read.
    let select = edition_identifiers::Entity::find()
        .filter(edition_identifiers::Column::Scheme.eq(resolve::IdentifierScheme::Isbn.as_str()))
        .filter(edition_identifiers::Column::Value.eq(isbn))
        .filter(
            edition_identifiers::Column::EditionId.in_subquery(
                sea_orm::sea_query::Query::select()
                    .column(editions::Column::Id)
                    .from(editions::Entity)
                    .and_where(
                        editions::Column::ExpressionId.in_subquery(
                            sea_orm::sea_query::Query::select()
                                .column(expressions::Column::Id)
                                .from(expressions::Entity)
                                .and_where(expressions::Column::WorkId.eq(work_id))
                                .to_owned(),
                        ),
                    )
                    .to_owned(),
            ),
        )
        .order_by_asc(edition_identifiers::Column::EditionId);
    let of_work: Vec<String> = read_paged(store, select, Some(2))
        .await?
        .into_iter()
        .map(|row| row.edition_id)
        .collect();
    Ok(match of_work.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    })
}

/// `observed_at` of an expired branch listing: older than any TTL, so
/// readers skip it and the catalog prune removes it once nothing refers
/// to it.
const EXPIRED_STAMP: &str = "1970-01-01T00:00:00Z";

/// A `branch:<node>` listing and the work its edition belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchListing {
    /// `store_listings.id`.
    pub listing_id: String,
    /// The branch node it is available through.
    pub node_id: String,
    /// The work it supplies.
    pub work_id: String,
    /// The store the branch has it from (`audible`).
    pub store: String,
    /// Lower-cased marketplace of the listing; empty when the store has
    /// none.
    pub marketplace: String,
    /// The store's product id.
    pub product_id: String,
    /// When the branch last named it.
    pub observed_at: DateTime<Utc>,
}

/// The works of `edition_ids`, by edition.
pub(crate) async fn works_of_editions(
    store: &LibraryStore,
    edition_ids: &[String],
) -> Result<HashMap<String, String>> {
    let editions = read_chunked(store, edition_ids, |part| {
        editions::Entity::find().filter(editions::Column::Id.is_in(part))
    })
    .await?;
    let expression_ids: Vec<String> = editions
        .iter()
        .map(|e| e.expression_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let work_of_expression: HashMap<String, String> =
        read_chunked(store, &expression_ids, |part| {
            expressions::Entity::find().filter(expressions::Column::Id.is_in(part))
        })
        .await?
        .into_iter()
        .map(|x| (x.id, x.work_id))
        .collect();
    Ok(editions
        .into_iter()
        .filter_map(|e| {
            work_of_expression
                .get(&e.expression_id)
                .map(|w| (e.id, w.clone()))
        })
        .collect())
}

/// The editions of `work_ids`, with their work.
pub(super) async fn editions_of_works(
    store: &LibraryStore,
    work_ids: &[String],
) -> Result<HashMap<String, String>> {
    let work_of_expression: HashMap<String, String> = read_chunked(store, work_ids, |part| {
        expressions::Entity::find().filter(expressions::Column::WorkId.is_in(part))
    })
    .await?
    .into_iter()
    .map(|x| (x.id, x.work_id))
    .collect();
    let expression_ids: Vec<String> = work_of_expression.keys().cloned().collect();
    Ok(read_chunked(store, &expression_ids, |part| {
        editions::Entity::find().filter(editions::Column::ExpressionId.is_in(part))
    })
    .await?
    .into_iter()
    .filter_map(|e| {
        work_of_expression
            .get(&e.expression_id)
            .map(|w| (e.id, w.clone()))
    })
    .collect())
}

/// Every `branch:<node>` listing (current or not) of `work_ids` from
/// `node_id`.
async fn branch_listings_of_works(
    store: &LibraryStore,
    node_id: &str,
    work_ids: &[String],
) -> Result<Vec<BranchListing>> {
    let key = branch_listing_key(node_id);
    Ok(branch_listings(store, work_ids, None)
        .await?
        .into_iter()
        .filter(|l| branch_listing_key(&l.node_id) == key)
        .collect())
}

/// The `branch:<node>` listings of `work_ids`, optionally only those named
/// since `since`.
async fn branch_listings(
    store: &LibraryStore,
    work_ids: &[String],
    since: Option<DateTime<Utc>>,
) -> Result<Vec<BranchListing>> {
    let editions = editions_of_works(store, work_ids).await?;
    let edition_ids: Vec<String> = editions.keys().cloned().collect();
    // Several branches can list one edition, so each chunk is read in pages.
    let rows = crate::store::library_model::find_chunked_paged::<store_listings::Entity, _>(
        store,
        &edition_ids,
        &[store_listings::Column::Id],
        |part| {
            store_listings::Entity::find()
                .filter(store_listings::Column::EditionId.is_in(part.to_vec()))
                .filter(store_listings::Column::PluginKey.starts_with(BRANCH_LISTING_PREFIX))
        },
    )
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let Some(node_id) = row.plugin_key.strip_prefix(BRANCH_LISTING_PREFIX) else {
            continue;
        };
        let Some(observed_at) = parse(&row.observed_at) else {
            continue;
        };
        if since.is_some_and(|since| observed_at < since) {
            continue;
        }
        let Some(work_id) = editions.get(&row.edition_id) else {
            continue;
        };
        let (store_id, product_id) = row
            .product_id
            .split_once(':')
            .map_or((String::new(), row.product_id.clone()), |(s, p)| {
                (s.to_string(), p.to_string())
            });
        out.push(BranchListing {
            listing_id: row.id,
            node_id: node_id.to_string(),
            work_id: work_id.clone(),
            store: store_id,
            marketplace: row.marketplace.trim().to_ascii_lowercase(),
            product_id,
            observed_at,
        });
    }
    out.sort_by(|a, b| {
        (&a.work_id, &a.node_id, &a.listing_id).cmp(&(&b.work_id, &b.node_id, &b.listing_id))
    });
    Ok(out)
}

/// The current branch listings of `work_ids`: those a branch this library
/// still trusts named within [`BRANCH_LISTING_TTL`].
///
/// # Errors
///
/// Returns the read error.
pub async fn branch_listings_for_works(
    store: &LibraryStore,
    work_ids: &[String],
) -> Result<Vec<BranchListing>> {
    let trusted: BTreeSet<String> = trusted_branches(store).await?.into_iter().collect();
    Ok(
        branch_listings(store, work_ids, Some(Utc::now() - BRANCH_LISTING_TTL))
            .await?
            .into_iter()
            .filter(|l| trusted.contains(&l.node_id))
            .collect(),
    )
}

/// One branch a work is available through, as Discover and search show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchOffer {
    /// The branch node.
    pub node_id: String,
    /// The branch owner's display name (or login name), for "available
    /// through Riley's branch"; `None` when the owner has neither.
    pub owner_name: Option<String>,
    /// The store the branch has the book from (`audible`).
    pub store: String,
    /// The store's product id.
    pub product_id: String,
}

/// The branches each of `work_ids` is currently available through.
///
/// Built from [`branch_listings_for_works`]: only answers a trusted branch
/// gave within [`BRANCH_LISTING_TTL`] count. A work with no current branch
/// listing is left out of the map. Each work's offers are ordered by node,
/// then store and product id, with duplicates removed.
///
/// # Errors
///
/// Returns the read error.
pub async fn branch_offers_for_works(
    store: &LibraryStore,
    work_ids: &[String],
) -> Result<HashMap<String, Vec<BranchOffer>>> {
    if work_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let listings = branch_listings_for_works(store, work_ids).await?;
    if listings.is_empty() {
        return Ok(HashMap::new());
    }
    let node_ids: Vec<String> = listings
        .iter()
        .map(|l| l.node_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let owner_of_node: HashMap<String, i64> = read_chunked(store, &node_ids, |part| {
        nodes::Entity::find().filter(nodes::Column::NodeId.is_in(part))
    })
    .await?
    .into_iter()
    .filter_map(|n| n.owner_user_id.map(|owner| (n.node_id, owner)))
    .collect();
    let owner_ids: Vec<i64> = owner_of_node
        .values()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut name_of_owner: HashMap<i64, String> = HashMap::new();
    for part in owner_ids.chunks(in_chunk(store, READ_FIXED_BINDS)) {
        let rows = users::Entity::find()
            .filter(users::Column::Id.is_in(part.to_vec()))
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        for user in rows {
            if let Some(name) = user
                .display_name
                .filter(|n| !n.trim().is_empty())
                .or(user.login_name.filter(|n| !n.trim().is_empty()))
            {
                name_of_owner.insert(user.id, name);
            }
        }
    }
    let mut out: HashMap<String, BTreeSet<(String, String, String)>> = HashMap::new();
    for listing in listings {
        out.entry(listing.work_id).or_default().insert((
            listing.node_id,
            listing.store,
            listing.product_id,
        ));
    }
    Ok(out
        .into_iter()
        .map(|(work_id, offers)| {
            let offers = offers
                .into_iter()
                .map(|(node_id, store_id, product_id)| BranchOffer {
                    owner_name: owner_of_node
                        .get(&node_id)
                        .and_then(|owner| name_of_owner.get(owner))
                        .cloned(),
                    node_id,
                    store: store_id,
                    product_id,
                })
                .collect();
            (work_id, offers)
        })
        .collect())
}

/// The work of each store listing in `listings`, by `(plugin key, product
/// id)`, for listings the shared pool already holds.
///
/// Product ids are compared in their stored spelling
/// ([`resolve::stored_product_id`]); the marketplace is not compared, so a
/// product sold in two marketplaces maps to the work of either listing.
/// Branch listings (`branch:<node>`) are never matched. A listing the pool
/// does not hold, or whose edition has no work, is left out.
///
/// # Arguments
///
/// * `store` - The library.
/// * `listings` - `(plugin key, product id)` pairs as the storefront
///   reports them.
///
/// # Errors
///
/// Returns the read error.
pub async fn works_of_listings(
    store: &LibraryStore,
    listings: &[(String, String)],
) -> Result<HashMap<(String, String), String>> {
    let mut wanted: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
    for (plugin_key, product_id) in listings {
        if plugin_key.starts_with(BRANCH_LISTING_PREFIX) {
            continue;
        }
        let stored = resolve::stored_product_id(product_id);
        if stored.is_empty() {
            continue;
        }
        wanted
            .entry((plugin_key.clone(), stored))
            .or_default()
            .push((plugin_key.clone(), product_id.clone()));
    }
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }
    let product_ids: Vec<String> = wanted
        .keys()
        .map(|(_, product)| product.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rows = read_chunked(store, &product_ids, |part| {
        store_listings::Entity::find().filter(store_listings::Column::ProductId.is_in(part))
    })
    .await?;
    let mut edition_of: BTreeMap<(String, String), String> = BTreeMap::new();
    for row in rows {
        let key = (row.plugin_key, row.product_id);
        if wanted.contains_key(&key) {
            // The same product in two marketplaces is two rows; keep the
            // smallest edition id so the answer does not depend on read
            // order.
            edition_of
                .entry(key)
                .and_modify(|e| {
                    if row.edition_id < *e {
                        e.clone_from(&row.edition_id);
                    }
                })
                .or_insert(row.edition_id);
        }
    }
    let edition_ids: Vec<String> = edition_of
        .values()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let work_of_edition = works_of_editions(store, &edition_ids).await?;
    let mut out = HashMap::new();
    for (key, edition_id) in edition_of {
        let Some(work_id) = work_of_edition.get(&edition_id) else {
            continue;
        };
        for asked in wanted.remove(&key).unwrap_or_default() {
            out.insert(asked, work_id.clone());
        }
    }
    Ok(out)
}

/// The works this library wants its branches asked about: those of open
/// wishes (most recently changed first), then those of Discover candidates
/// (most recently fetched first), at most `limit`.
///
/// # Errors
///
/// Returns the read error.
pub async fn works_of_interest(store: &LibraryStore, limit: u64) -> Result<Vec<String>> {
    use crate::entities::{discover_candidates, title_requests};
    let mut works: Vec<String> = read_paged(
        store,
        title_requests::Entity::find()
            .filter(title_requests::Column::Status.eq("open"))
            .order_by_desc(title_requests::Column::UpdatedAt),
        Some(limit),
    )
    .await?
    .into_iter()
    .map(|r| r.work_id)
    .collect();
    let listing_ids: Vec<String> = read_paged(
        store,
        discover_candidates::Entity::find().order_by_desc(discover_candidates::Column::FetchedAt),
        Some(limit),
    )
    .await?
    .into_iter()
    .map(|c| c.listing_id)
    .collect();
    let edition_of_listing: HashMap<String, String> = read_chunked(store, &listing_ids, |part| {
        store_listings::Entity::find().filter(store_listings::Column::Id.is_in(part))
    })
    .await?
    .into_iter()
    .map(|l| (l.id, l.edition_id))
    .collect();
    let edition_ids: Vec<String> = edition_of_listing
        .values()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let work_of_edition = works_of_editions(store, &edition_ids).await?;
    works.extend(listing_ids.iter().filter_map(|listing| {
        edition_of_listing
            .get(listing)
            .and_then(|edition| work_of_edition.get(edition))
            .cloned()
    }));
    let mut seen = BTreeSet::new();
    works.retain(|work| seen.insert(work.clone()));
    works.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(works)
}

// ---------------------------------------------------------------------------
// On the branch.

/// Records whether member `user_id`'s books are kept out of what this
/// branch lists to the libraries it joined.
///
/// # Errors
///
/// Returns the write error.
pub async fn set_catalog_listing_opt_out(
    store: &LibraryStore,
    user_id: i64,
    opted_out: bool,
) -> Result<()> {
    let statement = if opted_out {
        exec(
            "INSERT OR IGNORE INTO catalog_listing_optouts (user_id, created_at) VALUES (?, ?)",
            vec![super::batch::int(user_id), text(&stamp(Utc::now()))],
        )
    } else {
        exec(
            "DELETE FROM catalog_listing_optouts WHERE user_id = ?",
            vec![super::batch::int(user_id)],
        )
    };
    run_batches(store, "catalog listing opt-out", vec![statement]).await?;
    Ok(())
}

/// True when member `user_id` keeps their books out of this branch's
/// listings.
///
/// # Errors
///
/// Returns the read error.
pub async fn catalog_listing_opted_out(store: &LibraryStore, user_id: i64) -> Result<bool> {
    Ok(catalog_listing_optouts::Entity::find_by_id(user_id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some())
}

/// True when `user_id` is an active Owner of this branch, whose books are
/// always listed whatever their opt-out says.
///
/// # Errors
///
/// Returns the read error.
pub async fn catalog_listing_always(store: &LibraryStore, user_id: i64) -> Result<bool> {
    Ok(users::Entity::find_by_id(user_id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .is_some_and(|user| {
            user.role == "owner" && UserStatus::parse(&user.status) == Some(UserStatus::Active)
        }))
}

/// The work of this library a question names, by identifier: the one work
/// its strong identifiers (ASIN, OpenLibrary edition or work id) reach,
/// or, with none, the one work its ISBNs reach. `None` when no work, or
/// more than one, is reached.
pub(crate) async fn work_for_question(
    store: &LibraryStore,
    question: &LookupWork,
) -> Result<Option<String>> {
    let mut strong_editions = BTreeSet::new();
    let mut weak_editions = BTreeSet::new();
    let mut strong_works = BTreeSet::new();
    for id in &question.identifiers {
        match id.scheme {
            LookupScheme::OpenlibraryWork => {
                if let Some(row) = work_identifiers::Entity::find()
                    .filter(work_identifiers::Column::Scheme.eq(id.scheme.as_str()))
                    .filter(work_identifiers::Column::Value.eq(id.value.as_str()))
                    .one(store.db())
                    .await
                    .map_err(LibraryError::Orm)?
                {
                    strong_works.insert(row.work_id);
                }
            }
            LookupScheme::Asin | LookupScheme::Isbn | LookupScheme::OpenlibraryEdition => {
                let rows = read_paged(
                    store,
                    edition_identifiers::Entity::find()
                        .filter(edition_identifiers::Column::Scheme.eq(id.scheme.as_str()))
                        .filter(edition_identifiers::Column::Value.eq(id.value.as_str()))
                        .filter(
                            edition_identifiers::Column::Marketplace.eq(id.marketplace.as_str()),
                        ),
                    None,
                )
                .await?;
                for row in rows {
                    if row.strength == "strong" {
                        strong_editions.insert(row.edition_id);
                    } else {
                        weak_editions.insert(row.edition_id);
                    }
                }
            }
        }
    }
    let strong: Vec<String> = strong_editions.into_iter().collect();
    strong_works.extend(works_of_editions(store, &strong).await?.into_values());
    let works = if strong_works.is_empty() {
        let weak: Vec<String> = weak_editions.into_iter().collect();
        works_of_editions(store, &weak)
            .await?
            .into_values()
            .collect::<BTreeSet<_>>()
    } else {
        strong_works
    };
    if works.len() == 1 {
        Ok(works.into_iter().next())
    } else {
        Ok(None)
    }
}

/// Who may have their books listed: the users linked to each account,
/// whether each is an Owner, and who opted out.
struct Listers {
    /// Users linked to each `(plugin key, account id)`.
    users_of: HashMap<(String, String), Vec<i64>>,
    /// Active Owners.
    owners: BTreeSet<i64>,
    /// Active users.
    active: BTreeSet<i64>,
    /// Members who opted out.
    opted_out: BTreeSet<i64>,
}

impl Listers {
    /// Reads who holds the accounts of `titles`.
    async fn load(store: &LibraryStore, titles: &[ListedTitle]) -> Result<Self> {
        let account_ids: Vec<String> = titles
            .iter()
            .map(|t| t.title.account_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self::load_accounts(store, &account_ids).await
    }

    /// Reads who holds the store accounts `account_ids` (any plugin).
    async fn load_accounts(store: &LibraryStore, account_ids: &[String]) -> Result<Self> {
        let links = read_chunked(store, account_ids, |part| {
            account_links::Entity::find().filter(account_links::Column::AccountId.is_in(part))
        })
        .await?;
        let identity_ids: Vec<i64> = links.iter().map(|l| l.identity_id).collect();
        let mut user_of_identity = HashMap::new();
        for part in identity_ids.chunks(in_chunk(store, READ_FIXED_BINDS)) {
            for identity in portal_identities::Entity::find()
                .filter(portal_identities::Column::Id.is_in(part.to_vec()))
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)?
            {
                if let Some(user) = identity.user_id {
                    user_of_identity.insert(identity.id, user);
                }
            }
        }
        let mut users_of: HashMap<(String, String), Vec<i64>> = HashMap::new();
        for link in links {
            if let Some(user) = user_of_identity.get(&link.identity_id) {
                users_of
                    .entry((link.plugin_key, link.account_id))
                    .or_default()
                    .push(*user);
            }
        }
        let user_ids: Vec<i64> = users_of
            .values()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut owners = BTreeSet::new();
        let mut active = BTreeSet::new();
        let mut opted_out = BTreeSet::new();
        for part in user_ids.chunks(in_chunk(store, READ_FIXED_BINDS)) {
            for user in users::Entity::find()
                .filter(users::Column::Id.is_in(part.to_vec()))
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)?
            {
                if UserStatus::parse(&user.status) == Some(UserStatus::Active) {
                    active.insert(user.id);
                    if user.role == "owner" {
                        owners.insert(user.id);
                    }
                }
            }
            for row in catalog_listing_optouts::Entity::find()
                .filter(catalog_listing_optouts::Column::UserId.is_in(part.to_vec()))
                .all(store.db())
                .await
                .map_err(LibraryError::Orm)?
            {
                opted_out.insert(row.user_id);
            }
        }
        Ok(Self {
            users_of,
            owners,
            active,
            opted_out,
        })
    }

    /// True when `title` may be listed: its account belongs to an Owner,
    /// or, with `members` on, to an active member who has not opted out. A
    /// title on an account linked to no one (a member disconnected it, or
    /// was removed, and the holdings stayed) is never listed: nobody
    /// consented.
    fn may_list(&self, title: &AcquireTitle, members: bool) -> bool {
        self.may_list_account(&title.plugin_key, &title.account_id, members)
    }

    /// [`Self::may_list`] for the books of the store account
    /// `(plugin_key, account_id)`.
    fn may_list_account(&self, plugin_key: &str, account_id: &str, members: bool) -> bool {
        let Some(users) = self
            .users_of
            .get(&(plugin_key.to_string(), account_id.to_string()))
        else {
            return false;
        };
        users.iter().any(|u| self.owners.contains(u))
            || (members
                && users
                    .iter()
                    .any(|u| self.active.contains(u) && !self.opted_out.contains(u)))
    }
}

/// Of the store accounts `accounts` (`(plugin key, account id)`), those
/// whose books this branch lists now under [`answer_questions`]'s rules:
/// an Owner's always, an active member's with `list_members_books` on
/// when they did not opt out, and none linked to no one.
///
/// # Errors
///
/// Returns the read error.
pub(super) async fn listable_accounts(
    store: &LibraryStore,
    accounts: &BTreeSet<super::AccountKey>,
    list_members_books: bool,
) -> Result<BTreeSet<super::AccountKey>> {
    let account_ids: Vec<String> = accounts
        .iter()
        .map(|(_, account)| account.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let listers = Listers::load_accounts(store, &account_ids).await?;
    Ok(accounts
        .iter()
        .filter(|(plugin, account)| listers.may_list_account(plugin, account, list_members_books))
        .cloned()
        .collect())
}

/// One title this library holds of a store listing, with the listing's
/// text the answer frame carries beside the acquire view.
#[derive(Debug, Clone)]
pub(crate) struct ListedTitle {
    /// The account's title, as acquire reads it.
    pub(crate) title: AcquireTitle,
    /// Language code as the store lists it.
    pub(crate) language: Option<String>,
    /// Publication date text as the store lists it.
    pub(crate) published_at: Option<String>,
}

/// The store text of one listing the answer frame carries beside the
/// acquire view; columns are matched by name.
#[derive(Debug, sea_orm::FromQueryResult)]
struct ListingText {
    /// `store_listings.id`.
    id: String,
    /// Language code as the store lists it.
    language: Option<String>,
    /// Publication date text as the store lists it.
    published_at: Option<String>,
}

/// `titles` with their listings' language and publication text, read in
/// one narrow column read per chunk of listings.
///
/// Storefronts set that text, so a chunk's rows can pass the plugin's
/// `maxResultBytes` (or one cell its `maxCellBytes`); the chunk is then
/// read a listing at a time, and a
/// listing still too wide to read is listed without its text (and
/// logged) instead of failing the page.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn listed_titles(
    store: &LibraryStore,
    titles: Vec<AcquireTitle>,
) -> Result<Vec<ListedTitle>> {
    let listing_ids: Vec<String> = titles
        .iter()
        .map(|t| t.listing_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let read = |part: Vec<String>| {
        store_listings::Entity::find()
            .select_only()
            .column(store_listings::Column::Id)
            .column(store_listings::Column::Language)
            .column(store_listings::Column::PublishedAt)
            .filter(store_listings::Column::Id.is_in(part))
            .into_model::<ListingText>()
            .all(store.db())
    };
    let mut text: HashMap<String, ListingText> = HashMap::new();
    for part in listing_ids.chunks(in_chunk(store, READ_FIXED_BINDS).max(1)) {
        let rows = match read(part.to_vec()).await.map_err(LibraryError::Orm) {
            Ok(rows) => rows,
            Err(err) if is_too_wide_to_read(&err) => {
                // The store's text together passes one reply: read each
                // listing alone, and list one still too wide without it.
                let mut rows = Vec::with_capacity(part.len());
                for id in part {
                    match read(vec![id.clone()]).await.map_err(LibraryError::Orm) {
                        Ok(one) => rows.extend(one),
                        Err(err) if is_too_wide_to_read(&err) => {
                            tracing::warn!(
                                listing_id = %id,
                                error = %err,
                                "listing language and date left out: wider than one database reply"
                            );
                        }
                        Err(err) => return Err(err),
                    }
                }
                rows
            }
            Err(err) => return Err(err),
        };
        for row in rows {
            text.insert(row.id.clone(), row);
        }
    }
    Ok(titles
        .into_iter()
        .map(|title| {
            let listing = text.get(&title.listing_id);
            ListedTitle {
                language: listing.and_then(|l| l.language.clone()),
                published_at: listing.and_then(|l| l.published_at.clone()),
                title,
            }
        })
        .collect())
}

/// The answer edition for `listed`, when its store, product id and title
/// pass the frame rules. The formats are the edition's: what this library
/// holds of it, whichever account's acquire fetched it.
pub(crate) fn title_edition(listed: &ListedTitle) -> Option<LookupEdition> {
    let title = &listed.title;
    let mut formats = Vec::new();
    if title.status == AcquireStatus::Acquired {
        formats.push(LookupFormat::Audio);
    }
    if title.pdf_status == AcquireStatus::Acquired {
        formats.push(LookupFormat::Pdf);
    }
    let edition = LookupEdition {
        store: title.source.trim().to_ascii_lowercase(),
        marketplace: title.marketplace.trim().to_ascii_lowercase(),
        product_id: title.product_id.clone(),
        availability: Availability::Owned,
        formats,
        metadata: CatalogMetadata {
            title: title.title.clone(),
            subtitle: title.subtitle.clone(),
            authors: title.authors.clone(),
            narrators: title.narrators.clone(),
            series: title.series.clone(),
            series_index: title.series_index.clone(),
            asin: title.asin.clone(),
            isbn: title.isbn.clone(),
            publisher: title.publisher.clone(),
            length_minutes: title.length_minutes,
            content_kind: Some(title.content_kind.to_string()),
            language: listed.language.clone(),
            published_at: listed.published_at.clone(),
        },
    };
    edition.problem().is_none().then_some(edition)
}

/// Answers questions a library sent this branch from this branch's own
/// library.
///
/// Each question is mapped to a work here by identifier
/// (`work_for_question`); the answer lists the books of that work this
/// library holds whose holder may be listed (the owner's always; members'
/// only with `list_members_books` on and when they did not opt out), at
/// most [`MAX_LOOKUP_EDITIONS`]. A question with no such book is answered
/// as missing.
///
/// # Arguments
///
/// * `questions` - The library's questions (already validated).
/// * `list_members_books` - The link's "List my members' books" setting.
///
/// # Returns
///
/// The answers and the missing works, together naming every question.
///
/// # Errors
///
/// Returns the read error.
pub async fn answer_questions(
    store: &LibraryStore,
    questions: &[LookupWork],
    list_members_books: bool,
) -> Result<(Vec<LookupAnswer>, Vec<String>)> {
    let mut answers = Vec::new();
    let mut missing = Vec::new();
    for question in questions.iter().take(MAX_LOOKUP_WORKS) {
        let held = listable_titles(store, question, list_members_books).await?;
        let mut editions: Vec<LookupEdition> = Vec::new();
        for listed in &held {
            if editions.len() >= MAX_LOOKUP_EDITIONS {
                break;
            }
            let Some(edition) = title_edition(listed) else {
                continue;
            };
            let same = editions.iter().position(|e| {
                e.store == edition.store
                    && e.marketplace == edition.marketplace
                    && e.product_id == edition.product_id
            });
            match same {
                // Two people hold it: keep the copy with more formats.
                Some(at) if editions[at].formats.len() < edition.formats.len() => {
                    editions[at] = edition;
                }
                Some(_) => {}
                None => editions.push(edition),
            }
        }
        if editions.is_empty() {
            missing.push(question.work.clone());
        } else {
            answers.push(LookupAnswer {
                work: question.work.clone(),
                editions,
            });
        }
    }
    Ok((answers, missing))
}

/// The titles of this library a branch may list for `question`: every
/// account's holding of a store listing of the one work the question's
/// identifiers reach (`work_for_question`) whose holder may be listed
/// ([`Listers::may_list`]), in holding order. Empty when the identifiers
/// reach no work, or several.
///
/// # Errors
///
/// Returns the read error.
async fn listable_titles(
    store: &LibraryStore,
    question: &LookupWork,
    list_members_books: bool,
) -> Result<Vec<ListedTitle>> {
    let Some(work_id) = work_for_question(store, question).await? else {
        return Ok(Vec::new());
    };
    let edition_ids: Vec<String> = editions_of_works(store, std::slice::from_ref(&work_id))
        .await?
        .into_keys()
        .collect();
    let listings: HashMap<String, store_listings::Model> =
        read_chunked_all(store, &edition_ids, |part| {
            store_listings::Entity::find()
                .filter(store_listings::Column::EditionId.is_in(part))
                .order_by_asc(store_listings::Column::Id)
        })
        .await?
        .into_iter()
        .map(|l| (l.id.clone(), l))
        .collect();
    let listing_ids: Vec<String> = listings.keys().cloned().collect();
    let held: Vec<ListedTitle> = store
        .acquire_titles_of_listings(&listing_ids)
        .await?
        .into_iter()
        .map(|title| {
            let listing = listings.get(&title.listing_id);
            ListedTitle {
                language: listing.and_then(|l| l.language.clone()),
                published_at: listing.and_then(|l| l.published_at.clone()),
                title,
            }
        })
        .collect();
    let listers = Listers::load(store, &held).await?;
    Ok(held
        .into_iter()
        .filter(|listed| listers.may_list(&listed.title, list_members_books))
        .collect())
}

/// The title of this library that fulfils an interlibrary request: a
/// title this branch would list for the request's work
/// ([`answer_questions`]'s rules: the owner's always, members' only with
/// `list_members_books` on and when they did not opt out) whose store,
/// marketplace and product id are the request's. The first such holding
/// wins. `None` when this branch no longer lists that edition to the
/// library.
///
/// # Arguments
///
/// * `request` - The claimed request (already validated).
/// * `list_members_books` - The link's "List my members' books" setting.
///
/// # Errors
///
/// Returns the read error.
pub async fn title_for_request(
    store: &LibraryStore,
    request: &BranchRequest,
    list_members_books: bool,
) -> Result<Option<AcquireTitle>> {
    let held = listable_titles(store, &request.work, list_members_books).await?;
    Ok(held
        .into_iter()
        .find(|listed| {
            title_edition(listed).is_some_and(|edition| {
                edition.store == request.store
                    && edition.marketplace == request.marketplace
                    && edition.product_id == request.product_id
            })
        })
        .map(|listed| listed.title))
}

#[cfg(test)]
#[path = "catalog_lookup_tests.rs"]
mod tests;
