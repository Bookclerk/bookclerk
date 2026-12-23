//! Canonical SQL shared by every writer of an edition's acquire state.
//!
//! An edition's `edition_acquisitions` row is written by the named atomic
//! operation `setAcquireStatus` (`sql_plan::named`), by a branch upload's
//! commit batch (`control_plane::uploads`), by an imported file's batch
//! (`control_plane::ingest::record_ingest_acquired`) and by the companion
//! PDF batch (`pdf_status_statements`). Each takes the row's lock with
//! [`lock_edition_row`] before it decides anything, so on an engine whose
//! batches run at PostgreSQL `READ COMMITTED` every later statement of the
//! batch sees what the previous writer of the edition committed (#1305).
//! SQLite serializes writers, so there the lock changes nothing.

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

/// True when the holding that wrote an `edition_acquisitions` row's audio
/// state no longer sells the row's edition (no binds; read inside a
/// statement over `edition_acquisitions`): it is gone, or its listing was
/// linked to another edition since (#1602).
///
/// Such a holding writes nothing about the edition any more ([`HOLDS`]), so
/// its acquired state protects nothing: any holding that still sells the
/// edition may take it over.
#[doc(hidden)]
pub const WRITER_GONE: &str = "NOT EXISTS (SELECT 1 FROM holdings \
     WHERE id = edition_acquisitions.holding_id AND listing_id IN \
       (SELECT id FROM store_listings WHERE edition_id = edition_acquisitions.edition_id))";

/// [`WRITER_GONE`] for the holding that wrote the companion PDF's state.
const PDF_WRITER_GONE: &str = "NOT EXISTS (SELECT 1 FROM holdings \
     WHERE id = edition_acquisitions.pdf_holding_id AND listing_id IN \
       (SELECT id FROM store_listings WHERE edition_id = edition_acquisitions.edition_id))";

/// True when an acquire replaced the copy an `edition_acquisitions` row
/// names (binds: [`replaced_binds`]; read inside a statement over that
/// table): a destination stores the edition under the new key, and none
/// stores it under the row's key any more (#1644).
///
/// Copies are recorded before the acquired state that names them, so a
/// forced acquire that wrote the title anew moves the row to its key,
/// whichever holding first acquired it. A write that replaced nothing, such
/// as another account's acquire of a copy only one destination took, finds
/// the row's key still stored and leaves it.
pub(crate) const REPLACED: &str = "(EXISTS (SELECT 1 FROM edition_copies \
     WHERE edition_id = ? AND state = 'stored' AND storage_key = ?) \
     AND NOT EXISTS (SELECT 1 FROM edition_copies \
       WHERE edition_id = edition_acquisitions.edition_id AND state = 'stored' \
         AND storage_key = edition_acquisitions.storage_key))";

/// The binds of [`REPLACED`] for edition `edition_id` stored at
/// `storage_key`.
pub(crate) fn replaced_binds(edition_id: &str, storage_key: &str) -> [DbValue; 2] {
    [text(edition_id), text(storage_key)]
}

/// Clears the state of an acquire that never finished (`queued`,
/// `downloading` or `error`) from edition `edition_id` once the holding
/// that wrote it no longer sells the edition; part of the batch that links
/// a listing away from it, after the listing moved.
///
/// The acquire's later writes are refused (it is bound to this edition),
/// so nothing else would take the state off. An acquired edition keeps its
/// state: its files are stored.
#[doc(hidden)]
pub fn clear_unfinished_state(edition_id: &str, now: &str) -> SqlParts {
    (
        format!(
            "UPDATE edition_acquisitions SET status = 'not_acquired', error_message = NULL, \
                updated_at = ? \
             WHERE edition_id = ? AND status IN ('queued', 'downloading', 'error') \
               AND {WRITER_GONE}"
        ),
        vec![text(now), text(edition_id)],
    )
}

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
#[doc(hidden)]
pub fn lock_edition_row(edition_id: &str) -> SqlParts {
    (
        "UPDATE edition_acquisitions SET updated_at = updated_at WHERE edition_id = ?".into(),
        vec![text(edition_id)],
    )
}

/// The dedup key of a `book_acquired` whose spec carries the key prefix
/// (binds: [`announced_key_binds`]): the prefix followed by edition
/// `edition_id`'s announce round (`edition_acquisitions.announce_round`).
///
/// Read after the edition row's lock, so it names the round the last
/// writer of the edition committed. A write that repeats an acquire the
/// title already announced in this round finds its key taken and inserts
/// no event; each other acquire event (queued, started, failed, reset)
/// starts a new round ([`advance_announce_round`]), so the next acquire publishes again. The
/// order is the order the batches took the lock in, never a timestamp
/// chosen before it (#1407).
#[doc(hidden)]
pub const ANNOUNCED_KEY: &str = "(? || COALESCE((SELECT announce_round \
     FROM edition_acquisitions WHERE edition_id = ?), ''))";

