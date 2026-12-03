//! `intake_items`: what the host knows about each item in a drop folder
//! (`docs/server/drop-folders.md`).
//!
//! The intake runner lists a drop folder, groups the listing into items
//! with `bookclerk_intake::ItemGrouper`, and compares each with its stored
//! record through `bookclerk_intake::step`. This module loads those records
//! and writes the result: a new or changed item, an item handed to an
//! ingest batch, a finished ingest, an item whose files are being moved or
//! deleted (`cleanup`, recorded before the first file moves, so a stop
//! between two files leaves a plan the runner resumes), or an item that is
//! gone.
//!
//! Rows are keyed by the SHA-256 of the item's key, so a long file name
//! never makes a long primary key. Every write goes through the canonical
//! SQL-v1 contract in batches sized to the database plugin.

use std::collections::BTreeMap;

use bookclerk_intake::{ItemSignature, TrackedItem, TrackedState};
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::batch::{exec, int, rows_affected, text, text_opt};
use crate::entities::intake_items;
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

/// Most rows one read page asks for when the plugin sets no smaller cap.
const ITEM_PAGE: u64 = 500;

/// Longest stored failure reason, in bytes; longer text is cut at a
/// character boundary.
pub const MAX_INTAKE_ERROR_BYTES: usize = 512;

/// One item's stored record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntakeItemRecord {
    /// The item's path relative to the folder root.
    pub item_key: String,
    /// State, signature and quiet time.
    pub tracked: TrackedItem,
    /// The other unchanged membership if a provider lost the response to a removal.
    /// Only failed cleanup records carry a second signature.
    pub alternate_signature: Option<ItemSignature>,
    /// The ingest batch the item was handed to, once queued.
    pub batch_id: Option<String>,
    /// Why the last ingest, or the last cleanup attempt, failed.
    pub error: Option<String>,
    /// The cleanup plan of a [`TrackedState::Cleanup`] record.
    pub cleanup: Option<CleanupPlan>,
}

/// How an item's ingest ended, kept while its files are moved or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CleanupOutcome {
    /// The books were added.
    Added,
    /// Nothing was added, for this reason (bounded like `error`).
    Failed {
        /// Why the ingest failed.
        reason: String,
    },
}

/// What happens to an ingested item's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CleanupAction {
    /// Moved under this folder, relative to the drop folder
    /// (`_imported/<day>` or `_failed`).
    Move {
        /// The target folder.
        target: String,
    },
    /// Deleted.
    Delete,
}

/// A cleanup in progress: how the ingest ended, what happens to the files,
/// and when to try again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupPlan {
    /// How the ingest ended.
    pub outcome: CleanupOutcome,
    /// Where the files go.
    pub action: CleanupAction,
    /// True once the failure note was written beside an item moved to
    /// `_failed/`.
    pub note_written: bool,
    /// Attempts that stopped with files left.
    pub attempts: u32,
    /// Unix milliseconds before which no new attempt starts; zero for now.
    pub next_attempt_ms: u64,
}

impl CleanupPlan {
    /// A plan nobody has tried yet.
    #[must_use]
    pub fn new(outcome: CleanupOutcome, action: CleanupAction) -> Self {
        Self {
            outcome: match outcome {
                CleanupOutcome::Failed { reason } => CleanupOutcome::Failed {
                    reason: bounded(&reason),
                },
                CleanupOutcome::Added => CleanupOutcome::Added,
            },
            action,
            note_written: false,
            attempts: 0,
            next_attempt_ms: 0,
        }
    }

    /// This plan after an attempt at `now_ms` that left files: the next
    /// attempt waits a minute, doubling each time, at most
    /// [`MAX_CLEANUP_BACKOFF_MS`].
    #[must_use]
    pub fn after_attempt(&self, now_ms: u64) -> Self {
        let attempts = self.attempts.saturating_add(1);
        let backoff = CLEANUP_BACKOFF_MS
            .saturating_mul(1u64 << attempts.saturating_sub(1).min(16))
            .min(MAX_CLEANUP_BACKOFF_MS);
        Self {
            attempts,
            next_attempt_ms: now_ms.saturating_add(backoff),
            ..self.clone()
        }
    }
}

