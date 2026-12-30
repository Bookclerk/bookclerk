//! Routed job claims and library semaphores: two nodes, one database.
//!
//! Each scenario runs on two SQLite connections to one file and, when
//! `BOOKCLERK_TEST_POSTGRES_URL` is set, on two PostgreSQL pools.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sea_orm::sea_query::Expr;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};

use super::tests::{postgres_stores, postgres_tests_enabled};
use super::*;
use crate::entities::{accounts, jobs, library_leases};
use crate::models::{EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload, JobResourceClass};
use crate::store::LibraryStore;

const LOCAL_KEY: &str = "path:file:///tmp/local-out#local";

async fn sqlite_stores() -> (tempfile::TempDir, LibraryStore, LibraryStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let open = |path: std::path::PathBuf| async move {
        let db = bookclerk_plugin_database_sqlite::open(&path)
            .await
            .expect("open sqlite file");
        crate::apply_host_schema(&db).await.expect("schema");
        LibraryStore::from_connection(db)
    };
    let a = open(path.clone()).await;
    let b = open(path).await;
    (dir, a, b)
}

fn operator() -> ConfigActor {
    ConfigActor::Operator {
        id: "operator".into(),
    }
}

fn limits(class: u32) -> JobClaimLimits {
    JobClaimLimits {
        class,
        plugin_instance: 8,
    }
}

fn request<'a>(
    node_id: &'a str,
    owner: &'a str,
    lease_secs: u64,
    class: u32,
) -> JobClaimRequest<'a> {
    JobClaimRequest {
        resource_class: JobResourceClass::Network,
        node_id,
        claimant: Claimant::Local,
        owner,
        lease_secs,
        limits: limits(class),
        filter: None,
        node_bound: None,
    }
}

/// Deploys `instance` on `node` and records `status` as the node's observation.
async fn deploy(
    store: &LibraryStore,
    instance: &PluginInstanceId,
    node: &str,
    status: DeploymentStatus,
) {
    let deployment = ensure_plugin_deployment(
        store,
        &ConfigActor::Bootstrap,
        instance,
        node,
        DesiredState::Present,
    )
    .await
    .unwrap();
    upsert_observation(
        store,
        &DeploymentObservation {
            deployment_id: deployment.deployment_id,
            node_id: node.into(),
            incarnation: "test".into(),
            status,
            detail: String::new(),
            applied_config_revision: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
        },
    )
    .await
    .unwrap();
}

async fn enqueue(store: &LibraryStore, kind: JobKind, payload: JobPayload) -> String {
    match store
        .enqueue_job(EnqueueJobSpec {
            kind,
            payload,
            priority: 0,
            max_attempts: 3,
            max_pending: 256,
            run_after: None,
        })
        .await
        .unwrap()
    {
        EnqueueOutcome::Created { id } => id,
        other => panic!("expected a new job: {other:?}"),
    }
}

async fn acquire_title(store: &LibraryStore, title: &str, account: Option<&str>) -> String {
    enqueue(
        store,
        JobKind::Acquire,
        JobPayload {
            title: Some(title.into()),
            account: account.map(str::to_string),
            ..Default::default()
        },
    )
    .await
}

