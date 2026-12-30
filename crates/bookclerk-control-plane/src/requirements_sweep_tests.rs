//! The pending-job requirements sweep: two nodes, one database.
//!
//! Each scenario runs on two SQLite connections to one file and, when
//! `BOOKCLERK_TEST_POSTGRES_URL` is set, on two PostgreSQL pools.

use std::collections::BTreeSet;
use std::time::Duration;

use chrono::Utc;

use super::tests::{postgres_stores, postgres_tests_enabled};
use super::*;
use crate::models::{
    EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload, JobResourceClass, JobState, UserRole,
};
use crate::store::LibraryStore;

const LOCAL_KEY: &str = "path:file:///tmp/sweep-out#local";
const GRACE: Duration = Duration::from_secs(600);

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

fn bound() -> BTreeSet<String> {
    [LOCAL_KEY.to_string()].into()
}

/// Sets `instance`'s desired state on `node`, creating the row when absent,
/// and reports the guest healthy there.
async fn set_desired(
    store: &LibraryStore,
    instance: &PluginInstanceId,
    node: &str,
    desired: DesiredState,
) {
    let deployment = match load_deployment_for_node(store, instance, node)
        .await
        .unwrap()
    {
        Some(existing) => {
            replace_plugin_deployment(
                store,
                &operator(),
                &existing.deployment_id,
                existing.revision,
                desired,
                &uuid::Uuid::new_v4().to_string(),
            )
            .await
            .unwrap();
            existing
        }
        None => ensure_plugin_deployment(store, &ConfigActor::Bootstrap, instance, node, desired)
            .await
            .unwrap(),
    };
    upsert_observation(
        store,
        &DeploymentObservation {
            deployment_id: deployment.deployment_id,
            node_id: node.into(),
            incarnation: "test".into(),
            status: DeploymentStatus::Healthy,
            detail: String::new(),
            applied_config_revision: None,
            observed_at: Utc::now().to_rfc3339(),
        },
    )
    .await
    .unwrap();
}

/// Admits an acquire the way the daemon does: requirements resolved first.
async fn admit_acquire(store: &LibraryStore, title: &str) -> String {
    let payload = JobPayload {
        title: Some(title.into()),
        ..Default::default()
    };
    let requires = resolve_job_requirements(store, JobKind::Acquire, &payload, &bound())
        .await
        .unwrap();
    match store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                requires,
                ..payload
            },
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

async fn sweep(store: &LibraryStore, at: chrono::DateTime<Utc>) -> RequirementsSweepReport {
    sweep_from(store, "node-sweeper", at).await
}

/// [`sweep`], run by `sweeper`.
async fn sweep_from(
    store: &LibraryStore,
    sweeper: &str,
    at: chrono::DateTime<Utc>,
) -> RequirementsSweepReport {
    sweep_job_requirements(store, sweeper, &bound(), GRACE, at)
        .await
        .unwrap()
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// A `local` output deployed after admission is added to a pending acquire
/// at once, under a CAS that bumps the generation; a second sweep is a no-op.
async fn new_output_tightens_a_pending_acquire(store_a: LibraryStore, store_b: LibraryStore) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "tighten").await;
    let before = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(before.payload.requires, vec![first.id.to_string()]);

    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store_b, &second.id, "node-a", DesiredState::Present).await;
    let report = sweep(&store_b, Utc::now()).await;
    assert_eq!(report.rewritten, 1, "{report:?}");
    let after = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(
        after.payload.requires,
        sorted(vec![first.id.to_string(), second.id.to_string()])
    );
    assert_eq!(after.lease_generation, before.lease_generation + 1);
    assert_eq!(after.payload.requires_unsettled_since_ms, None);
    assert!(!sweep(&store_a, Utc::now()).await.changed());
}

