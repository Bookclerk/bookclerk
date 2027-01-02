//! Store listings resolved into works, expressions and editions.
//!
//! [`LibraryStore::record_listing`] reads the [`resolve::Snapshot`] the
//! resolver needs, runs [`resolve::resolve`] and writes its plan as one
//! guarded batch (`DbAtomicParams::LinkListing`). When another writer
//! got there first the batch answers `retry` and the listing is resolved
//! again against the new rows. Credits and series follow in idempotent
//! batches (`DbAtomicParams::WriteCredits`); a crash between the two only
//! leaves them for the next scan to write.

use crate::EntityKind;
use std::collections::{BTreeMap, BTreeSet};

use bookclerk_resolve as resolve;
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::listing_ids::ListingIds;
use super::listing_reads::{
    edition_identifier_key, work_identifier_key, ListingPage, SnapshotReader,
};
use super::work_texts::WorkTexts;
use super::{now_str, parse_dt, LibraryStore, NewBook};
use crate::atomic_ops::atomic_status;
use crate::atomic_txn::AtomicTxnBackend as _;
use crate::entities::{
    contributor_identifiers, contributors, credits, edition_identifiers, editions, expressions,
    store_listings, title_requests, work_identifiers, works,
};
use crate::error::{LibraryError, Result};
use crate::library_link::{
    ContributorRow, CreditBatchParams, CreditRow, EntityStoreIdRow, LinkConflictRow,
    LinkEditionFill, LinkEditionRow, LinkEvent, LinkExpressionFill, LinkExpressionRow,
    LinkHoldingRow, LinkIdentifierRow, LinkWorkConfirmation, LinkWorkIdentifierRow,
    LinkWorkMatchKey, LinkWorkParent, LinkWorkRow, ListingLinkParams, SeriesEntryRow, SeriesRow,
};
use crate::models::WorkRecord;

/// The key alone for a held-work lookup, without the page or taste body.
#[derive(sea_orm::FromQueryResult)]
pub(super) struct HeldWorkKey {
    /// Primary key of the matching index row.
    pub(super) work_id: String,
}

/// Binds a lookup keeps free for its predicates besides the `IN (...)`
/// list (at most a kind, a role or action, and a position today).
const LOOKUP_RESERVED_BINDS: usize = 8;

/// Most ids bound in one `IN (...)` lookup by the readers that size each
/// statement to the backend ([`find_chunked`], [`find_chunked_paged`]):
/// under the row cap first-party backends advertise, so a lookup by a
/// unique key still answers in one reply.
#[doc(hidden)]
pub const WIDE_LOOKUP_CHUNK: usize = 900;

/// Ids bound per `IN (...)` lookup by a reader that sizes each statement
/// to the backend: as many as `max_binds` allows after
/// `LOOKUP_RESERVED_BINDS`, up to [`WIDE_LOOKUP_CHUNK`]. Every lookup
/// probes its statements against the backend's byte limits and narrows
/// until they fit, so no reader keeps the D1-era fixed width of 90 ids.
pub fn wide_lookup_chunk(max_binds: u32) -> usize {
    usize::try_from(max_binds)
        .unwrap_or(WIDE_LOOKUP_CHUNK)
        .saturating_sub(LOOKUP_RESERVED_BINDS)
        .clamp(1, WIDE_LOOKUP_CHUNK)
}

