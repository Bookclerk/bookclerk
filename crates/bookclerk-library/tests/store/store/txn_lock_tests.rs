//! PostgreSQL concurrency tests for named transaction locks and skip-locked
//! claims (#1713): the job-queue and event-inflight locks that replaced
//! their `bookclerk_slots` rows, the skip-locked job claim, lease fencing,
//! concurrent last-Owner demotion, and a lock shared by a batch and an open
//! transaction.
//!
//! Each runs against a disposable database under
//! `BOOKCLERK_TEST_POSTGRES_URL` (CI sets it and runs ignored tests).

use super::*;
use crate::store::event_outbox::guard_tests::wait_for_a_lock_waiter;
use sea_orm::TransactionTrait as _;

/// A PostgreSQL store whose named operations run as compiled plans on its
/// own connection, as a host runs them through the database plugin.
pub(crate) async fn planned_store() -> Arc<LibraryStore> {
    planned_store_with_default_isolation(None).await
}

/// [`planned_store`] on a database whose sessions default to `isolation`.
async fn planned_store_with_default_isolation(isolation: Option<&str>) -> Arc<LibraryStore> {
    let store = postgres_test_store_with_default_isolation(isolation).await;
    let db = store.db().clone();
    Arc::new(store.with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db))))
}

/// The slot row a named lock used to bump, if one was written.
async fn slot_row(store: &LibraryStore, key: &str) -> Option<i64> {
    let rows = crate::sql_plan::query_sql_on(
        true,
        store.db(),
        "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
        [key.into()],
        &crate::migrations::host_sql_type_env(),
        1,
    )
    .await
    .unwrap();
    match rows.first()?.values.first()? {
        bookclerk_plugin_abi::DbValue::Int64(bump) => Some(*bump),
        other => panic!("bump is an integer, got {other:?}"),
    }
}

/// Planned admissions take the job-queue lock, so a burst never passes the
/// pending cap, and no slot row is written for it.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_planned_admits_never_exceed_max_pending() {
    let store = planned_store().await;
    let barrier = Arc::new(tokio::sync::Barrier::new(12));
    let mut handles = Vec::new();
    for i in 0..12 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            store
                .enqueue_job(scan_spec(Some(&format!("acct-{i}")), 3))
                .await
                .unwrap()
        }));
    }
    let mut created = 0u32;
    for handle in handles {
        if matches!(handle.await.unwrap(), EnqueueOutcome::Created { .. }) {
            created += 1;
        }
    }
    assert_eq!(created, 3);
    assert_eq!(store.count_active_jobs().await.unwrap(), 3);
    assert_eq!(slot_row(&store, "job-queue").await, None);
}

/// Planned scratch reservations share the job-queue lock, so two that
/// together pass the quota never both succeed.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_planned_reserves_respect_quota() {
    reserves_respect_quota(planned_store().await).await;
}

/// A batch that names locks runs `READ COMMITTED` even where the database
/// defaults to `REPEATABLE READ`: a reservation that waited for the lock
/// still counts the bytes the holder committed while it waited.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_reservation_that_waited_counts_the_holders_bytes_under_repeatable_read() {
    waiting_reservation_counts_the_holders_bytes(
        planned_store_with_default_isolation(Some("repeatable read")).await,
    )
    .await;
}

/// The in-process fallback (no atomic backend) begins `READ COMMITTED` too,
/// so its reservation also counts bytes committed while it waited.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_an_in_process_reservation_that_waited_counts_the_holders_bytes() {
    waiting_reservation_counts_the_holders_bytes(Arc::new(
        postgres_test_store_with_default_isolation(Some("repeatable read")).await,
    ))
    .await;
}

/// Holds the job-queue lock while a reservation of 80 of 100 bytes waits,
/// commits 80 bytes on another path, and asserts that the waiter fails on
/// the quota.
async fn waiting_reservation_counts_the_holders_bytes(store: Arc<LibraryStore>) {
    let EnqueueOutcome::Created { id } = store
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap()
    else {
        panic!("expected a created job");
    };
    #[allow(clippy::disallowed_methods)]
    let holder = store.db().begin().await.unwrap();
    bookclerk_db_exec::acquire_txn_locks(&holder, &[crate::sql_plan::job_queue_lock()])
        .await
        .unwrap();
    let waiter = {
        let store = store.clone();
        let id = id.clone();
        bookclerk_config::task::spawn(async move {
            store.reserve_job_temp_path(&id, "/tmp/b", 80, 100).await
        })
    };
    wait_for_a_lock_waiter(&holder).await;
    crate::sql_plan::exec::execute_sql_on(
        true,
        &holder,
        "INSERT INTO job_temp_paths (job_id, path, created_at, reserved_bytes) \
         VALUES (?, '/tmp/a', '2026-12-09T00:00:00Z', 80)",
        [id.clone().into()],
        crate::migrations::host_sql_type_env(),
    )
    .await
    .unwrap();
    holder.commit().await.unwrap();
    // Without `READ COMMITTED` the waiter's snapshot predates the holder's
    // commit, and it fails with a serialization error (or, with no shared
    // row between them, passes the quota) instead of counting the bytes.
    let err = waiter.await.unwrap().unwrap_err();
    assert!(
        err.to_string().contains("scratch quota exceeded"),
        "the waiting reservation must count the holder's 80 bytes: {err}"
    );
}