/// A move that briefly leaves no common node marks the job unsettled but
/// does not fail it inside the grace period; once both outputs share a node
/// again the mark is cleared and the job is claimable.
async fn placement_move_inside_grace_keeps_the_job(store_a: LibraryStore, store_b: LibraryStore) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    set_desired(&store_a, &second.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "move").await;

    // The second output moves from A to B; the first follows later.
    set_desired(&store_b, &second.id, "node-b", DesiredState::Present).await;
    set_desired(&store_b, &second.id, "node-a", DesiredState::Absent).await;
    let start = Utc::now();
    let report = sweep(&store_b, start).await;
    assert_eq!(report.unsettled, 1, "{report:?}");
    let marked = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(marked.state, JobState::Pending);
    assert_eq!(
        marked.payload.requires_unsettled_since_ms,
        Some(start.timestamp_millis())
    );
    let later = start + chrono::Duration::seconds(300);
    let report = sweep(&store_a, later).await;
    assert_eq!((report.unsettled, report.failed), (1, 0), "{report:?}");
    let held = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(held.state, JobState::Pending);
    assert_eq!(held.lease_generation, marked.lease_generation, "no write");

    set_desired(&store_a, &first.id, "node-b", DesiredState::Present).await;
    set_desired(&store_a, &first.id, "node-a", DesiredState::Absent).await;
    let report = sweep(&store_b, later).await;
    assert_eq!(report.settled, 1, "{report:?}");
    let settled = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(settled.payload.requires_unsettled_since_ms, None);
    let claim = claim_routed_job(
        &store_b,
        &JobClaimRequest {
            resource_class: JobResourceClass::Network,
            node_id: "node-b",
            claimant: Claimant::Local,
            owner: "worker-b",
            lease_secs: 60,
            limits: JobClaimLimits {
                class: 4,
                plugin_instance: 4,
            },
            filter: None,
            node_bound: None,
        },
    )
    .await
    .unwrap()
    .expect("node B now runs both outputs");
    assert_eq!(claim.job.id, job);
}

/// Requirements that stay split past the grace period fail the job with a
/// clear reason, which frees its dedup key for a new admission.
async fn split_past_grace_fails_the_job(store_a: LibraryStore, store_b: LibraryStore) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    set_desired(&store_a, &second.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "split").await;
    set_desired(&store_b, &second.id, "node-b", DesiredState::Present).await;
    set_desired(&store_b, &second.id, "node-a", DesiredState::Absent).await;

    let start = Utc::now();
    assert_eq!(sweep(&store_a, start).await.unsettled, 1);
    let expired = start + chrono::Duration::from_std(GRACE).unwrap() + chrono::Duration::seconds(1);
    let report = sweep(&store_b, expired).await;
    assert_eq!(report.failed, 1, "{report:?}");
    assert_eq!(report.failed_jobs.len(), 1, "{report:?}");
    let failed = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.error_kind.as_deref(), Some(UNROUTABLE_ERROR_KIND));
    let message = failed.error_message.unwrap();
    assert!(message.contains("no node runs all"), "{message}");
    assert!(message.contains(first.id.as_str()), "{message}");

    // The same work can be queued again (it is refused at admission until
    // the outputs share a node, as before).
    set_desired(&store_a, &second.id, "node-a", DesiredState::Present).await;
    let again = admit_acquire(&store_b, "split").await;
    assert_ne!(again, job);
}

/// A required output retired everywhere is dropped only after the grace
/// period, after which any node may claim the job.
async fn retired_output_is_dropped_after_grace(store_a: LibraryStore, store_b: LibraryStore) {
    let local = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &local.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "retired").await;
    set_desired(&store_b, &local.id, "node-a", DesiredState::Absent).await;

    let start = Utc::now();
    assert_eq!(sweep(&store_a, start).await.unsettled, 1);
    assert_eq!(
        store_b
            .get_job(&job)
            .await
            .unwrap()
            .unwrap()
            .payload
            .requires,
        vec![local.id.to_string()],
        "kept inside the grace period"
    );
    let expired = start + chrono::Duration::from_std(GRACE).unwrap();
    let report = sweep(&store_b, expired).await;
    assert_eq!(report.rewritten, 1, "{report:?}");
    let rewritten = store_a.get_job(&job).await.unwrap().unwrap();
    assert!(rewritten.payload.requires.is_empty());
    assert_eq!(rewritten.state, JobState::Pending);
    let claimed = store_b
        .claim_next_job(JobResourceClass::Network, "worker-b", 60)
        .await
        .unwrap()
        .expect("unrouted now");
    assert_eq!(claimed.id, job);
}

