//! Canonical SQL shared by every writer of an edition's acquire state.
//!
//! An edition's `edition_acquisitions` row is written by the named atomic
//! operation `setAcquireStatus` (`sql_plan::named`), by a branch upload's
//! commit batch (`control_plane::uploads`) and by the companion PDF batch
//! ([`pdf_status_statements`]). Each takes the row's lock with
//! [`lock_edition_row`] before it decides anything, so on an engine whose
//! batches run at PostgreSQL `READ COMMITTED` every later statement of the
//! batch sees what the previous writer of the edition committed (#1305).
//! SQLite and D1 serialize writers, so there the lock changes nothing.

use bookclerk_plugin_abi::{DbType, DbValue};

use crate::models::AcquireStatus;

/// One statement's canonical SQL and its binds, in order.
pub(crate) type SqlParts = (String, Vec<DbValue>);

/// True while the writing holding still holds the edition (binds:
/// [`holds_binds`]): the holding exists and its listing sells the edition.
///
/// The holding a write names was read before the write; a revoke or
/// rescan in between deletes or replaces it, and such a write must change
/// nothing.
pub(crate) const HOLDS: &str = "EXISTS (SELECT 1 FROM holdings WHERE id = ? \
     AND listing_id IN (SELECT id FROM store_listings WHERE edition_id = ?))";

/// The binds of [`HOLDS`] for holding `holding_id` and edition
/// `edition_id`.
pub(crate) fn holds_binds(holding_id: &str, edition_id: &str) -> [DbValue; 2] {
    [text(holding_id), text(edition_id)]
}

/// Takes edition `edition_id`'s `edition_acquisitions` row lock with a
/// no-op update; the first statement of every acquire state batch.
///
/// Under PostgreSQL `READ COMMITTED` each later statement of the batch
/// takes its snapshot after the lock is granted, so it sees the commit of
/// the writer that held the lock, including a holding that writer created
/// and acquired through. Without it, a guarded update that waited on the
/// row re-checked its owner-liveness subquery against a snapshot from
/// before that holding existed, and replaced its acquired state. A row
/// that does not exist yet takes no lock; two batches that both create it
/// are serialized by the insert's conflict instead.
pub(crate) fn lock_edition_row(edition_id: &str) -> SqlParts {
    (
        "UPDATE edition_acquisitions SET updated_at = updated_at WHERE edition_id = ?".into(),
        vec![text(edition_id)],
    )
}

/// The ` AND …` condition of a release ([`crate::AcquireWriteGuard::ReleaseUnstored`]):
/// edition `edition_id` is acquired by holding `holding_id`, and no
/// destination other than `losing` holds a stored copy of it.
///
/// Read by each statement of the release batch after the edition row's
/// lock, so a copy an acquire stored before the release's batch started is
/// seen, and an acquire whose status write follows its copies (as the
/// acquire pipeline's does) wins over the release.
pub(crate) fn release_unstored_guard(
    holding_id: &str,
    edition_id: &str,
    losing: Option<&str>,
) -> SqlParts {
    let (losing_sql, losing_binds) = match losing {
        Some(losing) => (" AND destination != ?", vec![text(losing)]),
        None => ("", Vec::new()),
    };
    let mut binds = vec![text(edition_id), text(holding_id), text(edition_id)];
    binds.extend(losing_binds);
    (
        format!(
            " AND EXISTS (SELECT 1 FROM edition_acquisitions \
               WHERE edition_id = ? AND status = 'acquired' AND holding_id = ?) \
              AND NOT EXISTS (SELECT 1 FROM edition_copies \
               WHERE edition_id = ? AND state = 'stored'{losing_sql})"
        ),
        binds,
    )
}

/// The batch that records holding `holding_id`'s companion PDF state on
/// edition `edition_id`'s row, stamped `now`: the row lock, the row
/// (audio not acquired) when the edition has none, then the PDF columns.
///
/// Once the PDF is acquired, only the holding that acquired it changes it
/// while that holding exists; the audio columns are never touched. Every
/// statement runs only while the holding still holds the edition.
pub(crate) fn pdf_status_statements(
    edition_id: &str,
    holding_id: &str,
    status: AcquireStatus,
    pdf_storage_key: Option<&str>,
    now: &str,
) -> Vec<SqlParts> {
    let gated = |mut binds: Vec<DbValue>| {
        binds.extend(holds_binds(holding_id, edition_id));
        binds
    };
    vec![
        lock_edition_row(edition_id),
        (
            format!(
                "INSERT OR IGNORE INTO edition_acquisitions (\
                    edition_id, status, storage_key, error_message, holding_id, updated_at, \
                    pdf_status, pdf_storage_key, pdf_holding_id\
                 ) SELECT ?, 'not_acquired', NULL, NULL, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) AND {HOLDS}"
            ),
            gated(vec![
                text(edition_id),
                text(holding_id),
                text(now),
                text(status.as_str()),
                opt_text(pdf_storage_key),
                text(holding_id),
                text(edition_id),
            ]),
        ),
        (
            format!(
                "UPDATE edition_acquisitions SET pdf_status = ?, pdf_storage_key = ?, \
                    pdf_holding_id = ?, updated_at = ? \
                 WHERE edition_id = ? \
                   AND (pdf_status != 'acquired' OR pdf_holding_id IS NULL \
                        OR pdf_holding_id = ? \
                        OR NOT EXISTS (SELECT 1 FROM holdings \
                          WHERE id = edition_acquisitions.pdf_holding_id)) \
                   AND {HOLDS}"
            ),
            gated(vec![
                text(status.as_str()),
                opt_text(pdf_storage_key),
                text(holding_id),
                text(now),
                text(edition_id),
                text(holding_id),
            ]),
        ),
    ]
}

/// A text bind.
fn text(value: &str) -> DbValue {
    DbValue::Text(value.to_owned())
}

/// A text bind, or an untyped null when absent.
fn opt_text(value: Option<&str>) -> DbValue {
    value.map_or(DbValue::Null(DbType::Unspecified), text)
}