/// Rows of `E` that `query` selects for `ids`, read in chunks no wider than
/// [`LibraryStore::wide_lookup_chunk`] or the backend's `maxResultRows`, and
/// narrowed further until each statement (SQL plus binds) fits the
/// backend's `maxBinds`, `maxPayloadBytes` and `maxRequestBytes`, so a
/// lookup of long ids never fails where reading them one by one would fit. A chunk whose reply is refused for its size is read again
/// in halves.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails.
#[doc(hidden)]
pub async fn find_chunked<E, F>(
    store: &LibraryStore,
    ids: &[String],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(&[String]) -> sea_orm::Select<E>,
{
    find_chunked_by(store, ids, 1, query).await
}

/// [`find_chunked`] over composite keys that each bind `binds_per_key`
/// values: chunks start [`LibraryStore::wide_lookup_chunk`]` / binds_per_key`
/// keys wide and narrow until the statement fits.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails.
pub(super) async fn find_chunked_by<K, E, F>(
    store: &LibraryStore,
    keys: &[K],
    binds_per_key: usize,
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(&[K]) -> sea_orm::Select<E>,
{
    let fits = |part: &[K]| {
        crate::store_support::sea_exec(&query(part))
            .map(|stmt| store.admits_read(&stmt))
            .unwrap_or(true)
    };
    let caps = store.db_capabilities();
    let mut width = (store.wide_lookup_chunk() / binds_per_key.max(1)).max(1);
    if caps.max_result_rows > 0 {
        // Lookups by a unique key return at most one row per key, so a
        // chunk no wider than the row cap fits it; other lookups narrow on
        // a refused reply below.
        width = width.min(usize::try_from(caps.max_result_rows).unwrap_or(usize::MAX));
    }
    read_in_chunks(keys, width, fits, |part| query(part).all(&store.db)).await
}

/// Most rows read per page by [`find_chunked_paged`] when the backend sets
/// no row cap.
const PAGED_LOOKUP_PAGE: u64 = 1_000;

/// Rows of `E` that `query` selects for `ids`, for a lookup that can return
/// several rows per id (credits or series entries of a work, identifiers or
/// files of an edition, listings of an edition, holdings of a listing).
///
/// Ids are chunked as [`find_chunked`] chunks them, so each statement
/// (with its keyset condition) fits the backend's bind and size caps, and
/// each chunk's rows are then read in keyset pages ordered by `key`
/// ([`super::keyset::read_keyset_pages`]) of at most the backend's
/// `maxResultRows`; a page refused as over a negotiated limit is read
/// again at half the size. One id with more rows than one result holds is
/// therefore still read whole, where [`find_chunked`] would fail, and a row
/// deleted between two page reads never makes the next page skip one.
///
/// # Arguments
///
/// * `store` - The store to read.
/// * `ids` - The ids the lookup is for.
/// * `key` - Columns unique together among the rows `query` selects and
///   all `NOT NULL`, most significant first; the rows come back in this
///   order within each chunk of ids.
/// * `query` - The unordered select for one chunk of ids.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails for another reason, or a
/// single row is still over a limit.
#[doc(hidden)]
pub async fn find_chunked_paged<E, F>(
    store: &LibraryStore,
    ids: &[String],
    key: &[E::Column],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(&[String]) -> sea_orm::Select<E>,
{
    find_chunked_paged_by(store, ids, key, query).await
}

/// Pages a one-to-many lookup for keys of any type, using the same bind,
/// byte and reply limits as [`find_chunked_paged`].
///
/// # Errors
///
/// Returns the store read error if a single row does not fit or the query fails.
#[doc(hidden)]
pub async fn find_chunked_paged_by<K, E, F>(
    store: &LibraryStore,
    ids: &[K],
    key: &[E::Column],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(&[K]) -> sea_orm::Select<E>,
{
    // A later page also binds its keyset condition: leave room for it,
    // valued as long text so a long key still fits.
    let probe_after: Vec<sea_orm::Value> = key
        .iter()
        .map(|_| sea_orm::Value::from(KEYSET_PROBE_VALUE))
        .collect();
    let fits = |part: &[K]| {
        let probe = query(part).filter(super::keyset::after_key(key, &probe_after));
        crate::store_support::sea_exec(&probe)
            .map(|stmt| store.admits_read(&stmt))
            .unwrap_or(true)
    };
    let caps = store.db_capabilities();
    let mut page = if caps.max_result_rows > 0 {
        PAGED_LOOKUP_PAGE.min(u64::from(caps.max_result_rows))
    } else {
        PAGED_LOOKUP_PAGE
    };
    let width = store.wide_lookup_chunk().max(1);
    let mut out = Vec::new();
    let mut rest = ids;
    while !rest.is_empty() {
        let mut n = width.min(rest.len());
        while n > 1 && !fits(&rest[..n]) {
            n /= 2;
        }
        let (part, tail) = rest.split_at(n);
        out.extend(super::keyset::read_keyset_pages(store, query(part), key, &mut page).await?);
        rest = tail;
    }
    Ok(out)
}

/// Some columns of the rows `query` selects for `ids`, read as
/// [`find_chunked_paged`] reads whole ones: for tables whose rows carry long
/// texts the caller has no use for.
///
/// # Arguments
///
/// * `store` - The store to read.
/// * `ids` - The ids the lookup is for.
/// * `key` - The table's text primary key, which `query` selects; the rows
///   come back in its order within each chunk of ids.
/// * `key_of` - That column of a row read.
/// * `query` - The unordered select of the wanted columns for one chunk.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails for another reason than a
/// limit a smaller page keeps, or a single row is over one.
pub(super) async fn find_chunked_columns<E, T, F>(
    store: &LibraryStore,
    ids: &[String],
    key: E::Column,
    key_of: fn(&T) -> &str,
    query: F,
) -> Result<Vec<T>>
where
    E: EntityTrait,
    T: sea_orm::FromQueryResult + Send + Sync,
    F: Fn(&[String]) -> sea_orm::Select<E>,
{
    use sea_orm::{QueryOrder as _, QuerySelect as _};

    use crate::store_support::paging::{read_shrinking_with_tail, result_page};
    let fits = |part: &[String]| {
        crate::store_support::sea_exec(&query(part).filter(key.gt(KEYSET_PROBE_VALUE)))
            .map(|stmt| store.admits_read(&stmt))
            .unwrap_or(true)
    };
    let page = u64::try_from(result_page(store)).unwrap_or(1);
    let mut out = Vec::new();
    let mut rest = ids;
    while !rest.is_empty() {
        let mut n = store.wide_lookup_chunk().max(1).min(rest.len());
        while n > 1 && !fits(&rest[..n]) {
            n /= 2;
        }
        let (part, tail) = rest.split_at(n);
        let select = query(part).order_by_asc(key);
        out.extend(
            read_shrinking_with_tail(page, None, |_, last: Option<&T>, limit| {
                let mut select = select.clone().limit(limit);
                if let Some(last) = last {
                    select = select.filter(key.gt(key_of(last)));
                }
                async move {
                    select
                        .into_model::<T>()
                        .all(&store.db)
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

/// The value [`find_chunked_paged`] sizes a keyset condition with: as long
/// as a UUID-keyed id plus room, so the probe is no smaller than a real
/// page's condition for the keys these lookups use.
const KEYSET_PROBE_VALUE: &str =
    "00000000-0000-0000-0000-000000000000:00000000-0000-0000-0000-000000000000";

/// Reads `keys` in chunks of at most `width`, halving a chunk until `fits`
/// accepts it and again when its read is refused as over a negotiated limit
/// (a reply too large for `maxResultRows` / `maxResultBytes`). Later chunks
/// start no wider than the last that was read.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails for another reason, or a
/// single key's read is still over a limit.
#[doc(hidden)]
pub async fn read_in_chunks<K, T, Fut>(
    keys: &[K],
    width: usize,
    fits: impl Fn(&[K]) -> bool,
    read: impl Fn(&[K]) -> Fut,
) -> Result<Vec<T>>
where
    Fut: std::future::Future<Output = std::result::Result<Vec<T>, sea_orm::DbErr>>,
{
    let mut out = Vec::new();
    let mut width = width.max(1);
    let mut rest = keys;
    while !rest.is_empty() {
        let mut n = width.min(rest.len());
        while n > 1 && !fits(&rest[..n]) {
            n /= 2;
        }
        let (part, tail) = rest.split_at(n);
        match read(part).await {
            Ok(rows) => {
                out.extend(rows);
                width = n;
                rest = tail;
            }
            Err(err)
                if n > 1
                    && bookclerk_plugin_abi::LimitExceeded::from_message(&err.to_string())
                        .is_some() =>
            {
                width = n / 2;
            }
            Err(err) => return Err(LibraryError::Orm(err)),
        }
    }
    Ok(out)
}

/// Times a listing is resolved again after a `retry` before giving up.
const LINK_ATTEMPTS: usize = 3;

/// Statements of a credit batch's statement cap kept for the receipt the
/// named operation wraps it in.
const CREDIT_RECEIPT_STATEMENTS: usize = 10;

/// Most inserts in one credit batch: the BookclerkSQL minimum statement
/// count every adapter accepts, less [`CREDIT_RECEIPT_STATEMENTS`].
#[doc(hidden)]
pub const CREDIT_BATCH_STATEMENTS: usize =
    bookclerk_plugin_abi::HOST_MIN_STATEMENTS as usize - CREDIT_RECEIPT_STATEMENTS;

/// Most encoded bytes of a credit batch's whole request (receipt and live
/// bump included): seven eighths of the BookclerkSQL minimum
/// `maxRequestBytes` every adapter accepts, so the `edition_updated` event
/// [`announce_credits`] adds to the last batch, and the request's hash and
/// deadline, still fit.
const CREDIT_BATCH_BYTES: usize = bookclerk_plugin_abi::HOST_MIN_REQUEST_BYTES as usize / 8 * 7;

/// Whether `batch`, compiled as the `writeCredits` operation it is sent as,
/// encodes within [`CREDIT_BATCH_BYTES`]. Names run to
/// [`resolve::listing::MAX_TEXT_BYTES`] and each is bound several times,
/// so a batch of long names reaches the byte limit well before the
/// statement cap. A batch that cannot be compiled or encoded is reported
/// as not fitting.
#[doc(hidden)]
pub fn credit_batch_fits(batch: &CreditBatchParams) -> bool {
    let operation_id = Uuid::nil().to_string();
    let params = crate::atomic_ops::DbAtomicParams::WriteCredits(Box::new(batch.clone()));
    crate::sql_plan::compile_named_request(&operation_id, &params, &now_str())
        .ok()
        .and_then(|compiled| {
            bookclerk_plugin_abi::encoded_execute_request_bytes(
                &compiled.into_typed_request(operation_id),
            )
            .ok()
        })
        .is_some_and(|bytes| bytes.len() <= CREDIT_BATCH_BYTES)
}

/// Most row inserts in one credit batch: one statement of every batch is
/// kept for the `edition_updated` event the last batch carries
/// ([`announce_credits`]), so the event commits with the rows it announces.
#[doc(hidden)]
pub const CREDIT_ROW_STATEMENTS: usize = CREDIT_BATCH_STATEMENTS - 1;

// One listing's series (a series row and an entry each) fit in one batch.
const _: () = assert!(2 * resolve::listing::MAX_SERIES <= CREDIT_ROW_STATEMENTS);

/// Fresh UUIDs for new rows; an edition's is derived from the listing that
/// first named it ([`edition_id_for_listing`]) unless `random_editions`.
#[derive(Default)]
#[doc(hidden)]
pub struct UuidIds {
    /// Mint random edition ids too: the derived id is already taken (the
    /// listing's first edition still holds other listings after the
    /// listing was moved off it).
    random_editions: bool,
}

impl resolve::IdSource for UuidIds {
    fn next_id(&mut self, _kind: resolve::EntityKind) -> String {
        Uuid::new_v4().to_string()
    }

    fn edition_id(&mut self, key: &resolve::listing::ListingKey) -> String {
        if self.random_editions {
            self.next_id(resolve::EntityKind::Edition)
        } else {
            edition_id_for_listing(key)
        }
    }
}

/// Namespace of the name-based (version 5) UUIDs that edition ids are.
const EDITION_ID_NAMESPACE: Uuid = Uuid::from_u128(0x6b1f_4e0a_93c2_5d7e_8a41_0c9b_2f63_d815);

/// The id of an edition first seen through the store listing `key`: a
/// version 5 UUID over its plugin key, marketplace and product id. Two
/// nodes (or one library rebuilt from a fresh scan) that resolve the same
/// listing first give its edition the same id, and so the same
/// `<call number>` in file names.
#[must_use]
pub fn edition_id_for_listing(key: &resolve::listing::ListingKey) -> String {
    let name = format!(
        "edition\0{}\0{}\0{}",
        key.plugin_key, key.marketplace, key.product_id
    );
    Uuid::new_v5(&EDITION_ID_NAMESPACE, name.as_bytes()).to_string()
}

/// Lower-case Crockford base32 digits, for [`call_number`].
const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// The `<call number>` of edition `edition_id`: its first 40 bits as 8
/// lower-case Crockford base32 characters (no `i`, `l`, `o` or `u`). An id
/// that is not a UUID falls back to its first 8 ASCII letters and digits.
/// Returns `None` when that leaves nothing.
#[must_use]
pub fn call_number(edition_id: &str) -> Option<String> {
    let short = match Uuid::parse_str(edition_id) {
        Ok(uuid) => {
            let bytes = uuid.as_bytes();
            let bits = bytes[..5]
                .iter()
                .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte));
            (0..8)
                .rev()
                .map(|digit| {
                    // Masked to five bits, so the conversion always succeeds.
                    let index = u8::try_from((bits >> (digit * 5)) & 0x1f).unwrap_or(0);
                    char::from(CROCKFORD[usize::from(index)])
                })
                .collect()
        }
        Err(_) => edition_id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect::<String>(),
    };
    Some(short).filter(|short| !short.is_empty())
}

/// A stored enum spelling the resolver does not know: the row was written
/// by something other than this host.
fn unknown(column: &str, value: &str) -> LibraryError {
    LibraryError::Other(anyhow::anyhow!("unknown {column} `{value}` in the library"))
}

/// Parses a stored spelling with `parse`, failing on an unknown one.
fn parse_stored<T>(column: &str, value: &str, parse: fn(&str) -> Option<T>) -> Result<T> {
    parse(value).ok_or_else(|| unknown(column, value))
}

/// The id a contributor or series with `name_key` always gets, so a credit
/// batch never reads before it writes.
fn derived_id(prefix: &str, name_key: &str) -> String {
    let digest = Sha256::digest(name_key.as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

/// The name a contributor sorts by: the last word first ("Herbert, Frank").
fn sort_name(name: &str) -> String {
    match name.rsplit_once(' ') {
        Some((rest, last)) if !rest.is_empty() => format!("{last}, {rest}"),
        _ => name.to_string(),
    }
}

/// Maps a stored listing row.
fn listing_row(m: store_listings::Model) -> resolve::ListingRow {
    resolve::ListingRow {
        id: m.id,
        key: resolve::ListingKey {
            plugin_key: m.plugin_key,
            marketplace: m.marketplace,
            product_id: m.product_id,
        },
        edition_id: m.edition_id,
        vouched: m.vouched != 0,
    }
}

/// Maps a stored edition identifier row.
fn edition_identifier_row(m: edition_identifiers::Model) -> Result<resolve::EditionIdentifierRow> {
    Ok(resolve::EditionIdentifierRow {
        edition_id: m.edition_id,
        key: resolve::IdentifierKey {
            scheme: parse_stored(
                "identifier scheme",
                &m.scheme,
                resolve::IdentifierScheme::parse,
            )?,
            value: m.value,
            marketplace: m.marketplace,
        },
    })
}

/// Maps a stored work row.
fn work_row(m: &works::Model) -> Result<resolve::WorkRow> {
    Ok(resolve::WorkRow {
        id: m.id.clone(),
        kind: parse_stored("work kind", &m.kind, resolve::WorkKind::parse)?,
        title: m.title.clone(),
        match_key: m.match_key.clone(),
        parent_work_id: m.parent_work_id.clone(),
        vouched: m.vouched != 0,
    })
}

/// Maps a stored expression row.
fn expression_row(m: expressions::Model) -> Result<resolve::ExpressionRow> {
    Ok(resolve::ExpressionRow {
        kind: parse_stored("expression kind", &m.kind, resolve::ExpressionKind::parse)?,
        abridgement: parse_stored("abridgement", &m.abridgement, resolve::Abridgement::parse)?,
        id: m.id,
        work_id: m.work_id,
        language: m.language,
        credit_key: m.credit_key,
    })
}

/// Maps a stored edition row.
fn edition_row(m: editions::Model) -> Result<resolve::EditionRow> {
    Ok(resolve::EditionRow {
        media_kind: parse_stored("media kind", &m.media_kind, resolve::MediaKind::parse)?,
        id: m.id,
        expression_id: m.expression_id,
        title: m.title,
        subtitle: m.subtitle,
        published_at: m.published_at,
        duration_minutes: m.duration_minutes,
    })
}

/// Maps a `works` row for callers outside the resolver.
fn map_work(m: works::Model) -> WorkRecord {
    WorkRecord {
        id: m.id,
        kind: m.kind,
        title: m.title,
        parent_work_id: m.parent_work_id,
        credits: Vec::new(),
        narrators: Vec::new(),
        series: Vec::new(),
        description: m.description,
        subjects: m.subjects,
        categories: m.categories,
        cover_url: m.cover_url,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
    }
}

/// Stored kind of a conflict and the ids it names, as a JSON array.
fn conflict_row(conflict: &resolve::Conflict) -> LinkConflictRow {
    let (kind, mut ids) = match conflict {
        resolve::Conflict::StrongIdentifiers { edition_ids } => {
            ("strong_identifiers", edition_ids.clone())
        }
        resolve::Conflict::WorkIdentifiers { work_ids } => ("work_identifiers", work_ids.clone()),
        resolve::Conflict::AmbiguousWork { work_ids } => ("ambiguous_work", work_ids.clone()),
        resolve::Conflict::WorkKindMismatch { work_id } => {
            ("work_kind_mismatch", vec![work_id.clone()])
        }
    };
    ids.sort();
    ids.dedup();
    LinkConflictRow {
        kind: kind.to_string(),
        subject_ids: serde_json::Value::from(ids).to_string(),
    }
}

/// The outbox `account_id` of a holding event: the account of an account
/// holder, empty for a branch or patron.
fn holder_account(holder: &resolve::Holder) -> String {
    match holder {
        resolve::Holder::Account(account_id) => account_id.clone(),
        resolve::Holder::Node(_) | resolve::Holder::Patron(_) => String::new(),
    }
}

/// The outbox row for one resolver event; `holding_id` is the id a new
/// holding is inserted with, and `edition_id` the edition the listing is
/// linked to.
fn link_event(
    listing: &resolve::Listing,
    event: &resolve::Event,
    holding_id: &str,
    edition_id: &str,
) -> LinkEvent {
    let holding = |mut fields: serde_json::Value| {
        if let Some(fields) = fields.as_object_mut() {
            ListingIds::of_listing(listing, edition_id).add_to(fields);
        }
        fields
    };
    let id = Uuid::new_v4().to_string();
    let (account_id, dedup_key, payload, ordering_key) = match event {
        resolve::Event::EditionLinked {
            edition_id,
            listing_id,
        } => (
            String::new(),
            format!("edition_linked:{listing_id}:{edition_id}"),
            serde_json::json!({ "editionId": edition_id, "listingId": listing_id }),
            edition_id.clone(),
        ),
        // A fill only ever adds fields, so each one is its own event.
        resolve::Event::EditionUpdated { edition_id } => (
            String::new(),
            format!("edition_updated:{edition_id}:{id}"),
            serde_json::json!({ "editionId": edition_id }),
            edition_id.clone(),
        ),
        resolve::Event::HoldingAdded { listing_id, holder } => (
            holder_account(holder),
            format!("holding_added:{holding_id}"),
            holding(serde_json::json!({
                "listingId": listing_id,
                "holder": holder.stored(),
                "holdingId": holding_id,
            })),
            listing_id.clone(),
        ),
        // The holding is already stored, under an id this plan does not
        // know, so the listing and holder name it.
        resolve::Event::HoldingAccessChanged {
            listing_id,
            holder,
            access: _,
        } => (
            holder_account(holder),
            format!("{}:{id}", event.event_type()),
            holding(serde_json::json!({
                "listingId": listing_id,
                "holder": holder.stored(),
            })),
            listing_id.clone(),
        ),
    };
    LinkEvent {
        id,
        event_type: event.event_type().to_string(),
        account_id,
        source: listing.key.plugin_key.clone(),
        dedup_key,
        payload: payload.to_string(),
        ordering_key,
    }
}

/// How long a stored listing's `observed_at` may lag before a rescan that
/// changes nothing else still writes it.
const OBSERVED_REFRESH: chrono::TimeDelta = chrono::TimeDelta::hours(24);

/// True when a rescan of an otherwise unchanged listing must still write
/// it: the store changed its title or categories, or `observed_at` is
/// older than [`OBSERVED_REFRESH`] (or unreadable).
#[doc(hidden)]
pub fn listing_needs_refresh(
    row: &store_listings::Model,
    listing: &resolve::Listing,
    now: chrono::DateTime<Utc>,
) -> bool {
    let stale = chrono::DateTime::parse_from_rfc3339(&row.observed_at).map_or(true, |seen| {
        now.signed_duration_since(seen) > OBSERVED_REFRESH
    });
    let rewrites = writes_text(row, listing)
        && (row.title != listing.title
            || listing
                .categories
                .as_ref()
                .is_some_and(|c| row.categories.as_ref() != Some(c)));
    rewrites || stale
}

/// Whether `listing` may rewrite the stored `row`: outside word never
/// changes the text of a listing the library vouches for.
fn writes_text(row: &store_listings::Model, listing: &resolve::Listing) -> bool {
    listing.reported_by == resolve::Reporter::Library || row.vouched == 0
}

/// The holder a snapshot is read for: the holding's, or for a catalog
/// listing a holder no row names (which finds no stored holding, and a
/// catalog plan ignores it anyway).
fn holder_of(holding: Option<&resolve::HoldingDraft>) -> resolve::Holder {
    holding.map_or_else(
        || resolve::Holder::Account(String::new()),
        |h| h.holder.clone(),
    )
}

/// One planned attempt at linking a listing
/// ([`LibraryStore::plan_link_step`]).
struct LinkStep {
    /// The snapshot the plan was made from.
    snapshot: resolve::Snapshot,
    /// The plan.
    plan: resolve::Plan,
    /// The link batch, or `None` when the plan writes nothing.
    params: Option<ListingLinkParams>,
    /// Whether the write announces no library event, so the caller
    /// refreshes the listing's taste row itself.
    unannounced: bool,
    /// The credit batches that follow a link that took.
    credits: Vec<CreditBatchParams>,
    /// Whose wishes follow the identifiers the plan takes.
    bereft: Bereft,
}

/// The doubtful rows a plan takes identifiers from
/// ([`resolve::Plan::identifiers_taken`]). A wish that named one of them
/// named the book by that identifier, so it follows it
/// ([`LibraryStore::move_wishes`]).
#[derive(Debug, Clone, Default)]
struct Bereft {
    /// The works that lose an identifier, their own or an edition's.
    works: BTreeSet<String>,
    /// The editions that lose one.
    editions: BTreeSet<String>,
}

impl Bereft {
    /// What `plan`, made from `snapshot`, takes identifiers from.
    fn of(plan: &resolve::Plan, snapshot: &resolve::Snapshot) -> Self {
        let taken = &plan.identifiers_taken;
        if taken.is_empty() {
            return Self::default();
        }
        Self {
            works: snapshot
                .doubtful_identifiers
                .iter()
                .filter(|(_, key)| taken.contains(key))
                .map(|(work_id, _)| work_id.clone())
                .collect(),
            editions: snapshot
                .edition_identifiers
                .iter()
                .filter(|row| taken.contains(&row.key))
                .map(|row| row.edition_id.clone())
                .collect(),
        }
    }
}

/// A page's listing planned from the page's rows, whose writes wait for
/// [`LibraryStore::write_page_links`].
pub(super) struct PageLink {
    /// The listing.
    listing: resolve::Listing,
    /// The holding recorded with it, or `None` for a catalog listing.
    holding: Option<resolve::HoldingDraft>,
    /// The plan.
    pub(super) plan: resolve::Plan,
    /// The link batch, or `None` when the plan writes nothing.
    params: Option<ListingLinkParams>,
    /// The credit batches that follow a link that took.
    credits: Vec<CreditBatchParams>,
    /// Whose wishes follow the identifiers the plan takes.
    bereft: Bereft,
}

impl PageLink {
    /// True when the stored rows already say what the listing does.
    fn writes_nothing(&self) -> bool {
        self.params.is_none() && self.credits.is_empty()
    }
}

/// A listing of a scanned page, once resolved
/// ([`LibraryStore::record_listing_page_with_details`]).
struct ResolvedListing {
    /// The plan that was written, or that had nothing to write.
    plan: resolve::Plan,
    /// The stored rows already said what the listing does, so nothing was
    /// written for it.
    settled: bool,
}

/// The plan a held `listing` resolves to against `read` (its snapshot and
/// stored row), when that plan writes nothing: no new or changed rows, no
/// conflicts, no credits or series, and no stale store metadata to refresh.
///
/// # Returns
///
/// `None` when the listing has something to write.
fn settled_plan(
    listing: &resolve::Listing,
    holding: &resolve::HoldingDraft,
    read: &(resolve::Snapshot, Option<store_listings::Model>),
) -> Option<resolve::Plan> {
    let (snapshot, stored_row) = read;
    let plan = resolve::resolve(listing, holding, snapshot, &mut UuidIds::default());
    let refresh = stored_row
        .as_ref()
        .is_some_and(|row| listing_needs_refresh(row, listing, Utc::now()));
    let settled = plan.is_noop()
        && plan.conflicts.is_empty()
        && !refresh
        && credit_batches(&plan, listing, "", false).is_empty();
    settled.then_some(plan)
}

/// The batch parameters for `plan`.
#[doc(hidden)]
pub fn link_params(
    listing: &resolve::Listing,
    plan: &resolve::Plan,
    snapshot: &resolve::Snapshot,
) -> ListingLinkParams {
    let gate_strong_keys = if plan.new_edition.is_some() {
        listing
            .edition_identifiers()
            .filter_map(resolve::IdentifierKey::strong_key)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };
    let holding_id = Uuid::new_v4().to_string();
    let identifier_row = |key: &resolve::IdentifierKey| LinkIdentifierRow {
        scheme: key.scheme.as_str().to_string(),
        value: key.value.clone(),
        marketplace: key.marketplace.clone(),
        strength: key.strength().as_str().to_string(),
        strong_key: key.strong_key(),
    };
    let work_identifier_row = |key: &resolve::IdentifierKey| LinkWorkIdentifierRow {
        scheme: key.scheme.as_str().to_string(),
        value: key.value.clone(),
    };
    let edition_row = |e: &resolve::EditionRow| LinkEditionRow {
        id: e.id.clone(),
        expression_id: e.expression_id.clone(),
        media_kind: e.media_kind.as_str().to_string(),
        title: e.title.clone(),
        subtitle: e.subtitle.clone(),
        published_at: e.published_at.clone(),
        duration_minutes: e.duration_minutes,
    };
    let expression_row = |x: &resolve::ExpressionRow| LinkExpressionRow {
        id: x.id.clone(),
        work_id: x.work_id.clone(),
        kind: x.kind.as_str().to_string(),
        language: x.language.clone(),
        abridgement: x.abridgement.as_str().to_string(),
        credit_key: x.credit_key.clone(),
    };
    ListingLinkParams {
        outside: plan.reported_by == resolve::Reporter::Outside,
        listing_confirmed: plan.listing_confirmed,
        strong_keys_taken: plan
            .identifiers_taken
            .iter()
            .filter(|key| key.scheme.level() != resolve::Level::Work)
            .filter_map(resolve::IdentifierKey::strong_key)
            .collect(),
        work_identifiers_taken: plan
            .identifiers_taken
            .iter()
            .filter(|key| key.scheme.level() == resolve::Level::Work)
            .map(work_identifier_row)
            .collect(),
        work_confirmed: plan.work_confirmed.as_ref().map(|confirmed| {
            let doubted = |level: resolve::Level| {
                snapshot
                    .doubtful_identifiers
                    .iter()
                    .filter(move |(work_id, key)| {
                        *work_id == confirmed.work_id && key.scheme.level() == level
                    })
                    .map(|(_, key)| key)
            };
            LinkWorkConfirmation {
                work_id: confirmed.work_id.clone(),
                title: confirmed.title.clone(),
                match_key: confirmed.match_key.clone(),
                parent_work_id: confirmed.parent_work_id.clone(),
                edition_identifiers: doubted(resolve::Level::Edition)
                    .map(identifier_row)
                    .collect(),
                work_identifiers: doubted(resolve::Level::Work)
                    .map(work_identifier_row)
                    .collect(),
                edition: edition_row(&confirmed.edition),
                expression: confirmed.expression.as_ref().map(expression_row),
            }
        }),
        listing_id: plan.listing.id.clone(),
        listing_is_new: plan.listing_is_new,
        plugin_key: listing.key.plugin_key.clone(),
        marketplace: listing.key.marketplace.clone(),
        product_id: listing.key.product_id.clone(),
        title: listing.title.clone(),
        categories: listing.categories.clone(),
        edition_id: plan.listing.edition_id.clone(),
        stored_edition_id: snapshot
            .listing
            .as_ref()
            .filter(|row| !plan.listing_is_new && row.key == listing.key)
            .map(|row| row.edition_id.clone()),
        gate_strong_keys,
        new_work: plan.new_work.as_ref().map(|w| LinkWorkRow {
            id: w.id.clone(),
            kind: w.kind.as_str().to_string(),
            title: w.title.clone(),
            match_key: w.match_key.clone(),
            parent_work_id: w.parent_work_id.clone(),
        }),
        new_expression: plan.new_expression.as_ref().map(expression_row),
        new_edition: plan.new_edition.as_ref().map(edition_row),
        edition_retold: plan
            .edition_update
            .as_ref()
            .filter(|_| plan.edition_retold)
            .map(edition_row),
        expression_retold: plan
            .expression_update
            .as_ref()
            .filter(|_| plan.expression_retold)
            .map(expression_row),
        edition_fill: plan
            .edition_update
            .as_ref()
            .filter(|_| !plan.edition_retold)
            .map(|e| LinkEditionFill {
                subtitle: e.subtitle.clone(),
                published_at: e.published_at.clone(),
                duration_minutes: e.duration_minutes,
            }),
        expression_fill: plan
            .expression_update
            .as_ref()
            .filter(|_| !plan.expression_retold)
            .map(|x| LinkExpressionFill {
                expression_id: x.id.clone(),
                kind: x.kind.as_str().to_string(),
                language: x.language.clone(),
                abridgement: x.abridgement.as_str().to_string(),
                credit_key: x.credit_key.clone(),
            }),
        work_parent: plan.work_parent.as_ref().map(|link| LinkWorkParent {
            work_id: link.work_id.clone(),
            parent_work_id: link.parent_work_id.clone(),
        }),
        known_rivals: plan
            .new_work
            .as_ref()
            .map(|w| {
                snapshot
                    .works
                    .iter()
                    .filter(|o| {
                        !w.match_key.is_empty()
                            && o.match_key == w.match_key
                            && o.kind == w.kind
                            && o.parent_work_id == w.parent_work_id
                    })
                    .map(|o| o.id.clone())
                    .collect()
            })
            .unwrap_or_default(),
        work_match_key: plan.work_match_key.as_ref().map(|fill| LinkWorkMatchKey {
            work_id: fill.work_id.clone(),
            kind: fill.kind.as_str().to_string(),
            parent_work_id: fill.parent_work_id.clone(),
            match_key: fill.match_key.clone(),
        }),
        edition_identifiers: plan
            .edition_identifiers
            .iter()
            .map(|row| identifier_row(&row.key))
            .collect(),
        work_id: plan
            .work_identifiers
            .first()
            .map(|row| row.work_id.clone())
            .unwrap_or_default(),
        work_identifiers: plan
            .work_identifiers
            .iter()
            .map(|row| work_identifier_row(&row.key))
            .collect(),
        holding: plan.holding.as_ref().map(|h| LinkHoldingRow {
            holder: h.holder.stored(),
            holding_id: holding_id.clone(),
            entitlement: h.entitlement.as_str().to_string(),
            access: h.access.map(|access| access.as_str().to_string()),
            purchased_at: h.purchased_at.clone(),
        }),
        conflicts: plan.conflicts.iter().map(conflict_row).collect(),
        events: plan
            .events
            .iter()
            .map(|e| link_event(listing, e, &holding_id, &plan.listing.edition_id))
            .collect(),
        taste_mark: None,
    }
}

/// The store id `listing` reports for a series or contributor, keyed by
/// the listing's store and marketplace.
fn entity_store_id(listing: &resolve::Listing, value: Option<&str>) -> Option<EntityStoreIdRow> {
    value.map(|value| EntityStoreIdRow {
        scheme: listing.key.plugin_key.clone(),
        marketplace: listing.key.marketplace.clone(),
        value: value.to_string(),
    })
}

/// The id of the row a listing makes for a series or contributor no stored
/// one matches: derived from the store id when there is one, so every
/// listing naming it makes the same row, else from the cleaned name and the
/// work, so a name joins nothing beyond its work.
fn entity_row_id(
    prefix: &str,
    name_key: &str,
    work_id: &str,
    store_id: Option<&EntityStoreIdRow>,
) -> String {
    match store_id {
        Some(id) => derived_id(
            prefix,
            &format!(
                "store\u{1f}{}\u{1f}{}\u{1f}{}",
                id.scheme, id.marketplace, id.value
            ),
        ),
        None => derived_id(prefix, &format!("{name_key}\u{1f}{work_id}")),
    }
}

/// The `contributors` row for `credit` on `work_id`.
fn contributor_row(
    listing: &resolve::Listing,
    credit: &resolve::Credit,
    work_id: &str,
) -> ContributorRow {
    let name_key = credit.name_key();
    let store_id = entity_store_id(listing, credit.store_id.as_deref());
    ContributorRow {
        id: entity_row_id("ctb", &name_key, work_id, store_id.as_ref()),
        name: credit.name.clone(),
        sort_name: sort_name(&credit.name),
        name_key,
        work_id: work_id.to_string(),
        store_id,
        merge_id: None,
        attach: false,
        authors_only: false,
    }
}

/// The `series` row for `entry` on `work_id`.
fn series_row(
    listing: &resolve::Listing,
    entry: &resolve::SeriesEntry,
    work_id: &str,
) -> SeriesRow {
    let name_key = entry.name_key();
    let store_id = entity_store_id(listing, entry.store_id.as_deref());
    SeriesRow {
        id: entity_row_id("ser", &name_key, work_id, store_id.as_ref()),
        name: entry.name.clone(),
        name_key,
        work_id: work_id.to_string(),
        store_id,
        merge_id: None,
        attach: false,
    }
}

/// Cuts `rows` into batches of at most [`CREDIT_ROW_STATEMENTS`]
/// statements, `cost` each.
fn identity_batches(
    contributors: Vec<ContributorRow>,
    series: Vec<SeriesRow>,
    cost: usize,
) -> Vec<CreditBatchParams> {
    let per_batch = (CREDIT_ROW_STATEMENTS / cost.max(1)).max(1);
    let mut batches = Vec::new();
    let mut batch = CreditBatchParams::default();
    let mut used = 0usize;
    for row in contributors {
        if used == per_batch {
            batches.push(std::mem::take(&mut batch));
            used = 0;
        }
        batch.contributors.push(row);
        used += 1;
    }
    for row in series {
        if used == per_batch {
            batches.push(std::mem::take(&mut batch));
            used = 0;
        }
        batch.series.push(row);
        used += 1;
    }
    if used > 0 {
        batches.push(batch);
    }
    batches
}

impl LibraryStore {
    /// Attaches a catalog's own author ids to the people `work_id` credits
    /// as authors, by cleaned name, the way a store listing's ids are
    /// attached. A narrator or other credit of the same name is never
    /// matched, and a person may receive more than one id.
    ///
    /// For each `(name, value)`: the id is attached to the work's
    /// contributor of that name; when another contributor already holds
    /// the id, the work's merges into it instead (so the person's works on
    /// both sides join). A name the work does not credit attaches nothing,
    /// and no credit or contributor is made. Several ids for one name are
    /// one person: when the work's contributor of the name merged into an
    /// id's holder, the later ids of that name go to that holder, whatever
    /// name it is kept under.
    ///
    /// Each pair is two atomic batches, the attach and then the merge, so
    /// each fits the smallest payload limit. The order makes them safe to
    /// race and to repeat: only one contributor ever takes an id, and the
    /// merge runs once the holder is settled, so of two callers attaching
    /// one id to different works the one that lost it merges into the other.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work whose credited people are named.
    /// * `scheme` - The catalog's scheme (its plugin key, such as
    ///   `openlibrary`); its ids are not scoped by marketplace.
    /// * `people` - Credited names with the catalog's id for each.
    /// * `led_by` - Whose word about the work led to the catalog's record.
    ///   After outside word nothing is attached to a work the library
    ///   vouches for by the time of the write.
    ///
    /// # Errors
    ///
    /// Returns an error when a batch fails.
    pub async fn attach_catalog_contributor_ids(
        &self,
        work_id: &str,
        scheme: &str,
        people: &[(String, String)],
        led_by: resolve::Reporter,
    ) -> Result<()> {
        let mut pairs: Vec<(String, String, String)> = Vec::new();
        for (name, value) in people {
            let pair = (
                resolve::normalize::clean_author(name),
                value.trim().to_string(),
                name.trim().to_string(),
            );
            let known = pairs.iter().any(|(k, v, _)| *k == pair.0 && *v == pair.1);
            if !(work_id.is_empty() || pair.0.is_empty() || pair.1.is_empty() || known) {
                pairs.push(pair);
            }
        }
        // The cleaned name the work's contributor is kept under, for each
        // name whose earlier id was held under another.
        let mut kept_under: BTreeMap<String, String> = BTreeMap::new();
        for (i, (given_key, value, name)) in pairs.iter().enumerate() {
            let name_key = kept_under.get(given_key).unwrap_or(given_key).clone();
            let store_id = EntityStoreIdRow {
                scheme: scheme.to_string(),
                marketplace: String::new(),
                value: value.clone(),
            };
            let row = ContributorRow {
                id: entity_row_id("ctb", &name_key, work_id, Some(&store_id)),
                name: name.clone(),
                sort_name: sort_name(name),
                name_key,
                work_id: work_id.to_string(),
                store_id: Some(store_id),
                merge_id: None,
                attach: false,
                authors_only: true,
            };
            // Only a name the work credits is carried on: the holder may be
            // another author of the work.
            let carried = pairs[i + 1..].iter().any(|(key, _, _)| key == given_key)
                && self
                    .author_keys(work_id)
                    .await?
                    .values()
                    .any(|key| *key == row.name_key);
            for step in [
                ContributorRow {
                    attach: true,
                    ..row.clone()
                },
                ContributorRow {
                    merge_id: Some(Uuid::new_v4().to_string()),
                    ..row
                },
            ] {
                self.run_write_credits(CreditBatchParams {
                    unless_vouched: (led_by == resolve::Reporter::Outside)
                        .then(|| work_id.to_string()),
                    contributors: vec![step],
                    ..CreditBatchParams::default()
                })
                .await?;
            }
            if carried {
                if let Some(key) = self.author_holding_id(work_id, scheme, value).await? {
                    kept_under.insert(given_key.clone(), key);
                }
            }
        }
        Ok(())
    }

    /// The cleaned name of the contributor that holds the catalog id
    /// `value` of `scheme`, when `work_id` credits them as an author.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn author_holding_id(
        &self,
        work_id: &str,
        scheme: &str,
        value: &str,
    ) -> Result<Option<String>> {
        let Some(holder) = contributor_identifiers::Entity::find()
            .filter(contributor_identifiers::Column::Scheme.eq(scheme))
            .filter(contributor_identifiers::Column::Marketplace.eq(""))
            .filter(contributor_identifiers::Column::Value.eq(value))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(None);
        };
        Ok(self
            .author_keys(work_id)
            .await?
            .remove(&holder.contributor_id))
    }

    /// The cleaned name of each author `work_id` credits, by contributor
    /// id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn author_keys(&self, work_id: &str) -> Result<BTreeMap<String, String>> {
        let ids: Vec<String> = self
            .people_of_works(
                &[work_id.to_string()],
                super::entity_pages::PersonRole::Author,
            )
            .await?
            .into_iter()
            .map(|a| a.entity.id)
            .collect();
        Ok(
            find_chunked_paged(self, &ids, &[contributors::Column::Id], |chunk| {
                contributors::Entity::find()
                    .filter(contributors::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|c| (c.id, c.name_key))
            .collect(),
        )
    }
}

/// The credit and series batches for `plan`, each within
/// [`CREDIT_ROW_STATEMENTS`]; every batch carries the contributors and
/// series its rows reference.
///
/// When `identify` is set, the listing's store ids for its series and
/// credited contributors are reconciled too, around those batches: first
/// one merge per store id (when the entity the store id names and the one
/// the shared work names differ, the work's moves into the store id's),
/// then the credits and entries, then the store ids attached to what they
/// were written against. The writes find each entity in SQL, so nothing
/// is read first (see [`ContributorRow`]).
///
/// # Arguments
///
/// * `plan` - The plan whose credits and series are written.
/// * `listing` - The listing, for its store ids.
/// * `work_id` - The work the listing's credits and series are on.
/// * `identify` - Reconcile the listing's store ids; set when the link
///   writes anything, so a listing settled as unchanged costs nothing.
#[doc(hidden)]
pub fn credit_batches(
    plan: &resolve::Plan,
    listing: &resolve::Listing,
    work_id: &str,
    identify: bool,
) -> Vec<CreditBatchParams> {
    let mut batches = Vec::new();
    // Every store id the listing reports, once each.
    let (mut identified_people, mut identified_series) = (Vec::new(), Vec::new());
    if identify && !work_id.is_empty() {
        for credit in listing.credits.iter().filter(|c| c.store_id.is_some()) {
            let row = contributor_row(listing, credit, work_id);
            if !identified_people
                .iter()
                .any(|r: &ContributorRow| r.id == row.id && r.name_key == row.name_key)
            {
                identified_people.push(row);
            }
        }
        for entry in listing.series.iter().filter(|e| e.store_id.is_some()) {
            let row = series_row(listing, entry, work_id);
            if !identified_series
                .iter()
                .any(|r: &SeriesRow| r.id == row.id && r.name_key == row.name_key)
            {
                identified_series.push(row);
            }
        }
    }
    batches.extend(identity_batches(
        identified_people
            .iter()
            .cloned()
            .map(|row| ContributorRow {
                merge_id: Some(Uuid::new_v4().to_string()),
                ..row
            })
            .collect(),
        identified_series
            .iter()
            .cloned()
            .map(|row| SeriesRow {
                merge_id: Some(Uuid::new_v4().to_string()),
                ..row
            })
            .collect(),
        crate::library_link::MERGE_STATEMENTS,
    ));
    let mut batch = CreditBatchParams::default();
    // Highest billing positions first, so each target's first-billed credit
    // (the snapshot's "credited" marker) is committed after the rest of it.
    let mut writes: Vec<&resolve::CreditWrite> = plan.credits.iter().collect();
    writes.sort_by_key(|w| std::cmp::Reverse(w.position));
    let add_credit = |batch: &mut CreditBatchParams, write: &resolve::CreditWrite| {
        let row = contributor_row(listing, &write.credit, work_id);
        let contributor_id = row.id.clone();
        if !batch.contributors.iter().any(|c| c.id == contributor_id) {
            batch.contributors.push(row);
        }
        batch.credits.push(CreditRow {
            target_kind: write.level.as_str().to_string(),
            target_id: write.target_id.clone(),
            contributor_id,
            role: write.credit.role.as_str().to_string(),
            position: i64::from(write.position),
        });
    };
    for write in writes {
        if batch.statement_count() + 2 > CREDIT_ROW_STATEMENTS {
            batches.push(std::mem::take(&mut batch));
        }
        // Long names fill the request before the statement cap: a credit
        // that would pass the byte budget starts the next batch.
        let mut grown = batch.clone();
        add_credit(&mut grown, write);
        if batch.credits.is_empty() || credit_batch_fits(&grown) {
            batch = grown;
        } else {
            batches.push(std::mem::take(&mut batch));
            add_credit(&mut batch, write);
        }
    }
    // A work's series go in one batch: the snapshot treats any stored entry
    // as the whole set, so they must never be part-written.
    let add_series = |batch: &mut CreditBatchParams| {
        for write in &plan.series {
            let row = series_row(listing, &write.entry, &write.work_id);
            let series_id = row.id.clone();
            if !batch.series.iter().any(|s| s.id == series_id) {
                batch.series.push(row);
            }
            batch.series_entries.push(SeriesEntryRow {
                series_id,
                work_id: write.work_id.clone(),
                language: write.language.clone(),
                position: write.entry.position.clone(),
                sort_position: write.entry.sort_position(),
            });
        }
    };
    if !plan.series.is_empty() {
        let mut grown = batch.clone();
        add_series(&mut grown);
        if batch.statement_count() > 0
            && (grown.statement_count() > CREDIT_ROW_STATEMENTS || !credit_batch_fits(&grown))
        {
            batches.push(std::mem::take(&mut batch));
            add_series(&mut batch);
        } else {
            batch = grown;
        }
    }
    if batch.statement_count() > 0 {
        batches.push(batch);
    }
    batches.extend(identity_batches(
        identified_people
            .into_iter()
            .map(|row| ContributorRow {
                attach: true,
                ..row
            })
            .collect(),
        identified_series
            .into_iter()
            .map(|row| SeriesRow {
                attach: true,
                ..row
            })
            .collect(),
        1,
    ));
    if listing.reported_by == resolve::Reporter::Outside {
        for batch in &mut batches {
            batch.unless_vouched = Some(work_id.to_string());
        }
    }
    batches
}

/// `batches` with one `edition_updated` for the listing's edition in the
/// last of them (which always has room for it), committed with the rows
/// it announces, so consumers that derive from credits and series see
/// them once they are written: the link that refreshed the edition's work
/// ran before them, in its own batch (#986). No credit batch, no event.
/// The event is written only while some listing of any edition of the
/// edition's work is held (checked in the batch itself), so a catalog
/// listing filling credits or series on a held work announces them, even
/// through a sibling edition nobody holds, while one for a work nobody
/// holds (a Discover or lookup answer) publishes nothing.
#[doc(hidden)]
pub fn announce_credits(
    mut batches: Vec<CreditBatchParams>,
    listing: &resolve::Listing,
    plan: &resolve::Plan,
) -> Vec<CreditBatchParams> {
    // Store ids reconciled on credits written earlier change no names.
    if batches.is_empty()
        || plan.listing.edition_id.is_empty()
        || (plan.credits.is_empty() && plan.series.is_empty())
    {
        return batches;
    }
    let edition_id = plan.listing.edition_id.clone();
    let id = Uuid::new_v4().to_string();
    let event = LinkEvent {
        event_type: resolve::Event::EditionUpdated {
            edition_id: edition_id.clone(),
        }
        .event_type()
        .to_string(),
        account_id: String::new(),
        source: listing.key.plugin_key.clone(),
        dedup_key: format!("edition_updated:{edition_id}:{id}"),
        payload: serde_json::json!({ "editionId": edition_id }).to_string(),
        ordering_key: edition_id,
        id,
    };
    // The last batch always has room: rows stop at CREDIT_ROW_STATEMENTS.
    if let Some(last) = batches.last_mut() {
        last.events.push(event);
    }
    batches
}

/// The structured listing a flat library row describes, for paths that
/// only have a [`NewBook`] (imports, seeds, tests).
///
/// Scans that carry a plugin's structured record use that instead. It is the
/// library's own word; a caller filing somebody else's turns it into outside
/// word ([`resolve::Listing::said_by`]).
///
/// # Errors
///
/// Returns [`resolve::ListingError`] when the row fails listing validation.
pub fn listing_from_book(
    book: &NewBook,
) -> std::result::Result<resolve::Listing, resolve::ListingError> {
    let decoded;
    let book = if book.needs_html_entity_decode() {
        let mut copy = book.clone();
        copy.decode_html_entities();
        decoded = copy;
        &decoded
    } else {
        book
    };
    let episode = crate::models::is_episode(&book.content_kind);
    let show = crate::models::is_podcast_parent(&book.content_kind);
    let (work_kind, expression_kind) = if episode || show {
        (
            resolve::WorkKind::Podcast,
            resolve::ExpressionKind::OriginalAudio,
        )
    } else {
        (resolve::WorkKind::Book, resolve::ExpressionKind::Narration)
    };
    let media_kind = resolve::MediaKind::Audio;
    let mut credits = Vec::new();
    for (names, role) in [
        (&book.authors, resolve::CreditRole::Author),
        (&book.narrators, resolve::CreditRole::Narrator),
        (&book.publisher, resolve::CreditRole::Publisher),
    ] {
        let Some(names) = names.as_deref() else {
            continue;
        };
        let split = if role == resolve::CreditRole::Publisher {
            vec![names.to_string()]
        } else {
            resolve::names::split_display_names(names)
        };
        credits.extend(split.into_iter().map(|name| (name, role, None)));
    }
    let mut identifiers = Vec::new();
    if let Some(asin) = book.asin.as_deref().filter(|a| !a.trim().is_empty()) {
        identifiers.push((
            resolve::IdentifierScheme::Asin,
            asin.to_string(),
            Some(book.marketplace.clone()),
        ));
    }
    if let Some(isbn) = book.isbn.as_deref().filter(|i| !i.trim().is_empty()) {
        identifiers.push((resolve::IdentifierScheme::Isbn, isbn.to_string(), None));
    }
    let draft = resolve::ListingDraft {
        reported_by: resolve::Reporter::Library,
        plugin_key: book.plugin_key.clone(),
        marketplace: Some(book.marketplace.clone()),
        product_id: book.product_id.clone(),
        work_kind: Some(work_kind),
        expression_kind: Some(expression_kind),
        media_kind: Some(media_kind),
        language: None,
        abridgement: Some(if book.is_abridged {
            resolve::Abridgement::Abridged
        } else {
            resolve::Abridgement::Unknown
        }),
        title: book.title.clone(),
        subtitle: book.subtitle.clone(),
        published_at: book.published_at.map(|t| t.to_rfc3339()),
        duration_minutes: book.length_minutes,
        categories: book.categories.clone(),
        identifiers,
        credits,
        series: book
            .series
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| (s.clone(), book.series_index.clone()))
            .collect(),
        // A book's series id names its series; an episode's names its show.
        store_ids: match (&book.series, &book.series_asin) {
            (Some(name), Some(id)) if !episode && !show => vec![resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: name.clone(),
                value: id.clone(),
            }],
            _ => Vec::new(),
        },
        // A flat episode row files its show's product id as the series id.
        parent_product_id: book
            .series_asin
            .clone()
            .filter(|show| episode && !show.trim().is_empty()),
    };
    resolve::Listing::from_draft(&draft)
}

/// Where the data model places one edition: the recording or text it is
/// an edition of, and that expression's work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditionPlacement {
    /// `expressions.id`: two editions with the same expression are the same
    /// recording (or text), sold under different products.
    pub(crate) expression_id: String,
    /// `works.id` of that expression.
    pub(crate) work_id: String,
    /// What the expression is; `None` for a kind a newer release wrote.
    pub(crate) kind: Option<resolve::ExpressionKind>,
}

/// A title someone asks about (a wish, a catalog card): what the resolver
/// needs to say which work it belongs to.
#[derive(Debug, Clone, Default)]
pub struct TitleQuery<'a> {
    /// Display title.
    pub title: &'a str,
    /// Comma-separated authors, when known.
    pub authors: Option<&'a str>,
    /// Audible ASIN, when known.
    pub asin: Option<&'a str>,
    /// ISBN, when known.
    pub isbn: Option<&'a str>,
    /// Series name, when known.
    pub series: Option<&'a str>,
    /// Position in the series, when known.
    pub series_index: Option<&'a str>,
}

/// Plugin key of the synthetic listing a [`TitleQuery`] is resolved as. It
/// names no plugin, so it never matches a stored listing.
const TITLE_QUERY_PLUGIN: &str = "bookclerk-query";

/// The listing the resolver sees for a [`TitleQuery`]: a narrated audio
/// book, with the query's identifiers, author credits and series. Language
/// and abridgement are left unknown, so the resolver only joins an existing
/// edition through a shared identifier and otherwise finds the work by its
/// identifiers or its title-and-author match key.
///
/// # Returns
///
/// `None` when the query cannot form a valid listing (a blank title, or a
/// field over the listing limits): no stored work can match it.
fn listing_from_query(query: &TitleQuery<'_>) -> Option<resolve::Listing> {
    let mut identifiers = Vec::new();
    if let Some(asin) = query.asin.map(str::trim).filter(|a| !a.is_empty()) {
        identifiers.push((resolve::IdentifierScheme::Asin, asin.to_string(), None));
    }
    if let Some(isbn) = query.isbn.map(str::trim).filter(|i| !i.is_empty()) {
        identifiers.push((resolve::IdentifierScheme::Isbn, isbn.to_string(), None));
    }
    let credits = query
        .authors
        .map(resolve::names::split_display_names)
        .unwrap_or_default()
        .into_iter()
        .map(|name| (name, resolve::CreditRole::Author, None))
        .collect();
    let product_id = query
        .asin
        .or(query.isbn)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("title:{}", query.title.trim().to_lowercase()));
    let draft = resolve::ListingDraft {
        // A person typed or picked it, so a work it makes waits for the
        // library's own word.
        reported_by: resolve::Reporter::Outside,
        plugin_key: TITLE_QUERY_PLUGIN.to_string(),
        marketplace: None,
        product_id,
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: None,
        abridgement: None,
        title: query.title.to_string(),
        subtitle: None,
        published_at: None,
        duration_minutes: None,
        categories: None,
        identifiers,
        credits,
        series: query
            .series
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| (s.to_string(), query.series_index.map(str::to_string)))
            .into_iter()
            .collect(),
        parent_product_id: None,
        store_ids: Vec::new(),
    };
    match resolve::Listing::from_draft(&draft) {
        Ok(listing) => Some(listing),
        Err(err) => {
            tracing::debug!(error = %err, "title query is not a valid listing; it matches no work");
            None
        }
    }
}

/// Namespace of the name-based (version 5) UUIDs that catalog work ids are.
const CATALOG_WORK_NAMESPACE: Uuid = Uuid::from_u128(0x2d7a_91c4_0b5e_5f38_a6e2_7c19_d40b_83f6);

/// The id of a catalog work (a work a wish made, with no edition): a
/// version 5 UUID over its kind and match key, so every wish for the same
/// new book, on any node, names the same work. A work with no match key
/// (no title words) gets the resolver's fresh id instead.
fn catalog_work_id(work: &resolve::WorkRow) -> String {
    if work.match_key.is_empty() {
        return work.id.clone();
    }
    let name = format!("work\0{}\0{}", work.kind.as_str(), work.match_key);
    Uuid::new_v5(&CATALOG_WORK_NAMESPACE, name.as_bytes()).to_string()
}

/// The ids a catalog work's rows are written under, in place of the fresh
/// ids the dry-run plan minted.
struct CatalogIds {
    /// `(planned, written)` work id.
    work: (String, String),
    /// `(planned, written)` expression id, when the plan made one.
    expression: Option<(String, String)>,
    /// `(planned, written)` edition id, when the plan made one.
    edition: Option<(String, String)>,
}

impl CatalogIds {
    /// The ids for `plan`'s new rows, with the work written as `work_id`.
    ///
    /// The expression's id is a version 5 UUID over the work id and the
    /// expression's kind, language, abridgement and credit key; the
    /// edition keeps the plan's id, which is already derived from the
    /// query's listing key ([`edition_id_for_listing`]).
    fn new(plan: &resolve::Plan, work_id: &str) -> Self {
        let planned_work = plan
            .new_work
            .as_ref()
            .map(|w| w.id.clone())
            .unwrap_or_default();
        let expression = plan.new_expression.as_ref().map(|x| {
            let name = format!(
                "expression\0{work_id}\0{}\0{}\0{}\0{}",
                x.kind.as_str(),
                x.language.as_deref().unwrap_or(""),
                x.abridgement.as_str(),
                x.credit_key
            );
            (
                x.id.clone(),
                Uuid::new_v5(&CATALOG_WORK_NAMESPACE, name.as_bytes()).to_string(),
            )
        });
        let edition = plan
            .new_edition
            .as_ref()
            .map(|e| (e.id.clone(), e.id.clone()));
        Self {
            work: (planned_work, work_id.to_string()),
            expression,
            edition,
        }
    }

    /// The written id of the planned row `planned` at `level`, or `None`
    /// when it is not one of the catalog rows.
    fn remap(&self, level: resolve::Level, planned: &str) -> Option<String> {
        let pair = match level {
            resolve::Level::Work => Some(&self.work),
            resolve::Level::Expression => self.expression.as_ref(),
            resolve::Level::Edition => self.edition.as_ref(),
        }?;
        (pair.0 == planned).then(|| pair.1.clone())
    }
}

/// The statements that write a catalog work's rows: the work and its
/// work-level identifiers, then its expression and edition when the plan
/// made them, then the edition's identifiers, each `INSERT OR IGNORE` (canonical SQL-v1) so a repeat or a
/// concurrent wish is a no-op. A strong identifier another edition already
/// carries is skipped by its unique key.
///
/// # Arguments
///
/// * `plan` - The dry-run plan for the wish's query.
/// * `work` - The plan's new work.
/// * `ids` - The ids the rows are written under.
/// * `now` - `created_at` / `updated_at` (RFC 3339).
fn catalog_statements(
    plan: &resolve::Plan,
    work: &resolve::WorkRow,
    ids: &CatalogIds,
    now: &str,
) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    use crate::store_support::batch::{exec, int, int_opt, text, text_opt};
    let vouched = || int(i64::from(work.vouched));
    // What the library's word takes off a doubtful work goes first, so the
    // rows below find it unowned.
    let mut statements: Vec<_> = plan
        .identifiers_taken
        .iter()
        .map(|key| match key.scheme.level() {
            resolve::Level::Edition | resolve::Level::Expression => exec(
                "DELETE FROM edition_identifiers WHERE strong_key = ? AND vouched = 0",
                vec![text_opt(key.strong_key().as_deref())],
            ),
            resolve::Level::Work => exec(
                "DELETE FROM work_identifiers WHERE scheme = ? AND value = ? AND vouched = 0",
                vec![text(key.scheme.as_str()), text(&key.value)],
            ),
        })
        .collect();
    statements.push(exec(
        "INSERT OR IGNORE INTO works (id, kind, title, match_key, vouched, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        vec![
            text(&ids.work.1),
            text(work.kind.as_str()),
            text(&work.title),
            text(&work.match_key),
            vouched(),
            text(now),
            text(now),
        ],
    ));
    for row in plan
        .work_identifiers
        .iter()
        .filter(|row| row.work_id == ids.work.0)
    {
        statements.push(exec(
            "INSERT OR IGNORE INTO work_identifiers (scheme, value, work_id, vouched, created_at) \
             VALUES (?, ?, ?, ?, ?)",
            vec![
                text(row.key.scheme.as_str()),
                text(&row.key.value),
                text(&ids.work.1),
                vouched(),
                text(now),
            ],
        ));
    }
    let (Some(x), Some((_, expression_id))) = (&plan.new_expression, &ids.expression) else {
        return statements;
    };
    statements.push(exec(
        "INSERT OR IGNORE INTO expressions \
         (id, work_id, kind, language, abridgement, credit_key, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        vec![
            text(expression_id),
            text(&ids.work.1),
            text(x.kind.as_str()),
            text_opt(x.language.as_deref()),
            text(x.abridgement.as_str()),
            text(&x.credit_key),
            text(now),
            text(now),
        ],
    ));
    let (Some(e), Some((_, edition_id))) = (&plan.new_edition, &ids.edition) else {
        return statements;
    };
    statements.push(exec(
        "INSERT OR IGNORE INTO editions \
         (id, expression_id, media_kind, title, subtitle, published_at, duration_minutes, \
          created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        vec![
            text(edition_id),
            text(expression_id),
            text(e.media_kind.as_str()),
            text(&e.title),
            text_opt(e.subtitle.as_deref()),
            text_opt(e.published_at.as_deref()),
            int_opt(e.duration_minutes),
            text(now),
            text(now),
        ],
    ));
    for row in plan
        .edition_identifiers
        .iter()
        .filter(|row| &row.edition_id == edition_id)
    {
        statements.push(exec(
            "INSERT OR IGNORE INTO edition_identifiers \
             (edition_id, scheme, value, marketplace, strength, strong_key, vouched, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                text(edition_id),
                text(row.key.scheme.as_str()),
                text(&row.key.value),
                text(&row.key.marketplace),
                text(row.key.strength().as_str()),
                text_opt(row.key.strong_key().as_deref()),
                vouched(),
                text(now),
            ],
        ));
    }
    statements
}