/// The binds of [`ANNOUNCED_KEY`] for key prefix `prefix` and edition
/// `edition_id`.
#[doc(hidden)]
pub fn announced_key_binds(prefix: &str, edition_id: &str) -> [DbValue; 2] {
    [text(prefix), text(edition_id)]
}

/// Starts edition `edition_id`'s next announce round when the
/// acquire event `event_id`, any but `book_acquired`, was inserted by this batch:
/// the round becomes that event's id. Runs after the event's insert, in the
/// same batch and after the row's lock.
///
/// [`INSERTED_HERE`] tells this batch's insert from an older row with the
/// same id (an event resubmitted under another operation).
#[doc(hidden)]
pub fn advance_announce_round(edition_id: &str, event_id: &str, now: &str) -> SqlParts {
    let mut binds = vec![text(event_id), text(edition_id)];
    binds.extend(inserted_here_binds(event_id, now));
    (
        format!(
            "UPDATE edition_acquisitions SET announce_round = ? \
             WHERE edition_id = ? AND {INSERTED_HERE}"
        ),
        binds,
    )
}

/// True when this batch inserted event `id` (binds:
/// [`inserted_here_binds`]): the row exists with the batch's own
/// `created_at` stamp, so an older event that happens to share the id
/// (resubmitted under another operation) does not count.
pub(crate) const INSERTED_HERE: &str =
    "EXISTS (SELECT 1 FROM domain_events WHERE id = ? AND created_at = ?)";

/// The binds of [`INSERTED_HERE`] for event `event_id` inserted at `now`.
pub(crate) fn inserted_here_binds(event_id: &str, now: &str) -> [DbValue; 2] {
    [text(event_id), text(now)]
}

/// The ` AND …` condition of a release ([`crate::AcquireWriteGuard::ReleaseUnstored`]):
/// edition `edition_id` is acquired by holding `holding_id` (or by one that
/// no longer sells it, [`WRITER_GONE`]), and no destination holds a stored
/// copy of it other than the `losing` copy as it was read.
///
/// Read by each statement of the release batch after the edition row's
/// lock, so a copy an acquire stored before the release's batch started is
/// seen, and an acquire whose status write follows its copies (as the
/// acquire pipeline's does) wins over the release. The losing copy is set
/// aside only at the version that was read (its `write_id`, which every
/// copy write replaces): a copy at that destination stored again since
/// counts as stored, even within the same second.
pub(crate) fn release_unstored_guard(
    holding_id: &str,
    edition_id: &str,
    losing: Option<&crate::LosingCopy>,
) -> SqlParts {
    let (losing_sql, losing_binds) = match losing {
        Some(losing) => (
            " AND NOT (destination = ? AND write_id = ?)",
            vec![text(&losing.destination), text(&losing.write_id)],
        ),
        None => ("", Vec::new()),
    };
    let mut binds = vec![text(edition_id), text(holding_id), text(edition_id)];
    binds.extend(losing_binds);
    (
        format!(
            " AND EXISTS (SELECT 1 FROM edition_acquisitions \
               WHERE edition_id = ? AND status = 'acquired' \
                 AND (holding_id = ? OR {WRITER_GONE})) \
              AND NOT EXISTS (SELECT 1 FROM edition_copies \
               WHERE edition_id = ? AND state = 'stored'{losing_sql})"
        ),
        binds,
    )
}

/// The batch that releases acquired edition `edition_id` when no holding
/// sells it any more to write the release through: the row lock, then the
/// row turned not acquired under [`release_unstored_guard`]'s condition.
///
/// It publishes no event, since no title is left for one to name.
#[doc(hidden)]
pub fn release_unheld_statements(
    edition_id: &str,
    losing: Option<&crate::LosingCopy>,
    now: &str,
) -> Vec<SqlParts> {
    // No holding has the empty id, so only a writer that is gone matches.
    let (guard, guard_binds) = release_unstored_guard("", edition_id, losing);
    let mut binds = vec![text(now), text(edition_id)];
    binds.extend(guard_binds);
    vec![
        lock_edition_row(edition_id),
        (
            format!(
                "UPDATE edition_acquisitions SET status = 'not_acquired', storage_key = NULL, \
                    error_message = NULL, updated_at = ? WHERE edition_id = ?{guard}"
            ),
            binds,
        ),
    ]
}

/// The batch that records holding `holding_id`'s companion PDF state on
/// edition `edition_id`'s row, stamped `now`: the row lock, the row
/// (audio not acquired) when the edition has none, then the PDF columns.
///
/// Once the PDF is acquired, only the holding that acquired it changes it
/// while that holding still sells the edition; the audio columns are never
/// touched. Every statement runs only while the holding still holds the
/// edition.
#[doc(hidden)]
pub fn pdf_status_statements(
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
                        OR {PDF_WRITER_GONE}) \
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