/// Wait before the first retry of a cleanup, in milliseconds.
pub const CLEANUP_BACKOFF_MS: u64 = 60 * 1_000;

/// Longest wait between two cleanup attempts, in milliseconds.
pub const MAX_CLEANUP_BACKOFF_MS: u64 = 6 * 60 * 60 * 1_000;

/// One change to a drop folder's records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntakeWrite {
    /// Store a new or changed record; clears its batch and error.
    Store {
        /// The item's key.
        item_key: String,
        /// The record to store.
        tracked: TrackedItem,
    },
    /// The item settled and was handed to `batch_id`: store it `queued`.
    Queue {
        /// The item's key.
        item_key: String,
        /// The signature that settled.
        signature: ItemSignature,
        /// The ingest batch it went to.
        batch_id: String,
    },
    /// The item is gone from the folder: delete its record.
    Forget {
        /// The item's key.
        item_key: String,
    },
}

/// How an ingest batch ended for one item, or how its cleanup went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntakeFinish {
    /// Ingested and left in place (`after_ingest = leave`), or the files
    /// changed meanwhile and were left.
    Done,
    /// The ingest failed for this reason, and the files stay in place.
    Failed(String),
    /// The ingest ended and the item's files are to be moved or deleted:
    /// the queued record turns `cleanup` with this plan, before any file is
    /// touched, so a stop between two files is resumed.
    BeginCleanup(CleanupPlan),
    /// The cleanup is about to move or delete one more file: the record
    /// takes the signature of the files left now and, as its alternate, of
    /// the files left once that file is gone, so a stop before the result
    /// is stored still recognizes what is left and resumes it.
    CleanupProgress {
        /// The signature of the files left before this step.
        remaining: ItemSignature,
        /// The signature of the files left after this step.
        next: ItemSignature,
    },
    /// A cleanup attempt stopped with files left: the record keeps the
    /// plan (attempts and next attempt updated) under the signature of the
    /// files left, so they are not ingested again on their own and the
    /// runner retries them; files that change are a new version.
    CleanupPending {
        /// The plan after this attempt.
        plan: CleanupPlan,
        /// Why the attempt stopped.
        reason: String,
        /// The signature of the files left.
        remaining: ItemSignature,
        /// The other possible remainder when the provider may have removed
        /// one more file before its answer was lost.
        alternate: Option<ItemSignature>,
    },
    /// Every file is moved or deleted. An added item's record is dropped;
    /// a failed one is kept `failed` with this reason until the folder no
    /// longer lists it.
    CleanupFinished {
        /// The ingest's failure, `None` when the books were added.
        failure: Option<String>,
    },
    /// The batch never became one the job runs (it was not written, or
    /// was not queued and has been cancelled): the item settles again from
    /// this time, unix milliseconds, and is handed off anew.
    Retry {
        /// When the new quiet period starts, unix milliseconds.
        quiet_since_ms: u64,
    },
}

/// The lowercase hex SHA-256 of an item key: its row's key.
#[must_use]
pub fn intake_item_hash(item_key: &str) -> String {
    hex::encode(Sha256::digest(item_key.as_bytes()))
}

/// Every stored record of the drop folder `instance_id`, by item key.
/// Read in keyset pages no larger than the plugin's `maxResultRows`.
///
/// # Errors
///
/// Returns an error when a read fails or a row holds a state or signature
/// this version does not know.
pub async fn load_intake_items(
    store: &LibraryStore,
    instance_id: &str,
) -> Result<BTreeMap<String, IntakeItemRecord>> {
    let mut page = match store.db_capabilities().max_result_rows {
        0 => ITEM_PAGE,
        rows => u64::from(rows).clamp(1, ITEM_PAGE),
    };
    let mut out = BTreeMap::new();
    let mut after: Option<String> = None;
    loop {
        let mut query = intake_items::Entity::find()
            .filter(intake_items::Column::PluginInstanceId.eq(instance_id))
            .order_by_asc(intake_items::Column::ItemHash);
        if let Some(after) = &after {
            query = query.filter(intake_items::Column::ItemHash.gt(after.as_str()));
        }
        // Keys run to 1 KiB, so a plugin with a small `maxResultBytes` can
        // refuse a page for its bytes: read it again with half the rows.
        let rows = match query.limit(page).all(store.db()).await {
            Ok(rows) => rows,
            Err(err) => {
                let err = LibraryError::Orm(err);
                if page > 1 && super::catalog_lookup::is_result_bytes_limit(&err) {
                    page /= 2;
                    continue;
                }
                return Err(err);
            }
        };
        let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
        after = rows.last().map(|row| row.item_hash.clone());
        for row in rows {
            let record = record_from_row(row)?;
            out.insert(record.item_key.clone(), record);
        }
        if !full {
            return Ok(out);
        }
    }
}