/// The work a dry-run plan reached, or `None` when it would make a new one.
fn planned_work_id(plan: &resolve::Plan, snapshot: &resolve::Snapshot) -> Option<String> {
    if plan.new_work.is_some() {
        return None;
    }
    if let Some(expression) = &plan.new_expression {
        return Some(expression.work_id.clone());
    }
    let expression_id = match &plan.new_edition {
        Some(edition) => edition.expression_id.clone(),
        None => snapshot
            .editions
            .iter()
            .find(|e| e.id == plan.listing.edition_id)?
            .expression_id
            .clone(),
    };
    snapshot
        .expressions
        .iter()
        .find(|e| e.id == expression_id)
        .map(|e| e.work_id.clone())
}

/// The holding a flat library row describes. A flat row says nothing about
/// access, so a stored holding keeps the access a scan recorded.
#[must_use]
pub fn holding_from_book(book: &NewBook) -> resolve::HoldingDraft {
    resolve::HoldingDraft {
        holder: resolve::Holder::Account(book.account_id.clone()),
        entitlement: resolve::Entitlement::Purchase,
        access: None,
        purchased_at: book.purchased_at.map(|t| t.to_rfc3339()),
    }
}

impl LibraryStore {
    /// Ids bound per `IN (...)` lookup by a reader that probes each
    /// statement against this backend's limits and narrows it until it
    /// fits ([`find_chunked`], [`find_chunked_paged`]).
    #[doc(hidden)]
    pub fn wide_lookup_chunk(&self) -> usize {
        wide_lookup_chunk(self.max_binds)
    }