/// The sweep's CAS loses to a claim taken after it read the row, and a
/// claimer that read the row before a sweep write loses to the sweep.
async fn sweep_writes_never_overwrite_a_claim(store_a: LibraryStore, store_b: LibraryStore) {
    let local = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &local.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "race").await;
    let read = store_b.get_job(&job).await.unwrap().unwrap();

    let claimed = store_a
        .claim_job_by_id(&job, read.lease_generation, "worker-a", 60)
        .await
        .unwrap();
    assert!(claimed.is_some());
    let cleared = JobPayload {
        requires: Vec::new(),
        ..read.payload.clone()
    };
    assert!(!store_b
        .rewrite_pending_job_payload(&job, read.lease_generation, &cleared)
        .await
        .unwrap());
    assert!(!store_b
        .fail_pending_job(&job, read.lease_generation, UNROUTABLE_ERROR_KIND, "x")
        .await
        .unwrap());
    let running = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(running.state, JobState::Running);
    assert_eq!(running.payload.requires, vec![local.id.to_string()]);

    // A second pending job: the sweep writes first, so a stale claim fails.
    let other = admit_acquire(&store_a, "race-2").await;
    let stale = store_b.get_job(&other).await.unwrap().unwrap();
    assert!(store_a
        .rewrite_pending_job_payload(&other, stale.lease_generation, &stale.payload)
        .await
        .unwrap());
    assert!(!store_b
        .rewrite_pending_job_payload(&other, stale.lease_generation, &stale.payload)
        .await
        .unwrap());
}

fn claim_request(node_id: &str) -> JobClaimRequest<'_> {
    JobClaimRequest {
        resource_class: JobResourceClass::Network,
        node_id,
        claimant: Claimant::Local,
        owner: "worker",
        lease_secs: 60,
        limits: JobClaimLimits {
            class: 4,
            plugin_instance: 4,
        },
        filter: None,
        node_bound: None,
    }
}

/// An output deployed where the job's recorded outputs are not leaves the
/// job unsettled, but the new output is recorded at once: the node that ran
/// the old set can no longer claim the job and skip it during the grace
/// period, and the job fails as unroutable once the grace period is over.
async fn unsettled_gain_is_recorded_inside_grace(store_a: LibraryStore, store_b: LibraryStore) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "gain").await;
    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store_b, &second.id, "node-b", DesiredState::Present).await;

    let start = Utc::now();
    let report = sweep(&store_b, start).await;
    assert_eq!((report.unsettled, report.failed), (1, 0), "{report:?}");
    let held = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(held.state, JobState::Pending);
    assert_eq!(
        held.payload.requires,
        sorted(vec![first.id.to_string(), second.id.to_string()])
    );
    assert_eq!(
        held.payload.requires_unsettled_since_ms,
        Some(start.timestamp_millis())
    );
    for node in ["node-a", "node-b"] {
        assert!(
            claim_routed_job(&store_a, &claim_request(node))
                .await
                .unwrap()
                .is_none(),
            "{node} does not run both outputs"
        );
    }
    // A later sweep inside the grace period writes nothing more.
    let later = start + chrono::Duration::seconds(300);
    let report = sweep(&store_a, later).await;
    assert_eq!((report.unsettled, report.lost), (1, 0), "{report:?}");
    let same = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(same.lease_generation, held.lease_generation, "no write");

    let expired = start + chrono::Duration::from_std(GRACE).unwrap();
    assert_eq!(sweep(&store_b, expired).await.failed, 1);
    let failed = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(failed.error_kind.as_deref(), Some(UNROUTABLE_ERROR_KIND));
}