async fn add_account(store: &LibraryStore, plugin_key: &str, account_id: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    accounts::ActiveModel {
        plugin_key: Set(plugin_key.into()),
        account_id: Set(account_id.into()),
        marketplace: Set("us".into()),
        label: Set(None),
        scan_enabled: Set(0),
        source: Set("test".into()),
        connection_status: Set("active".into()),
        created_at: Set(now.clone()),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// An acquire bound to a `local` output deployed only on node A is never
/// claimed by node B (neither routed nor unrouted), and A claims it.
async fn incompatible_node_does_not_claim_a_routed_job(
    store_a: LibraryStore,
    store_b: LibraryStore,
) {
    let local = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    deploy(&store_a, &local.id, "node-a", DeploymentStatus::Healthy).await;
    // B has the deployment too, but its guest failed: not runnable there.
    deploy(&store_b, &local.id, "node-b", DeploymentStatus::Error).await;

    let bound: BTreeSet<String> = [LOCAL_KEY.to_string()].into();
    let payload = JobPayload {
        title: Some("routed".into()),
        ..Default::default()
    };
    let requires = resolve_job_requirements(&store_b, JobKind::Acquire, &payload, &bound)
        .await
        .unwrap();
    assert_eq!(requires, vec![local.id.to_string()]);
    let routed = enqueue(
        &store_b,
        JobKind::Acquire,
        JobPayload {
            requires,
            ..payload
        },
    )
    .await;

    assert!(
        node_can_run_job(&store_a, "node-a", &[local.id.to_string()])
            .await
            .unwrap()
    );
    assert!(
        !node_can_run_job(&store_b, "node-b", &[local.id.to_string()])
            .await
            .unwrap()
    );
    assert!(!node_can_run_job(&store_b, "", &[local.id.to_string()])
        .await
        .unwrap());

    let none = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 4))
        .await
        .unwrap();
    assert!(none.is_none(), "node B cannot run the local output");
    let unrouted = store_b
        .claim_next_job(JobResourceClass::Network, "worker-b", 60)
        .await
        .unwrap();
    assert!(
        unrouted.is_none(),
        "the unrouted claim never takes a routed job"
    );

    // A job without requirements is still claimable anywhere.
    let free = acquire_title(&store_a, "free", None).await;
    let claimed_b = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 4))
        .await
        .unwrap()
        .expect("node B claims the unconstrained job");
    assert_eq!(claimed_b.job.id, free);

    let claimed_a = claim_routed_job(&store_a, &request("node-a", "worker-a", 60, 4))
        .await
        .unwrap()
        .expect("node A runs the local output and claims the routed job");
    assert_eq!(claimed_a.job.id, routed);
    let names: BTreeSet<&str> = claimed_a
        .permits
        .iter()
        .map(|p| p.semaphore.as_str())
        .collect();
    assert!(names.contains("jobs:network"));
    assert!(names.contains(instance_semaphore(local.id.as_str()).as_str()));
}

/// Many claimers on two nodes never hold more permits, or run more jobs,
/// than the class limit.
async fn semaphore_never_exceeds_its_limit(store_a: LibraryStore, store_b: LibraryStore) {
    const LIMIT: u32 = 2;
    const JOBS: usize = 10;
    for i in 0..JOBS {
        acquire_title(&store_a, &format!("title-{i}"), None).await;
    }
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::new();
    for w in 0..6 {
        let store = if w % 2 == 0 {
            store_a.clone()
        } else {
            store_b.clone()
        };
        let (in_flight, peak, done) = (in_flight.clone(), peak.clone(), done.clone());
        workers.push(bookclerk_config::task::spawn(async move {
            let node = if w % 2 == 0 { "node-a" } else { "node-b" };
            let owner = format!("worker-{w}");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            while done.load(Ordering::SeqCst) < JOBS {
                assert!(tokio::time::Instant::now() < deadline, "claimers stalled");
                let claimed =
                    match claim_routed_job(&store, &request(node, &owner, 60, LIMIT)).await {
                        Ok(Some(claimed)) => claimed,
                        Ok(None) | Err(_) => {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                            continue;
                        }
                    };
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let live = live_permits(&store, "jobs:network", MAX_SEMAPHORE_LIMIT)
                    .await
                    .unwrap();
                assert!(live.len() <= LIMIT as usize, "live permits {live:?}");
                tokio::time::sleep(Duration::from_millis(10)).await;
                let fence = claimed.job.fence().unwrap();
                in_flight.fetch_sub(1, Ordering::SeqCst);
                loop {
                    match store.complete_job(&fence, Some("ok")).await {
                        Ok(finished) => {
                            assert!(finished, "the holder finalizes its own job");
                            break;
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                    }
                }
                while release_permits(&store, &claimed.permits).await.is_err() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                done.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    for worker in workers {
        worker.await.unwrap();
    }
    assert!(peak.load(Ordering::SeqCst) <= LIMIT as usize);
    let succeeded = jobs::Entity::find()
        .filter(jobs::Column::State.eq("succeeded"))
        .all(store_a.db())
        .await
        .unwrap();
    assert_eq!(succeeded.len(), JOBS);
    assert!(live_permits(&store_b, "jobs:network", MAX_SEMAPHORE_LIMIT)
        .await
        .unwrap()
        .is_empty());
}

/// Two acquires of one store account never run at once, even with class
/// room to spare; a different account is not blocked.
async fn one_job_per_account(store_a: LibraryStore, store_b: LibraryStore) {
    add_account(&store_a, "path:file:///tmp/store#store", "acct-1").await;
    add_account(&store_a, "path:file:///tmp/store#store", "acct-2").await;
    let first = acquire_title(&store_a, "one", Some("acct-1")).await;
    let second = acquire_title(&store_b, "two", Some("acct-1")).await;
    let other = acquire_title(&store_b, "three", Some("acct-2")).await;

    let a = claim_routed_job(&store_a, &request("node-a", "worker-a", 60, 8))
        .await
        .unwrap()
        .expect("first claim");
    assert_eq!(a.job.id, first);
    assert!(a
        .permits
        .iter()
        .any(|p| p.semaphore == account_semaphore("path:file:///tmp/store#store", "acct-1")));
    let b = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 8))
        .await
        .unwrap()
        .expect("another account is free");
    assert_eq!(b.job.id, other, "acct-1 is busy, so B skips `{second}`");
    assert!(
        claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 8))
            .await
            .unwrap()
            .is_none()
    );
    store_a
        .complete_job(&a.job.fence().unwrap(), None)
        .await
        .unwrap();
    release_permits(&store_a, &a.permits).await.unwrap();
    let next = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 8))
        .await
        .unwrap()
        .expect("acct-1 is free again");
    assert_eq!(next.job.id, second);
}