/// Races two scratch reservations that together pass the quota on `store`
/// and asserts that one succeeds.
async fn reserves_respect_quota(store: Arc<LibraryStore>) {
    let EnqueueOutcome::Created { id } = store
        .enqueue_job(acquire_spec(None, None, 8))
        .await
        .unwrap()
    else {
        panic!("expected a created job");
    };
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for path in ["/tmp/a", "/tmp/b"] {
        let store = store.clone();
        let id = id.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            store.reserve_job_temp_path(&id, path, 80, 100).await
        }));
    }
    let mut ok = 0u32;
    for handle in handles {
        ok += u32::from(handle.await.unwrap().is_ok());
    }
    assert_eq!(ok, 1);
}

/// Planned event claims take the per-plugin event-inflight lock, so two
/// claimers racing for one in-flight slot claim one delivery between them.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_planned_event_claims_respect_in_flight_cap() {
    let store = planned_store().await;
    let sub = [EventSubscriber::plugin("echo")];
    for (dedup, key) in [("pg-lock-a", "ka"), ("pg-lock-b", "kb")] {
        let created = persist_outbox_event(
            &store,
            outbox_spec_ordered(
                "book_acquired",
                &format!("book_acquired:{dedup}"),
                "{}",
                key,
            ),
        )
        .await
        .unwrap();
        let id = expect_created(created);
        store
            .dispatch_event_deliveries(&id, &sub, &format!("d-{id}"))
            .await
            .unwrap();
    }
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for i in 0..4 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            store
                .lease_next_event_delivery(
                    &format!("pg-lock-{i}"),
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    &["echo".into()],
                    1,
                    "",
                )
                .await
                .unwrap()
        }));
    }
    let mut claimed = 0u32;
    for handle in handles {
        claimed += u32::from(handle.await.unwrap().is_some());
    }
    assert_eq!(claimed, 1);
}

/// Many workers racing for the same jobs claim each exactly once.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_claims_never_duplicate() {
    let store = planned_store().await;
    for i in 0..6 {
        store
            .enqueue_job(scan_spec(Some(&format!("dup-{i}")), 100))
            .await
            .unwrap();
    }
    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for w in 0..8 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(bookclerk_config::task::spawn(async move {
            barrier.wait().await;
            let mut mine = Vec::new();
            // Each worker pages the same candidates and claims by id, the
            // daemon's routed path.
            for _ in 0..6 {
                let page = store
                    .list_job_claim_candidates(JobResourceClass::Network, None, 8)
                    .await
                    .unwrap();
                for candidate in page.jobs {
                    if let Some(job) = store
                        .claim_job_by_id(
                            &candidate.id,
                            candidate.lease_generation,
                            &format!("w{w}"),
                            60,
                        )
                        .await
                        .unwrap()
                    {
                        mine.push(job.id);
                    }
                }
            }
            mine
        }));
    }
    let mut all = Vec::new();
    for handle in handles {
        all.extend(handle.await.unwrap());
    }
    let unique: std::collections::BTreeSet<_> = all.iter().cloned().collect();
    assert_eq!(all.len(), unique.len(), "a job was claimed twice: {all:?}");
    assert_eq!(unique.len(), 6);
}

/// A claim passes over a job another transaction holds instead of waiting
/// for it, and claims it once that transaction ends.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_claim_skips_a_held_job_without_waiting() {
    let store = planned_store().await;
    store.enqueue_job(scan_spec(None, 10)).await.unwrap();
    let page = store
        .list_job_claim_candidates(JobResourceClass::Network, None, 8)
        .await
        .unwrap();
    let candidate = page.jobs.first().expect("a candidate").clone();
    #[allow(clippy::disallowed_methods)]
    let holder = store.db().begin().await.unwrap();
    holder
        .execute_unprepared(&format!(
            "SELECT 1 FROM jobs WHERE id = '{}' FOR UPDATE",
            candidate.id
        ))
        .await
        .unwrap();
    let skipped = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        store.claim_job_by_id(&candidate.id, candidate.lease_generation, "w1", 60),
    )
    .await
    .expect("a claim of a held job must not wait for its holder")
    .unwrap();
    assert!(skipped.is_none());
    holder.rollback().await.unwrap();
    let claimed = store
        .claim_job_by_id(&candidate.id, candidate.lease_generation, "w1", 60)
        .await
        .unwrap();
    assert!(claimed.is_some());
}