/// Applies `writes` to the drop folder `instance_id`'s records.
///
/// Each write is its own pair of statements, and the pairs are committed in
/// batches sized to the database plugin; a crash between batches leaves
/// earlier writes in place, which the next listing reconciles.
///
/// # Errors
///
/// Returns an error when a batch fails.
pub async fn apply_intake_writes(
    store: &LibraryStore,
    instance_id: &str,
    writes: &[IntakeWrite],
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let mut statements = Vec::with_capacity(writes.len() * 2);
    for write in writes {
        match write {
            IntakeWrite::Store { item_key, tracked } => {
                statements.extend(upsert(
                    instance_id,
                    item_key,
                    tracked.state,
                    tracked.signature,
                    tracked.quiet_since_ms,
                    None,
                    &now,
                ));
            }
            IntakeWrite::Queue {
                item_key,
                signature,
                batch_id,
            } => {
                statements.push(exec(
                    "UPDATE intake_items
                        SET state = 'queued', batch_id = ?, error = NULL, updated_at = ?
                      WHERE plugin_instance_id = ? AND item_hash = ? AND signature = ?",
                    vec![
                        text(batch_id),
                        text(&now),
                        text(instance_id),
                        text(&intake_item_hash(item_key)),
                        text(&signature.to_hex()),
                    ],
                ));
            }
            IntakeWrite::Forget { item_key } => statements.push(exec(
                "DELETE FROM intake_items WHERE plugin_instance_id = ? AND item_hash = ?",
                vec![text(instance_id), text(&intake_item_hash(item_key))],
            )),
        }
    }
    super::catalog_lookup::run_batches(store, "drop folder item", statements).await?;
    Ok(())
}

