//! Trust predicate, filtered claims, handoff re-check, and the scan planner.
//!
//! Each scenario runs on two SQLite connections to one file (the owner
//! node's worker and the connection serving a Host) and, when
//! `BOOKCLERK_TEST_POSTGRES_URL` is set, on two PostgreSQL pools.

use sea_orm::sea_query::Expr;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};

use super::tests::{postgres_stores, postgres_tests_enabled};
use super::*;
use crate::entities::{accounts, jobs, node_credentials, nodes};
use crate::error::LibraryError;
use crate::models::{
    EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload, JobResourceClass, JobState, UserRole,
    UserStatus,
};
use crate::store::LibraryStore;

const PLUGIN: &str = "path:file:///tmp/store#store";
const OTHER_PLUGIN: &str = "path:file:///tmp/other#other";
const HOST: &str = "host-riley";

async fn sqlite_stores() -> (tempfile::TempDir, LibraryStore, LibraryStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let open = |path: std::path::PathBuf| async move {
        let db = bookclerk_plugin_database_sqlite::open_library(&path)
            .await
            .expect("open sqlite file");
        LibraryStore::from_connection(db)
    };
    let a = open(path.clone()).await;
    let b = open(path).await;
    (dir, a, b)
}

fn request<'a>(node_id: &'a str, claimant: Claimant, owner: &'a str) -> JobClaimRequest<'a> {
    JobClaimRequest {
        resource_class: JobResourceClass::Network,
        node_id,
        claimant,
        owner,
        lease_secs: 60,
        limits: JobClaimLimits {
            class: 8,
            plugin_instance: 8,
        },
        filter: None,
        node_bound: None,
    }
}

async fn user(store: &LibraryStore, role: UserRole, name: &str) -> i64 {
    store.create_user(role, Some(name), None).await.unwrap().id
}

async fn add_account(store: &LibraryStore, plugin_key: &str, account_id: &str, scan: bool) {
    let now = chrono::Utc::now().to_rfc3339();
    accounts::ActiveModel {
        plugin_key: Set(plugin_key.into()),
        account_id: Set(account_id.into()),
        marketplace: Set("us".into()),
        label: Set(None),
        scan_enabled: Set(i64::from(scan)),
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

/// Links `(plugin_key, account_id)` to `user_id` through a local identity.
async fn link(store: &LibraryStore, user_id: i64, plugin_key: &str, account_id: &str) {
    let identity = store
        .ensure_local_portal_identity(user_id, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, plugin_key, account_id, "test")
        .await
        .unwrap();
}

/// Inserts a node row of `kind` owned by `owner`, with a live credential
/// when it is a Host.
async fn add_node(store: &LibraryStore, node_id: &str, kind: &str, owner: Option<i64>) {
    let now = chrono::Utc::now().to_rfc3339();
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
        kind: Set(kind.into()),
        owner_user_id: Set(owner),
        owner_confirmed: Set(1),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    if kind == "branch" {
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
}

async fn scan(store: &LibraryStore, account: Option<&str>) -> String {
    match store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload {
                account: account.map(str::to_string),
                ..Default::default()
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

async fn claim(store: &LibraryStore, node: &str, claimant: Claimant) -> Option<RoutedJobClaim> {
    claim_routed_job(store, &request(node, claimant, node))
        .await
        .unwrap()
}

async fn finish(store: &LibraryStore, claimed: &RoutedJobClaim) {
    let fence = claimed.job.fence().unwrap();
    assert!(store.complete_job(&fence, None).await.unwrap());
    release_permits(store, &claimed.permits).await.unwrap();
}

/// A Member's Host claims only its owner's account. Another user's job and
/// a scan-all are refused until the owner is promoted and confirms the branch,
/// then both are claimed.
async fn host_trust_follows_its_owners_role(owner_db: LibraryStore, host_db: LibraryStore) {
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    add_account(&owner_db, PLUGIN, "riley-acct", true).await;
    add_account(&owner_db, PLUGIN, "sam-acct", true).await;
    link(&owner_db, riley, PLUGIN, "riley-acct").await;
    link(&owner_db, sam, PLUGIN, "sam-acct").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;

    let all = scan(&owner_db, None).await;
    let sams = scan(&owner_db, Some("sam-acct")).await;
    let rileys = scan(&owner_db, Some("riley-acct")).await;

    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::OwnedBy(riley)
    );
    let first = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("the host claims its owner's account");
    assert_eq!(first.job.id, rileys);
    assert!(
        claim(&host_db, HOST, Claimant::Remote).await.is_none(),
        "another user's job and the scan-all are refused"
    );
    // Handoff of the trusted job keeps the claim.
    let kept = handoff_routed_job(&host_db, &request(HOST, Claimant::Remote, HOST), first)
        .await
        .unwrap()
        .expect("still trusted at handoff");
    finish(&host_db, &kept).await;

    // It joined as a Member's branch: a promotion alone widens nothing.
    nodes::Entity::update_many()
        .col_expr(nodes::Column::OwnerConfirmed, Expr::value(0_i64))
        .filter(nodes::Column::NodeId.eq(HOST))
        .exec(owner_db.db())
        .await
        .unwrap();
    assert!(matches!(
        confirm_branch(&owner_db, HOST, Some(riley)).await,
        Err(LibraryError::Invalid(_))
    ));
    owner_db
        .set_user_role(riley, UserRole::Administrator)
        .await
        .unwrap();
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::OwnedBy(riley)
    );
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
    assert!(
        matches!(
            confirm_branch(&owner_db, HOST, Some(sam)).await,
            Err(LibraryError::Forbidden(_))
        ),
        "only its owner or the operator confirms it"
    );
    confirm_branch(&owner_db, HOST, Some(riley)).await.unwrap();
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::All
    );
    let mut claimed = Vec::new();
    while let Some(next) = claim(&host_db, HOST, Claimant::Remote).await {
        claimed.push(next.job.id.clone());
        finish(&host_db, &next).await;
    }
    claimed.sort();
    let mut expected = vec![all, sams];
    expected.sort();
    assert_eq!(claimed, expected, "confirmed, the host claims both");
}

/// A demotion that lands after the claim but before handoff denies: the job
/// returns to pending with no attempt spent and its permits released, and
/// the shared node then runs it.
async fn demotion_before_handoff_denies(owner_db: LibraryStore, host_db: LibraryStore) {
    let riley = user(&owner_db, UserRole::Administrator, "Riley").await;
    add_account(&owner_db, PLUGIN, "sam-acct", true).await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let job = scan(&owner_db, Some("sam-acct")).await;

    let host_request = request(HOST, Claimant::Remote, HOST);
    let claimed = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("an Administrator's host claims any job");
    assert_eq!(claimed.job.id, job);
    assert_eq!(claimed.job.attempt_count, 1);

    owner_db
        .set_user_role(riley, UserRole::Member)
        .await
        .unwrap();
    let handed = handoff_routed_job(&host_db, &host_request, claimed.clone())
        .await
        .unwrap();
    assert!(handed.is_none(), "demotion before handoff denies");

    let row = owner_db.get_job(&job).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Pending);
    assert_eq!(row.attempt_count, 0, "a refused handoff spends no attempt");
    assert!(row.lease_owner.is_none());
    for permit in &claimed.permits {
        assert!(
            live_permits(&owner_db, &permit.semaphore, 8)
                .await
                .unwrap()
                .is_empty(),
            "{} was released",
            permit.semaphore
        );
    }
    // The refused claimer's fence is dead.
    let stale = claimed.job.fence().unwrap();
    assert!(!host_db.complete_job(&stale, None).await.unwrap());
    assert!(!host_db.release_job_claim(&stale, false).await.unwrap());

    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
    let local = claim(&owner_db, "node-owner", Claimant::Local)
        .await
        .expect("the shared node's worker runs it");
    assert_eq!(local.job.id, job);
    assert_eq!(local.job.attempt_count, 1);
}

/// Handoff requires the claim to still own the job's running lease: a claim
/// presented under another worker's owner, a claim whose lease expired, a
/// claim reclaimed by another node, and a finished claim hand nothing over,
/// and only the expired claim's own row and permits are released.
async fn stale_claim_handoff_denies(owner_db: LibraryStore, host_db: LibraryStore) {
    let riley = user(&owner_db, UserRole::Administrator, "Riley").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let job = scan(&owner_db, Some("acct")).await;
    let host_request = request(HOST, Claimant::Remote, HOST);

    let claimed = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("an Administrator's host claims any job");
    // Another worker's request may not take, or release, this claim.
    let other = request(HOST, Claimant::Remote, "other-worker");
    assert!(handoff_routed_job(&host_db, &other, claimed.clone())
        .await
        .unwrap()
        .is_none());
    let row = owner_db.get_job(&job).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Running);
    assert_eq!(row.fence(), claimed.job.fence(), "the row is left alone");
    for permit in &claimed.permits {
        assert_eq!(
            live_permits(&owner_db, &permit.semaphore, 8)
                .await
                .unwrap()
                .len(),
            1,
            "{} is still held",
            permit.semaphore
        );
    }

    // An expired lease hands nothing over; its own fence releases the row.
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::LeaseExpiresAt,
            Expr::value(Some(
                (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
            )),
        )
        .filter(jobs::Column::Id.eq(job.as_str()))
        .exec(owner_db.db())
        .await
        .unwrap();
    assert!(handoff_routed_job(&host_db, &host_request, claimed.clone())
        .await
        .unwrap()
        .is_none());
    let row = owner_db.get_job(&job).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Pending);
    assert_eq!(row.attempt_count, 0);

    // Once another node holds the job, the old claim hands nothing over and
    // does not disturb the new holder.
    let local = claim(&owner_db, "node-owner", Claimant::Local)
        .await
        .expect("the shared node's worker claims it");
    assert!(handoff_routed_job(&host_db, &host_request, claimed.clone())
        .await
        .unwrap()
        .is_none());
    let row = owner_db.get_job(&job).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Running);
    assert_eq!(row.fence(), local.job.fence());
    for permit in &local.permits {
        assert_eq!(
            live_permits(&owner_db, &permit.semaphore, 8)
                .await
                .unwrap()
                .len(),
            1,
            "{} is still held by the new claim",
            permit.semaphore
        );
    }

    // A finished claim hands nothing over either.
    finish(&owner_db, &local).await;
    let request_local = request("node-owner", Claimant::Local, "node-owner");
    assert!(handoff_routed_job(&owner_db, &request_local, local)
        .await
        .unwrap()
        .is_none());
    let row = owner_db.get_job(&job).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Succeeded);
}