/// A claimer that evaluated a candidate before the sweep rewrote its
/// requirements loses the claim instead of running the rewritten job on its
/// stale check; it claims the job once it evaluates the new record.
async fn claim_after_rewrite_uses_the_evaluated_generation(
    store_a: LibraryStore,
    store_b: LibraryStore,
) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "stale-claim").await;

    // Node A evaluates the candidate against its recorded requirements.
    let page = store_a
        .list_job_claim_candidates(JobResourceClass::Network, None, 16)
        .await
        .unwrap();
    let evaluated = page
        .jobs
        .into_iter()
        .find(|candidate| candidate.id == job)
        .expect("candidate");
    assert!(
        node_can_run_job(&store_a, "node-a", &evaluated.payload.requires)
            .await
            .unwrap()
    );

    // The sweep records an output deployed only on node B meanwhile.
    let second = create_plugin_instance(&store_b, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store_b, &second.id, "node-b", DesiredState::Present).await;
    assert_eq!(sweep(&store_b, Utc::now()).await.unsettled, 1);
    let rewritten = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(rewritten.lease_generation, evaluated.lease_generation + 1);
    assert!(
        !node_can_run_job(&store_a, "node-a", &rewritten.payload.requires)
            .await
            .unwrap()
    );

    assert!(store_a
        .claim_job_by_id(&job, evaluated.lease_generation, "worker-a", 60)
        .await
        .unwrap()
        .is_none());
    let still = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(still.state, JobState::Pending);
    assert_eq!(still.lease_generation, rewritten.lease_generation);

    // The fence is the generation alone: a claimer that read the current
    // record (and checked its requirements) claims it.
    let claimed = store_a
        .claim_job_by_id(&job, rewritten.lease_generation, "worker-a", 60)
        .await
        .unwrap()
        .expect("current generation claims");
    assert_eq!(claimed.state, JobState::Running);
}

/// Jobs that admission never routes (scans that are not pinned) are left
/// untouched.
async fn unrouted_scans_are_not_rewritten(store_a: LibraryStore, _store_b: LibraryStore) {
    let local = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &local.id, "node-a", DesiredState::Present).await;
    let scan = match store_a
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 256,
            run_after: None,
        })
        .await
        .unwrap()
    {
        EnqueueOutcome::Created { id } => id,
        other => panic!("{other:?}"),
    };
    let before = store_a.get_job(&scan).await.unwrap().unwrap();
    let report = sweep(&store_a, Utc::now()).await;
    assert_eq!(report.examined, 0, "{report:?}");
    let after = store_a.get_job(&scan).await.unwrap().unwrap();
    assert_eq!(after.lease_generation, before.lease_generation);
}

/// A cron fire whose instance is undeployed is held through the grace
/// period, then failed rather than left claimable by any node.
async fn undeployed_cron_fire_fails_after_grace(store_a: LibraryStore, store_b: LibraryStore) {
    let instance = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &instance.id, "node-a", DesiredState::Present).await;
    let cron = "0 * * * *";
    let cursor = ensure_cron_cursor(&store_a, instance.id.as_str(), cron, 0)
        .await
        .unwrap();
    let CronFireClaim::Claimed { job_id: Some(job) } = claim_cron_fire(
        &store_a,
        instance.id.as_str(),
        cron,
        cursor.last_fire_ms,
        3_600_000,
    )
    .await
    .unwrap() else {
        panic!("expected an admitted fire");
    };
    set_desired(&store_b, &instance.id, "node-a", DesiredState::Absent).await;

    let start = Utc::now();
    assert_eq!(sweep(&store_a, start).await.unsettled, 1);
    let held = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(held.payload.requires, vec![instance.id.to_string()]);
    let expired = start + chrono::Duration::from_std(GRACE).unwrap() + chrono::Duration::seconds(1);
    let report = sweep(&store_b, expired).await;
    assert_eq!(report.failed, 1, "{report:?}");
    let failed = store_a.get_job(&job).await.unwrap().unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.error_kind.as_deref(), Some(UNROUTABLE_ERROR_KIND));
    assert!(
        failed
            .error_message
            .as_deref()
            .is_some_and(|e| e.contains("deployed on no node")),
        "{:?}",
        failed.error_message
    );
}