/// Records how the ingest batch `batch_id` ended for one item, if the item
/// is still queued on that batch, or how its cleanup went, if it is still
/// in cleanup for that batch.
///
/// # Returns
///
/// True when the record was updated; false when the item is no longer
/// queued (or in cleanup) on `batch_id` (a later listing replaced it).
///
/// # Errors
///
/// Returns an error when the plan cannot be encoded or the write fails.
pub async fn finish_intake_item(
    store: &LibraryStore,
    instance_id: &str,
    item_key: &str,
    batch_id: &str,
    finish: &IntakeFinish,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let hash = intake_item_hash(item_key);
    let plan_json = |plan: &CleanupPlan| {
        serde_json::to_string(plan)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("encode cleanup plan: {err}")))
    };
    let statement = match finish {
        IntakeFinish::BeginCleanup(plan) => exec(
            "UPDATE intake_items SET state = 'cleanup', cleanup = ?, error = NULL, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'queued' AND batch_id = ?",
            vec![
                text(&plan_json(plan)?),
                text(&now),
                text(instance_id),
                text(&hash),
                text(batch_id),
            ],
        ),
        IntakeFinish::CleanupProgress { remaining, next } => exec(
            "UPDATE intake_items SET signature = ?, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'cleanup' AND batch_id = ?",
            vec![
                text(&format!("{}:{}", remaining.to_hex(), next.to_hex())),
                text(&now),
                text(instance_id),
                text(&hash),
                text(batch_id),
            ],
        ),
        IntakeFinish::CleanupPending {
            plan,
            reason,
            remaining,
            alternate,
        } => {
            let signature = match alternate {
                Some(alternate) => format!("{}:{}", remaining.to_hex(), alternate.to_hex()),
                None => remaining.to_hex(),
            };
            exec(
                "UPDATE intake_items SET signature = ?, cleanup = ?, error = ?, updated_at = ?
                  WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'cleanup'
                    AND batch_id = ?",
                vec![
                    text(&signature),
                    text(&plan_json(plan)?),
                    text(&bounded(reason)),
                    text(&now),
                    text(instance_id),
                    text(&hash),
                    text(batch_id),
                ],
            )
        }
        IntakeFinish::CleanupFinished { failure: None } => exec(
            "DELETE FROM intake_items
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'cleanup' AND batch_id = ?",
            vec![text(instance_id), text(&hash), text(batch_id)],
        ),
        IntakeFinish::CleanupFinished {
            failure: Some(reason),
        } => exec(
            "UPDATE intake_items SET state = 'failed', cleanup = NULL, error = ?, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'cleanup' AND batch_id = ?",
            vec![
                text(&bounded(reason)),
                text(&now),
                text(instance_id),
                text(&hash),
                text(batch_id),
            ],
        ),
        IntakeFinish::Retry { quiet_since_ms } => exec(
            "UPDATE intake_items
                SET state = 'settling', batch_id = NULL, error = NULL, quiet_since_ms = ?,
                    updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'queued' AND batch_id = ?",
            vec![
                int(i64::try_from(*quiet_since_ms).unwrap_or(i64::MAX)),
                text(&now),
                text(instance_id),
                text(&hash),
                text(batch_id),
            ],
        ),
        IntakeFinish::Done => exec(
            "UPDATE intake_items SET state = 'done', error = NULL, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'queued' AND batch_id = ?",
            vec![text(&now), text(instance_id), text(&hash), text(batch_id)],
        ),
        IntakeFinish::Failed(reason) => exec(
            "UPDATE intake_items SET state = 'failed', error = ?, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ? AND state = 'queued' AND batch_id = ?",
            vec![
                text(&bounded(reason)),
                text(&now),
                text(instance_id),
                text(&hash),
                text(batch_id),
            ],
        ),
    };
    let reply = store
        .execute_host_batch(super::batch::request(
            &format!("intake-finish-{}", uuid::Uuid::new_v4().simple()),
            vec![statement],
        ))
        .await?;
    Ok(rows_affected(&reply, 0) > 0)
}

/// The insert-or-update pair for one record (SQL-v1 has no `DO UPDATE`).
fn upsert(
    instance_id: &str,
    item_key: &str,
    state: TrackedState,
    signature: ItemSignature,
    quiet_since_ms: u64,
    error: Option<&str>,
    now: &str,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    let hash = intake_item_hash(item_key);
    let quiet = i64::try_from(quiet_since_ms).unwrap_or(i64::MAX);
    let signature = signature.to_hex();
    [
        exec(
            "INSERT OR IGNORE INTO intake_items (
                plugin_instance_id, item_hash, item_key, state, signature,
                quiet_since_ms, batch_id, error, cleanup, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, NULL, ?, NULL, ?)",
            vec![
                text(instance_id),
                text(&hash),
                text(item_key),
                text(state_text(state)),
                text(&signature),
                int(quiet),
                text_opt(error),
                text(now),
            ],
        ),
        exec(
            "UPDATE intake_items
                SET item_key = ?, state = ?, signature = ?, quiet_since_ms = ?,
                    batch_id = NULL, error = ?, cleanup = NULL, updated_at = ?
              WHERE plugin_instance_id = ? AND item_hash = ?",
            vec![
                text(item_key),
                text(state_text(state)),
                text(&signature),
                int(quiet),
                text_opt(error),
                text(now),
                text(instance_id),
                text(&hash),
            ],
        ),
    ]
}

/// The stored text of a state.
fn state_text(state: TrackedState) -> &'static str {
    match state {
        TrackedState::Settling => "settling",
        TrackedState::Queued => "queued",
        TrackedState::Done => "done",
        TrackedState::Failed => "failed",
        TrackedState::Cleanup => "cleanup",
    }
}

/// Reads a stored state.
fn parse_state(text: &str) -> Option<TrackedState> {
    match text {
        "settling" => Some(TrackedState::Settling),
        "queued" => Some(TrackedState::Queued),
        "done" => Some(TrackedState::Done),
        "failed" => Some(TrackedState::Failed),
        "cleanup" => Some(TrackedState::Cleanup),
        _ => None,
    }
}