/// Nodes that are trusted with nothing: an unknown remote node, a Host with
/// no owner, a disabled owner, and a revoked credential. A shared node is
/// trusted with everything.
async fn untrusted_nodes_claim_nothing(owner_db: LibraryStore, host_db: LibraryStore) {
    // Another Owner, so Riley is not the last one and may be disabled.
    user(&owner_db, UserRole::Owner, "Olive").await;
    let riley = user(&owner_db, UserRole::Owner, "Riley").await;
    add_account(&owner_db, PLUGIN, "acct", true).await;
    link(&owner_db, riley, PLUGIN, "acct").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    add_node(&owner_db, "host-orphan", "branch", None).await;
    add_node(&owner_db, "shared-node", "shared", None).await;
    scan(&owner_db, Some("acct")).await;

    for (node, claimant) in [
        ("nobody", Claimant::Remote),
        ("", Claimant::Remote),
        ("host-orphan", Claimant::Remote),
    ] {
        assert_eq!(
            node_trust(&host_db, node, claimant).await.unwrap(),
            NodeTrust::Nothing,
            "{node}"
        );
        assert!(claim(&host_db, node, claimant).await.is_none(), "{node}");
    }
    assert_eq!(
        node_trust(&host_db, "shared-node", Claimant::Remote)
            .await
            .unwrap(),
        NodeTrust::All
    );
    // A Host row is judged by its owner whichever way it claims.
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Local).await.unwrap(),
        NodeTrust::All
    );

    owner_db
        .set_user_status(riley, UserStatus::Disabled)
        .await
        .unwrap();
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::Nothing
    );
    owner_db
        .set_user_status(riley, UserStatus::Active)
        .await
        .unwrap();
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::All
    );
    node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::RevokedAt,
            Expr::value(Some(chrono::Utc::now().to_rfc3339())),
        )
        .filter(node_credentials::Column::NodeId.eq(HOST))
        .exec(owner_db.db())
        .await
        .unwrap();
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::Nothing
    );
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
}

/// Jobs a Member's Host is never trusted with, even for its owner's account.
async fn scoped_trust_refuses_unowned_secrets(owner_db: LibraryStore, host_db: LibraryStore) {
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    add_account(&owner_db, PLUGIN, "shared-id", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "shared-id", true).await;
    link(&owner_db, riley, PLUGIN, "shared-id").await;
    link(&owner_db, sam, OTHER_PLUGIN, "shared-id").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let trust = node_trust(&host_db, HOST, Claimant::Remote).await.unwrap();
    assert_eq!(trust, NodeTrust::OwnedBy(riley));

    let job = |kind: JobKind, payload: JobPayload| crate::models::JobRecord {
        id: "j".into(),
        kind,
        state: JobState::Pending,
        priority: 0,
        resource_class: JobResourceClass::Network,
        payload,
        progress: None,
        attempt_count: 0,
        max_attempts: 3,
        run_after: chrono::Utc::now(),
        lease_owner: None,
        lease_expires_at: None,
        lease_generation: 0,
        trace_parent: None,
        dedup_key: String::new(),
        error_kind: None,
        error_message: None,
        cancel_requested: false,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        started_at: None,
        finished_at: None,
    };
    let account = |id: &str| JobPayload {
        account: Some(id.into()),
        ..Default::default()
    };
    // The id is held on two plugins, one of them Sam's: the job would touch both.
    assert!(
        !job_trusted(&host_db, &trust, &job(JobKind::Scan, account("shared-id")))
            .await
            .unwrap()
    );
    accounts::Entity::delete_many()
        .filter(accounts::Column::PluginKey.eq(OTHER_PLUGIN))
        .exec(owner_db.db())
        .await
        .unwrap();
    assert!(
        job_trusted(&host_db, &trust, &job(JobKind::Scan, account("shared-id")))
            .await
            .unwrap()
    );
    assert!(job_trusted(
        &host_db,
        &trust,
        &job(JobKind::Acquire, account("shared-id"))
    )
    .await
    .unwrap());
    // The executor matches an account needle by id or label, ignoring
    // case, so Sam's `SHARED-ID` or an account labeled `shared-id` would be
    // touched too.
    for (id, label) in [("SHARED-ID", None), ("sam-other", Some("Shared-Id"))] {
        add_account(&owner_db, OTHER_PLUGIN, id, true).await;
        if let Some(label) = label {
            accounts::Entity::update_many()
                .col_expr(accounts::Column::Label, Expr::value(label))
                .filter(accounts::Column::AccountId.eq(id))
                .exec(owner_db.db())
                .await
                .unwrap();
        }
        link(&owner_db, sam, OTHER_PLUGIN, id).await;
        assert!(
            !job_trusted(&host_db, &trust, &job(JobKind::Scan, account("shared-id")))
                .await
                .unwrap(),
            "{id} {label:?}"
        );
        accounts::Entity::delete_many()
            .filter(accounts::Column::PluginKey.eq(OTHER_PLUGIN))
            .exec(owner_db.db())
            .await
            .unwrap();
    }
    let refused = [
        job(JobKind::Scan, JobPayload::default()),
        job(JobKind::Acquire, JobPayload::default()),
        job(JobKind::Scan, account("unknown")),
        job(
            JobKind::Scan,
            JobPayload {
                plugin_instance_id: Some("pi_pinned".into()),
                ..account("shared-id")
            },
        ),
        job(
            JobKind::Acquire,
            JobPayload {
                requires: vec!["pi_local".into()],
                ..account("shared-id")
            },
        ),
        job(JobKind::ListenSync, JobPayload::default()),
        job(JobKind::IntegrationScan, JobPayload::default()),
        job(JobKind::PluginCopy, JobPayload::default()),
        job(JobKind::Invalid, account("shared-id")),
    ];
    // The position, not the payload: a payload names an account, and a failed
    // assertion prints its message.
    for (position, item) in refused.iter().enumerate() {
        assert!(
            !job_trusted(&host_db, &trust, item).await.unwrap(),
            "refused job {position}: {:?}",
            item.kind
        );
    }
}