/// Inserts a Branch node owned by a new user of `role`, with a live
/// credential.
async fn add_branch_node(store: &LibraryStore, node_id: &str, role: UserRole) {
    use crate::entities::{node_credentials, nodes};
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};

    let owner = store
        .create_user(role, Some(node_id), None)
        .await
        .unwrap()
        .id;
    let now = Utc::now().to_rfc3339();
    nodes::ActiveModel {
        node_id: Set(node_id.into()),
        library_id: Set("library".into()),
        created_at: Set(now.clone()),
        incarnation: Set("test".into()),
        heartbeat_at: Set(now.clone()),
        software_version: Set("1.0.0".into()),
        schema_state: Set("current".into()),
        compatible: Set(1),
        logical_cpus: Set(None),
        cpu_max_quota_us: Set(None),
        cpu_max_period_us: Set(None),
        memory_max_bytes: Set(None),
        memory_current_bytes: Set(None),
        memory_anon_bytes: Set(None),
        files_dir_free_bytes: Set(None),
        scratch_bytes: Set(None),
        target: Set(String::new()),
        labels_json: Set("[]".into()),
        kind: Set("branch".into()),
        owner_user_id: Set(Some(owner)),
        owner_confirmed: Set(1),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    node_credentials::ActiveModel {
        node_id: Set(node_id.into()),
        sign_public_key: Set(vec![1; 32]),
        box_public_key: Set(vec![2; 32]),
        link_id: Set(format!("link-{node_id}")),
        enrolled_at: Set(now),
        revoked_at: Set(None),
        last_connected_at: Set(None),
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// A cron fire whose instance runs only on a branch node owned by a member
/// user cannot be claimed by anyone, so it fails after the grace period;
/// one on an administrator's branch node stays routable.
async fn cron_fire_on_member_host_fails_after_grace(store_a: LibraryStore, store_b: LibraryStore) {
    add_branch_node(&store_a, "host-member", UserRole::Member).await;
    add_branch_node(&store_a, "host-admin", UserRole::Administrator).await;
    let mut jobs = Vec::new();
    for host in ["host-member", "host-admin"] {
        let instance = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, host)
            .await
            .unwrap();
        set_desired(&store_a, &instance.id, "node-a", DesiredState::Present).await;
        let cron = "0 * * * *";
        let cursor = ensure_cron_cursor(&store_a, instance.id.as_str(), cron, 0)
            .await
            .unwrap();
        let CronFireClaim::Claimed { job_id: Some(job) } = claim_cron_fire(
            &store_a,
            instance.id.as_str(),
            cron,
            cursor.last_fire_ms,
            3_600_000,
        )
        .await
        .unwrap() else {
            panic!("expected an admitted fire");
        };
        set_desired(&store_b, &instance.id, "node-a", DesiredState::Absent).await;
        set_desired(&store_b, &instance.id, host, DesiredState::Present).await;
        jobs.push(job);
    }

    let start = Utc::now();
    assert_eq!(sweep(&store_a, start).await.unsettled, 1);
    let expired = start + chrono::Duration::from_std(GRACE).unwrap() + chrono::Duration::seconds(1);
    let report = sweep(&store_b, expired).await;
    assert_eq!(report.failed, 1, "{report:?}");
    let member = store_a.get_job(&jobs[0]).await.unwrap().unwrap();
    assert_eq!(member.state, JobState::Failed);
    assert!(
        member
            .error_message
            .as_deref()
            .is_some_and(|e| e.contains("may run its jobs")),
        "{:?}",
        member.error_message
    );
    let admin = store_a.get_job(&jobs[1]).await.unwrap().unwrap();
    assert_eq!(admin.state, JobState::Pending);
}

/// A store sync whose storefront moved to a branch with its own database is
/// claimable nowhere, even when an administrator owns the branch, so it
/// fails after the grace period.
async fn store_sync_on_a_branch_fails_after_grace(store_a: LibraryStore, store_b: LibraryStore) {
    add_branch_node(&store_a, "host-admin", UserRole::Administrator).await;
    let store = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "store")
        .await
        .unwrap();
    set_desired(&store_a, &store.id, "node-a", DesiredState::Present).await;
    let EnqueueOutcome::Created { id } = store_a
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::PersonalSync,
            payload: JobPayload {
                account: Some("riley-acct".into()),
                title: Some("a-work".into()),
                plugin_instance_id: Some(store.id.as_str().to_owned()),
                requires: vec![store.id.as_str().to_owned()],
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 256,
            run_after: None,
        })
        .await
        .unwrap()
    else {
        panic!("expected a new job");
    };
    let start = Utc::now();
    sweep(&store_a, start).await;
    let job = store_a.get_job(&id).await.unwrap().unwrap();
    assert!(job.payload.requires_unsettled_since_ms.is_none());

    set_desired(&store_b, &store.id, "node-a", DesiredState::Absent).await;
    set_desired(&store_b, &store.id, "host-admin", DesiredState::Present).await;
    assert_eq!(sweep(&store_a, start).await.unsettled, 1);
    let expired = start + chrono::Duration::from_std(GRACE).unwrap() + chrono::Duration::seconds(1);
    assert_eq!(sweep(&store_b, expired).await.failed, 1);
    let job = store_a.get_job(&id).await.unwrap().unwrap();
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.error_kind.as_deref(), Some(UNROUTABLE_ERROR_KIND));
}