    /// True when an edition with id `edition_id` is in the library.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    async fn edition_exists(&self, edition_id: &str) -> Result<bool> {
        use sea_orm::PaginatorTrait as _;
        let found = editions::Entity::find_by_id(edition_id.to_string())
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(found > 0)
    }

    /// The work in the library that `query` belongs to, when the library
    /// holds one.
    ///
    /// The query is resolved exactly as a scanned listing would be (shared
    /// identifiers first, then the work's identifiers, then the work-level
    /// title-and-author match), but nothing is written. A query that would
    /// make a new work, or whose work nothing in the library holds, is not
    /// owned: *Dune Messiah* is its own work beside *Dune*. A query that
    /// cannot form a valid listing (a blank title, or a field over the
    /// listing limits) matches no work, so it is not owned either.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read fails.
    pub async fn owned_work_for(&self, query: &TitleQuery<'_>) -> Result<Option<String>> {
        let Some(work_id) = self.work_for(query).await? else {
            return Ok(None);
        };
        if !self
            .held_works(std::slice::from_ref(&work_id))
            .await?
            .contains(&work_id)
        {
            return Ok(None);
        }
        Ok(Some(work_id))
    }

    /// The existing work `query` belongs to, held by a library title or
    /// not, when the resolver finds one; `None` when it would make a new
    /// work. Nothing is written. A wish stores this id when it is created,
    /// so the queue and the shelves compare works, not words.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read fails. A query that cannot form
    /// a valid listing (a blank title, or a field over the listing limits)
    /// names no work.
    pub async fn work_for(&self, query: &TitleQuery<'_>) -> Result<Option<String>> {
        let Some(listing) = listing_from_query(query) else {
            return Ok(None);
        };
        let (plan, snapshot) = self.dry_run(&listing).await?;
        Ok(planned_work_id(&plan, &snapshot))
    }

    /// The work of the stored edition `listing` would join, without
    /// writing anything: `Some` only when the resolver places it on an
    /// edition this library already has (through a shared identifier), so
    /// no new work, expression or edition, and no title match, is involved.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read fails.
    pub async fn existing_edition_work(
        &self,
        listing: &resolve::Listing,
    ) -> Result<Option<String>> {
        let (plan, snapshot) = self.dry_run(listing).await?;
        if plan.new_edition.is_some() || plan.new_expression.is_some() {
            return Ok(None);
        }
        Ok(planned_work_id(&plan, &snapshot))
    }

    /// Resolves `listing` against the stored rows without writing: the
    /// plan [`Self::record_listing`] would write, and the snapshot it read.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read fails.
    async fn dry_run(
        &self,
        listing: &resolve::Listing,
    ) -> Result<(resolve::Plan, resolve::Snapshot)> {
        let holder = resolve::Holder::Account(String::from("query"));
        let holding = resolve::HoldingDraft {
            holder: holder.clone(),
            entitlement: resolve::Entitlement::Purchase,
            access: None,
            purchased_at: None,
        };
        let snapshot = self.listing_snapshot(listing, &holder).await?;
        let plan = resolve::resolve(listing, &holding, &snapshot, &mut UuidIds::default());
        Ok((plan, snapshot))
    }

    /// The work a wish for `query` is for, made when the library has none.
    ///
    /// The query is resolved exactly as [`Self::work_for`] resolves it. When
    /// that names an existing work (held by a library title or not), that is
    /// the work. Otherwise a catalog work is written as one atomic batch:
    /// the work, an expression and an edition carrying the wish's ASIN and
    /// ISBN (a non-acquirable catalog edition, as the data model ADR keeps
    /// catalog results), then their credits and series. No store listing or
    /// holding is written, so the library does not hold it. A later wish
    /// with the same identifiers joins that edition, and a later scan of the
    /// book finds the work through the work matcher (same title, authors
    /// and kind), so wishes and the scanned title share the work.
    ///
    /// Every id is derived (the work's from its match key, the edition's
    /// from the query, the expression's from both) and every row is
    /// inserted with `INSERT OR IGNORE`, so two wishes for one new book made
    /// at once (on one node or two) name the same rows.
    ///
    /// # Arguments
    ///
    /// * `query` - The wished title, authors, identifiers and series.
    ///
    /// # Returns
    ///
    /// The work, and the existing edition the query's identifiers reached
    /// (`None` when they reached none).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the query cannot form a valid
    /// listing (a blank title, or a field over the listing limits), and
    /// [`LibraryError`] when a read or write fails.
    pub async fn work_for_wish(&self, query: &TitleQuery<'_>) -> Result<(String, Option<String>)> {
        let Some(listing) = listing_from_query(query) else {
            return Err(LibraryError::Invalid(String::from(
                "a wish needs a title within the listing limits",
            )));
        };
        self.catalog_work_for_listing(&listing).await
    }

    /// Writes the work identifiers `plan` attaches to the existing work
    /// `work_id`; an identifier another work already holds stays with it.
    /// On a work only outside word has, they are no better than the title
    /// that found them, so they are not vouched for either.
    ///
    /// # Arguments
    ///
    /// * `plan` - The resolver's plan for a listing that reached `work_id`.
    /// * `work_id` - The stored work.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    async fn attach_planned_work_identifiers(
        &self,
        plan: &resolve::Plan,
        work_id: &str,
    ) -> Result<()> {
        use crate::store_support::batch::{exec, text};
        let now = now_str();
        let statements: Vec<_> = plan
            .work_identifiers
            .iter()
            .filter(|row| row.work_id == work_id)
            .map(|row| {
                exec(
                    "INSERT OR IGNORE INTO work_identifiers \
                     (scheme, value, work_id, vouched, created_at) \
                     SELECT ?, ?, id, vouched, ? FROM works WHERE id = ?",
                    vec![
                        text(row.key.scheme.as_str()),
                        text(&row.key.value),
                        text(&now),
                        text(work_id),
                    ],
                )
            })
            .collect();
        if statements.is_empty() {
            return Ok(());
        }
        let operation_id = format!("work-identifiers-{}", Uuid::new_v4());
        self.execute_host_batch(crate::store_support::batch::request(
            &operation_id,
            statements,
        ))
        .await?;
        Ok(())
    }

    /// The work `listing` belongs to, made as a catalog work when the
    /// library has none: what [`Self::work_for_wish`] does for a wish's
    /// query, for any listing (a metadata provider's edition placed by the
    /// edition lookup, for one).
    ///
    /// No store listing or holding is written. A new work also carries the
    /// listing's work-level identifiers (an Open Library work id), so a
    /// later listing naming the same work id joins it.
    ///
    /// # Arguments
    ///
    /// * `listing` - The validated listing. Its plugin key and product id
    ///   only derive the catalog edition's id.
    ///
    /// # Returns
    ///
    /// The work, and the existing edition the listing's identifiers reached
    /// (`None` when they reached none).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write fails, or when the
    /// resolver reached no work.
    pub async fn catalog_work_for_listing(
        &self,
        listing: &resolve::Listing,
    ) -> Result<(String, Option<String>)> {
        let (plan, snapshot) = self.dry_run(listing).await?;
        let edition = plan
            .new_edition
            .is_none()
            .then(|| plan.listing.edition_id.clone());
        if let Some(work_id) = planned_work_id(&plan, &snapshot) {
            // An existing work the listing reached keeps the work-level
            // identifiers it lacked (an Open Library work id), so a later
            // listing naming them joins it by identifier.
            self.attach_planned_work_identifiers(&plan, &work_id)
                .await?;
            return Ok((work_id, edition));
        }
        let Some(planned) = &plan.new_work else {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "the resolver reached no work for wish {:?}",
                listing.title
            )));
        };
        let work_id = catalog_work_id(planned);
        let ids = CatalogIds::new(&plan, &work_id);
        let statements = catalog_statements(&plan, planned, &ids, &now_str());
        let operation_id = format!("catalog-work-{}", Uuid::new_v4());
        self.execute_host_batch(crate::store_support::batch::request(
            &operation_id,
            statements,
        ))
        .await?;
        let mut catalog_plan = plan.clone();
        catalog_plan.credits = plan
            .credits
            .iter()
            .filter_map(|c| {
                let mut c = c.clone();
                c.target_id = ids.remap(c.level, &c.target_id)?;
                Some(c)
            })
            .collect();
        catalog_plan.series = plan
            .series
            .iter()
            .filter(|s| s.work_id == planned.id)
            .cloned()
            .map(|mut s| {
                s.work_id.clone_from(&work_id);
                s
            })
            .collect();
        for batch in credit_batches(&catalog_plan, listing, &work_id, false) {
            self.run_write_credits(batch).await?;
        }
        let made = super::WishWork {
            work_id,
            edition_id: ids.edition.map(|(_, id)| id),
        };
        self.move_wishes(&Bereft::of(&plan, &snapshot), &made).await;
        Ok((made.work_id, made.edition_id))
    }

    /// Resolves `listing` into the library and records `holding` of it.
    ///
    /// # Arguments
    ///
    /// * `listing` - The validated listing a storefront reported.
    /// * `holding` - Who holds it, and how.
    ///
    /// # Returns
    ///
    /// The plan that was written (a no-op plan when nothing changed).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write fails, when the stored
    /// rows are inconsistent, or when other writers kept changing the rows
    /// for three attempts.
    pub async fn record_listing(
        &self,
        listing: &resolve::Listing,
        holding: &resolve::HoldingDraft,
    ) -> Result<resolve::Plan> {
        self.link_listing(listing, Some(holding)).await
    }

    /// Resolves a catalog `listing` (a title a store sells that nobody in
    /// the library holds) into the library: its work, expression, edition
    /// and `store_listings` row, with no holding.
    ///
    /// A later scan of the same product finds the same listing row and adds
    /// only its holding, so a catalog listing and a held one never diverge.
    ///
    /// # Returns
    ///
    /// The plan that was written (a no-op plan when nothing changed).
    ///
    /// # Errors
    ///
    /// As [`Self::record_listing`].
    pub async fn record_catalog_listing(
        &self,
        listing: &resolve::Listing,
    ) -> Result<resolve::Plan> {
        self.link_listing(listing, None).await
    }

    /// [`Self::record_listing`] and [`Self::record_catalog_listing`]: links
    /// `listing`, recording `holding` when one is given.
    ///
    /// # Errors
    ///
    /// As [`Self::try_link_listing`], plus [`LibraryError::Other`] when
    /// other writers kept changing the rows for every attempt.
    async fn link_listing(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
    ) -> Result<resolve::Plan> {
        self.try_link_listing(listing, holding)
            .await?
            .ok_or_else(|| {
                LibraryError::Other(anyhow::anyhow!(
                    "listing {} kept changing under concurrent writers",
                    listing.key.product_id
                ))
            })
    }

    /// Links `listing` like [`Self::link_listing`], but reports running out
    /// of attempts apart from failures.
    ///
    /// # Returns
    ///
    /// The plan that was written, or `None` when other writers changed the
    /// rows between the read and the write on every one of the
    /// `LINK_ATTEMPTS` attempts (nothing was written).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write fails or when the
    /// stored rows are inconsistent.
    pub(super) async fn try_link_listing(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
    ) -> Result<Option<resolve::Plan>> {
        self.try_link_listing_on(listing, holding, None).await
    }

    /// [`Self::try_link_listing`] for a listing of a page whose rows were
    /// read ahead.
    ///
    /// The first attempt plans from `page`'s rows when nothing the page
    /// wrote bears on the listing (see [`ListingPage`]); a listing
    /// something bears on, and every attempt after a write that answered
    /// `retry`, reads its own snapshot. What is written is recorded on
    /// `page`.
    ///
    /// # Returns
    ///
    /// As [`Self::try_link_listing`].
    ///
    /// # Errors
    ///
    /// As [`Self::try_link_listing`].
    pub(super) async fn try_link_listing_of_page(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
        page: &mut ListingPage,
    ) -> Result<Option<resolve::Plan>> {
        self.try_link_listing_on(listing, holding, Some(page)).await
    }

    /// [`Self::try_link_listing`], reading through `page` when one is
    /// given.
    async fn try_link_listing_on(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
        mut page: Option<&mut ListingPage>,
    ) -> Result<Option<resolve::Plan>> {
        for attempt in 0..LINK_ATTEMPTS {
            // The page's rows serve the first attempt only: a write that
            // answered `retry` saw rows the page did not.
            let paged = match page.as_deref().filter(|_| attempt == 0) {
                Some(page) => self.page_snapshot(listing, holding, page).await?,
                None => None,
            };
            let from_page = paged.is_some();
            let read = match paged {
                Some(read) => read,
                None => {
                    let holder = holder_of(holding);
                    self.listing_snapshot_and_row(listing, &holder).await?
                }
            };
            let known = page.as_deref().filter(|_| from_page);
            let step = self.plan_link_step(listing, holding, read, known).await?;
            let mut wrote = false;
            if let Some(params) = step.params.clone() {
                if self.run_link_listing(params).await? != atomic_status::OK {
                    continue;
                }
                wrote = true;
                self.move_wishes_of_link(&step.bereft, &step.plan).await;
            }
            if wrote && step.unannounced && page.is_none() {
                self.refresh_taste_rows_of_listings(std::slice::from_ref(&step.plan.listing.id))
                    .await?;
            }
            // Recorded before the credits are written: a credit write that
            // fails part-way has still changed rows.
            if wrote || !step.credits.is_empty() {
                if let Some(page) = page.as_deref_mut() {
                    page.note_written(listing, &step.snapshot, &step.plan);
                }
            }
            for batch in step.credits {
                self.run_write_credits(batch).await?;
            }
            return Ok(Some(step.plan));
        }
        Ok(None)
    }

    /// The snapshot of `listing` read from `page`'s rows, with its stored
    /// listing row, or `None` when the page cannot stand for a read of its
    /// own: something the page wrote bears on the listing, or rows another
    /// writer removed since the page was read leave the snapshot open.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read the page does not cover fails.
    async fn page_snapshot(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
        page: &ListingPage,
    ) -> Result<Option<(resolve::Snapshot, Option<store_listings::Model>)>> {
        if !page.keys_unwritten(listing) {
            return Ok(None);
        }
        let reads = SnapshotReader {
            store: self,
            pool: Some(page.pool()),
        };
        let holder = holder_of(holding);
        let read = self.listing_snapshot_from(reads, listing, &holder).await?;
        Ok((page.rows_unwritten(&read.0) && read.0.is_closed().is_none()).then_some(read))
    }

    /// Plans one attempt at linking `listing` from the snapshot `read`
    /// (with its stored listing row): the plan, the link batch it needs
    /// and the credit batches that follow it.
    ///
    /// # Arguments
    ///
    /// * `holding` - The holding to record, or `None` for a catalog
    ///   listing.
    /// * `read` - The snapshot and the stored listing row.
    /// * `page` - The page the snapshot was read from, which also knows
    ///   whether a derived edition id is taken; `None` for a snapshot read
    ///   on its own.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Other`] when the snapshot references a
    /// missing row, or the read error of the edition id check.
    async fn plan_link_step(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
        read: (resolve::Snapshot, Option<store_listings::Model>),
        page: Option<&ListingPage>,
    ) -> Result<LinkStep> {
        let (snapshot, stored_row) = read;
        let plan_for = |snapshot: &resolve::Snapshot, ids: &mut UuidIds| match holding {
            Some(holding) => resolve::resolve(listing, holding, snapshot, ids),
            None => resolve::resolve_catalog(listing, snapshot, ids),
        };
        if let Some(missing) = snapshot.is_closed() {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "library rows for listing {} reference a missing {missing}",
                listing.key.product_id
            )));
        }
        let mut plan = plan_for(&snapshot, &mut UuidIds::default());
        if let Some(edition) = &plan.new_edition {
            let known = page.and_then(|page| page.derived_edition_stored(&edition.id));
            let taken = match known {
                Some(taken) => taken,
                None => self.edition_exists(&edition.id).await?,
            };
            if taken {
                plan = plan_for(
                    &snapshot,
                    &mut UuidIds {
                        random_editions: true,
                    },
                );
            }
        }
        let refresh = stored_row
            .as_ref()
            .is_some_and(|row| listing_needs_refresh(row, listing, Utc::now()));
        // A taste reads a held listing's categories and its edition's
        // identifiers, and a write that only corrects or attaches them
        // announces no library event.
        let recategorised = stored_row.as_ref().is_some_and(|row| {
            writes_text(row, listing)
                && listing
                    .categories
                    .as_ref()
                    .is_some_and(|c| row.categories.as_ref() != Some(c))
        });
        // A plan that announces an event has its rows refreshed by the
        // event's consumer, and a page refreshes its listings' rows
        // together once it is resolved.
        let unannounced = plan.events.is_empty() && (recategorised || !plan.is_noop());
        let params = (!plan.is_noop() || !plan.conflicts.is_empty() || refresh).then(|| {
            let mut params = link_params(listing, &plan, &snapshot);
            // The row refresh follows the write; the mark has the
            // heartbeat refresh the row when that refresh fails.
            params.taste_mark = unannounced.then(super::taste_rows::mark_time);
            params
        });
        let work_id = plan
            .new_work
            .as_ref()
            .map(|w| w.id.clone())
            .or_else(|| planned_work_id(&plan, &snapshot))
            .unwrap_or_default();
        // A listing that newly reports store ids plans no bibliographic
        // change, so its ids are checked against the work's rows before
        // its identity counts as settled.
        let identify = params.is_some()
            || !plan.credits.is_empty()
            || !plan.series.is_empty()
            || (!work_id.is_empty() && self.store_ids_unreconciled(listing, &work_id).await?);
        let credits = announce_credits(
            credit_batches(&plan, listing, &work_id, identify),
            listing,
            &plan,
        );
        Ok(LinkStep {
            bereft: Bereft::of(&plan, &snapshot),
            snapshot,
            plan,
            params,
            unannounced,
            credits,
        })
    }

    /// Plans a listing of a page from the page's rows, leaving its writes
    /// to the caller's next [`Self::write_page_links`].
    ///
    /// `holding` is recorded with the listing; `None` plans a catalog
    /// listing. A held listing the library already stores as the store
    /// describes it gets a link with nothing to write, and costs no read of
    /// its own.
    ///
    /// The listing is recorded on `page` as written when it is planned, so
    /// a later listing that bears on it reads its own rows, and the caller
    /// writes the pending links before that read.
    ///
    /// # Returns
    ///
    /// `None` when the page cannot stand for a read of the listing's own
    /// ([`Self::page_snapshot`]): the caller writes its pending links,
    /// then links the listing through
    /// [`Self::try_link_listing_of_page`].
    ///
    /// # Errors
    ///
    /// As [`Self::plan_link_step`].
    pub(super) async fn plan_listing_of_page(
        &self,
        listing: &resolve::Listing,
        holding: Option<&resolve::HoldingDraft>,
        page: &mut ListingPage,
    ) -> Result<Option<PageLink>> {
        let Some(read) = self.page_snapshot(listing, holding, page).await? else {
            return Ok(None);
        };
        if let Some(plan) = holding.and_then(|holding| settled_plan(listing, holding, &read)) {
            return Ok(Some(PageLink {
                listing: listing.clone(),
                holding: holding.cloned(),
                plan,
                params: None,
                credits: Vec::new(),
                bereft: Bereft::default(),
            }));
        }
        let step = self
            .plan_link_step(listing, holding, read, Some(page))
            .await?;
        if step.params.is_some() || !step.credits.is_empty() {
            page.note_written(listing, &step.snapshot, &step.plan);
        }
        Ok(Some(PageLink {
            listing: listing.clone(),
            holding: holding.cloned(),
            plan: step.plan,
            params: step.params,
            credits: step.credits,
            bereft: step.bereft,
        }))
    }

    /// Writes the planned links of a page's listings
    /// ([`Self::plan_listing_of_page`]) in shared host batches
    /// sized from the database plugin's limits, then the credits of those
    /// whose link took.
    ///
    /// Each listing's statements keep their own guards and land in one
    /// batch; its outcome `SELECT` in the reply says whether the listing
    /// now sells the planned edition. A listing whose guards held it back
    /// (another writer changed its rows since the page was read) is linked
    /// again on its own, reading its own rows, as a `retry` answer of its
    /// own batch would be.
    ///
    /// # Returns
    ///
    /// One entry per link, in order: the plan that was written, or `None`
    /// when other writers kept changing the listing's rows.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a batch, a credit batch or a retried
    /// link fails; batches before it stay written.
    pub(super) async fn write_page_links(
        &self,
        links: Vec<PageLink>,
        page: &mut ListingPage,
    ) -> Result<Vec<Option<resolve::Plan>>> {
        let now = Utc::now().to_rfc3339();
        let mut cut = super::write_batches::CountedBatches::new(
            super::write_batches::WriteBatches::new(self.db_capabilities(), "listing link"),
        );
        let writing: Vec<usize> = (0..links.len())
            .filter(|&i| links[i].params.is_some())
            .collect();
        for &i in &writing {
            if let Some(params) = &links[i].params {
                let statements = crate::sql_plan::link_listing_statements(params, &now);
                let outcome = statements.len().saturating_sub(1);
                cut.push_group(statements, outcome)?;
            }
        }
        let mut linked = Vec::with_capacity(writing.len());
        for (statements, outcomes) in cut.finish() {
            let reply = self
                .execute_host_batch(crate::store_support::batch::request(
                    &format!("listing-links-{}", Uuid::new_v4()),
                    statements,
                ))
                .await?;
            for index in outcomes {
                let status = reply
                    .statements
                    .get(index)
                    .and_then(|s| s.rows.first())
                    .and_then(|row| row.values.first());
                linked.push(matches!(
                    status,
                    Some(bookclerk_plugin_abi::DbValue::Text(text)) if text == atomic_status::OK
                ));
            }
        }
        let mut took = vec![true; links.len()];
        for (&i, ok) in writing.iter().zip(linked) {
            took[i] = ok;
        }
        let mut credits =
            super::write_batches::WriteBatches::new(self.db_capabilities(), "listing credits");
        let mut out = Vec::with_capacity(links.len());
        let mut retried = Vec::new();
        for (link, took) in links.into_iter().zip(took) {
            if !took {
                retried.push(out.len());
                out.push(Some(link));
                continue;
            }
            self.move_wishes_of_link(&link.bereft, &link.plan).await;
            for batch in &link.credits {
                let statements = crate::sql_plan::write_credits_statements(batch, &now);
                if let Some(full) = credits.push_group(statements)? {
                    self.run_credit_statements(full).await?;
                }
            }
            out.push(Some(link));
        }
        if let Some(last) = credits.finish() {
            self.run_credit_statements(last).await?;
        }
        let mut plans: Vec<Option<resolve::Plan>> = out
            .iter()
            .map(|link| link.as_ref().map(|link| link.plan.clone()))
            .collect();
        for index in retried {
            if let Some(link) = out.get_mut(index).and_then(Option::take) {
                plans[index] = self
                    .try_link_listing_of_page(&link.listing, link.holding.as_ref(), page)
                    .await?;
            }
        }
        Ok(plans)
    }

    /// Moves the open wishes that named a doubtful title by an identifier
    /// the library's own listing just took to the book that listing is, so
    /// a wish is met by the store's copy of what it asked for even when the
    /// two spell the authors differently.
    ///
    /// A wish that cannot be moved is logged and stays where it is: the
    /// link it follows is written either way.
    async fn move_wishes(&self, bereft: &Bereft, to: &super::WishWork) {
        if let Err(err) = self.try_move_wishes(bereft, to).await {
            tracing::warn!(
                work_id = %to.work_id,
                error = %err,
                "could not move the wishes for a title to the library's own"
            );
        }
    }

    /// [`Self::move_wishes`] to the work and edition `plan` linked its
    /// listing to.
    async fn move_wishes_of_link(&self, bereft: &Bereft, plan: &resolve::Plan) {
        if bereft.works.is_empty() {
            return;
        }
        let edition_id = plan.listing.edition_id.clone();
        match self.work_of_edition(&edition_id).await {
            Ok(Some(work_id)) => {
                let to = super::WishWork {
                    work_id,
                    edition_id: Some(edition_id),
                };
                self.move_wishes(bereft, &to).await;
            }
            Ok(None) => {}
            Err(err) => tracing::warn!(
                edition_id,
                error = %err,
                "could not read the work wishes should move to"
            ),
        }
    }

    /// [`Self::move_wishes`], which logs what this returns.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write fails; wishes moved
    /// before it stay moved.
    async fn try_move_wishes(&self, bereft: &Bereft, to: &super::WishWork) -> Result<()> {
        let works: Vec<String> = bereft.works.iter().cloned().collect();
        let wishes = find_chunked_paged::<title_requests::Entity, _>(
            self,
            &works,
            &[title_requests::Column::Id],
            |part| {
                title_requests::Entity::find()
                    .filter(title_requests::Column::WorkId.is_in(part.iter().cloned()))
                    .filter(
                        title_requests::Column::Status
                            .eq(crate::models::RequestStatus::Open.as_str()),
                    )
            },
        )
        .await?;
        for wish in wishes {
            let to = match &wish.edition_id {
                // Another edition of the work kept its identifiers.
                Some(edition) if !bereft.editions.contains(edition) => continue,
                Some(_) => to.clone(),
                // Any recording was wished for, and still is.
                None => super::WishWork {
                    edition_id: None,
                    ..to.clone()
                },
            };
            self.repoint_read_wish(wish, &to).await?;
        }
        Ok(())
    }

    /// Sends one host batch of credit writes.
    async fn run_credit_statements(
        &self,
        statements: Vec<bookclerk_plugin_abi::TypedDbStatement>,
    ) -> Result<()> {
        self.execute_host_batch(crate::store_support::batch::request(
            &format!("listing-credits-{}", Uuid::new_v4()),
            statements,
        ))
        .await?;
        self.mark_entities_written();
        Ok(())
    }

    /// [`Self::record_listing_page_with_details`] with no store text, as
    /// the page tests drive it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn record_listing_page(
        &self,
        items: &[(resolve::Listing, resolve::HoldingDraft, WorkEnrichment)],
    ) {
        self.record_listing_page_with_details(items, &[]).await;
    }

    /// Resolves a page of listings, each with its holding and the fields
    /// its library title offers its work, logging a listing that fails
    /// rather than returning it (see [`LibraryStore::record_listing`]).
    ///
    /// The rows every listing's snapshot reads are read once for the page
    /// ([`ListingPage`]). A listing the library already holds as the store
    /// describes it is settled from those rows without another read. Every
    /// other listing is planned from them too, and the page's links and
    /// credits are written in shared batches under the usual guards
    /// ([`Self::write_page_links`]), so a page of new titles costs a
    /// handful of writes rather than several per title.
    ///
    /// A listing something earlier on the page bears on (a second edition
    /// of a new work, an episode of a new show) is resolved after those
    /// batches through [`Self::record_listing`], which reads its own
    /// snapshot. The result is the same as scanning it after the others,
    /// which a scan is free to do. When the shared batches fail, each of
    /// their listings is resolved on its own, so one title the database
    /// refuses does not cost the page.
    ///
    /// Each resolved listing's store text is filled from `details` (same
    /// order as `items`; a missing entry writes none). A settled listing
    /// whose stored text already says the same costs no write; the rest
    /// are written together once the page is resolved, as are the fields
    /// the titles offer their works, and a failed write is logged. The
    /// works whose listings gained a cover then have their page index rows
    /// refreshed: a list that read a row before its cover was written
    /// would otherwise count as current and stay coverless.
    ///
    /// # Returns
    ///
    /// How many of `items` were resolved.
    pub(crate) async fn record_listing_page_with_details(
        &self,
        items: &[(resolve::Listing, resolve::HoldingDraft, WorkEnrichment)],
        details: &[crate::ListingDetail],
    ) -> usize {
        let Some((_, first, _)) = items.first() else {
            return 0;
        };
        let listings: Vec<&resolve::Listing> = items.iter().map(|(l, _, _)| l).collect();
        let mut page = match ListingPage::load(self, &listings, &first.holder).await {
            Ok(page) => Some(page),
            Err(err) => {
                tracing::warn!(error = %err, "page of listings not read ahead; resolving each on its own");
                None
            }
        };
        let resolved = self.resolve_listing_page(items, page.as_mut()).await;
        let pool = page.as_ref().map(ListingPage::pool);
        let mut recorded = 0usize;
        let mut text_writes: Vec<(String, crate::ListingDetail, resolve::Reporter)> = Vec::new();
        let mut covered_editions: BTreeSet<String> = BTreeSet::new();
        let mut fills: Vec<(String, &WorkEnrichment, resolve::Reporter)> = Vec::new();
        for (index, ((listing, _, fill), resolved)) in items.iter().zip(resolved).enumerate() {
            let Some(ResolvedListing { plan, settled }) = resolved else {
                continue;
            };
            recorded = recorded.saturating_add(1);
            let edition_id = plan.listing.edition_id;
            if let Some(detail) = details.get(index) {
                // The text the listing stored before this page, if any.
                let stored = pool.and_then(|p| p.stored_listing(&listing.key));
                if detail.cover_url.is_some() && stored.is_none_or(|row| detail.changes_cover(row))
                {
                    covered_editions.insert(edition_id.clone());
                }
                if !settled
                    || stored.is_none_or(|row| writes_text(row, listing) && detail.changes(row))
                {
                    text_writes.push((plan.listing.id, detail.clone(), listing.reported_by));
                }
            }
            let filled = settled
                && pool
                    .and_then(|p| p.work_of_edition(&edition_id))
                    .is_some_and(|work| !fill.fills_from(listing.reported_by, work));
            if !filled && !fill.is_empty() {
                fills.push((edition_id, fill, listing.reported_by));
            }
        }
        if let Err(err) = self.fill_works_from_books(&fills).await {
            tracing::warn!(
                error = %err,
                "work text of a page of listings not written; the next scan retries"
            );
        }
        if text_writes.is_empty() {
            return recorded;
        }
        if let Err(err) = self.record_listing_details(&text_writes).await {
            tracing::warn!(
                error = %err,
                "store text of a page of listings not written; the next scan retries"
            );
        }
        let covered: Vec<String> = covered_editions.into_iter().collect();
        if let Err(err) = self.refresh_covered_works(&covered).await {
            tracing::warn!(
                error = %err,
                "library rows of newly covered titles not refreshed and no index rebuild queued"
            );
        }
        recorded
    }

    /// Resolves and links every listing of a page, in shared batches where
    /// `page` answers for it and on its own where it does not
    /// ([`Self::record_listing_page_with_details`]).
    ///
    /// # Returns
    ///
    /// One entry per item, in order; `None` for a listing that could not
    /// be resolved, which is logged.
    async fn resolve_listing_page(
        &self,
        items: &[(resolve::Listing, resolve::HoldingDraft, WorkEnrichment)],
        page: Option<&mut ListingPage>,
    ) -> Vec<Option<ResolvedListing>> {
        let mut resolved: Vec<Option<ResolvedListing>> = items.iter().map(|_| None).collect();
        // Items to resolve on their own, once the shared batches are in.
        let mut alone: BTreeSet<usize> = BTreeSet::new();
        if let Some(page) = page {
            let mut slots = Vec::new();
            let mut links = Vec::new();
            for (index, (listing, holding, _)) in items.iter().enumerate() {
                match self
                    .plan_listing_of_page(listing, Some(holding), page)
                    .await
                {
                    Ok(Some(link)) if link.writes_nothing() => {
                        resolved[index] = Some(ResolvedListing {
                            plan: link.plan,
                            settled: true,
                        });
                    }
                    Ok(Some(link)) => {
                        slots.push(index);
                        links.push(link);
                    }
                    Ok(None) | Err(_) => {
                        // A later listing this one bears on waits as well,
                        // so an episode is not placed before its show.
                        page.note_deferred(listing);
                        alone.insert(index);
                    }
                }
            }
            match self.write_page_links(links, page).await {
                Ok(plans) => {
                    for (index, plan) in slots.into_iter().zip(plans) {
                        match plan {
                            Some(plan) => {
                                resolved[index] = Some(ResolvedListing {
                                    plan,
                                    settled: false,
                                });
                            }
                            None => {
                                alone.insert(index);
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        titles = slots.len(),
                        "shared link batches of a page not written; resolving its titles one by one"
                    );
                    alone.extend(slots);
                }
            }
        } else {
            alone.extend(0..items.len());
        }
        for index in alone {
            let (listing, holding, _) = &items[index];
            match self.record_listing(listing, holding).await {
                Ok(plan) => {
                    resolved[index] = Some(ResolvedListing {
                        plan,
                        settled: false,
                    });
                }
                Err(err) => tracing::warn!(
                    product_id = %listing.key.product_id,
                    plugin_key = %listing.key.plugin_key,
                    error = %err,
                    "library title not resolved into the library model; the next scan retries"
                ),
            }
        }
        resolved
    }

    /// Runs one link batch and returns its status (`ok` or `retry`).
    ///
    /// A store with no database plugin attached runs it through the
    /// in-process backend, which checks the plan and its result budgets
    /// against the SQLite advertisement as the adapter would (#822).
    #[doc(hidden)]
    pub async fn run_link_listing(&self, params: ListingLinkParams) -> Result<String> {
        if let Some(atomic) = &self.atomic {
            return atomic.link_listing(params).await;
        }
        crate::in_process_atomic::InProcessSqliteAtomic::on(self.db.clone())
            .link_listing(params)
            .await
    }

    /// Runs one credit batch, through the in-process backend when no
    /// database plugin is attached (as [`Self::run_link_listing`] does).
    #[doc(hidden)]
    pub async fn run_write_credits(&self, params: CreditBatchParams) -> Result<()> {
        let names_any = !params.contributors.is_empty() || !params.series.is_empty();
        if let Some(atomic) = &self.atomic {
            atomic.write_credits(params).await?;
        } else {
            crate::in_process_atomic::InProcessSqliteAtomic::on(self.db.clone())
                .write_credits(params)
                .await?;
        }
        if names_any {
            self.mark_entities_written();
        }
        Ok(())
    }

    /// Tells [`Self::entities_written`] that people or series were written.
    fn mark_entities_written(&self) {
        self.entities_written
            .send_modify(|written| *written = written.wrapping_add(1));
    }

    /// Reads the stored rows that bear on `listing`, as the resolver's
    /// [`resolve::Snapshot`] contract describes.
    #[doc(hidden)]
    pub async fn listing_snapshot(
        &self,
        listing: &resolve::Listing,
        holder: &resolve::Holder,
    ) -> Result<resolve::Snapshot> {
        Ok(self.listing_snapshot_and_row(listing, holder).await?.0)
    }

    /// [`Self::listing_snapshot`], plus the stored listing row itself, whose
    /// store metadata (title, categories, `observed_at`) the resolver does
    /// not see.
    #[doc(hidden)]
    pub async fn listing_snapshot_and_row(
        &self,
        listing: &resolve::Listing,
        holder: &resolve::Holder,
    ) -> Result<(resolve::Snapshot, Option<store_listings::Model>)> {
        self.listing_snapshot_from(
            SnapshotReader {
                store: self,
                pool: None,
            },
            listing,
            holder,
        )
        .await
    }

    /// [`Self::listing_snapshot_and_row`] through `reads`, which answers
    /// from a page's [`ListingPool`] where it covers the ask.
    #[doc(hidden)]
    pub async fn listing_snapshot_from(
        &self,
        reads: SnapshotReader<'_>,
        listing: &resolve::Listing,
        holder: &resolve::Holder,
    ) -> Result<(resolve::Snapshot, Option<store_listings::Model>)> {
        let stored_row = reads.listing(&listing.key).await?;
        let stored = stored_row.clone().map(listing_row);
        let parent = match listing.parent_key() {
            Some(key) => reads.listing(&key).await?.map(listing_row),
            None => None,
        };

        let mut overrides = Vec::new();
        if let Some(row) = &stored {
            let pins = reads.pins(std::slice::from_ref(&row.id)).await?;
            overrides.extend(pins.into_iter().filter_map(|m| {
                m.target_id.map(|edition_id| resolve::Override::PinListing {
                    listing: listing.key.clone(),
                    edition_id,
                })
            }));
        }

        // Identifier rows sharing one of the listing's edition identifiers.
        let keys: Vec<_> = listing
            .edition_identifiers()
            .map(edition_identifier_key)
            .collect();
        let mut identifier_rows = BTreeSet::new();
        for m in reads.edition_identifiers_matching(&keys).await? {
            identifier_rows.insert(edition_identifier_row(m)?);
        }

        let mut edition_ids: BTreeSet<String> = BTreeSet::new();
        edition_ids.extend(stored.iter().map(|l| l.edition_id.clone()));
        edition_ids.extend(parent.iter().map(|l| l.edition_id.clone()));
        edition_ids.extend(overrides.iter().filter_map(|o| match o {
            resolve::Override::PinListing { edition_id, .. } => Some(edition_id.clone()),
            resolve::Override::IsolateWork { .. } => None,
        }));
        edition_ids.extend(identifier_rows.iter().map(|r| r.edition_id.clone()));

        let edition_list: Vec<String> = edition_ids.iter().cloned().collect();
        let mut editions_found = Vec::new();
        for m in reads.editions(&edition_list).await? {
            editions_found.push(edition_row(m)?);
        }
        for m in reads.edition_identifiers_of(&edition_list).await? {
            identifier_rows.insert(edition_identifier_row(m)?);
        }

        let mut work_identifier_rows = Vec::new();
        let work_keys: Vec<_> = listing
            .work_identifiers()
            .map(work_identifier_key)
            .collect();
        for m in reads.work_identifiers_matching(&work_keys).await? {
            work_identifier_rows.push(resolve::WorkIdentifierRow {
                key: resolve::IdentifierKey {
                    scheme: parse_stored(
                        "identifier scheme",
                        &m.scheme,
                        resolve::IdentifierScheme::parse,
                    )?,
                    value: m.value,
                    marketplace: String::new(),
                },
                work_id: m.work_id,
            });
        }

        let expression_ids: Vec<String> = editions_found
            .iter()
            .map(|e| e.expression_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut expressions_found = Vec::new();
        for m in reads.expressions(&expression_ids).await? {
            expressions_found.push(expression_row(m)?);
        }

        let mut work_ids: BTreeSet<String> = expressions_found
            .iter()
            .map(|x| x.work_id.clone())
            .collect();
        work_ids.extend(work_identifier_rows.iter().map(|r| r.work_id.clone()));
        let match_key = listing.work_match_key();
        if !match_key.is_empty() {
            work_ids.extend(
                reads
                    .works_matching(&match_key, listing.work_kind.as_str())
                    .await?,
            );
        }

        let work_list: Vec<String> = work_ids.iter().cloned().collect();
        let mut works_found = Vec::new();
        for m in reads.works(&work_list).await? {
            works_found.push(work_row(&m)?);
        }
        for m in reads.expressions_of_works(&work_list).await? {
            if !expressions_found.iter().any(|x| x.id == m.id) {
                expressions_found.push(expression_row(m)?);
            }
        }
        overrides.extend(reads.isolations(&work_list).await?.into_iter().map(|m| {
            resolve::Override::IsolateWork {
                work_id: m.subject_id,
            }
        }));

        let holding = match &stored {
            Some(row) => reads
                .holdings(std::slice::from_ref(&row.id), &holder.stored())
                .await?
                .into_iter()
                .next()
                .map(|m| -> Result<resolve::HoldingRow> {
                    Ok(resolve::HoldingRow {
                        holder: resolve::Holder::parse(&m.holder)
                            .ok_or_else(|| unknown("holder", &m.holder))?,
                        entitlement: parse_stored(
                            "entitlement",
                            &m.entitlement,
                            resolve::Entitlement::parse,
                        )?,
                        access: Some(parse_stored(
                            "access",
                            &m.access,
                            resolve::HoldingAccess::parse,
                        )?),
                        listing_id: m.listing_id,
                        purchased_at: m.purchased_at,
                    })
                })
                .transpose()?,
            None => None,
        };

        let all_expression_ids: Vec<String> = expressions_found
            .iter()
            .map(|x| x.id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut credited = BTreeSet::new();
        for (level, ids) in [
            (resolve::Level::Work, &work_list),
            (resolve::Level::Expression, &all_expression_ids),
            (resolve::Level::Edition, &edition_list),
        ] {
            // A target counts as credited once its first-billed credit is
            // stored: `credit_batches` writes it last, so a credit write
            // that stopped part-way leaves the target uncredited and the
            // next scan finishes it.
            credited.extend(
                reads
                    .first_credits(level, ids)
                    .await?
                    .into_iter()
                    .map(|id| (level, id)),
            );
        }
        let series_languages: Vec<(String, String)> = reads
            .series_languages(&work_list)
            .await?
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let works_with_episodes: Vec<String> = if listing.is_episode() {
            reads
                .works_with_episodes(&work_list)
                .await?
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };

        // Both readers can return rows in any order; sort the lists so a
        // snapshot does not depend on which one answered.
        editions_found.sort_by(|a, b| a.id.cmp(&b.id));
        expressions_found.sort_by(|a, b| a.id.cmp(&b.id));
        works_found.sort_by(|a, b| a.id.cmp(&b.id));
        work_identifier_rows.sort_by(|a, b| {
            (a.key.scheme.as_str(), &a.key.value).cmp(&(b.key.scheme.as_str(), &b.key.value))
        });

        let doubtful_identifiers = self
            .doubtful_identifiers(&works_found, &expressions_found)
            .await?;
        // The library's own rescan of a listing it vouches for needs no read.
        let (outside_editions, outside_expressions) = if listing.reported_by
            == resolve::Reporter::Library
            && !stored.as_ref().is_some_and(|row| row.vouched)
        {
            self.outside_only(&editions_found).await?
        } else {
            (Vec::new(), Vec::new())
        };
        let snapshot = resolve::Snapshot {
            doubtful_identifiers,
            outside_editions,
            outside_expressions,
            listing: stored,
            parent_listing: parent,
            edition_identifiers: identifier_rows.into_iter().collect(),
            work_identifiers: work_identifier_rows,
            editions: editions_found,
            expressions: expressions_found,
            works: works_found,
            overrides,
            holding,
            credited: credited.into_iter().collect(),
            series_languages,
            works_with_episodes,
        };
        Ok((snapshot, stored_row))
    }

    /// The editions among `found` that only outside word lists, and the
    /// expressions whose every edition is such an edition
    /// ([`resolve::Snapshot::outside_editions`]). Costs no read when `found`
    /// is empty.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn outside_only(
        &self,
        found: &[resolve::EditionRow],
    ) -> Result<(Vec<String>, Vec<String>)> {
        let expression_ids: Vec<String> = found
            .iter()
            .map(|e| e.expression_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if expression_ids.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let expression_of: BTreeMap<String, String> = find_chunked_paged::<editions::Entity, _>(
            self,
            &expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|e| (e.id, e.expression_id))
        .collect();
        let edition_ids: Vec<String> = expression_of.keys().cloned().collect();
        // Whether every listing seen so far of each edition is outside word.
        let mut told: BTreeMap<String, bool> = BTreeMap::new();
        for listing in find_chunked_paged::<store_listings::Entity, _>(
            self,
            &edition_ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            *told.entry(listing.edition_id).or_insert(true) &= listing.vouched == 0;
        }
        let is_told = |edition: &str| told.get(edition).copied().unwrap_or(false);
        let editions: Vec<String> = found
            .iter()
            .filter(|e| is_told(&e.id))
            .map(|e| e.id.clone())
            .collect();
        let known: BTreeSet<&String> = expression_of
            .iter()
            .filter(|(edition, _)| !is_told(edition))
            .map(|(_, expression)| expression)
            .collect();
        let expressions = expression_ids
            .iter()
            .filter(|id| !known.contains(id))
            .cloned()
            .collect();
        Ok((editions, expressions))
    }

    /// The identifiers outside word gave the works in `works` the library
    /// does not vouch for, and every edition of them
    /// ([`resolve::Snapshot::doubtful_identifiers`]). Costs no read when the
    /// library vouches for them all.
    ///
    /// # Arguments
    ///
    /// * `works` - The snapshot's works.
    /// * `expressions` - Every expression of those works.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read fails or a stored scheme is
    /// unknown.
    async fn doubtful_identifiers(
        &self,
        works: &[resolve::WorkRow],
        expressions: &[resolve::ExpressionRow],
    ) -> Result<Vec<(String, resolve::IdentifierKey)>> {
        let work_ids: Vec<String> = works
            .iter()
            .filter(|w| !w.vouched)
            .map(|w| w.id.clone())
            .collect();
        if work_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        // Outside word may have put any number of rows here, more than one
        // read returns.
        for m in find_chunked_paged::<work_identifiers::Entity, _>(
            self,
            &work_ids,
            &[
                work_identifiers::Column::Scheme,
                work_identifiers::Column::Value,
            ],
            |part| {
                work_identifiers::Entity::find()
                    .filter(work_identifiers::Column::WorkId.is_in(part.iter().cloned()))
                    .filter(work_identifiers::Column::Vouched.eq(0))
            },
        )
        .await?
        {
            let key = resolve::IdentifierKey {
                scheme: parse_stored(
                    "identifier scheme",
                    &m.scheme,
                    resolve::IdentifierScheme::parse,
                )?,
                value: m.value,
                marketplace: String::new(),
            };
            found.push((m.work_id, key));
        }
        let work_of_expression: BTreeMap<&str, &str> = expressions
            .iter()
            .filter(|x| work_ids.contains(&x.work_id))
            .map(|x| (x.id.as_str(), x.work_id.as_str()))
            .collect();
        let expression_ids: Vec<String> = work_of_expression
            .keys()
            .map(|id| (*id).to_string())
            .collect();
        let work_of_edition: BTreeMap<String, String> = find_chunked_paged::<editions::Entity, _>(
            self,
            &expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .filter_map(|e| {
            let work = work_of_expression.get(e.expression_id.as_str())?;
            Some((e.id, (*work).to_string()))
        })
        .collect();
        let edition_ids: Vec<String> = work_of_edition.keys().cloned().collect();
        for m in find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &edition_ids,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(edition_identifiers::Column::Vouched.eq(0))
            },
        )
        .await?
        {
            let row = edition_identifier_row(m)?;
            if let Some(work_id) = work_of_edition.get(&row.edition_id) {
                found.push((work_id.clone(), row.key));
            }
        }
        found.sort();
        // Many editions may carry one weak identifier. Each is named once,
        // so a confirmation never binds more than its listing carries.
        found.dedup();
        Ok(found)
    }

    /// Loads many works by id, with their work-level credits, narrators and
    /// series, in chunked bulk reads.
    ///
    /// # Arguments
    ///
    /// * `ids` - Work ids; unknown ids are left out of the result.
    ///
    /// # Returns
    ///
    /// The works found, keyed by id.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn works_by_ids(
        &self,
        ids: &[String],
    ) -> Result<std::collections::BTreeMap<String, WorkRecord>> {
        let rows = find_chunked(self, ids, |part| {
            works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let found = self.work_records(rows).await?;
        Ok(found.into_iter().map(|w| (w.id.clone(), w)).collect())
    }

    /// Loads a work by id, with its work-level credits and series.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn get_work(&self, id: &str) -> Result<Option<WorkRecord>> {
        let Some(work) = works::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(self.work_records(vec![work]).await?.pop())
    }

    /// Lists up to `limit` works with ids after `after_id`, in id order, with
    /// their work-level credits and series.
    ///
    /// A keyset page: pass the last id of one page as `after_id` of the
    /// next, and stop at a short page. Unlike [`Self::list_works`] it never
    /// reads the whole table at once.
    ///
    /// # Arguments
    ///
    /// * `after_id` - Exclusive lower bound on `works.id`; `None` starts at
    ///   the first work.
    /// * `limit` - Page size, clamped to 1..=500.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn list_works_page(
        &self,
        after_id: Option<&str>,
        limit: u64,
    ) -> Result<Vec<WorkRecord>> {
        let mut query = works::Entity::find();
        if let Some(after) = after_id {
            query = query.filter(works::Column::Id.gt(after));
        }
        let rows = super::keyset::read_keyset_limit(
            self,
            query,
            &[works::Column::Id],
            super::keyset::KeyOrder::Ascending,
            limit.clamp(1, 500),
        )
        .await?;
        self.work_records(rows).await
    }

    /// Lists every work by title, with its work-level credits and series.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn list_works(&self) -> Result<Vec<WorkRecord>> {
        let rows = crate::store::keyset::read_keyset(
            self,
            works::Entity::find(),
            &[works::Column::Title, works::Column::Id],
        )
        .await?;
        self.work_records(rows).await
    }

    /// `rows` as work records: their texts completed, then their credited
    /// names, narrators and series filled.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn work_records(&self, mut rows: Vec<works::Model>) -> Result<Vec<WorkRecord>> {
        self.complete_work_texts(&mut rows).await?;
        let mut works: Vec<WorkRecord> = rows.into_iter().map(map_work).collect();
        self.fill_work_names(&mut works).await?;
        Ok(works)
    }

    /// Fills each work's credited names, its expressions' narrators and
    /// its series names.
    async fn fill_work_names(&self, works: &mut [WorkRecord]) -> Result<()> {
        use crate::entities::{contributors, series};
        use std::collections::BTreeMap;
        if works.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = works.iter().map(|w| w.id.clone()).collect();
        // Every lookup but the names is one-to-many (several credits or
        // series per work, several expressions per work), so each is read
        // in pages that fit the backend's result cap. Ordering ends with
        // the primary key so pages neither skip nor repeat a row.
        let work_credits = find_chunked_paged(
            self,
            &ids,
            &[
                credits::Column::TargetId,
                credits::Column::Position,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.eq(resolve::Level::Work.as_str()))
                    .filter(credits::Column::Role.is_in([
                        resolve::CreditRole::Author.as_str(),
                        resolve::CreditRole::Host.as_str(),
                    ]))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        // A podcast's hosts are its authors; a book's host is not.
        let podcasts: BTreeSet<&str> = works
            .iter()
            .filter(|work| work.kind == resolve::WorkKind::Podcast.as_str())
            .map(|work| work.id.as_str())
            .collect();
        let work_credits: Vec<credits::Model> = work_credits
            .into_iter()
            .filter(|credit| {
                credit.role == resolve::CreditRole::Author.as_str()
                    || podcasts.contains(credit.target_id.as_str())
            })
            .collect();
        let entries = self.series_entries_of(&ids).await?;
        // Narrators are credited on expressions, not on the work.
        let expression_work: BTreeMap<String, String> =
            find_chunked_paged(self, &ids, &[expressions::Column::Id], |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id, x.work_id))
            .collect();
        let expression_ids: Vec<String> = expression_work.keys().cloned().collect();
        let narrator_credits = find_chunked_paged(
            self,
            &expression_ids,
            &[
                credits::Column::TargetId,
                credits::Column::Position,
                credits::Column::ContributorId,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.eq(resolve::Level::Expression.as_str()))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
                    .filter(credits::Column::Role.eq(resolve::CreditRole::Narrator.as_str()))
            },
        )
        .await?;
        let contributor_ids: Vec<String> = work_credits
            .iter()
            .chain(&narrator_credits)
            .map(|c| c.contributor_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let series_ids: Vec<String> = entries
            .iter()
            .map(|e| e.series_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut names: BTreeMap<String, String> = find_chunked(self, &contributor_ids, |part| {
            contributors::Entity::find()
                .filter(contributors::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect();
        names.extend(
            find_chunked(self, &series_ids, |part| {
                series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|s| (s.id, s.name)),
        );
        // Grouped by work once, in the order the rows were read, so a
        // library of many works is one pass over each list rather than one
        // pass per work.
        let mut credits_of: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for credit in &work_credits {
            if let Some(name) = names.get(&credit.contributor_id) {
                credits_of
                    .entry(credit.target_id.as_str())
                    .or_default()
                    .push(name.clone());
            }
        }
        let mut narrators_of: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for credit in &narrator_credits {
            let (Some(work_id), Some(name)) = (
                expression_work.get(&credit.target_id),
                names.get(&credit.contributor_id),
            ) else {
                continue;
            };
            let narrators = narrators_of.entry(work_id.as_str()).or_default();
            if !narrators.contains(name) {
                narrators.push(name.clone());
            }
        }
        let mut series_of: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for entry in &entries {
            if let Some(name) = names.get(&entry.series_id) {
                series_of
                    .entry(entry.work_id.as_str())
                    .or_default()
                    .push(name.clone());
            }
        }
        for work in works.iter_mut() {
            work.credits = credits_of
                .get(work.id.as_str())
                .cloned()
                .unwrap_or_default();
            work.narrators = narrators_of
                .get(work.id.as_str())
                .cloned()
                .unwrap_or_default();
            work.series = series_of.get(work.id.as_str()).cloned().unwrap_or_default();
        }
        Ok(())
    }

    /// The work holding `holding_id` (`holdings.id`) reaches through its
    /// listing's edition; `None` when the holding or its listing is gone.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn work_of_holding(&self, holding_id: &str) -> Result<Option<String>> {
        let Some(edition_id) = self.edition_of_holding(holding_id).await? else {
            return Ok(None);
        };
        Ok(self
            .works_of_editions(BTreeSet::from([edition_id.clone()]))
            .await?
            .remove(&edition_id))
    }

    /// Each edition's work, through its expression, read in chunks that
    /// fit the database's limits.
    ///
    /// # Returns
    ///
    /// Edition id to work id; an edition that no longer exists, or whose
    /// expression row is missing, is left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn works_of_editions(
        &self,
        edition_ids: BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        Ok(self
            .placements_of_editions(edition_ids)
            .await?
            .into_iter()
            .map(|(edition, placement)| (edition, placement.work_id))
            .collect())
    }

    /// Each edition's expression and work.
    ///
    /// An edition whose expression row is missing is left out, as it is
    /// from [`Self::works_of_editions`].
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub(crate) async fn placements_of_editions(
        &self,
        edition_ids: BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, EditionPlacement>> {
        use std::collections::BTreeMap;
        let edition_ids: Vec<String> = edition_ids.into_iter().collect();
        // Unique-key lookups through the row-capped helper, so each chunk
        // also fits the adapter's result-row limit.
        let mut expression_of = BTreeMap::new();
        for e in find_chunked::<editions::Entity, _>(self, &edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        {
            expression_of.insert(e.id, e.expression_id);
        }
        let expression_ids: Vec<String> = expression_of
            .values()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut work_of_expression = BTreeMap::new();
        for x in find_chunked::<expressions::Entity, _>(self, &expression_ids, |part| {
            expressions::Entity::find().filter(expressions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        {
            let kind = resolve::ExpressionKind::parse(&x.kind);
            work_of_expression.insert(x.id, (x.work_id, kind));
        }
        Ok(expression_of
            .into_iter()
            .filter_map(|(edition, expression_id)| {
                let (work_id, kind) = work_of_expression.get(&expression_id)?.clone();
                Some((
                    edition,
                    EditionPlacement {
                        expression_id,
                        work_id,
                        kind,
                    },
                ))
            })
            .collect())
    }

    /// Fills a work's enrichment fields; `None` keeps the stored value.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work.
    /// * `enrichment` - Description, subjects and cover found by enrichment.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the work is gone, or
    /// [`LibraryError::Orm`] when the write fails.
    pub async fn set_work_enrichment(
        &self,
        work_id: &str,
        enrichment: &WorkEnrichment,
    ) -> Result<()> {
        let found = self
            .update_work_texts(work_id, |existing| {
                Some(WorkTexts {
                    description: enrichment
                        .description
                        .clone()
                        .or_else(|| existing.description.clone()),
                    subjects: enrichment
                        .subjects
                        .clone()
                        .or_else(|| existing.subjects.clone()),
                    categories: enrichment
                        .categories
                        .clone()
                        .or_else(|| existing.categories.clone()),
                    cover_url: enrichment
                        .cover_url
                        .clone()
                        .or_else(|| existing.cover_url.clone()),
                })
            })
            .await?;
        if found {
            Ok(())
        } else {
            Err(LibraryError::not_found(EntityKind::Work, work_id))
        }
    }

    /// Fills the work an edition belongs to from a library title's
    /// metadata, only where the work has none yet; a work an enricher
    /// already described keeps its own values.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - An edition of the work.
    /// * `fill` - The title's description, subjects, categories and cover.
    /// * `reported_by` - Whose word they are. Outside word fills only a work
    ///   the library does not vouch for.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails.
    #[doc(hidden)]
    pub async fn fill_work_from_book(
        &self,
        edition_id: &str,
        fill: &WorkEnrichment,
        reported_by: resolve::Reporter,
    ) -> Result<()> {
        if fill.is_empty() {
            return Ok(());
        }
        let Some(work_id) = self
            .works_of_editions(BTreeSet::from([edition_id.to_string()]))
            .await?
            .remove(edition_id)
        else {
            return Ok(());
        };
        self.update_work_texts(&work_id, |work| fill.filled(reported_by, work))
            .await?;
        Ok(())
    }

    /// [`Self::fill_work_from_book`] for many titles at once: their works
    /// are read together and the changed ones written in shared batches.
    ///
    /// Of several titles of one work, the first that offers a field fills
    /// it, as filling them one after another would.
    ///
    /// # Arguments
    ///
    /// * `fills` - `(edition id, fields the title offers, whose word they
    ///   are)`; an edition no longer stored fills nothing, and outside word
    ///   fills only a work the library does not vouch for.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write fails; works written
    /// before the failure stay filled.
    pub(crate) async fn fill_works_from_books(
        &self,
        fills: &[(String, &WorkEnrichment, resolve::Reporter)],
    ) -> Result<()> {
        let editions: BTreeSet<String> = fills
            .iter()
            .filter(|(_, fill, _)| !fill.is_empty())
            .map(|(edition, _, _)| edition.clone())
            .collect();
        if editions.is_empty() {
            return Ok(());
        }
        let work_of = self.works_of_editions(editions).await?;
        // The library's own word first, so outside word fills only what that
        // leaves missing.
        for reporter in [resolve::Reporter::Library, resolve::Reporter::Outside] {
            let mut offers: std::collections::BTreeMap<String, WorkEnrichment> =
                std::collections::BTreeMap::new();
            for (edition, fill, _) in fills.iter().filter(|(_, _, by)| *by == reporter) {
                if let Some(work_id) = work_of.get(edition) {
                    offers.entry(work_id.clone()).or_default().add_missing(fill);
                }
            }
            if !offers.is_empty() {
                self.update_many_work_texts(&offers, |work, offer| offer.filled(reporter, work))
                    .await?;
            }
        }
        Ok(())
    }

    /// Attaches a work-level identifier enrichment found (an OpenLibrary
    /// work id).
    ///
    /// A value another work already holds says the two are one: `work_id`
    /// is joined into that work, unless something keeps them apart (no
    /// author in common, an Administrator's split, a podcast, or a person
    /// who has shelved, rated, reviewed or wished for both), and then the
    /// value stays where it is. A work the library vouches for is never
    /// joined with one only outside word has: it takes the value from it.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work the value is for; one joined away since it
    ///   was read stands for the work it was joined into.
    /// * `scheme` - The value's scheme; one that names an edition attaches
    ///   nothing.
    /// * `raw` - The value as the provider wrote it.
    ///
    /// # Returns
    ///
    /// The work that stands for `work_id` now: itself, or the work it was
    /// joined into. A caller that goes on writing to the work uses this id.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write.
    pub async fn add_work_identifier(
        &self,
        work_id: &str,
        scheme: resolve::IdentifierScheme,
        raw: &str,
    ) -> Result<String> {
        self.add_work_identifier_led_by(work_id, scheme, raw, resolve::Reporter::Library)
            .await
    }

    /// [`Self::add_work_identifier`] for a value that `led_by`'s word about
    /// the work led to: one that followed outside word is attached to, and
    /// joins, only a work the library does not vouch for by the time of the
    /// write.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write.
    pub async fn add_work_identifier_led_by(
        &self,
        work_id: &str,
        scheme: resolve::IdentifierScheme,
        raw: &str,
        led_by: resolve::Reporter,
    ) -> Result<String> {
        let outside = led_by == resolve::Reporter::Outside;
        let given = work_id.to_string();
        if scheme.level() != resolve::Level::Work {
            return Ok(given);
        }
        let Some(key) = resolve::IdentifierKey::new(scheme, raw, None, "") else {
            return Ok(given);
        };
        let mut owner = self.owner_of_work_identifier(&key).await?;
        if owner.as_ref().is_some_and(|row| row.work_id == work_id) {
            return Ok(given);
        }
        let Some(work_id) = self.current_work_id(work_id).await? else {
            return Ok(given);
        };
        // On a work only outside word has, the identifier followed that word,
        // so the batch below does not vouch for it either.
        let vouched = works::Entity::find_by_id(work_id.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map_or(1, |work| work.vouched);
        if outside && vouched != 0 {
            return Ok(work_id);
        }
        let taken = vouched != 0 && owner.as_ref().is_some_and(|row| row.vouched == 0);
        if owner.is_none() || taken {
            use crate::store_support::batch;
            let statements = vec![
                // The library's own work takes it from one only outside word
                // has, in the batch that claims it.
                batch::exec(
                    "DELETE FROM work_identifiers \
                     WHERE scheme = ? AND value = ? AND vouched = 0 AND work_id <> ? \
                       AND EXISTS (SELECT 1 FROM works WHERE id = ? AND vouched = 1)",
                    vec![
                        batch::text(key.scheme.as_str()),
                        batch::text(&key.value),
                        batch::text(&work_id),
                        batch::text(&work_id),
                    ],
                ),
                // The first work to claim an identifier keeps it, including
                // one a concurrent link batch claimed a moment ago.
                batch::exec(
                    "INSERT OR IGNORE INTO work_identifiers \
                     (scheme, value, work_id, vouched, created_at) \
                     SELECT ?, ?, id, vouched, ? FROM works \
                     WHERE id = ? AND (vouched = 0 OR ? = 0)",
                    vec![
                        batch::text(key.scheme.as_str()),
                        batch::text(&key.value),
                        batch::text(&now_str()),
                        batch::text(&work_id),
                        batch::int(i64::from(outside)),
                    ],
                ),
            ];
            let operation_id = format!("work-identifier-{}", Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            owner = self.owner_of_work_identifier(&key).await?;
        }
        match owner.map(|row| row.work_id) {
            Some(owner)
                if owner != work_id
                    && self
                        .join_works(
                            &owner,
                            &work_id,
                            super::work_join::JoinEvidence::Identifier(&key),
                            led_by,
                        )
                        .await? =>
            {
                Ok(owner)
            }
            _ => Ok(work_id),
        }
    }
}

/// Enrichment fields for [`LibraryStore::set_work_enrichment`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkEnrichment {
    /// Blurb / synopsis text.
    pub description: Option<String>,
    /// Subject tags (serialized).
    pub subjects: Option<String>,
    /// Category labels (serialized).
    pub categories: Option<String>,
    /// HTTPS cover URL.
    pub cover_url: Option<String>,
}

impl WorkEnrichment {
    /// The fields a scanned library title offers its work: its store
    /// categories (a scan reports no synopsis, subjects or cover).
    #[must_use]
    pub fn of_new_book(book: &crate::NewBook) -> Self {
        Self {
            categories: book.categories.clone(),
            ..Self::default()
        }
    }

    /// True when writing these fields would change `work`: one of them is
    /// set here and missing there.
    #[must_use]
    pub(crate) fn fills(&self, work: &works::Model) -> bool {
        let missing = |stored: &Option<String>, offered: &Option<String>| {
            stored.is_none() && offered.is_some()
        };
        missing(&work.description, &self.description)
            || missing(&work.subjects, &self.subjects)
            || missing(&work.categories, &self.categories)
            || missing(&work.cover_url, &self.cover_url)
    }

    /// [`Self::fills`], when these fields are `reported_by`'s word: outside
    /// word fills only a work the library does not vouch for.
    fn fills_from(&self, reported_by: resolve::Reporter, work: &works::Model) -> bool {
        (reported_by == resolve::Reporter::Library || work.vouched == 0) && self.fills(work)
    }

    /// The texts of `work` with its missing fields taken from these, or
    /// `None` when that changes nothing or `reported_by` may not
    /// ([`Self::fills_from`]).
    fn filled(&self, reported_by: resolve::Reporter, work: &works::Model) -> Option<WorkTexts> {
        let or = |stored: &Option<String>, offered: &Option<String>| {
            stored.clone().or_else(|| offered.clone())
        };
        self.fills_from(reported_by, work).then(|| WorkTexts {
            description: or(&work.description, &self.description),
            subjects: or(&work.subjects, &self.subjects),
            categories: or(&work.categories, &self.categories),
            cover_url: or(&work.cover_url, &self.cover_url),
        })
    }

    /// Takes from `other` each field that is not set here.
    fn add_missing(&mut self, other: &Self) {
        for (own, offered) in [
            (&mut self.description, &other.description),
            (&mut self.subjects, &other.subjects),
            (&mut self.categories, &other.categories),
            (&mut self.cover_url, &other.cover_url),
        ] {
            if own.is_none() {
                own.clone_from(offered);
            }
        }
    }

    /// True when no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.description.is_none()
            && self.subjects.is_none()
            && self.categories.is_none()
            && self.cover_url.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_ids_are_stable_and_prefixed() {
        assert_eq!(
            derived_id("ctb", "frank herbert"),
            derived_id("ctb", "frank herbert")
        );
        assert!(derived_id("ser", "dune").starts_with("ser_"));
        assert_ne!(derived_id("ctb", "a"), derived_id("ctb", "b"));
    }

    #[test]
    fn edition_ids_are_derived_from_the_listing_key() {
        let key = |plugin: &str, market: &str, product: &str| resolve::listing::ListingKey {
            plugin_key: plugin.into(),
            marketplace: market.into(),
            product_id: product.into(),
        };
        let id = edition_id_for_listing(&key("audible", "us", "B001"));
        assert_eq!(id, edition_id_for_listing(&key("audible", "us", "B001")));
        assert_eq!(Uuid::parse_str(&id).unwrap().get_version_num(), 5);
        for other in [
            key("audible", "uk", "B001"),
            key("libro", "us", "B001"),
            key("audible", "us", "B002"),
            // The separator keeps fields from running together.
            key("audibleu", "s", "B001"),
        ] {
            assert_ne!(id, edition_id_for_listing(&other), "{other:?}");
        }
    }

    #[test]
    fn a_call_number_is_eight_crockford_digits_of_the_edition_id() {
        assert_eq!(
            call_number("00000000-0000-4000-8000-000000000000").as_deref(),
            Some("00000000")
        );
        // 0xffffffffff is all ones: the last digit of the alphabet.
        assert_eq!(
            call_number("ffffffff-ff00-4000-8000-000000000000").as_deref(),
            Some("zzzzzzzz")
        );
        // 0x0123456789 in five-bit groups.
        assert_eq!(
            call_number("01234567-8900-4000-8000-000000000000").as_deref(),
            Some("04hmasw9")
        );
        let id = call_number(&Uuid::new_v4().to_string()).unwrap();
        assert_eq!(id.len(), 8);
        assert!(id.bytes().all(|b| CROCKFORD.contains(&b)), "{id}");
        assert_eq!(call_number("edition-12").as_deref(), Some("edition1"));
        assert_eq!(call_number("--"), None);
    }

    #[test]
    fn sort_names_put_the_last_word_first() {
        assert_eq!(sort_name("Frank Herbert"), "Herbert, Frank");
        assert_eq!(sort_name("Plato"), "Plato");
    }

    #[test]
    fn conflicts_store_sorted_json_ids() {
        let row = conflict_row(&resolve::Conflict::StrongIdentifiers {
            edition_ids: vec!["b".into(), "a".into(), "a".into()],
        });
        assert_eq!(row.kind, "strong_identifiers");
        assert_eq!(row.subject_ids, r#"["a","b"]"#);
    }
}