/// `reason` cut to [`MAX_INTAKE_ERROR_BYTES`] at a character boundary.
fn bounded(reason: &str) -> String {
    if reason.len() <= MAX_INTAKE_ERROR_BYTES {
        return reason.to_string();
    }
    let mut end = MAX_INTAKE_ERROR_BYTES;
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_string()
}

/// Reads one row, refusing a state or signature this version cannot read.
fn record_from_row(row: intake_items::Model) -> Result<IntakeItemRecord> {
    let invalid = |what: &str| {
        LibraryError::Invalid(format!(
            "intake_items row {}/{}: {what}",
            row.plugin_instance_id, row.item_hash
        ))
    };
    let state = parse_state(&row.state).ok_or_else(|| invalid("unknown state"))?;
    let (primary, alternate_signature) = match row.signature.split_once(':') {
        Some((first, second)) if matches!(state, TrackedState::Failed | TrackedState::Cleanup) => (
            first,
            Some(
                ItemSignature::from_hex(second)
                    .ok_or_else(|| invalid("bad alternate signature"))?,
            ),
        ),
        _ => (row.signature.as_str(), None),
    };
    let cleanup = match (state, row.cleanup.as_deref()) {
        (TrackedState::Cleanup, Some(plan)) => Some(
            serde_json::from_str::<CleanupPlan>(plan).map_err(|_| invalid("bad cleanup plan"))?,
        ),
        (TrackedState::Cleanup, None) => return Err(invalid("cleanup without a plan")),
        _ => None,
    };
    let signature = ItemSignature::from_hex(primary).ok_or_else(|| invalid("bad signature"))?;
    let quiet_since_ms = u64::try_from(row.quiet_since_ms).unwrap_or(0);
    Ok(IntakeItemRecord {
        tracked: TrackedItem {
            state,
            signature,
            quiet_since_ms,
        },
        alternate_signature,
        item_key: row.item_key,
        batch_id: row.batch_id,
        error: row.error,
        cleanup,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane::{create_plugin_instance, ConfigActor};
    use crate::test_support::{sqlite::memory, Profile};

    async fn drop_folder(store: &LibraryStore) -> String {
        let operator = ConfigActor::Operator {
            id: "operator:test".into(),
        };
        create_plugin_instance(store, &operator, "local", "Drop")
            .await
            .unwrap()
            .id
            .as_str()
            .to_string()
    }

    fn sig(byte: u8) -> ItemSignature {
        ItemSignature::from_hex(&hex::encode([byte; 32])).unwrap()
    }

    fn queue(key: &str, batch: &str) -> Vec<IntakeWrite> {
        vec![
            IntakeWrite::Store {
                item_key: key.into(),
                tracked: TrackedItem {
                    state: TrackedState::Settling,
                    signature: sig(4),
                    quiet_since_ms: 0,
                },
            },
            IntakeWrite::Queue {
                item_key: key.into(),
                signature: sig(4),
                batch_id: batch.into(),
            },
        ]
    }

    #[tokio::test]
    async fn many_records_page_and_batch_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = memory(profile).await.into_store();
            let id = drop_folder(&store).await;
            let writes: Vec<IntakeWrite> = (0..700u64)
                .map(|n| IntakeWrite::Store {
                    item_key: format!("Book {n:04} {}", "y".repeat(200)),
                    tracked: TrackedItem {
                        state: TrackedState::Settling,
                        signature: sig(u8::try_from(n % 251).unwrap()),
                        quiet_since_ms: n,
                    },
                })
                .collect();
            apply_intake_writes(&store, &id, &writes).await.unwrap();
            let items = load_intake_items(&store, &id).await.unwrap();
            assert_eq!(items.len(), 700, "{name}");
            let forget: Vec<IntakeWrite> = items
                .keys()
                .map(|key| IntakeWrite::Forget {
                    item_key: key.clone(),
                })
                .collect();
            apply_intake_writes(&store, &id, &forget).await.unwrap();
            assert!(
                load_intake_items(&store, &id).await.unwrap().is_empty(),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_cleanup_is_recorded_before_it_starts_and_resumed_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = memory(profile).await.into_store();
            let id = drop_folder(&store).await;
            apply_intake_writes(&store, &id, &queue("Book", "batch"))
                .await
                .unwrap();
            let plan = CleanupPlan::new(
                CleanupOutcome::Added,
                CleanupAction::Move {
                    target: "_imported/2026-12-03".into(),
                },
            );
            let begin = IntakeFinish::BeginCleanup(plan.clone());
            assert!(
                !finish_intake_item(&store, &id, "Book", "stale-batch", &begin)
                    .await
                    .unwrap(),
                "{name}"
            );
            assert!(finish_intake_item(&store, &id, "Book", "batch", &begin)
                .await
                .unwrap());
            let record = &load_intake_items(&store, &id).await.unwrap()["Book"];
            assert_eq!(record.tracked.state, TrackedState::Cleanup, "{name}");
            assert_eq!(record.tracked.signature, sig(4));
            assert_eq!(record.cleanup.as_ref(), Some(&plan));

            // Before each file the record names what is left now and after.
            let progress = IntakeFinish::CleanupProgress {
                remaining: sig(4),
                next: sig(3),
            };
            assert!(finish_intake_item(&store, &id, "Book", "batch", &progress)
                .await
                .unwrap());
            let record = &load_intake_items(&store, &id).await.unwrap()["Book"];
            assert_eq!(record.tracked.signature, sig(4), "{name}");
            assert_eq!(record.alternate_signature, Some(sig(3)), "{name}");
            assert_eq!(record.cleanup.as_ref(), Some(&plan), "{name}");

            // An attempt that may have removed one more file keeps both
            // possible remainders and waits before the next attempt.
            let later = plan.after_attempt(1_000);
            assert_eq!(later.attempts, 1);
            assert_eq!(later.next_attempt_ms, 1_000 + CLEANUP_BACKOFF_MS);
            let pending = IntakeFinish::CleanupPending {
                plan: later.clone(),
                reason: "lost deletion response".into(),
                remaining: sig(4),
                alternate: Some(sig(2)),
            };
            assert!(finish_intake_item(&store, &id, "Book", "batch", &pending)
                .await
                .unwrap());
            let record = &load_intake_items(&store, &id).await.unwrap()["Book"];
            assert_eq!(record.tracked.state, TrackedState::Cleanup, "{name}");
            assert_eq!(record.alternate_signature, Some(sig(2)));
            assert_eq!(record.error.as_deref(), Some("lost deletion response"));
            assert_eq!(record.cleanup.as_ref(), Some(&later));
            // A queued-only finish no longer applies to it.
            assert!(
                !finish_intake_item(&store, &id, "Book", "batch", &IntakeFinish::Done)
                    .await
                    .unwrap()
            );

            let finished = IntakeFinish::CleanupFinished { failure: None };
            assert!(finish_intake_item(&store, &id, "Book", "batch", &finished)
                .await
                .unwrap());
            assert!(load_intake_items(&store, &id).await.unwrap().is_empty());
        }
    }

    #[test]
    fn the_cleanup_backoff_doubles_up_to_its_cap() {
        let mut plan = CleanupPlan::new(
            CleanupOutcome::Failed {
                reason: "é".repeat(400),
            },
            CleanupAction::Delete,
        );
        let CleanupOutcome::Failed { reason } = &plan.outcome else {
            panic!("failed outcome");
        };
        assert!(reason.len() <= MAX_INTAKE_ERROR_BYTES);
        let mut waits = Vec::new();
        for _ in 0..12 {
            plan = plan.after_attempt(0);
            waits.push(plan.next_attempt_ms);
        }
        assert_eq!(waits[0], CLEANUP_BACKOFF_MS);
        assert_eq!(waits[1], 2 * CLEANUP_BACKOFF_MS);
        assert_eq!(waits[11], MAX_CLEANUP_BACKOFF_MS);
        assert_eq!(plan.attempts, 12);
    }

    #[tokio::test]
    async fn records_round_trip_through_settle_queue_and_finish() {
        let store = crate::control_plane::tests::memory_store().await;
        let id = drop_folder(&store).await;
        let long_key = "x".repeat(1000);
        apply_intake_writes(
            &store,
            &id,
            &[
                IntakeWrite::Store {
                    item_key: "Book A".into(),
                    tracked: TrackedItem {
                        state: TrackedState::Settling,
                        signature: sig(1),
                        quiet_since_ms: 10,
                    },
                },
                IntakeWrite::Store {
                    item_key: long_key.clone(),
                    tracked: TrackedItem {
                        state: TrackedState::Settling,
                        signature: sig(2),
                        quiet_since_ms: 20,
                    },
                },
            ],
        )
        .await
        .unwrap();
        let items = load_intake_items(&store, &id).await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items["Book A"].tracked.quiet_since_ms, 10);

        // A queue write for a signature that moved does nothing.
        apply_intake_writes(
            &store,
            &id,
            &[
                IntakeWrite::Queue {
                    item_key: "Book A".into(),
                    signature: sig(9),
                    batch_id: "b0".into(),
                },
                IntakeWrite::Queue {
                    item_key: long_key.clone(),
                    signature: sig(2),
                    batch_id: "b1".into(),
                },
            ],
        )
        .await
        .unwrap();
        let items = load_intake_items(&store, &id).await.unwrap();
        assert_eq!(items["Book A"].tracked.state, TrackedState::Settling);
        assert_eq!(items[&long_key].tracked.state, TrackedState::Queued);
        assert_eq!(items[&long_key].batch_id.as_deref(), Some("b1"));

        // Only the batch the item is queued on may finish it.
        let reason = "é".repeat(400);
        assert!(
            !finish_intake_item(&store, &id, &long_key, "b0", &IntakeFinish::Done)
                .await
                .unwrap()
        );
        assert!(
            finish_intake_item(&store, &id, &long_key, "b1", &IntakeFinish::Failed(reason))
                .await
                .unwrap()
        );
        let items = load_intake_items(&store, &id).await.unwrap();
        let failed = &items[&long_key];
        assert_eq!(failed.tracked.state, TrackedState::Failed);
        assert!(failed.error.as_ref().unwrap().len() <= MAX_INTAKE_ERROR_BYTES);

        apply_intake_writes(
            &store,
            &id,
            &[
                IntakeWrite::Forget {
                    item_key: long_key.clone(),
                },
                IntakeWrite::Forget {
                    item_key: "Book A".into(),
                },
            ],
        )
        .await
        .unwrap();
        assert!(load_intake_items(&store, &id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_item_moved_away_stays_failed_until_it_is_gone() {
        let store = crate::control_plane::tests::memory_store().await;
        let id = drop_folder(&store).await;
        apply_intake_writes(&store, &id, &queue("B", "b"))
            .await
            .unwrap();
        let plan = CleanupPlan::new(
            CleanupOutcome::Failed {
                reason: "no audio".into(),
            },
            CleanupAction::Move {
                target: "_failed".into(),
            },
        );
        assert!(
            finish_intake_item(&store, &id, "B", "b", &IntakeFinish::BeginCleanup(plan))
                .await
                .unwrap()
        );
        let finished = IntakeFinish::CleanupFinished {
            failure: Some("no audio".into()),
        };
        assert!(finish_intake_item(&store, &id, "B", "b", &finished)
            .await
            .unwrap());
        let record = &load_intake_items(&store, &id).await.unwrap()["B"];
        assert_eq!(record.tracked.state, TrackedState::Failed);
        assert_eq!(record.error.as_deref(), Some("no audio"));
        assert_eq!(record.cleanup, None);
    }

    #[tokio::test]
    async fn a_retry_rewrites_the_queued_record() {
        let store = crate::control_plane::tests::memory_store().await;
        let id = drop_folder(&store).await;
        apply_intake_writes(&store, &id, &queue("R", "r"))
            .await
            .unwrap();
        let retry = IntakeFinish::Retry {
            quiet_since_ms: 5_000,
        };
        assert!(!finish_intake_item(&store, &id, "R", "other", &retry)
            .await
            .unwrap());
        assert!(finish_intake_item(&store, &id, "R", "r", &retry)
            .await
            .unwrap());
        let items = load_intake_items(&store, &id).await.unwrap();
        assert_eq!(
            items["R"].tracked,
            TrackedItem {
                state: TrackedState::Settling,
                signature: sig(4),
                quiet_since_ms: 5_000,
            }
        );
        assert_eq!(items["R"].batch_id, None);
    }
}