/// True for the test's node-bound output key, as the daemon's check is
/// for the first-party local destination.
fn is_local_key(key: &str) -> bool {
    key == LOCAL_KEY
}

/// A deployment committed on one node while the sweep has not yet run (its
/// lease held elsewhere) stops claims of a pending job on its old
/// requirements: the claim resolves them again, skips the job, and claims
/// it once the sweep has recorded the new output.
async fn a_claim_waits_for_the_sweep_after_a_deployment(
    store_a: LibraryStore,
    store_b: LibraryStore,
) {
    let first = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store_a, &first.id, "node-a", DesiredState::Present).await;
    let job = admit_acquire(&store_a, "gate").await;
    let second = create_plugin_instance(&store_a, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    // Deployed through the other node; no sweep has run.
    set_desired(&store_b, &second.id, "node-a", DesiredState::Present).await;
    let gated = JobClaimRequest {
        node_bound: Some(is_local_key),
        ..claim_request("node-a")
    };
    assert!(
        claim_routed_job(&store_a, &gated).await.unwrap().is_none(),
        "the job is not claimed on its pre-deployment requirements"
    );
    let pending = store_b.get_job(&job).await.unwrap().unwrap();
    assert_eq!(pending.state, JobState::Pending);
    assert_eq!(pending.payload.requires, vec![first.id.to_string()]);

    assert_eq!(sweep(&store_b, Utc::now()).await.rewritten, 1);
    let claim = claim_routed_job(&store_a, &gated)
        .await
        .unwrap()
        .expect("claimed once the sweep recorded the new output");
    assert_eq!(claim.job.id, job);
    assert_eq!(
        claim.job.payload.requires,
        sorted(vec![first.id.to_string(), second.id.to_string()])
    );
}

macro_rules! twin {
    ($scenario:ident, $sqlite:ident, $postgres:ident) => {
        #[tokio::test]
        async fn $sqlite() {
            let (_dir, a, b) = sqlite_stores().await;
            $scenario(a, b).await;
        }

        #[tokio::test]
        async fn $postgres() {
            if !postgres_tests_enabled() {
                return;
            }
            let (a, b) = postgres_stores().await;
            $scenario(a, b).await;
        }
    };
}