/// A holder that stops heartbeating loses its permit and its job to the
/// other node after expiry, and can neither renew nor finalize afterwards.
async fn crashed_holder_is_reclaimed_and_fenced(store_a: LibraryStore, store_b: LibraryStore) {
    let first = acquire_title(&store_a, "first", None).await;
    let _second = acquire_title(&store_a, "second", None).await;
    let held = claim_routed_job(&store_a, &request("node-a", "worker-a", 60, 1))
        .await
        .unwrap()
        .expect("A claims");
    assert_eq!(held.job.id, first);
    assert!(
        claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 1))
            .await
            .unwrap()
            .is_none(),
        "the single network permit is held by A"
    );
    assert!(
        renew_permits(&store_a, &held.permits, Duration::from_secs(60))
            .await
            .unwrap()
    );

    // A crashes: no heartbeat until its job lease and permit expire.
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::LeaseExpiresAt, Expr::value(Some(past)))
        .filter(jobs::Column::Id.eq(first.as_str()))
        .exec(store_a.db())
        .await
        .unwrap();
    for permit in &held.permits {
        library_leases::Entity::update_many()
            .col_expr(
                library_leases::Column::ExpiresAtMs,
                Expr::value(chrono::Utc::now().timestamp_millis() - 5_000),
            )
            .filter(library_leases::Column::Name.eq(permit.lease.name.as_str()))
            .exec(store_a.db())
            .await
            .unwrap();
    }
    assert!(live_permits(&store_b, "jobs:network", 1)
        .await
        .unwrap()
        .is_empty());

    assert_eq!(store_b.reclaim_expired_leases().await.unwrap(), 1);
    let taken = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 1))
        .await
        .unwrap()
        .expect("B takes over the crashed job");
    assert_eq!(taken.job.id, first);
    let old = &held.permits[0];
    let new = taken
        .permits
        .iter()
        .find(|p| p.semaphore == old.semaphore)
        .unwrap();
    assert_eq!(new.lease.name, old.lease.name);
    assert!(
        new.lease.token > old.lease.token,
        "takeover bumps the token"
    );
    assert!(taken.job.lease_generation > held.job.lease_generation);

    // The stale holder wakes up: every fenced write misses.
    let stale = held.job.fence().unwrap();
    assert!(
        !renew_permits(&store_a, &held.permits, Duration::from_secs(60))
            .await
            .unwrap()
    );
    assert!(!store_a.heartbeat_job(&stale, 60, None).await.unwrap());
    assert!(!store_a.complete_job(&stale, Some("stale")).await.unwrap());
    assert!(!store_a.fail_job(&stale, "handler", "stale").await.unwrap());
    release_permits(&store_a, &held.permits).await.unwrap();
    let live = live_permits(&store_a, "jobs:network", 1).await.unwrap();
    assert_eq!(live.len(), 1, "a stale release does not free B's permit");
    assert_eq!(live[0].lease.holder, new.lease.holder);

    let fence = taken.job.fence().unwrap();
    assert!(store_b.complete_job(&fence, Some("done")).await.unwrap());
    release_permits(&store_b, &taken.permits).await.unwrap();
    assert!(live_permits(&store_b, "jobs:network", 1)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn sqlite_incompatible_node_does_not_claim_a_routed_job() {
    let (_dir, a, b) = sqlite_stores().await;
    incompatible_node_does_not_claim_a_routed_job(a, b).await;
}

#[tokio::test]
async fn sqlite_semaphore_never_exceeds_its_limit_across_two_connections() {
    let (_dir, a, b) = sqlite_stores().await;
    semaphore_never_exceeds_its_limit(a, b).await;
}

#[tokio::test]
async fn sqlite_one_job_per_account_across_two_connections() {
    let (_dir, a, b) = sqlite_stores().await;
    one_job_per_account(a, b).await;
}

#[tokio::test]
async fn sqlite_crashed_holder_is_reclaimed_and_fenced() {
    let (_dir, a, b) = sqlite_stores().await;
    crashed_holder_is_reclaimed_and_fenced(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_incompatible_node_does_not_claim_a_routed_job() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    incompatible_node_does_not_claim_a_routed_job(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_semaphore_never_exceeds_its_limit_across_two_pools() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    semaphore_never_exceeds_its_limit(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_one_job_per_account_across_two_pools() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    one_job_per_account(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_crashed_holder_is_reclaimed_and_fenced() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    crashed_holder_is_reclaimed_and_fenced(a, b).await;
}

/// More routed jobs than one candidate page sit ahead of runnable work: a
/// node that can run none of them still reaches the jobs behind them, on
/// both the routed and the unrouted claim.
async fn blocked_rows_do_not_hide_runnable_jobs(store_a: LibraryStore, store_b: LibraryStore) {
    let local = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    deploy(&store_a, &local.id, "node-a", DeploymentStatus::Healthy).await;
    let blocked = usize::try_from(ROUTED_CLAIM_CANDIDATES).unwrap() + 4;
    for i in 0..blocked {
        enqueue(
            &store_a,
            JobKind::Acquire,
            JobPayload {
                title: Some(format!("routed-{i}")),
                requires: vec![local.id.to_string()],
                ..Default::default()
            },
        )
        .await;
    }
    let first_free = acquire_title(&store_a, "free-1", None).await;
    let second_free = acquire_title(&store_a, "free-2", None).await;

    let routed = claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 4))
        .await
        .unwrap()
        .expect("node B pages past the jobs it cannot run");
    assert_eq!(routed.job.id, first_free);
    let unrouted = store_b
        .claim_next_job(JobResourceClass::Network, "worker-b", 60)
        .await
        .unwrap()
        .expect("the unrouted claim pages past routed rows");
    assert_eq!(unrouted.id, second_free);
    assert!(
        claim_routed_job(&store_b, &request("node-b", "worker-b", 60, 4))
            .await
            .unwrap()
            .is_none(),
        "only routed jobs remain"
    );
}

/// Admission refuses requirements no single node can meet (two `local`
/// instances deployed on different nodes) and accepts them once one node
/// runs both.
async fn requirements_without_a_common_node_are_refused(
    store_a: LibraryStore,
    store_b: LibraryStore,
) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    deploy(&store_a, &first.id, "node-a", DeploymentStatus::Healthy).await;
    deploy(&store_b, &second.id, "node-b", DeploymentStatus::Healthy).await;
    let bound: BTreeSet<String> = [LOCAL_KEY.to_string()].into();
    let payload = JobPayload {
        title: Some("split".into()),
        ..Default::default()
    };
    let err = resolve_job_requirements(&store_a, JobKind::Acquire, &payload, &bound)
        .await
        .expect_err("no node runs both outputs");
    assert!(
        matches!(err, crate::error::LibraryError::Conflict(_)),
        "{err:?}"
    );

    deploy(&store_a, &second.id, "node-a", DeploymentStatus::Healthy).await;
    let mut requires = resolve_job_requirements(&store_a, JobKind::Acquire, &payload, &bound)
        .await
        .unwrap();
    requires.sort();
    let mut expected = vec![first.id.to_string(), second.id.to_string()];
    expected.sort();
    assert_eq!(requires, expected);
    assert_eq!(
        common_deployment_nodes(&store_b, &requires).await.unwrap(),
        BTreeSet::from(["node-a".to_string()])
    );
}

/// After a limit drop, live permits on slots at or above the new limit
/// still count: nothing is granted until the live count is under it.
async fn lowered_limit_counts_high_slots(store_a: LibraryStore, store_b: LibraryStore) {
    const NAME: &str = "jobs:lowered";
    let ttl = Duration::from_secs(60);
    let mut held = Vec::new();
    for i in 0..3 {
        let permit = acquire_permit(&store_a, NAME, 3, &format!("h{i}"), ttl)
            .await
            .unwrap()
            .expect("room under the old limit");
        assert_eq!(permit.slot, i);
        held.push(permit);
    }
    // Slot 0 frees up, but slots 1 and 2 are still live: 2 >= the new limit.
    release_permits(&store_a, &held[..1]).await.unwrap();
    assert!(acquire_permit(&store_b, NAME, 2, "new-1", ttl)
        .await
        .unwrap()
        .is_none());
    // Slot 1 drains too; one live permit (slot 2) is under the new limit.
    release_permits(&store_a, &held[1..2]).await.unwrap();
    let granted = acquire_permit(&store_b, NAME, 2, "new-1", ttl)
        .await
        .unwrap()
        .expect("the live count is under the new limit");
    assert!(granted.slot < 2);
    assert!(acquire_permit(&store_b, NAME, 2, "new-2", ttl)
        .await
        .unwrap()
        .is_none());
    // Another semaphore whose name extends this one is not counted.
    assert!(acquire_permit(&store_b, "jobs:lowered#x", 1, "other", ttl)
        .await
        .unwrap()
        .is_some());
    release_permits(&store_a, &held[2..]).await.unwrap();
    assert!(acquire_permit(&store_b, NAME, 2, "new-2", ttl)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn sqlite_blocked_rows_do_not_hide_runnable_jobs() {
    let (_dir, a, b) = sqlite_stores().await;
    blocked_rows_do_not_hide_runnable_jobs(a, b).await;
}

#[tokio::test]
async fn sqlite_requirements_without_a_common_node_are_refused() {
    let (_dir, a, b) = sqlite_stores().await;
    requirements_without_a_common_node_are_refused(a, b).await;
}

#[tokio::test]
async fn sqlite_lowered_limit_counts_high_slots() {
    let (_dir, a, b) = sqlite_stores().await;
    lowered_limit_counts_high_slots(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_blocked_rows_do_not_hide_runnable_jobs() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    blocked_rows_do_not_hide_runnable_jobs(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_requirements_without_a_common_node_are_refused() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    requirements_without_a_common_node_are_refused(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_lowered_limit_counts_high_slots() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    lowered_limit_counts_high_slots(a, b).await;
}

#[tokio::test]
async fn a_job_pinned_to_a_node_is_claimed_by_that_node_only() {
    let (_dir, a, b) = sqlite_stores().await;
    let pinned = enqueue(
        &a,
        JobKind::CacheSweep,
        JobPayload {
            node_id: Some("node-a".into()),
            ..Default::default()
        },
    )
    .await;
    // The unrouted claim never takes it, and another node skips it.
    assert!(b
        .claim_next_job(JobResourceClass::Network, "worker-b", 60)
        .await
        .unwrap()
        .is_none());
    assert!(claim_routed_job(&b, &request("node-b", "worker-b", 60, 4))
        .await
        .unwrap()
        .is_none());
    let claim = claim_routed_job(&a, &request("node-a", "worker-a", 60, 4))
        .await
        .unwrap()
        .expect("the pinned node claims it");
    assert_eq!(claim.job.id, pinned);
    assert_eq!(claim.job.kind, JobKind::CacheSweep);
}

#[tokio::test]
async fn an_instance_runs_only_where_an_up_guest_has_a_live_database_node() {
    let (_dir, store, _b) = sqlite_stores().await;
    let local = create_plugin_instance(&store, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let running =
        |now_ms: i64| instance_running_on_database_node(&store, local.id.as_str(), now_ms);
    assert!(!running(now_ms).await.unwrap(), "no deployment");
    assert!(
        !instance_running_on_database_node(&store, "not an id", now_ms)
            .await
            .unwrap()
    );
    let beat = |node: &'static str| {
        let store = store.clone();
        async move {
            crate::test_support::register_test_node(&store, node).await;
            crate::node_status::record_node_heartbeat(
                &store,
                node,
                &crate::node_status::NodeHeartbeat {
                    incarnation: "test".into(),
                    started_at: chrono::Utc::now().to_rfc3339(),
                    interval: Duration::from_secs(15),
                    cpu_millicores: 1000,
                    memory_bytes: None,
                    cpu_used_millicores: None,
                    memory_available_bytes: None,
                    files_dir_free_bytes: None,
                    cache: None,
                    public_origin: None,
                    budget_share: None,
                    gpu_model: None,
                },
            )
            .await
            .unwrap();
        }
    };
    deploy(&store, &local.id, "node-a", DeploymentStatus::Error).await;
    beat("node-a").await;
    assert!(!running(now_ms).await.unwrap(), "the guest is not up");
    // A branch with its own database runs it, but cannot run work that
    // needs the library's database.
    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::nodes::ActiveModel {
        node_id: Set("branch-c".into()),
        library_id: Set("library".into()),
        created_at: Set(now.clone()),
        incarnation: Set("test".into()),
        heartbeat_at: Set(now),
        software_version: Set("1.0.0".into()),
        schema_state: Set("current".into()),
        compatible: Set(1),
        target: Set(String::new()),
        labels_json: Set("[]".into()),
        kind: Set("branch".into()),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    deploy(&store, &local.id, "branch-c", DeploymentStatus::Healthy).await;
    beat("branch-c").await;
    assert!(!running(now_ms).await.unwrap(), "only on a branch");
    deploy(&store, &local.id, "node-b", DeploymentStatus::Running).await;
    assert!(
        !running(now_ms).await.unwrap(),
        "node-b never sent a heartbeat"
    );
    deploy(&store, &local.id, "node-a", DeploymentStatus::Healthy).await;
    assert!(running(now_ms).await.unwrap(), "up on a live node");
    let much_later = now_ms + 60 * 60 * 1000;
    assert!(
        !running(much_later).await.unwrap(),
        "the node's heartbeat went stale"
    );
}

/// Metadata providers are preferred for an acquire, never required: a
/// provider that runs with the `local` output is added, so the acquire goes
/// to a node with both; one deployed only elsewhere, or down, is left out.
#[tokio::test]
async fn acquires_prefer_nodes_that_run_the_metadata_providers() {
    const PROVIDER_KEY: &str = "path:file:///tmp/audnexus#audnexus";
    let (_dir, store, _other) = sqlite_stores().await;
    let bound: BTreeSet<String> = [LOCAL_KEY.to_string()].into();
    let providers: BTreeSet<String> = [PROVIDER_KEY.to_string()].into();
    let payload = JobPayload {
        title: Some("overlay".into()),
        ..Default::default()
    };
    let requires = || async {
        let hard = resolve_job_requirements(&store, JobKind::Acquire, &payload, &bound)
            .await
            .unwrap();
        prefer_metadata_providers(&store, JobKind::Acquire, hard, &providers)
            .await
            .unwrap()
    };

    // With no output deployed, a running provider alone routes the acquire.
    let provider = create_plugin_instance(&store, &operator(), PROVIDER_KEY, "")
        .await
        .unwrap();
    deploy(&store, &provider.id, "node-b", DeploymentStatus::Healthy).await;
    assert_eq!(requires().await, vec![provider.id.to_string()]);

    // The output lives on node A only: the provider cannot join it there,
    // so the acquire still goes where the output is, without the overlay.
    let local = create_plugin_instance(&store, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    deploy(&store, &local.id, "node-a", DeploymentStatus::Healthy).await;
    assert_eq!(requires().await, vec![local.id.to_string()]);

    // A provider deployed beside the output but down is left out too.
    deploy(&store, &provider.id, "node-a", DeploymentStatus::Error).await;
    assert_eq!(requires().await, vec![local.id.to_string()]);

    // Once it is up there, the acquire needs both, on node A.
    deploy(&store, &provider.id, "node-a", DeploymentStatus::Running).await;
    let mut expected = vec![local.id.to_string(), provider.id.to_string()];
    expected.sort();
    assert_eq!(requires().await, expected);
    assert!(node_can_run_job(&store, "node-a", &expected).await.unwrap());

    // No provider keys, no change.
    let hard = vec![local.id.to_string()];
    assert_eq!(
        prefer_metadata_providers(&store, JobKind::Acquire, hard.clone(), &BTreeSet::new())
            .await
            .unwrap(),
        hard
    );
}

/// An edition match runs only where the library database is, so a provider
/// that runs only on a branch with its own database is not preferred for it.
#[tokio::test]
async fn edition_matches_ignore_providers_on_a_branch_with_its_own_database() {
    const PROVIDER_KEY: &str = "path:file:///tmp/audnexus#audnexus";
    let (_dir, store, _other) = sqlite_stores().await;
    let now = chrono::Utc::now().to_rfc3339();
    crate::entities::nodes::ActiveModel {
        node_id: Set("branch-c".into()),
        library_id: Set("library".into()),
        created_at: Set(now.clone()),
        incarnation: Set("test".into()),
        heartbeat_at: Set(now),
        software_version: Set("1.0.0".into()),
        schema_state: Set("current".into()),
        compatible: Set(1),
        target: Set(String::new()),
        labels_json: Set("[]".into()),
        kind: Set("branch".into()),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    let providers: BTreeSet<String> = [PROVIDER_KEY.to_string()].into();
    let provider = create_plugin_instance(&store, &operator(), PROVIDER_KEY, "")
        .await
        .unwrap();
    let preferred = |kind| prefer_metadata_providers(&store, kind, Vec::new(), &providers);
    let known = || any_deployed_on_database_node(&store, &providers);
    let id = vec![provider.id.to_string()];

    deploy(&store, &provider.id, "branch-c", DeploymentStatus::Healthy).await;
    assert!(preferred(JobKind::EditionMatch).await.unwrap().is_empty());
    assert_eq!(preferred(JobKind::Acquire).await.unwrap(), id);
    assert!(!known().await.unwrap());

    deploy(&store, &provider.id, "node-a", DeploymentStatus::Healthy).await;
    assert_eq!(preferred(JobKind::EditionMatch).await.unwrap(), id);
    assert!(known().await.unwrap());
}

/// What an idle network worker's pass does costs no write: with nothing
/// queued, reclaiming leases and scan rows and asking for a job only read.
#[tokio::test]
async fn an_idle_claim_pass_writes_nothing() {
    for profile in crate::test_support::Profile::ALL {
        let library = crate::test_support::sqlite::memory(profile).await;
        let store = library.store();
        let writes = library.batch_sizes().len();
        assert_eq!(store.reclaim_expired_leases().await.unwrap(), 0);
        store
            .storage_scan_reclaim_terminal_page(None, 32)
            .await
            .unwrap();
        let claimed = claim_routed_job(store, &request("node-a", "network-0-a", 60, 4))
            .await
            .unwrap();
        assert!(claimed.is_none(), "{profile:?}");
        assert_eq!(
            library.batch_sizes().len(),
            writes,
            "an idle pass wrote ({profile:?})"
        );
    }
}