/// More untrusted jobs than one claim page queued ahead of a trusted one do
/// not hide it: untrusted rows are skipped and paging continues.
async fn untrusted_window_does_not_hide_trusted_jobs(
    owner_db: LibraryStore,
    host_db: LibraryStore,
) {
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let ahead = ROUTED_CLAIM_CANDIDATES + 1;
    for n in 0..ahead {
        let account = format!("sam-{n}");
        add_account(&owner_db, PLUGIN, &account, true).await;
        link(&owner_db, sam, PLUGIN, &account).await;
        scan(&owner_db, Some(&account)).await;
    }
    add_account(&owner_db, PLUGIN, "riley-1", true).await;
    link(&owner_db, riley, PLUGIN, "riley-1").await;
    let riley_job = scan(&owner_db, Some("riley-1")).await;

    let claimed = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("the trusted job past the first page is claimed");
    assert_eq!(claimed.job.id, riley_job);
    finish(&host_db, &claimed).await;
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
}

/// Scan-all is split per scan-enabled account for operators, Owners and
/// Administrators; anyone else scans only what they own.
async fn scan_planner_splits_and_scopes(owner_db: LibraryStore, host_db: LibraryStore) {
    user(&owner_db, UserRole::Owner, "Olive").await;
    let admin = user(&owner_db, UserRole::Administrator, "Ada").await;
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;

    // With nothing to scan, a privileged scan stays one unsplit job.
    let empty = plan_scan(&host_db, ScanRequester::Operator, None, None)
        .await
        .unwrap();
    assert_eq!(empty.len(), 1);
    assert!(empty[0].account.is_none());
    assert!(plan_scan(&host_db, ScanRequester::User(riley), None, None)
        .await
        .unwrap()
        .is_empty());

    add_account(&owner_db, PLUGIN, "a1", true).await;
    add_account(&owner_db, PLUGIN, "a2", true).await;
    add_account(&owner_db, PLUGIN, "a3", false).await;
    add_account(&owner_db, PLUGIN, "shared", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "shared", true).await;
    link(&owner_db, riley, PLUGIN, "a1").await;
    link(&owner_db, riley, PLUGIN, "a3").await;
    link(&owner_db, riley, PLUGIN, "shared").await;
    link(&owner_db, sam, PLUGIN, "a2").await;
    link(&owner_db, sam, OTHER_PLUGIN, "shared").await;

    let accounts_of = |plan: Vec<JobPayload>| -> Vec<String> {
        plan.into_iter()
            .map(|payload| payload.account.expect("split per account"))
            .collect()
    };
    for requester in [ScanRequester::Operator, ScanRequester::User(admin)] {
        let plan = plan_scan(&host_db, requester, None, None).await.unwrap();
        assert_eq!(accounts_of(plan), vec!["a1", "a2", "shared"]);
    }
    // Riley: a1 only (a3 is not scan-enabled; `shared` is also Sam's elsewhere).
    let plan = plan_scan(&host_db, ScanRequester::User(riley), None, None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a1"]);
    let plan = plan_scan(&host_db, ScanRequester::User(sam), None, None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a2"]);

    // A named account: explicit, so scan_enabled does not matter, but it must be theirs.
    let plan = plan_scan(&host_db, ScanRequester::User(riley), Some("a3"), None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a3"]);
    for named in ["a2", "shared", "missing"] {
        let err = plan_scan(&host_db, ScanRequester::User(riley), Some(named), None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Forbidden(_)), "{named}: {err}");
    }
    let plan = plan_scan(&host_db, ScanRequester::User(admin), Some("a2"), None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a2"]);

    // An Owner can turn library-wide scans off for the Administrator, who
    // then scans only the accounts linked to them, like a Member.
    let mut overrides = crate::AdminControlOverrides::default();
    overrides.set(crate::AdminControl::LibraryScan, Some(false));
    crate::set_admin_control_overrides(&owner_db, admin, overrides)
        .await
        .unwrap();
    assert!(plan_scan(&host_db, ScanRequester::User(admin), None, None)
        .await
        .unwrap()
        .is_empty());
    let err = plan_scan(&host_db, ScanRequester::User(admin), Some("a2"), None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");
    // An account linked to them still scans, named or not.
    add_account(&owner_db, PLUGIN, "a4", true).await;
    link(&owner_db, admin, PLUGIN, "a4").await;
    let plan = plan_scan(&host_db, ScanRequester::User(admin), None, None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a4"]);
    let plan = plan_scan(&host_db, ScanRequester::User(admin), Some("a4"), None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a4"]);
    // Out of the unnamed scans below again.
    owner_db
        .set_scan_enabled(PLUGIN, "a4", false)
        .await
        .unwrap();
    crate::set_admin_control_overrides(&owner_db, admin, crate::AdminControlOverrides::default())
        .await
        .unwrap();

    // Promotion widens the plan; disabling refuses it.
    owner_db
        .set_user_role(riley, UserRole::Owner)
        .await
        .unwrap();
    let plan = plan_scan(&host_db, ScanRequester::User(riley), None, None)
        .await
        .unwrap();
    assert_eq!(accounts_of(plan), vec!["a1", "a2", "shared"]);
    owner_db
        .set_user_status(riley, UserStatus::Disabled)
        .await
        .unwrap();
    let err = plan_scan(&host_db, ScanRequester::User(riley), None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");
    let err = plan_scan(&host_db, ScanRequester::User(9_999), None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");

    // Each planned job is a separate scan that a trusted Host can claim.
    for payload in plan_scan(&host_db, ScanRequester::Operator, None, None)
        .await
        .unwrap()
    {
        let outcome = owner_db
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Scan,
                payload,
                priority: 0,
                max_attempts: 3,
                max_pending: 256,
                run_after: None,
            })
            .await
            .unwrap();
        assert!(matches!(outcome, EnqueueOutcome::Created { .. }));
    }
    let pending = jobs::Entity::find()
        .filter(jobs::Column::State.eq("pending"))
        .all(owner_db.db())
        .await
        .unwrap();
    assert_eq!(pending.len(), 3);
}

/// A pending job record of `kind` with `payload`, as a claim reads it.
fn record(kind: JobKind, payload: JobPayload) -> crate::models::JobRecord {
    crate::models::JobRecord {
        id: "j".into(),
        kind,
        state: JobState::Pending,
        priority: 0,
        resource_class: JobResourceClass::Network,
        payload,
        progress: None,
        attempt_count: 0,
        max_attempts: 3,
        run_after: chrono::Utc::now(),
        lease_owner: None,
        lease_expires_at: None,
        lease_generation: 0,
        trace_parent: None,
        dedup_key: String::new(),
        error_kind: None,
        error_message: None,
        cancel_requested: false,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        started_at: None,
        finished_at: None,
    }
}

/// Writes a library row of `product_id` with `asin` for `account_id`.
async fn add_book(store: &LibraryStore, account_id: &str, product_id: &str, asin: &str) {
    store
        .scope(PLUGIN, "test")
        .upsert_book(&crate::store::NewBook {
            product_id: product_id.into(),
            plugin_key: PLUGIN.into(),
            source: "test".into(),
            account_id: account_id.into(),
            asin: Some(asin.into()),
            isbn: None,
            marketplace: "us".into(),
            title: format!("Title {product_id}"),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
}

/// An acquire payload naming `account` and `title`.
fn acquire(account: Option<&str>, title: Option<&str>) -> JobPayload {
    JobPayload {
        account: account.map(str::to_string),
        title: title.map(str::to_string),
        ..Default::default()
    }
}

/// A Member's Host takes an acquire only when it names an account of its
/// owner's, never a forced or PDF-only one, and the acquire planner names
/// that account for a Member's title so the Host can take it.
async fn acquires_are_trusted_and_planned_per_item(owner_db: LibraryStore, host_db: LibraryStore) {
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    let admin = user(&owner_db, UserRole::Administrator, "Ada").await;
    add_account(&owner_db, PLUGIN, "a1", true).await;
    add_account(&owner_db, PLUGIN, "a2", true).await;
    link(&owner_db, riley, PLUGIN, "a1").await;
    link(&owner_db, sam, PLUGIN, "a2").await;
    add_book(&owner_db, "a1", "r1", "B0RILEY").await;
    add_book(&owner_db, "a2", "s1", "B0SAM").await;
    add_book(&owner_db, "a1", "x1", "B0BOTH").await;
    add_book(&owner_db, "a2", "x2", "B0BOTH").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    add_node(&owner_db, "host-ownerless", "branch", None).await;
    let trust = node_trust(&host_db, HOST, Claimant::Remote).await.unwrap();
    assert_eq!(trust, NodeTrust::OwnedBy(riley));

    let key = |account: &str| (PLUGIN.to_string(), account.to_string());
    let items = |payload: JobPayload| {
        let host_db = host_db.clone();
        async move {
            job_item_accounts(&host_db, &record(JobKind::Acquire, payload))
                .await
                .unwrap()
        }
    };
    let both: std::collections::BTreeSet<AccountKey> = [key("a1"), key("a2")].into();
    assert_eq!(
        items(acquire(None, Some("b0riley"))).await,
        Some([key("a1")].into())
    );
    assert_eq!(
        items(acquire(None, Some("B0BOTH"))).await,
        Some(both.clone())
    );
    assert_eq!(items(acquire(None, None)).await, Some(both));
    assert_eq!(
        items(acquire(None, Some("missing"))).await,
        Some(std::collections::BTreeSet::new())
    );
    assert_eq!(
        items(acquire(Some("a1"), Some("B0BOTH"))).await,
        Some([key("a1")].into())
    );
    assert_eq!(
        job_item_accounts(&host_db, &record(JobKind::Scan, JobPayload::default()))
            .await
            .unwrap(),
        None
    );

    let trusted = |payload: JobPayload| {
        let host_db = host_db.clone();
        let trust = trust.clone();
        async move {
            job_trusted(&host_db, &trust, &record(JobKind::Acquire, payload))
                .await
                .unwrap()
        }
    };
    assert!(trusted(acquire(Some("a1"), Some("B0RILEY"))).await);
    assert!(trusted(acquire(Some("a1"), None)).await);
    assert!(trusted(acquire(Some("a1"), Some("B0BOTH"))).await);
    for refused in [
        acquire(None, Some("B0RILEY")),
        acquire(None, Some("B0SAM")),
        acquire(None, Some("B0BOTH")),
        acquire(None, None),
        acquire(None, Some("missing")),
        acquire(Some("a2"), None),
    ] {
        assert!(!trusted(refused.clone()).await, "{refused:?}");
    }

    // Forced, PDF-only, paced and fill acquires run only where the library
    // lives.
    let forced = record(
        JobKind::Acquire,
        JobPayload {
            force: true,
            ..acquire(Some("a1"), None)
        },
    );
    let pdf = record(
        JobKind::Acquire,
        JobPayload {
            pdf_only: true,
            ..acquire(Some("a1"), None)
        },
    );
    let paced = record(
        JobKind::Acquire,
        JobPayload {
            paced: true,
            ..acquire(Some("a1"), None)
        },
    );
    let fill = record(
        JobKind::Acquire,
        JobPayload {
            copies_only: true,
            ..acquire(Some("a1"), None)
        },
    );
    let forced_scan = record(
        JobKind::Scan,
        JobPayload {
            force: true,
            ..acquire(Some("a1"), None)
        },
    );
    assert!(!claimant_may_run(Claimant::Remote, &forced));
    assert!(!claimant_may_run(Claimant::Remote, &pdf));
    assert!(claimant_may_run(Claimant::Local, &forced));
    assert!(claimant_may_run(Claimant::Local, &pdf));
    assert!(!claimant_may_run(Claimant::Remote, &paced));
    assert!(claimant_may_run(Claimant::Local, &paced));
    assert!(!claimant_may_run(Claimant::Remote, &fill));
    assert!(claimant_may_run(Claimant::Local, &fill));
    assert!(claimant_may_run(Claimant::Remote, &forced_scan));
    let align = record(
        JobKind::ChapterAlign,
        JobPayload {
            title: Some("edition".into()),
            ..JobPayload::default()
        },
    );
    assert!(!claimant_may_run(Claimant::Remote, &align));
    assert!(claimant_may_run(Claimant::Local, &align));
    let probe = record(
        JobKind::FileProbe,
        JobPayload {
            node_id: Some("node".into()),
            ..JobPayload::default()
        },
    );
    assert!(!claimant_may_run(Claimant::Remote, &probe));
    assert!(claimant_may_run(Claimant::Local, &probe));
    let print = record(
        JobKind::FileFingerprint,
        JobPayload {
            node_id: Some("node".into()),
            ..JobPayload::default()
        },
    );
    assert!(!claimant_may_run(Claimant::Remote, &print));
    assert!(claimant_may_run(Claimant::Local, &print));
    let transcribe = record(
        JobKind::Transcribe,
        JobPayload {
            node_id: Some("node".into()),
            ..JobPayload::default()
        },
    );
    assert!(!claimant_may_run(Claimant::Remote, &transcribe));
    assert!(claimant_may_run(Claimant::Local, &transcribe));
    let matching = record(JobKind::EditionMatch, JobPayload::default());
    assert!(!claimant_may_run(Claimant::Remote, &matching));
    assert!(claimant_may_run(Claimant::Local, &matching));
    assert!(job_trusted(&host_db, &trust, &forced).await.unwrap());
    assert!(
        !node_may_claim_job(&host_db, HOST, Claimant::Remote, &forced)
            .await
            .unwrap()
    );

    // The queue agrees: of these, the Host claims only Riley's own title.
    for payload in [
        acquire(None, Some("B0SAM")),
        acquire(None, Some("B0BOTH")),
        JobPayload {
            force: true,
            ..acquire(None, Some("B0RILEY"))
        },
        acquire(None, None),
        acquire(None, Some("B0RILEY")),
        acquire(Some("a1"), Some("B0RILEY")),
    ] {
        let outcome = owner_db
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload,
                priority: 0,
                max_attempts: 3,
                max_pending: 256,
                run_after: None,
            })
            .await
            .unwrap();
        assert!(matches!(outcome, EnqueueOutcome::Created { .. }));
    }
    let claimed = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("Riley's title is claimed");
    assert_eq!(claimed.job.payload.title.as_deref(), Some("B0RILEY"));
    assert!(!claimed.job.payload.force);
    assert_eq!(
        job_plugin_keys(&host_db, &claimed.job).await.unwrap(),
        Some([PLUGIN.to_string()].into()),
        "an unpinned title acquire runs the plugins of the rows it matches"
    );
    assert!(remote_node_may_view_job(&host_db, HOST, &claimed.job)
        .await
        .unwrap());
    finish(&host_db, &claimed).await;
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
    for hidden in [
        acquire(None, Some("B0SAM")),
        acquire(Some("a2"), None),
        acquire(None, Some("B0RILEY")),
    ] {
        let job = record(JobKind::Acquire, hidden.clone());
        assert!(
            !remote_node_may_view_job(&host_db, HOST, &job)
                .await
                .unwrap(),
            "{hidden:?}"
        );
    }
    // A pinned acquire of Riley's account is not the Host's to claim, but
    // its owner queued it, so the Host may follow it.
    let pinned = record(
        JobKind::Acquire,
        JobPayload {
            plugin_instance_id: Some(uuid::Uuid::new_v4().to_string()),
            ..acquire(Some("a1"), None)
        },
    );
    assert!(!job_trusted(&host_db, &trust, &pinned).await.unwrap());
    assert!(remote_node_may_view_job(&host_db, HOST, &pinned)
        .await
        .unwrap());

    // Whom a Host's own requests run as.
    assert_eq!(
        remote_node_requester(&host_db, HOST).await.unwrap(),
        Some(ScanRequester::User(riley))
    );
    for node in ["host-ownerless", "host-missing"] {
        assert_eq!(
            remote_node_requester(&host_db, node).await.unwrap(),
            None,
            "{node}"
        );
    }

    // The planner: privileged requests split per title, and a title per
    // account id it is in, so a Host trusted with that account can take it;
    // a title in no account keeps one unsplit job.
    let titles = |ids: &[&str]| ids.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    let shape = |plan: Vec<JobPayload>| -> Vec<(Option<String>, Option<String>)> {
        plan.into_iter()
            .map(|payload| (payload.account, payload.title))
            .collect()
    };
    let s = |v: &str| Some(v.to_string());
    for requester in [ScanRequester::Operator, ScanRequester::User(admin)] {
        let plan = plan_acquire(
            &host_db,
            requester,
            None,
            &titles(&["B0RILEY", " b0riley ", "B0SAM", "B0BOTH", "B0NONE", ""]),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            shape(plan),
            vec![
                (s("a1"), s("B0RILEY")),
                (s("a2"), s("B0SAM")),
                (s("a1"), s("B0BOTH")),
                (s("a2"), s("B0BOTH")),
                (None, s("B0NONE")),
            ]
        );
        let plan = plan_acquire(&host_db, requester, None, &[], None)
            .await
            .unwrap();
        assert_eq!(shape(plan), vec![(None, None)]);
        // A fill keeps one job per title unless an account is named: a
        // branch may share the only stored edition the id names.
        let ids = titles(&["B0RILEY", "B0BOTH", "B0NONE"]);
        let plan = plan_fill(&host_db, requester, None, &ids).await.unwrap();
        assert!(plan.iter().all(|payload| payload.copies_only));
        assert_eq!(
            shape(plan),
            vec![
                (None, s("B0RILEY")),
                (None, s("B0BOTH")),
                (None, s("B0NONE")),
            ]
        );
        let plan = plan_fill(&host_db, requester, Some("a1"), &ids[..1])
            .await
            .unwrap();
        assert_eq!(shape(plan), vec![(s("a1"), s("B0RILEY"))]);
    }
    // Two ids that reach one account (here a label equal to the other id,
    // ignoring case) would acquire the title twice: it stays unsplit.
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("A1"))
        .filter(accounts::Column::AccountId.eq("a2"))
        .exec(host_db.db())
        .await
        .unwrap();
    let plan = plan_acquire(
        &host_db,
        ScanRequester::Operator,
        None,
        &titles(&["B0BOTH", "B0SAM"]),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        shape(plan),
        vec![(None, s("B0BOTH")), (s("a2"), s("B0SAM"))]
    );
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value(Option::<String>::None))
        .filter(accounts::Column::AccountId.eq("a2"))
        .exec(host_db.db())
        .await
        .unwrap();
    // A Member: their own titles, accounts, or every account they own.
    let plan = plan_acquire(
        &host_db,
        ScanRequester::User(riley),
        None,
        &titles(&["B0RILEY"]),
        None,
    )
    .await
    .unwrap();
    assert_eq!(shape(plan), vec![(s("a1"), s("B0RILEY"))]);
    let plan = plan_acquire(
        &host_db,
        ScanRequester::User(riley),
        Some("a1"),
        &titles(&["B0BOTH"]),
        None,
    )
    .await
    .unwrap();
    assert_eq!(shape(plan), vec![(s("a1"), s("B0BOTH"))]);
    // A label names the account as its id does, and the jobs carry the id
    // (the library rows and the executor match by id).
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("My Audible"))
        .filter(accounts::Column::AccountId.eq("a1"))
        .exec(host_db.db())
        .await
        .unwrap();
    for requester in [ScanRequester::User(riley), ScanRequester::Operator] {
        let plan = plan_acquire(
            &host_db,
            requester,
            Some("my audible"),
            &titles(&["B0RILEY"]),
            None,
        )
        .await
        .unwrap();
        assert_eq!(shape(plan), vec![(s("a1"), s("B0RILEY"))], "{requester:?}");
        let scans = plan_scan(&host_db, requester, Some("MY AUDIBLE"), None)
            .await
            .unwrap();
        let accounts: Vec<_> = scans.into_iter().map(|p| p.account).collect();
        assert_eq!(accounts, vec![s("a1")], "{requester:?}");
    }
    // When the id would match more than the label did (here Sam's account
    // is labelled with Riley's id), the job keeps the label, so it never
    // touches an account ownership was not checked against.
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("A1"))
        .filter(accounts::Column::AccountId.eq("a2"))
        .exec(host_db.db())
        .await
        .unwrap();
    let scans = plan_scan(
        &host_db,
        ScanRequester::User(riley),
        Some("My Audible"),
        None,
    )
    .await
    .unwrap();
    let accounts: Vec<_> = scans.into_iter().map(|p| p.account).collect();
    assert_eq!(accounts, vec![s("My Audible")]);
    // The retained label still reaches the titles of the account it names,
    // and the job's holdings and its trust read that account the same way.
    let plan = plan_acquire(
        &host_db,
        ScanRequester::User(riley),
        Some("My Audible"),
        &titles(&["B0RILEY"]),
        None,
    )
    .await
    .unwrap();
    assert_eq!(shape(plan), vec![(s("My Audible"), s("B0RILEY"))]);
    let held: Vec<String> = host_db
        .acquire_titles_named(Some("my audible"), "B0RILEY")
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.account_id)
        .collect();
    assert_eq!(held, vec!["a1".to_string()]);
    let page = host_db
        .acquire_titles_page(Some("MY AUDIBLE"), None, 64)
        .await
        .unwrap();
    assert!(
        page.titles.iter().all(|t| t.account_id == "a1") && !page.titles.is_empty(),
        "{page:?}"
    );
    assert_eq!(
        host_db
            .accounts_holding_titles(Some("My Audible"), None)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>(),
        vec!["a1".to_string()]
    );
    assert!(host_db
        .acquire_titles_named(Some("nobody"), "B0RILEY")
        .await
        .unwrap()
        .is_empty());
    assert!(host_db
        .acquire_titles_page(Some("nobody"), None, 64)
        .await
        .unwrap()
        .titles
        .is_empty());
    // A named account that is blank never widens to every account, and a
    // list of blank titles never widens to every title.
    for requester in [ScanRequester::User(riley), ScanRequester::Operator] {
        let err = plan_scan(&host_db, requester, Some("  "), None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
        let err = plan_acquire(&host_db, requester, Some(""), &[], None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
        let err = plan_acquire(&host_db, requester, None, &titles(&["", " "]), None)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
    }
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("My Audible"))
        .filter(accounts::Column::AccountId.eq("a2"))
        .exec(host_db.db())
        .await
        .unwrap();
    let err = plan_acquire(
        &host_db,
        ScanRequester::Operator,
        Some("My Audible"),
        &[],
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
    for id in ["a1", "a2"] {
        accounts::Entity::update_many()
            .col_expr(accounts::Column::Label, Expr::value(None::<String>))
            .filter(accounts::Column::AccountId.eq(id))
            .exec(host_db.db())
            .await
            .unwrap();
    }
    let plan = plan_acquire(&host_db, ScanRequester::User(riley), None, &[], None)
        .await
        .unwrap();
    assert_eq!(shape(plan), vec![(s("a1"), None)]);
    let plan = plan_acquire(&host_db, ScanRequester::User(sam), None, &[], None)
        .await
        .unwrap();
    assert_eq!(shape(plan), vec![(s("a2"), None)]);
    for (case, (account, ids)) in [
        (None, titles(&["B0BOTH"])),
        (None, titles(&["B0SAM"])),
        (None, titles(&["missing"])),
        (Some("a2"), Vec::new()),
        (Some("missing"), Vec::new()),
    ]
    .into_iter()
    .enumerate()
    {
        let err = plan_acquire(&host_db, ScanRequester::User(riley), account, &ids, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, LibraryError::Forbidden(_)),
            "case {case} {ids:?}: {err}"
        );
    }
    let err = plan_acquire(&host_db, ScanRequester::User(9_999), None, &[], None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");
    let err = plan_acquire(
        &host_db,
        ScanRequester::User(riley),
        None,
        &[],
        Some("not an instance id"),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
}

/// A Member's title acquire whose account id another user also holds on a
/// different store is pinned to their store instead of refused, and a
/// title whose only row is on the other user's store stays refused.
async fn shared_account_id_pins_a_members_title(owner_db: LibraryStore, host_db: LibraryStore) {
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    let instance = super::instances::create_plugin_instance(&owner_db, &operator, PLUGIN, "")
        .await
        .unwrap();
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    add_account(&owner_db, PLUGIN, "shared", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "shared", true).await;
    link(&owner_db, riley, PLUGIN, "shared").await;
    link(&owner_db, sam, OTHER_PLUGIN, "shared").await;
    add_book(&owner_db, "shared", "r1", "B0RILEY").await;

    let titles = vec!["B0RILEY".to_string()];
    let plan = plan_acquire(&host_db, ScanRequester::User(riley), None, &titles, None)
        .await
        .unwrap();
    let shape: Vec<_> = plan
        .into_iter()
        .map(|p| (p.account, p.title, p.plugin_instance_id))
        .collect();
    assert_eq!(
        shape,
        vec![(
            Some("shared".to_string()),
            Some("B0RILEY".to_string()),
            Some(instance.id.to_string())
        )]
    );
    let err = plan_acquire(&host_db, ScanRequester::User(sam), None, &titles, None)
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");

    // Riley's Host may follow the scan pinned to Riley's store that the
    // planner admitted, though Sam holds the same id on another store; an
    // unpinned scan of that id touches Sam's account too, so it stays hidden.
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let instance_id = instance.id.to_string();
    let pinned = plan_scan(
        &host_db,
        ScanRequester::User(riley),
        Some("shared"),
        Some(&instance_id),
    )
    .await
    .unwrap();
    assert_eq!(pinned.len(), 1);
    let job = record(JobKind::Scan, pinned[0].clone());
    assert!(remote_node_may_view_job(&host_db, HOST, &job)
        .await
        .unwrap());
    let unpinned = record(
        JobKind::Scan,
        JobPayload {
            account: Some("shared".into()),
            ..Default::default()
        },
    );
    assert!(!remote_node_may_view_job(&host_db, HOST, &unpinned)
        .await
        .unwrap());
}

/// A just-connected account's scan is the job scan-all plans for it, and is
/// pinned to its own store when another store holds the same id.
async fn connected_scan_names_one_account(owner_db: LibraryStore, host_db: LibraryStore) {
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    add_account(&owner_db, PLUGIN, "solo", true).await;
    add_account(&owner_db, PLUGIN, "off", false).await;
    let solo = plan_connected_scan(&host_db, PLUGIN, "solo")
        .await
        .unwrap()
        .expect("a connected account is scanned");
    let all = plan_scan(&host_db, ScanRequester::Operator, None, None)
        .await
        .unwrap();
    assert_eq!(
        JobKind::Scan.dedup_key(&solo),
        JobKind::Scan.dedup_key(&all[0]),
        "the two fold into one job"
    );
    for (plugin, account) in [(PLUGIN, "off"), (PLUGIN, "gone"), (OTHER_PLUGIN, "solo")] {
        assert!(plan_connected_scan(&host_db, plugin, account)
            .await
            .unwrap()
            .is_none());
    }

    // One email at two stores: only the store just connected is scanned.
    add_account(&owner_db, PLUGIN, "both", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "both", true).await;
    assert!(
        plan_connected_scan(&host_db, PLUGIN, "both")
            .await
            .unwrap()
            .is_none(),
        "no instance to pin to yet"
    );
    let instance = super::instances::create_plugin_instance(&owner_db, &operator, PLUGIN, "")
        .await
        .unwrap();
    let both = plan_connected_scan(&host_db, PLUGIN, "both")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(both.account.as_deref(), Some("both"));
    assert_eq!(both.plugin_instance_id, Some(instance.id.to_string()));
}

/// Scan-all leaves a scan-disabled account alone even when another plugin
/// holds the same id with scanning on, and a pinned scan does not stand in
/// for the unpinned one.
async fn scan_all_respects_per_plugin_flags(owner_db: LibraryStore, host_db: LibraryStore) {
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    let instance = super::instances::create_plugin_instance(&owner_db, &operator, PLUGIN, "")
        .await
        .unwrap();
    add_account(&owner_db, PLUGIN, "mixed", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "mixed", false).await;
    add_account(&owner_db, PLUGIN, "plain", true).await;
    // Another case on another plugin is another account: each id is
    // named exactly, so each gets its own job and neither reaches the other.
    add_account(&owner_db, OTHER_PLUGIN, "Plain", true).await;

    let plan = plan_scan(&host_db, ScanRequester::Operator, None, None)
        .await
        .unwrap();
    let jobs: Vec<(Option<String>, Option<String>)> = plan
        .iter()
        .map(|p| (p.account.clone(), p.plugin_instance_id.clone()))
        .collect();
    assert_eq!(
        jobs,
        vec![
            (Some("Plain".into()), None),
            (Some("mixed".into()), Some(instance.id.to_string())),
            (Some("plain".into()), None),
        ]
    );
    assert!(
        plan.iter()
            .all(|p| p.account_match == bookclerk_storefront::AccountMatch::ExactId),
        "scan-all names every account exactly"
    );

    // A queued pinned scan of `plain` does not swallow scan-all's unpinned one.
    let enqueue = |payload: JobPayload| {
        let owner_db = owner_db.clone();
        async move {
            owner_db
                .enqueue_job(EnqueueJobSpec {
                    kind: JobKind::Scan,
                    payload,
                    priority: 0,
                    max_attempts: 3,
                    max_pending: 256,
                    run_after: None,
                })
                .await
                .unwrap()
        }
    };
    let pinned = JobPayload {
        account: Some("plain".into()),
        plugin_instance_id: Some(instance.id.to_string()),
        ..Default::default()
    };
    assert!(matches!(
        enqueue(pinned.clone()).await,
        EnqueueOutcome::Created { .. }
    ));
    for payload in plan {
        assert!(matches!(
            enqueue(payload).await,
            EnqueueOutcome::Created { .. }
        ));
    }
    assert!(!matches!(
        enqueue(pinned).await,
        EnqueueOutcome::Created { .. }
    ));

    // Riley's account is labelled with Sam's account id. The job for Sam's id
    // would touch both, so Riley's plan drops it but keeps Riley's own id.
    let riley = user(&owner_db, UserRole::Member, "Riley").await;
    let sam = user(&owner_db, UserRole::Member, "Sam").await;
    add_account(&owner_db, OTHER_PLUGIN, "acct-a", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "acct-b", true).await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("acct-a"))
        .filter(accounts::Column::AccountId.eq("acct-b"))
        .exec(owner_db.db())
        .await
        .unwrap();
    link(&owner_db, sam, OTHER_PLUGIN, "acct-a").await;
    link(&owner_db, riley, OTHER_PLUGIN, "acct-b").await;
    let plan = plan_scan(&host_db, ScanRequester::User(riley), None, None)
        .await
        .unwrap();
    let accounts: Vec<Option<String>> = plan.into_iter().map(|p| p.account).collect();
    assert_eq!(accounts, vec![Some("acct-b".into())]);

    // `acct-c` is labelled with `acct-d`, and `acct-e` with `acct-c`: a
    // chain. Each id is named exactly, so every account gets one job and
    // none reaches another through its label (#305).
    add_account(&owner_db, OTHER_PLUGIN, "acct-c", true).await;
    add_account(&owner_db, OTHER_PLUGIN, "acct-d", true).await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("acct-d"))
        .filter(accounts::Column::AccountId.eq("acct-c"))
        .exec(owner_db.db())
        .await
        .unwrap();
    add_account(&owner_db, OTHER_PLUGIN, "acct-e", true).await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("acct-c"))
        .filter(accounts::Column::AccountId.eq("acct-e"))
        .exec(owner_db.db())
        .await
        .unwrap();
    let plan = plan_scan(&host_db, ScanRequester::Operator, None, None)
        .await
        .unwrap();
    let accounts: Vec<String> = plan.into_iter().filter_map(|p| p.account).collect();
    let acct: Vec<&str> = accounts
        .iter()
        .map(String::as_str)
        .filter(|a| a.starts_with("acct-"))
        .collect();
    assert_eq!(acct, ["acct-a", "acct-b", "acct-c", "acct-d", "acct-e"]);

    // Trust reads an exact job the way it runs: a node of acct-c's owner
    // may take scan-all's acct-c job although acct-e (someone else's) is
    // labelled acct-c, but not the id-or-label job of that name.
    link(&owner_db, riley, OTHER_PLUGIN, "acct-c").await;
    link(&owner_db, sam, OTHER_PLUGIN, "acct-e").await;
    let named = |how| JobPayload {
        account: Some("acct-c".into()),
        account_match: how,
        ..Default::default()
    };
    let trust = NodeTrust::OwnedBy(riley);
    let exact = named(bookclerk_storefront::AccountMatch::ExactId);
    let wide = named(bookclerk_storefront::AccountMatch::IdOrLabel);
    assert!(
        job_trusted(&host_db, &trust, &record(JobKind::Scan, exact.clone()))
            .await
            .unwrap()
    );
    assert!(
        !job_trusted(&host_db, &trust, &record(JobKind::Scan, wide.clone()))
            .await
            .unwrap()
    );
    // Nor do the two fold into each other when queued.
    assert_ne!(
        JobKind::Scan.dedup_key(&exact),
        JobKind::Scan.dedup_key(&wide)
    );
}

#[tokio::test]
async fn sqlite_host_trust_follows_its_owners_role() {
    let (_dir, a, b) = sqlite_stores().await;
    host_trust_follows_its_owners_role(a, b).await;
}

#[tokio::test]
async fn sqlite_demotion_before_handoff_denies() {
    let (_dir, a, b) = sqlite_stores().await;
    demotion_before_handoff_denies(a, b).await;
}

#[tokio::test]
async fn sqlite_stale_claim_handoff_denies() {
    let (_dir, a, b) = sqlite_stores().await;
    stale_claim_handoff_denies(a, b).await;
}

#[tokio::test]
async fn sqlite_untrusted_nodes_claim_nothing() {
    let (_dir, a, b) = sqlite_stores().await;
    untrusted_nodes_claim_nothing(a, b).await;
}

#[tokio::test]
async fn sqlite_scoped_trust_refuses_unowned_secrets() {
    let (_dir, a, b) = sqlite_stores().await;
    scoped_trust_refuses_unowned_secrets(a, b).await;
}

#[tokio::test]
async fn sqlite_untrusted_window_does_not_hide_trusted_jobs() {
    let (_dir, a, b) = sqlite_stores().await;
    untrusted_window_does_not_hide_trusted_jobs(a, b).await;
}

#[tokio::test]
async fn sqlite_scan_planner_splits_and_scopes() {
    let (_dir, a, b) = sqlite_stores().await;
    scan_planner_splits_and_scopes(a, b).await;
}

#[tokio::test]
async fn sqlite_scan_all_respects_per_plugin_flags() {
    let (_dir, a, b) = sqlite_stores().await;
    scan_all_respects_per_plugin_flags(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_scan_all_respects_per_plugin_flags() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    scan_all_respects_per_plugin_flags(a, b).await;
}

#[tokio::test]
async fn sqlite_connected_scan_names_one_account() {
    let (_dir, a, b) = sqlite_stores().await;
    connected_scan_names_one_account(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_connected_scan_names_one_account() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    connected_scan_names_one_account(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_host_trust_follows_its_owners_role() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    host_trust_follows_its_owners_role(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_demotion_before_handoff_denies() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    demotion_before_handoff_denies(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_stale_claim_handoff_denies() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    stale_claim_handoff_denies(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_untrusted_nodes_claim_nothing() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    untrusted_nodes_claim_nothing(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_scoped_trust_refuses_unowned_secrets() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    scoped_trust_refuses_unowned_secrets(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_scan_planner_splits_and_scopes() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    scan_planner_splits_and_scopes(a, b).await;
}

#[tokio::test]
async fn sqlite_acquires_are_trusted_and_planned_per_item() {
    let (_dir, a, b) = sqlite_stores().await;
    acquires_are_trusted_and_planned_per_item(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_acquires_are_trusted_and_planned_per_item() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    acquires_are_trusted_and_planned_per_item(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_untrusted_window_does_not_hide_trusted_jobs() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    untrusted_window_does_not_hide_trusted_jobs(a, b).await;
}

#[tokio::test]
async fn sqlite_shared_account_id_pins_a_members_title() {
    let (_dir, a, b) = sqlite_stores().await;
    shared_account_id_pins_a_members_title(a, b).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_shared_account_id_pins_a_members_title() {
    if !postgres_tests_enabled() {
        return;
    }
    let (a, b) = postgres_stores().await;
    shared_account_id_pins_a_members_title(a, b).await;
}

#[tokio::test]
async fn an_acquire_by_edition_picks_a_title_the_requester_may_acquire() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        for account in ["a1", "a2"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
        }
        let riley = user(&store, UserRole::Member, "Riley").await;
        let sam = user(&store, UserRole::Member, "Sam").await;
        link(&store, riley, "audible", "a1").await;
        link(&store, sam, "audible", "a2").await;
        let save = |product: &'static str, account: &'static str| {
            let store = store.clone();
            async move {
                store
                    .upsert_book(&crate::NewBook::minimal(product, account, "us", product))
                    .await
                    .unwrap()
                    .holding_id
            }
        };
        let both_a1 = save("B0BOTH", "a1").await;
        let both_a2 = save("B0BOTH", "a2").await;
        let only_sam = save("B0SAM", "a2").await;
        let both = store.edition_of_holding(&both_a1).await.unwrap().unwrap();
        assert_eq!(
            store.edition_of_holding(&both_a2).await.unwrap().as_deref(),
            Some(both.as_str()),
            "one edition, held on two accounts"
        );
        let sams = store.edition_of_holding(&only_sam).await.unwrap().unwrap();
        // A title is picked by its account holding.
        let holding = |uuid: String| {
            let store = store.clone();
            async move {
                store
                    .acquire_title_of_holding(&uuid)
                    .await
                    .unwrap()
                    .unwrap()
                    .holding_id
            }
        };
        let both_a1 = holding(both_a1).await;
        let both_a2 = holding(both_a2).await;
        let only_sam = holding(only_sam).await;
        let ids = |ids: &[&str]| ids.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let first = both_a1.clone().min(both_a2.clone());

        // Privileged: the edition's first title, once however often named;
        // both titles' accounts reach it (read in pages on every profile).
        let picked = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            None,
            None,
            &ids(&[&both, &format!(" {both} "), &sams]),
            crate::TitleUse::Download,
        )
        .await
        .unwrap();
        assert_eq!(picked, vec![first.clone(), only_sam.clone()], "{profile:?}");
        let picked = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            Some("a2"),
            None,
            &ids(&[&both]),
            crate::TitleUse::Download,
        )
        .await
        .unwrap();
        assert_eq!(picked, vec![both_a2.clone()], "{profile:?}");

        // A member: the title in their own account.
        for (who, title) in [(riley, &both_a1), (sam, &both_a2)] {
            let picked = acquire_titles_of_editions(
                &store,
                ScanRequester::User(who),
                None,
                None,
                &ids(&[&both]),
                crate::TitleUse::Download,
            )
            .await
            .unwrap();
            assert_eq!(&picked, &vec![title.clone()], "{profile:?}");
        }
        for (account, edition) in [(None, &sams), (Some("a2"), &both)] {
            let err = acquire_titles_of_editions(
                &store,
                ScanRequester::User(riley),
                account,
                None,
                &ids(&[edition]),
                crate::TitleUse::Download,
            )
            .await
            .unwrap_err();
            assert!(matches!(err, LibraryError::Forbidden(_)), "{err}");
        }

        // A pin narrows the titles to its plugin; an unknown one narrows
        // nothing (the plan refuses it), and one that does not parse is
        // refused here.
        let actor = crate::documents::ConfigActor::Operator {
            id: "operator".into(),
        };
        let audible = crate::instances::create_plugin_instance(&store, &actor, "audible", "")
            .await
            .unwrap()
            .id
            .to_string();
        let libro = crate::instances::create_plugin_instance(&store, &actor, "libro", "")
            .await
            .unwrap()
            .id
            .to_string();
        let unknown = uuid::Uuid::new_v4().to_string();
        for pin in [&audible, &unknown] {
            let picked = acquire_titles_of_editions(
                &store,
                ScanRequester::User(riley),
                None,
                Some(pin.as_str()),
                &ids(&[&both]),
                crate::TitleUse::Download,
            )
            .await
            .unwrap();
            assert_eq!(picked, vec![both_a1.clone()], "{profile:?}");
        }
        for pin in [libro.as_str(), "not-a-uuid"] {
            let err = acquire_titles_of_editions(
                &store,
                ScanRequester::Operator,
                None,
                Some(pin),
                &ids(&[&both]),
                crate::TitleUse::Download,
            )
            .await
            .unwrap_err();
            assert!(matches!(err, LibraryError::Invalid(_)), "{pin}: {err}");
        }

        // Nothing to acquire: blanks, an unknown edition, another account.
        for (account, editions) in [
            (None, ids(&["", " "])),
            (None, ids(&["no-such-edition"])),
            (Some("missing"), ids(&[&both])),
            (Some(" "), ids(&[&both])),
        ] {
            let err = acquire_titles_of_editions(
                &store,
                ScanRequester::Operator,
                account,
                None,
                &editions,
                crate::TitleUse::Download,
            )
            .await
            .unwrap_err();
            assert!(matches!(err, LibraryError::Invalid(_)), "{err}");
        }
    }
}

/// An acquire of a title no store account holds (one only a branch shares)
/// stays for a node that holds the library: a remote node, trusted with
/// everything or not, would find nothing in it and finish it.
#[tokio::test]
async fn a_title_no_account_holds_is_acquired_by_the_library_only() {
    let (_dir, owner_db, host_db) = sqlite_stores().await;
    let riley = user(&owner_db, UserRole::Owner, "Riley").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let outcome = owner_db
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                title: Some("a-branchs-title".into()),
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 256,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = outcome else {
        panic!("expected a new job: {outcome:?}");
    };
    assert_eq!(
        node_trust(&host_db, HOST, Claimant::Remote).await.unwrap(),
        NodeTrust::All
    );
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
    let local = claim(&owner_db, "node-owner", Claimant::Local)
        .await
        .expect("the library's own worker runs it");
    assert_eq!(local.job.id, id);
}

/// Holds a title of `content_kind`, named by its product id, in `account`.
async fn hold(
    store: &LibraryStore,
    account: &str,
    product_id: &str,
    content_kind: &str,
) -> crate::store::AcquireTitle {
    let is_episode = content_kind == "episode";
    store
        .scope(PLUGIN, "test")
        .upsert_book(&crate::store::NewBook {
            product_id: product_id.into(),
            plugin_key: PLUGIN.into(),
            source: "test".into(),
            account_id: account.into(),
            asin: None,
            isbn: None,
            marketplace: "us".into(),
            title: product_id.into(),
            authors: None,
            narrators: None,
            series: is_episode.then(|| "A show".into()),
            series_index: None,
            series_asin: is_episode.then(|| format!("show-{product_id}")),
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: content_kind.into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap()
}

/// An episode of a followed show stays with the library, whether or not the
/// job names the library's account: its address never goes to another node.
/// The same store's episode in a patron's own account is handed out.
#[tokio::test]
async fn a_followed_episode_is_acquired_by_the_library_only() {
    let (_dir, owner_db, host_db) = sqlite_stores().await;
    let riley = user(&owner_db, UserRole::Owner, "Riley").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let library_account = super::open_titles::library_account_id("test");
    let mut held = Vec::new();
    for account in [library_account.as_str(), "riley-acct"] {
        add_account(&owner_db, PLUGIN, account, true).await;
        let title = format!("ep-{account}");
        let book = hold(&owner_db, account, &title, "episode").await;
        held.push(book.holding_id);
    }
    let acquire = |account: Option<&str>, title: &str| EnqueueJobSpec {
        kind: JobKind::Acquire,
        payload: JobPayload {
            account: account.map(str::to_owned),
            title: Some(title.to_owned()),
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending: 256,
        run_after: None,
    };
    for account in [None, Some(library_account.as_str())] {
        let outcome = owner_db
            .enqueue_job(acquire(account, &held[0]))
            .await
            .unwrap();
        let EnqueueOutcome::Created { id } = outcome else {
            panic!("expected a new job: {outcome:?}");
        };
        assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
        let job = owner_db.get_job(&id).await.unwrap().unwrap();
        assert!(super::job_titles(&owner_db, HOST, &job)
            .await
            .unwrap()
            .unwrap()
            .is_empty());
    }
    owner_db.enqueue_job(acquire(None, &held[1])).await.unwrap();
    let theirs = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("a patron's own episode is handed out");
    assert_eq!(theirs.job.payload.title.as_deref(), Some(held[1].as_str()));
    finish(&host_db, &theirs).await;
    let local = claim(&owner_db, "node-owner", Claimant::Local)
        .await
        .expect("the library's own worker runs the others");
    assert_eq!(local.job.payload.title.as_deref(), Some(held[0].as_str()));
}

/// Everything pending stays with the library while a followed show's episode
/// is among it, since the job would finish elsewhere without that episode;
/// once the episode is downloaded, the job is handed out again.
#[tokio::test]
async fn a_bulk_acquire_with_a_followed_episode_stays_with_the_library() {
    let (_dir, owner_db, host_db) = sqlite_stores().await;
    let riley = user(&owner_db, UserRole::Owner, "Riley").await;
    add_node(&owner_db, HOST, "branch", Some(riley)).await;
    let library_account = super::open_titles::library_account_id("test");
    let mut held = Vec::new();
    for (account, product_id, kind) in [
        (library_account.as_str(), "ep-1", "episode"),
        ("riley-acct", "book-1", "book"),
    ] {
        add_account(&owner_db, PLUGIN, account, true).await;
        let title = hold(&owner_db, account, product_id, kind).await;
        held.push(title);
    }
    let show = owner_db
        .add_followed_show(
            &bookclerk_library::NewShow {
                plugin_key: PLUGIN,
                source: "test",
                product_id: "show-1",
                title: "A show",
                site: "feeds.example.org",
                address: None,
            },
            chrono::Utc::now(),
        )
        .await
        .unwrap();
    let episode = bookclerk_library::ShowEpisode {
        product_id: "ep-1".into(),
        title: "ep-1".into(),
        kind: "full",
        season: 0,
        number: 1,
        published_at: None,
        duration_ms: 0,
        url: None,
        record: "{}".into(),
    };
    owner_db
        .save_show_episodes(&show.id, &[episode])
        .await
        .unwrap();
    let everything = |account: Option<&str>| EnqueueJobSpec {
        kind: JobKind::Acquire,
        payload: JobPayload {
            account: account.map(str::to_owned),
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending: 256,
        run_after: None,
    };
    owner_db
        .enqueue_job(everything(Some("riley-acct")))
        .await
        .unwrap();
    let theirs = claim(&host_db, HOST, Claimant::Remote)
        .await
        .expect("an account without the show's episodes is handed out");
    finish(&host_db, &theirs).await;

    owner_db.enqueue_job(everything(None)).await.unwrap();
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_none());
    owner_db
        .set_holding_acquire_status(
            &held[0].holding_id,
            crate::models::AcquireStatus::Acquired,
            Some("ep-1.mp3"),
            None,
        )
        .await
        .unwrap();
    assert!(claim(&host_db, HOST, Claimant::Remote).await.is_some());
}
