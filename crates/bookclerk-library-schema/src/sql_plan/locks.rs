//! Named transaction locks the host takes for COUNT+mutate admissions.
//!
//! A host batch names its locks on the request
//! (`AdapterExecuteRequest.locks`); the database plugin takes them before
//! the first statement, inside the batch's transaction, and the engine
//! releases them when that transaction ends (see
//! [`bookclerk_plugin_abi::db_locks`] and the SQL contract's "Locks and
//! claims" section). A lock gives exclusion, never a fresher view: under
//! `READ COMMITTED` every later statement reads what committed before it
//! started, which is what makes `COUNT` then `INSERT` safe.
//!
//! These replace the `bookclerk_slots` rows that only ever served as a
//! write lock (`job-queue`, `event-inflight:…`): a slot bump wrote one row
//! and one WAL record per admission, the named lock writes nothing.

use bookclerk_plugin_abi::TxnLockName;
use sea_orm::{ConnectionTrait, StreamTrait};
use sha2::{Digest, Sha256};

use crate::error::{LibraryError, Result};

/// Lock name for job admission and scratch-quota reservation.
pub const JOB_QUEUE_LOCK: &str = "job-queue";

/// The lock that serializes job admission (`COUNT` of active jobs then
/// `INSERT`) and scratch-quota reservation (`SUM` then `UPDATE`).
#[must_use]
pub fn job_queue_lock() -> TxnLockName {
    // A constant inside the name grammar; `lock_names_satisfy_the_grammar` pins it.
    #[allow(clippy::expect_used)]
    TxnLockName::parse(JOB_QUEUE_LOCK).expect("constant lock name")
}

/// The lock that serializes in-flight event claims for one plugin and
/// resource class (`COUNT` of running deliveries then the claim `UPDATE`).
///
/// Plugin ids and class names are free text, so the name carries a digest
/// of both rather than the text: it always fits the lock-name grammar and
/// two different pairs never share a lock in practice.
#[must_use]
pub fn event_inflight_lock(plugin_id: &str, resource_class: &str) -> TxnLockName {
    let class = if resource_class.trim().is_empty() {
        crate::EVENT_RESOURCE_CLASS_NETWORK
    } else {
        resource_class.trim()
    };
    let mut hasher = Sha256::new();
    hasher.update(plugin_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(class.as_bytes());
    let digest = hasher.finalize();
    let name = format!("event-inflight:{}", hex::encode(&digest[..16]));
    // 15 bytes of prefix plus 32 lowercase hex digits: always inside the
    // grammar and under the length cap.
    #[allow(clippy::expect_used)]
    TxnLockName::parse(&name).expect("digest lock name")
}

/// The lock that serializes making and using up link codes for one plugin:
/// both read `plugin_link_codes` before they write.
#[must_use]
pub fn link_code_lock(plugin_key: &str) -> TxnLockName {
    let digest = Sha256::digest(plugin_key.as_bytes());
    let name = format!("link-codes:{}", hex::encode(&digest[..16]));
    // Lowercase letters, a hyphen, a colon and 32 hex digits, as above.
    #[allow(clippy::expect_used)]
    TxnLockName::parse(&name).expect("digest lock name")
}

/// The lock that serializes the batches that remove or publish the
/// transcript rows of one edition.
///
/// Two writes of one edition each hold their own rows and then touch the
/// other's (publishing one removes the rest), so without a common lock
/// PostgreSQL may find them deadlocked. Edition ids are free text, so the
/// name carries a digest.
#[must_use]
pub fn transcript_lock(edition_id: &str) -> TxnLockName {
    let digest = Sha256::digest(edition_id.as_bytes());
    let name = format!("transcript:{}", hex::encode(&digest[..16]));
    // 11 bytes of prefix plus 32 lowercase hex digits: always inside the
    // grammar and under the length cap.
    #[allow(clippy::expect_used)]
    TxnLockName::parse(&name).expect("digest lock name")
}

/// Takes `locks` on the caller's open transaction, for the in-process
/// fallbacks local tools and tests run without a database plugin.
///
/// First one canonical statement that writes nothing (a zero-row `UPDATE`):
/// on SQLite, whose deferred `BEGIN` does not claim the single writer, it
/// claims the writer lock as the adapter's `BEGIN IMMEDIATE` does, so reads
/// after it cannot race another writer; elsewhere it touches no row. Then
/// the engine locks the adapter would take
/// ([`bookclerk_db_exec::acquire_txn_locks`], advisory locks on
/// PostgreSQL, nothing on SQLite).
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a lock statement fails.
pub async fn lock_in_process<C>(db: &C, in_process: bool, locks: &[TxnLockName]) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    if locks.is_empty() {
        return Ok(());
    }
    const CLAIM_WRITER: &str =
        "UPDATE bookclerk_slots SET bump = bump WHERE slot_key = ? AND bump < 0";
    crate::sql_plan::execute_sql_on(
        in_process,
        db,
        CLAIM_WRITER,
        [JOB_QUEUE_LOCK.into()],
        crate::migrations::host_sql_type_env(),
    )
    .await?;
    bookclerk_db_exec::acquire_txn_locks(db, locks)
        .await
        .map_err(LibraryError::from_db_err)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn lock_names_satisfy_the_grammar() {
        assert_eq!(job_queue_lock().as_str(), JOB_QUEUE_LOCK);
        assert_ne!(link_code_lock("a"), link_code_lock("b"));
        let a = event_inflight_lock("Some Plugin/ID", "");
        assert!(a.as_str().starts_with("event-inflight:"));
        assert_eq!(a, event_inflight_lock("Some Plugin/ID", "network"));
        assert_ne!(a, event_inflight_lock("Some Plugin/ID", "cpu"));
        assert_ne!(a, event_inflight_lock("other", "network"));
        let heard = transcript_lock("Edition 1/of free text");
        assert!(heard.as_str().starts_with("transcript:"));
        assert_eq!(heard, transcript_lock("Edition 1/of free text"));
        assert_ne!(heard, transcript_lock("edition-2"));
        // A plugin/class split at another place is another lock.
        assert_ne!(
            event_inflight_lock("ab", "c"),
            event_inflight_lock("a", "bc")
        );
    }
}