twin!(
    a_claim_waits_for_the_sweep_after_a_deployment,
    sqlite_a_claim_waits_for_the_sweep_after_a_deployment,
    postgres_a_claim_waits_for_the_sweep_after_a_deployment
);
twin!(
    new_output_tightens_a_pending_acquire,
    sqlite_new_output_tightens_a_pending_acquire,
    postgres_new_output_tightens_a_pending_acquire
);
twin!(
    placement_move_inside_grace_keeps_the_job,
    sqlite_placement_move_inside_grace_keeps_the_job,
    postgres_placement_move_inside_grace_keeps_the_job
);
twin!(
    split_past_grace_fails_the_job,
    sqlite_split_past_grace_fails_the_job,
    postgres_split_past_grace_fails_the_job
);
twin!(
    retired_output_is_dropped_after_grace,
    sqlite_retired_output_is_dropped_after_grace,
    postgres_retired_output_is_dropped_after_grace
);
twin!(
    sweep_writes_never_overwrite_a_claim,
    sqlite_sweep_writes_never_overwrite_a_claim,
    postgres_sweep_writes_never_overwrite_a_claim
);
twin!(
    unrouted_scans_are_not_rewritten,
    sqlite_unrouted_scans_are_not_rewritten,
    postgres_unrouted_scans_are_not_rewritten
);
twin!(
    unsettled_gain_is_recorded_inside_grace,
    sqlite_unsettled_gain_is_recorded_inside_grace,
    postgres_unsettled_gain_is_recorded_inside_grace
);
twin!(
    claim_after_rewrite_uses_the_evaluated_generation,
    sqlite_claim_after_rewrite_uses_the_evaluated_generation,
    postgres_claim_after_rewrite_uses_the_evaluated_generation
);
twin!(
    undeployed_cron_fire_fails_after_grace,
    sqlite_undeployed_cron_fire_fails_after_grace,
    postgres_undeployed_cron_fire_fails_after_grace
);
twin!(
    cron_fire_on_member_host_fails_after_grace,
    sqlite_cron_fire_on_member_host_fails_after_grace,
    postgres_cron_fire_on_member_host_fails_after_grace
);
twin!(
    store_sync_on_a_branch_fails_after_grace,
    sqlite_store_sync_on_a_branch_fails_after_grace,
    postgres_store_sync_on_a_branch_fails_after_grace
);

/// A job pinned to a node waits while the node heartbeats and fails as
/// unroutable once it has been silent for the grace period; a node that
/// never heartbeated fails its jobs at once. The heartbeat carries the
/// node's cache use.
#[tokio::test]
async fn pinned_job_of_a_silent_node_fails_after_grace() {
    let (_dir, store, _other) = sqlite_stores().await;
    let pin = |node: &str| JobPayload {
        node_id: Some(node.into()),
        ..Default::default()
    };
    let mut ids = Vec::new();
    for node in ["node-a", "node-gone"] {
        let outcome = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::CacheSweep,
                payload: pin(node),
                priority: 0,
                max_attempts: 3,
                max_pending: 16,
                run_after: None,
            })
            .await
            .unwrap();
        let EnqueueOutcome::Created { id } = outcome else {
            panic!("expected a new job: {outcome:?}");
        };
        ids.push(id);
    }
    let heartbeat = NodeHeartbeat {
        incarnation: "test".into(),
        started_at: Utc::now().to_rfc3339(),
        interval: NODE_HEARTBEAT_INTERVAL,
        cpu_millicores: 1000,
        memory_bytes: None,
        cpu_used_millicores: None,
        memory_available_bytes: None,
        files_dir_free_bytes: None,
        cache: Some(CacheUsage {
            bytes: 4096,
            budget_bytes: 1 << 30,
            swept_ms: Some(1_793_212_800_000),
        }),
        public_origin: None,
        budget_share: None,
        gpu_model: Some("NVIDIA GeForce RTX 4060".into()),
    };
    crate::test_support::register_test_node(&store, "node-a").await;
    let status = record_node_heartbeat(&store, "node-a", &heartbeat)
        .await
        .unwrap();
    assert_eq!(status.cache_bytes, Some(4096));
    let stored = load_node_status(&store, "node-a").await.unwrap().unwrap();
    assert_eq!(stored.cache_budget_bytes, Some(1 << 30));
    assert_eq!(stored.cache_swept_ms, Some(1_793_212_800_000));
    // A node that never wrote its runtime document offers the card it found.
    assert_eq!(stored.gpu_model.as_deref(), Some("NVIDIA GeForce RTX 4060"));
    assert!(stored.gpu_offered);
    // With the node's switch off the card is still reported, and withheld.
    crate::update_node_runtime(&store, &operator(), "node-a", |runtime| runtime.gpu = false)
        .await
        .unwrap();
    let withheld = record_node_heartbeat(&store, "node-a", &heartbeat)
        .await
        .unwrap();
    assert_eq!(withheld.gpu_model, heartbeat.gpu_model);
    assert!(!withheld.gpu_offered);
    // A node with no card offers none, whatever its switch says.
    crate::update_node_runtime(&store, &operator(), "node-a", |runtime| runtime.gpu = true)
        .await
        .unwrap();
    let none = NodeHeartbeat {
        gpu_model: None,
        ..heartbeat.clone()
    };
    let bare = record_node_heartbeat(&store, "node-a", &none)
        .await
        .unwrap();
    assert_eq!(bare.gpu_model, None);
    assert!(!bare.gpu_offered);
    record_node_heartbeat(&store, "node-a", &heartbeat)
        .await
        .unwrap();

    let now = Utc::now();
    let report = sweep(&store, now).await;
    assert_eq!(report.examined, 2);
    assert_eq!(report.failed, 1, "the node that never heartbeated");
    let live = store.get_job(&ids[0]).await.unwrap().unwrap();
    assert_eq!(live.state, JobState::Pending);
    let gone = store.get_job(&ids[1]).await.unwrap().unwrap();
    assert_eq!(gone.state, JobState::Failed);
    assert_eq!(gone.error_kind.as_deref(), Some(UNROUTABLE_ERROR_KIND));

    let later = now + chrono::Duration::from_std(GRACE).unwrap();
    assert_eq!(sweep(&store, later).await.failed, 1);
    let silent = store.get_job(&ids[0]).await.unwrap().unwrap();
    assert_eq!(silent.state, JobState::Failed);
    assert!(silent
        .error_message
        .as_deref()
        .is_some_and(|reason| reason.contains("node-a")));
}