/// After a lease runs out and another worker claims the job, the first
/// worker's fence no longer finishes, heartbeats or fails it.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_reclaimed_lease_fences_out_its_old_owner() {
    let store = planned_store().await;
    store.enqueue_job(scan_spec(None, 10)).await.unwrap();
    let first = claim_job_routed(&store, "old").await;
    let old = fence_of(&first);
    // The lease runs out.
    store
        .db()
        .execute_unprepared(&format!(
            "UPDATE jobs SET lease_expires_at = '2000-01-01T00:00:00+00:00' WHERE id = '{}'",
            first.id
        ))
        .await
        .unwrap();
    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);
    let second = claim_job_routed(&store, "new").await;
    let new = fence_of(&second);
    assert!(new.generation > old.generation);
    assert!(!store.heartbeat_job(&old, 60, None).await.unwrap());
    assert!(!store.complete_job(&old, None).await.unwrap());
    assert!(!store.fail_job(&old, "x", "stale").await.unwrap());
    assert!(store.complete_job(&new, None).await.unwrap());
}

/// Two Owners demoting each other at once: the Owners invariant leaves one.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_last_owner_demotions_keep_one_owner() {
    use crate::models::UserRole;
    let store = planned_store().await;
    let a = store
        .create_user(UserRole::Owner, Some("A"), None)
        .await
        .unwrap();
    let b = store
        .create_user(UserRole::Owner, Some("B"), None)
        .await
        .unwrap();
    for _ in 0..5 {
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for id in [a.id, b.id] {
            let store = store.clone();
            let barrier = barrier.clone();
            handles.push(bookclerk_config::task::spawn(async move {
                barrier.wait().await;
                store.set_user_role(id, UserRole::Member).await
            }));
        }
        let mut ok = 0u32;
        for handle in handles {
            ok += u32::from(handle.await.unwrap().is_ok());
        }
        assert_eq!(ok, 1, "exactly one demotion may win");
        assert_eq!(store.count_owners().await.unwrap(), 1);
        // Restore both Owners for the next round.
        for id in [a.id, b.id] {
            store.set_user_role(id, UserRole::Owner).await.unwrap();
        }
    }
}

/// A batch naming a lock waits for an open transaction holding the same
/// lock (a transaction handle takes it through the same call), and runs
/// once that transaction commits; a batch naming another lock does not
/// wait.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_batch_waits_for_a_transaction_holding_its_lock() {
    use crate::store_support::batch::{exec, request, text};
    let store = planned_store().await;
    let lock = crate::sql_plan::job_queue_lock();
    #[allow(clippy::disallowed_methods)]
    let holder = store.db().begin().await.unwrap();
    bookclerk_db_exec::acquire_txn_locks(&holder, std::slice::from_ref(&lock))
        .await
        .unwrap();
    let insert = |key: &str| {
        request(
            &format!("lock-test:{key}"),
            vec![exec(
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, 0)",
                vec![text(key)],
            )],
        )
    };
    // Another lock is free.
    let other = crate::sql_plan::event_inflight_lock("echo", "network");
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        store.execute_host_batch_with(
            insert("other"),
            crate::sql_plan::TxnConcurrency {
                locks: vec![other],
                skip_locked_statements: Vec::new(),
            },
            8,
        ),
    )
    .await
    .expect("a different lock does not wait")
    .unwrap();
    let writer = {
        let store = store.clone();
        let lock = lock.clone();
        bookclerk_config::task::spawn(async move {
            store
                .execute_host_batch_with(
                    insert("waited"),
                    crate::sql_plan::TxnConcurrency {
                        locks: vec![lock],
                        skip_locked_statements: Vec::new(),
                    },
                    8,
                )
                .await
        })
    };
    wait_for_a_lock_waiter(&holder).await;
    assert_eq!(slot_row(&store, "waited").await, None);
    holder.commit().await.unwrap();
    writer.await.unwrap().unwrap();
    assert_eq!(slot_row(&store, "waited").await, Some(0));
}
