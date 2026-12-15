//! Paged reads within a database plugin's advertised limits.
//!
//! Every read the host sends must fit the plugin's `maxBinds`,
//! `maxResultRows` and result-byte limits. These helpers size `IN (...)`
//! lists and pages from the store's capabilities, and halve a page the
//! plugin refuses for its bytes. The store and the control plane both use
//! them.

use sea_orm::{EntityTrait, QueryOrder, QuerySelect};

use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

/// Most ids per `IN (...)` list, whatever the adapter allows.
pub const MAX_IN_LIST: usize = 200;

/// Ids per `IN (...)` list on `store`'s database plugin: its advertised
/// bind limit less `fixed` binds the statement also carries, at least 1
/// and at most [`MAX_IN_LIST`].
pub fn in_chunk(store: &LibraryStore, fixed: usize) -> usize {
    usize::try_from(store.db_capabilities().max_binds)
        .unwrap_or(usize::MAX)
        .saturating_sub(fixed)
        .clamp(1, MAX_IN_LIST)
        .min(result_page(store))
}

/// Rows per read on `store`'s database plugin: its advertised
/// `maxResultRows` (at least 1; [`MAX_IN_LIST`] when it sets none).
pub fn result_page(store: &LibraryStore) -> usize {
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
pub async fn read_paged<E>(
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
pub async fn read_paged_by<E>(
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
pub fn is_result_bytes_limit(err: &LibraryError) -> bool {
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
pub fn is_too_wide_to_read(err: &LibraryError) -> bool {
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
pub async fn read_shrinking<T, F, Fut>(page: u64, cap: Option<u64>, mut fetch: F) -> Result<Vec<T>>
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
pub async fn read_shrinking_with_tail<T, F, Fut>(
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