/// A node's own sweep never fails the work pinned to it for the node's
/// silence: started again after a long stop, it may sweep before its first
/// heartbeat.
#[tokio::test]
async fn a_node_never_fails_its_own_pinned_job_for_silence() {
    let (_dir, store, _other) = sqlite_stores().await;
    let outcome = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::CacheSweep,
            payload: JobPayload {
                node_id: Some("node-a".into()),
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 16,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = outcome else {
        panic!("expected a new job: {outcome:?}");
    };
    let report = sweep_from(&store, "node-a", Utc::now()).await;
    assert_eq!((report.examined, report.failed), (1, 0), "{report:?}");
    let job = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(job.state, JobState::Pending);
    // Another node's sweep still fails it.
    assert_eq!(sweep(&store, Utc::now()).await.failed, 1);
}

/// A job pinned to a live node still has its requirements reconciled: an
/// output deployed after admission is added to it as to any other job.
#[tokio::test]
async fn a_live_pinned_job_still_has_its_requirements_reconciled() {
    let (_dir, store, _other) = sqlite_stores().await;
    let first = create_plugin_instance(&store, &operator(), LOCAL_KEY, "")
        .await
        .unwrap();
    set_desired(&store, &first.id, "node-a", DesiredState::Present).await;
    let payload = JobPayload {
        title: Some("pinned".into()),
        node_id: Some("node-a".into()),
        ..Default::default()
    };
    let requires = resolve_job_requirements(&store, JobKind::Acquire, &payload, &bound())
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                requires,
                ..payload
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 16,
            run_after: None,
        })
        .await
        .unwrap()
    else {
        panic!("expected a new job");
    };
    let heartbeat = NodeHeartbeat {
        incarnation: "test".into(),
        started_at: Utc::now().to_rfc3339(),
        interval: NODE_HEARTBEAT_INTERVAL,
        cpu_millicores: 1000,
        memory_bytes: None,
        cpu_used_millicores: None,
        memory_available_bytes: None,
        files_dir_free_bytes: None,
        cache: None,
        public_origin: None,
        budget_share: None,
        gpu_model: None,
    };
    crate::test_support::register_test_node(&store, "node-a").await;
    record_node_heartbeat(&store, "node-a", &heartbeat)
        .await
        .unwrap();

    let second = create_plugin_instance(&store, &operator(), LOCAL_KEY, "second")
        .await
        .unwrap();
    set_desired(&store, &second.id, "node-a", DesiredState::Present).await;
    let report = sweep(&store, Utc::now()).await;
    assert_eq!(report.rewritten, 1, "{report:?}");
    let after = store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(after.state, JobState::Pending);
    assert_eq!(
        after.payload.requires,
        sorted(vec![first.id.to_string(), second.id.to_string()])
    );
}
