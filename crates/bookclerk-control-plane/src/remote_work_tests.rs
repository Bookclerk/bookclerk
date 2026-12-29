//! Host work over the node API: remote claims hand only trusted secrets,
//! fences lost while a Host was away stay lost, and write-back needs a
//! live fence.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
};

use super::*;
use crate::entities::{
    account_links, accounts, jobs, library_leases, node_credentials, node_upload_sessions, nodes,
};
use crate::master_key::master_key_test_lock_async;
use crate::models::UserRole;
use crate::models::{EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload, JobResourceClass};
use crate::secrets::{
    build_sealed_record, get_secret, secret_account_type, secret_kind, unseal_secret, upsert_secret,
};
use crate::store::LibraryStore;

const PLUGIN: &str = "path:file:///tmp/store#store";
const HOST: &str = "host-riley";

const SETTINGS: RemoteClaimSettings = RemoteClaimSettings {
    lease_secs: 60,
    limits: JobClaimLimits {
        class: 8,
        plugin_instance: 8,
    },
    node_bound: None,
};

/// A store on a fresh SQLite file in `dir`, with the host schema and a master key.
async fn store_in(dir: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.join("library.db"))
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    crate::configure_master_key(dir).expect("master key");
    LibraryStore::from_connection(db)
}

/// Adds an `accounts` row for `account_id` under [`PLUGIN`].
async fn add_account(store: &LibraryStore, account_id: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    accounts::ActiveModel {
        plugin_key: Set(PLUGIN.into()),
        account_id: Set(account_id.into()),
        marketplace: Set("us".into()),
        label: Set(None),
        scan_enabled: Set(1),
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

/// Links `account_id` to `user_id`'s local portal identity.
async fn link(store: &LibraryStore, user_id: i64, account_id: &str) {
    let identity = store
        .ensure_local_portal_identity(user_id, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, PLUGIN, account_id, "test")
        .await
        .unwrap();
}

/// Adds the [`HOST`] node, owned by `owner`, with a live credential.
async fn add_host(store: &LibraryStore, owner: i64) {
    add_branch_node(store, HOST, owner).await;
}

/// Adds the Host `node_id`, owned by `owner`, with a live credential.
async fn add_branch_node(store: &LibraryStore, node_id: &str, owner: i64) {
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

/// Seals `value` as the store token of `account_id` and names its row.
async fn save_token(store: &LibraryStore, account_id: &str, value: &str) -> JobSecretRef {
    let name = format!("{account_id}.auth");
    let record = build_sealed_record(
        value.as_bytes(),
        secret_kind::SOURCE_AUTH,
        PLUGIN,
        secret_account_type::INTEGRATION,
        account_id,
        &name,
    )
    .unwrap();
    upsert_secret(store.db(), &record).await.unwrap();
    JobSecretRef {
        kind: secret_kind::SOURCE_AUTH.into(),
        provider: PLUGIN.into(),
        account_id: account_id.into(),
        name,
    }
}

/// Unseals the current value of `secret`.
async fn read_token(store: &LibraryStore, secret: &JobSecretRef) -> String {
    let record = get_secret(
        store.db(),
        &secret.kind,
        Some(&secret.provider),
        secret_account_type::INTEGRATION,
        Some(&secret.account_id),
        &secret.name,
    )
    .await
    .unwrap()
    .unwrap();
    String::from_utf8(unseal_secret(&record).unwrap()).unwrap()
}

/// Enqueues a `kind` job for `account` and returns its id.
async fn enqueue(store: &LibraryStore, kind: JobKind, account: &str) -> String {
    match store
        .enqueue_job(EnqueueJobSpec {
            kind,
            payload: JobPayload {
                account: Some(account.into()),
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

/// A Member's Host with Riley's and Sam's accounts and tokens in place.
struct World {
    /// Keeps the database file and master key alive.
    _dir: tempfile::TempDir,
    store: LibraryStore,
    riley: i64,
    riley_token: JobSecretRef,
    sam_token: JobSecretRef,
}

/// Builds the [`World`]: Riley owns the Host, Sam does not.
async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(dir.path()).await;
    world_on(dir, store).await
}

/// Builds the [`World`] on an in-memory library that behaves like an
/// external database plugin under `profile`.
async fn profile_world(profile: crate::test_support::Profile) -> World {
    let dir = tempfile::tempdir().unwrap();
    crate::configure_master_key(dir.path()).expect("master key");
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    world_on(dir, store).await
}

/// Fills `store` with the [`World`]'s users, accounts, Host and tokens.
async fn world_on(dir: tempfile::TempDir, store: LibraryStore) -> World {
    let riley = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    let sam = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap()
        .id;
    add_account(&store, "riley-acct").await;
    add_account(&store, "sam-acct").await;
    link(&store, riley, "riley-acct").await;
    link(&store, sam, "sam-acct").await;
    add_host(&store, riley).await;
    let riley_token = save_token(&store, "riley-acct", "riley-token-v1").await;
    let sam_token = save_token(&store, "sam-acct", "sam-token-v1").await;
    World {
        _dir: dir,
        store,
        riley,
        riley_token,
        sam_token,
    }
}

/// Claims the next network job as [`HOST`].
async fn claim(store: &LibraryStore) -> Option<RemoteJobClaim> {
    claim_remote_job(store, HOST, JobResourceClass::Network, SETTINGS, None)
        .await
        .unwrap()
        .claimed()
}

/// Expires the job's lease as if the Host vanished, and reclaims it.
async fn expire_lease(store: &LibraryStore, job_id: &str) {
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::LeaseExpiresAt, Expr::value(Some(past)))
        .filter(jobs::Column::Id.eq(job_id))
        .exec(store.db())
        .await
        .unwrap();
    assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);
    // The vanished holder's permits expire with its lease.
    library_leases::Entity::update_many()
        .col_expr(library_leases::Column::ExpiresAtMs, Expr::value(0i64))
        .exec(store.db())
        .await
        .unwrap();
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::RunAfter,
            Expr::value(chrono::Utc::now().to_rfc3339()),
        )
        .filter(jobs::Column::Id.eq(job_id))
        .exec(store.db())
        .await
        .unwrap();
}

/// A Host is handed only its owner's jobs and secrets, and gives its
/// permits back when the job ends.
#[tokio::test]
async fn a_remote_claim_hands_only_the_owners_secrets() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    enqueue(&w.store, JobKind::Scan, "sam-acct").await;
    let riley_job = enqueue(&w.store, JobKind::Scan, "riley-acct").await;

    let claimed = claim(&w.store).await.expect("Riley's job is claimed");
    assert_eq!(claimed.job.id, riley_job);
    assert_eq!(
        claimed.job.lease_owner.as_deref(),
        Some(remote_lease_owner(HOST).as_str())
    );
    assert_eq!(claimed.secrets.len(), 1);
    assert_eq!(claimed.secrets[0].secret_ref, w.riley_token);
    assert_eq!(claimed.secrets[0].value.as_slice(), b"riley-token-v1");
    let debug = format!("{claimed:?}");
    assert!(!debug.contains("riley-token-v1"), "{debug}");
    assert!(claim(&w.store).await.is_none(), "Sam's job is never handed");

    let fence = claimed.job.lease_generation;
    // The handoff names the rows handed, for this node and fence only.
    assert_eq!(
        handed_secret_refs(&w.store, HOST, &riley_job, fence)
            .await
            .unwrap(),
        std::slice::from_ref(&w.riley_token)
    );
    assert!(
        handed_secret_refs(&w.store, "another-node", &riley_job, fence)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(handed_secret_refs(&w.store, HOST, &riley_job, fence + 1)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        renew_remote_job(&w.store, HOST, &riley_job, fence, SETTINGS, Some("half"))
            .await
            .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &riley_job,
            fence,
            SETTINGS.limits,
            RemoteOutcome::Complete {
                detail: Some("done"),
                download_episodes: true,
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    assert!(
        live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "permits are given back at the end"
    );
}

/// A job that names its account by label, or by its id in another case,
/// is handed that account's secrets: the same accounts the executor and
/// the trust check resolve.
#[tokio::test]
async fn a_job_naming_its_account_by_label_gets_its_secrets() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("Riley Main"))
        .filter(accounts::Column::AccountId.eq("riley-acct"))
        .exec(w.store.db())
        .await
        .unwrap();
    for needle in ["riley main", "RILEY-ACCT"] {
        let job = enqueue(&w.store, JobKind::Scan, needle).await;
        let claimed = claim(&w.store).await.expect("Riley's job is claimed");
        assert_eq!(claimed.job.id, job, "{needle}");
        let refs: Vec<&JobSecretRef> = claimed.secrets.iter().map(|s| &s.secret_ref).collect();
        assert_eq!(refs, vec![&w.riley_token], "{needle}");
        assert_eq!(
            finish_remote_job(
                &w.store,
                HOST,
                &job,
                claimed.job.lease_generation,
                SETTINGS.limits,
                RemoteOutcome::Complete {
                    detail: None,
                    download_episodes: true,
                }
            )
            .await
            .unwrap(),
            RemoteFinish::Done,
            "{needle}"
        );
    }
}

/// A handoff whose lease ran out while the secrets were read records
/// nothing, so the secrets are not handed out.
#[tokio::test]
async fn a_handoff_after_the_lease_ran_out_records_nothing() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.fence().unwrap();
    assert!(remote_work::record_handoff(&w.store, HOST, &fence, &[])
        .await
        .unwrap());
    let past = (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::LeaseExpiresAt, Expr::value(Some(past)))
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    assert!(!remote_work::record_handoff(&w.store, HOST, &fence, &[])
        .await
        .unwrap());
}

/// A job pinned to an instance is handed only that plugin's secrets, even
/// when another plugin holds an account with the same id.
#[tokio::test]
async fn a_pinned_job_gets_only_its_plugins_secrets() {
    const OTHER: &str = "path:file:///tmp/other#other";
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let now = chrono::Utc::now().to_rfc3339();
    accounts::ActiveModel {
        plugin_key: Set(OTHER.into()),
        account_id: Set("riley-acct".into()),
        marketplace: Set("us".into()),
        label: Set(None),
        scan_enabled: Set(1),
        source: Set("test".into()),
        connection_status: Set("active".into()),
        created_at: Set(now.clone()),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(w.store.db())
    .await
    .unwrap();
    let other = build_sealed_record(
        b"other-token",
        secret_kind::SOURCE_AUTH,
        OTHER,
        secret_account_type::INTEGRATION,
        "riley-acct",
        "riley-acct.auth",
    )
    .unwrap();
    upsert_secret(w.store.db(), &other).await.unwrap();
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    let instance = super::instances::create_plugin_instance(&w.store, &operator, PLUGIN, "")
        .await
        .unwrap();

    let job_for = |instance_id: Option<String>| {
        let store = w.store.clone();
        async move {
            let outcome = store
                .enqueue_job(EnqueueJobSpec {
                    kind: JobKind::Scan,
                    payload: JobPayload {
                        account: Some("riley-acct".into()),
                        plugin_instance_id: instance_id,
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
            store.get_job(&id).await.unwrap().unwrap()
        }
    };
    let unpinned = job_for(None).await;
    assert_eq!(job_secret_refs(&w.store, &unpinned).await.unwrap().len(), 2);
    let pinned = job_for(Some(instance.id.to_string())).await;
    assert_eq!(
        job_secret_refs(&w.store, &pinned).await.unwrap(),
        vec![w.riley_token.clone()]
    );
    let dangling = job_for(Some("pi_missing".into())).await;
    assert!(job_secret_refs(&w.store, &dangling)
        .await
        .unwrap()
        .is_empty());
}

/// A Host renews the permits its claim took even after the account is
/// relabelled so the job's name no longer reaches it.
#[tokio::test]
async fn a_relabelled_account_keeps_the_claims_permit_renewed() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    // An Administrator's Host is trusted with every job, so the relabel
    // does not cost it the job's trust.
    crate::entities::users::Entity::update_many()
        .col_expr(
            crate::entities::users::Column::Role,
            Expr::value(UserRole::Administrator.as_str()),
        )
        .filter(crate::entities::users::Column::Id.eq(w.riley))
        .exec(w.store.db())
        .await
        .unwrap();
    let label = |value: &'static str| {
        let store = w.store.clone();
        async move {
            accounts::Entity::update_many()
                .col_expr(accounts::Column::Label, Expr::value(value))
                .filter(accounts::Column::AccountId.eq("riley-acct"))
                .exec(store.db())
                .await
                .unwrap();
        }
    };
    label("Riley Main").await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley main").await;
    let claimed = claim(&w.store).await.unwrap();
    let account = account_semaphore(PLUGIN, "riley-acct");
    let before = live_permits(&w.store, &account, 1).await.unwrap();
    assert_eq!(before.len(), 1);

    label("Something Else").await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(
        renew_remote_job(
            &w.store,
            HOST,
            &job_id,
            claimed.job.lease_generation,
            SETTINGS,
            None
        )
        .await
        .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );
    let after = live_permits(&w.store, &account, 1).await.unwrap();
    assert_eq!(after.len(), 1);
    assert!(
        after[0].lease.expires_at_ms > before[0].lease.expires_at_ms,
        "the account permit the claim took is still renewed"
    );
}

/// Jobs naming one account by id and by label share its permit: the
/// second is not claimed while the first runs.
#[tokio::test]
async fn jobs_naming_one_account_two_ways_share_its_permit() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("Riley Main"))
        .filter(accounts::Column::AccountId.eq("riley-acct"))
        .exec(w.store.db())
        .await
        .unwrap();
    enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    enqueue(&w.store, JobKind::Scan, "riley main").await;
    let first = claim(&w.store).await.expect("one job is claimed");
    assert!(
        claim(&w.store).await.is_none(),
        "the other waits for the account's permit"
    );
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &first.job.id,
            first.job.lease_generation,
            SETTINGS.limits,
            RemoteOutcome::Complete {
                detail: None,
                download_episodes: true,
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    assert!(claim(&w.store).await.is_some(), "then the other runs");
}

/// Giving back a claim that resumed a suspended job keeps it a resume:
/// the flag is set again and no attempt is taken back.
#[tokio::test]
async fn a_released_resume_stays_a_resume() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let payload = serde_json::to_string(&JobPayload {
        account: Some("riley-acct".into()),
        resume_pending: true,
        ..Default::default()
    })
    .unwrap();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::Payload, Expr::value(payload))
        .col_expr(jobs::Column::AttemptCount, Expr::value(1i64))
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    let claimed = claim(&w.store).await.unwrap();
    assert!(claimed.resumed);
    assert_eq!(
        release_remote_job(
            &w.store,
            HOST,
            &job_id,
            claimed.job.lease_generation,
            SETTINGS.limits
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert!(job.payload.resume_pending, "the resume flag is back");
    assert_eq!(job.attempt_count, 1, "the earlier attempt is kept");
    assert!(claim(&w.store).await.unwrap().resumed);
}

/// Whether a released claim was a resume is the library's record, not the
/// Host's: a claim that spent an attempt gets it back and never becomes a
/// resume, even right after a resumed claim of the same job, so a Host
/// cannot keep a job by claiming and releasing it without spending its
/// attempts.
#[tokio::test]
async fn a_release_follows_the_librarys_record_of_the_claim() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let payload = serde_json::to_string(&JobPayload {
        account: Some("riley-acct".into()),
        resume_pending: true,
        ..Default::default()
    })
    .unwrap();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::Payload, Expr::value(payload))
        .col_expr(jobs::Column::AttemptCount, Expr::value(1i64))
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    // The resumed claim finishes as a failure, so the next claim is an
    // ordinary one that spends an attempt.
    let resumed = claim(&w.store).await.unwrap();
    assert!(resumed.resumed);
    assert_eq!(
        resumed.job.payload.resumed_generation,
        Some(resumed.job.lease_generation)
    );
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &job_id,
            resumed.job.lease_generation,
            SETTINGS.limits,
            RemoteOutcome::Fail {
                kind: "store_error",
                message: "the store failed",
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    // Past its retry backoff.
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::RunAfter,
            Expr::value((chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339()),
        )
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    for _ in 0..3 {
        let ordinary = claim(&w.store).await.unwrap();
        assert!(!ordinary.resumed);
        assert_eq!(ordinary.job.attempt_count, 2);
        assert_eq!(
            release_remote_job(
                &w.store,
                HOST,
                &job_id,
                ordinary.job.lease_generation,
                SETTINGS.limits
            )
            .await
            .unwrap(),
            RemoteFinish::Done
        );
        let job = w.store.get_job(&job_id).await.unwrap().unwrap();
        assert!(!job.payload.resume_pending, "never made a resume");
        assert_eq!(job.attempt_count, 1, "the attempt it spent is back");
    }
}

/// A fence reclaimed while the Host was away, presented by another node,
/// or whose account was unlinked, is lost.
#[tokio::test]
async fn fences_lost_while_the_host_was_away_stay_lost() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let first = claim(&w.store).await.unwrap();
    let stale = first.job.lease_generation;

    // A reconnect within the lease presents the fence again and keeps it.
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, stale, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );

    // The host stays away past its lease; the job is reclaimed and claimed
    // again under a new generation.
    expire_lease(&w.store, &job_id).await;
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, stale, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Lost,
        "a reclaimed fence is lost on resume"
    );
    let second = claim(&w.store).await.expect("claimed again");
    assert!(second.job.lease_generation > stale);
    for outcome in [
        RemoteOutcome::Complete {
            detail: None,
            download_episodes: true,
        },
        RemoteOutcome::Fail {
            kind: "x",
            message: "y",
        },
    ] {
        assert_eq!(
            finish_remote_job(&w.store, HOST, &job_id, stale, SETTINGS.limits, outcome)
                .await
                .unwrap(),
            RemoteFinish::Lost
        );
    }
    // Another node cannot present the Host's fence.
    assert_eq!(
        renew_remote_job(
            &w.store,
            "other-node",
            &job_id,
            second.job.lease_generation,
            SETTINGS,
            None
        )
        .await
        .unwrap(),
        RemoteRenew::Lost
    );
    // Unlinking the account mid-job loses the fence on the next renewal.
    account_links::Entity::delete_many()
        .exec(w.store.db())
        .await
        .unwrap();
    assert_eq!(
        renew_remote_job(
            &w.store,
            HOST,
            &job_id,
            second.job.lease_generation,
            SETTINGS,
            None
        )
        .await
        .unwrap(),
        RemoteRenew::Lost
    );
    let _ = w.riley;
}

/// Write-back needs a live fence, a secret handed under it, a valid value
/// and a node that is still trusted.
#[tokio::test]
async fn write_back_needs_a_live_fence_and_a_handed_secret() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;

    let write = |secret: JobSecretRef, generation: i64, value: &'static str| {
        let store = w.store.clone();
        let job_id = job_id.clone();
        async move {
            write_back_job_secret(&store, HOST, &job_id, generation, &secret, value.as_bytes())
                .await
                .unwrap()
        }
    };
    assert_eq!(
        write(w.riley_token.clone(), fence, "riley-token-v2").await,
        WriteBack::Written
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v2");
    assert_eq!(
        write(w.sam_token.clone(), fence, "stolen").await,
        WriteBack::Refused("secret_not_handed")
    );
    assert_eq!(read_token(&w.store, &w.sam_token).await, "sam-token-v1");
    assert_eq!(
        write(w.riley_token.clone(), fence + 1, "riley-token-v3").await,
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(
        write(w.riley_token.clone(), fence, "").await,
        WriteBack::Refused("invalid_value")
    );

    // After the job ends the fence is gone, so is write-back.
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &job_id,
            fence,
            SETTINGS.limits,
            RemoteOutcome::Fail {
                kind: "store",
                message: "boom"
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    assert_eq!(
        write(w.riley_token.clone(), fence, "riley-token-v4").await,
        WriteBack::Refused("fence_not_live")
    );

    // A revoked node writes nothing back even under a live fence.
    let retry = claim(&w.store).await;
    assert!(retry.is_none(), "the failed job waits out its backoff");
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::RunAfter,
            Expr::value(chrono::Utc::now().to_rfc3339()),
        )
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    let again = claim(&w.store).await.expect("claimed after backoff");
    node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::RevokedAt,
            Expr::value(Some(chrono::Utc::now().to_rfc3339())),
        )
        .exec(w.store.db())
        .await
        .unwrap();
    assert_eq!(
        write(
            w.riley_token.clone(),
            again.job.lease_generation,
            "riley-token-v5"
        )
        .await,
        WriteBack::Refused("node_untrusted")
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v2");
}

fn filter(kinds: &[&str], plugins: &[&str]) -> JobClaimFilter {
    JobClaimFilter {
        kinds: kinds.iter().map(|k| (*k).to_string()).collect(),
        plugin_keys: plugins.iter().map(|p| (*p).to_string()).collect(),
        scope: bookclerk_node_proto::ClaimScope::AllMembers,
    }
}

async fn claim_filtered(store: &LibraryStore, filter: &JobClaimFilter) -> Option<RemoteJobClaim> {
    claim_remote_job(
        store,
        HOST,
        JobResourceClass::Network,
        SETTINGS,
        Some(filter),
    )
    .await
    .unwrap()
    .claimed()
}

/// A Host's own filter narrows its claims: a plugin it did not consent to
/// and a kind it does not run are never claimed, and the job stays
/// pending, unspent, for a node that can take it.
#[tokio::test]
async fn a_host_claims_only_consented_plugins_and_kinds() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;

    for refused in [
        filter(&["scan"], &[]),
        filter(&["scan"], &["path:file:///tmp/other#other"]),
        filter(&["acquire"], &[PLUGIN]),
        filter(&[], &[PLUGIN]),
    ] {
        assert!(
            claim_filtered(&w.store, &refused).await.is_none(),
            "{refused:?} claimed the job"
        );
    }
    let untouched = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(untouched.state, crate::models::JobState::Pending);
    assert_eq!(untouched.attempt_count, 0);
    assert!(
        live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "a filtered-out job takes no permit"
    );

    let claimed = claim_filtered(&w.store, &filter(&["scan"], &[PLUGIN]))
        .await
        .expect("a consented plugin is claimed");
    assert_eq!(claimed.job.id, job_id);
    assert_eq!(claimed.plugin_keys, vec![PLUGIN.to_string()]);
    assert_eq!(claimed.source_plugin_key.as_deref(), Some(PLUGIN));
}

/// An unpinned job whose account id exists under two plugins has no one
/// source a Host could run, so no filter admits it, even one consenting to
/// both plugins: it stays pending for a node that holds the database.
#[tokio::test]
async fn a_job_without_one_source_plugin_passes_no_filter() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    const OTHER: &str = "path:file:///tmp/other#other";
    let now = chrono::Utc::now().to_rfc3339();
    accounts::ActiveModel {
        plugin_key: Set(OTHER.into()),
        account_id: Set("riley-acct".into()),
        marketplace: Set("us".into()),
        label: Set(None),
        scan_enabled: Set(1),
        source: Set("test".into()),
        connection_status: Set("active".into()),
        created_at: Set(now.clone()),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(w.store.db())
    .await
    .unwrap();
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let record = w.store.get_job(&job_id).await.unwrap().unwrap();
    let keys = job_plugin_keys(&w.store, &record).await.unwrap().unwrap();
    assert_eq!(keys.len(), 2, "both plugins hold the account");
    assert_eq!(
        job_source_plugin_key(&w.store, &record).await.unwrap(),
        None
    );
    let both = filter(&["scan"], &[PLUGIN, OTHER]);
    assert!(!both.admits(&w.store, &record).await.unwrap());
    assert!(claim_filtered(&w.store, &both).await.is_none());
    let untouched = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(untouched.state, crate::models::JobState::Pending);
    assert_eq!(untouched.attempt_count, 0, "no attempt is spent");
}

/// A job pinned to an instance but naming no account has one source
/// plugin, yet no filter admits it: a Host is handed one account's
/// secrets, and this job has none to hand. Naming the account admits it.
#[tokio::test]
async fn a_pinned_job_without_an_account_passes_no_filter() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let actor = ConfigActor::Operator { id: "test".into() };
    let instance = create_plugin_instance(&w.store, &actor, PLUGIN, "Pinned")
        .await
        .unwrap();
    let pinned = |account: Option<&str>| JobPayload {
        plugin_instance_id: Some(instance.id.to_string()),
        account: account.map(str::to_string),
        ..Default::default()
    };
    let EnqueueOutcome::Created { id } = w
        .store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: pinned(None),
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
    let mut record = w.store.get_job(&id).await.unwrap().unwrap();
    assert_eq!(
        job_source_plugin_key(&w.store, &record)
            .await
            .unwrap()
            .as_deref(),
        Some(PLUGIN)
    );
    let consented = filter(&["acquire"], &[PLUGIN]);
    assert!(!consented.admits(&w.store, &record).await.unwrap());
    record.payload = pinned(Some("riley-acct"));
    assert!(consented.admits(&w.store, &record).await.unwrap());
}

/// A job naming its account by label, or by its id in another case, is
/// filtered by that account's plugin, as the executor resolves it.
#[tokio::test]
async fn a_filter_resolves_an_account_named_by_label() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value("Riley Main"))
        .filter(accounts::Column::AccountId.eq("riley-acct"))
        .exec(w.store.db())
        .await
        .unwrap();
    for needle in ["riley main", "RILEY-ACCT"] {
        let job_id = enqueue(&w.store, JobKind::Scan, needle).await;
        let claimed = claim_filtered(&w.store, &filter(&["scan"], &[PLUGIN]))
            .await
            .unwrap_or_else(|| panic!("{needle}: a consented plugin is claimed"));
        assert_eq!(claimed.job.id, job_id, "{needle}");
        assert_eq!(claimed.plugin_keys, vec![PLUGIN.to_string()], "{needle}");
        finish_remote_job(
            &w.store,
            HOST,
            &job_id,
            claimed.job.lease_generation,
            SETTINGS.limits,
            RemoteOutcome::Complete {
                detail: None,
                download_episodes: true,
            },
        )
        .await
        .unwrap();
    }
}

/// A scan of every account names no plugin, so no filter admits it.
#[tokio::test]
async fn a_job_whose_plugins_are_unknown_passes_no_filter() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job = w
        .store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 256,
            run_after: None,
        })
        .await
        .unwrap();
    assert!(matches!(job, EnqueueOutcome::Created { .. }));
    let record = w
        .store
        .list_job_claim_candidates(JobResourceClass::Network, None, 8)
        .await
        .unwrap()
        .jobs
        .pop()
        .unwrap();
    assert_eq!(job_plugin_keys(&w.store, &record).await.unwrap(), None);
    assert!(!filter(&["scan"], &[PLUGIN])
        .admits(&w.store, &record)
        .await
        .unwrap());
}

/// A released job goes back to pending without spending its attempt and
/// with its permits given back; the released fence is lost.
#[tokio::test]
async fn a_released_job_returns_unspent() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;
    assert_eq!(claimed.job.attempt_count, 1);

    assert_eq!(
        release_remote_job(&w.store, HOST, &job_id, fence, SETTINGS.limits)
            .await
            .unwrap(),
        RemoteFinish::Done
    );
    let back = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(back.state, crate::models::JobState::Pending);
    assert_eq!(back.attempt_count, 0);
    assert!(
        live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "permits are given back"
    );
    assert_eq!(
        release_remote_job(&w.store, HOST, &job_id, fence, SETTINGS.limits)
            .await
            .unwrap(),
        RemoteFinish::Lost
    );
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Lost
    );
    let again = claim(&w.store).await.expect("the job is claimable again");
    assert_eq!(again.job.id, job_id);
    assert!(again.job.lease_generation > fence);
}

/// What a Host reads about its deployments is scoped to the deployments
/// that target it: another node's instance, observation and archive are
/// out of reach, a Host cannot claim `healthy`, and a revoked Host reads
/// nothing.
#[tokio::test]
async fn remote_reads_are_scoped_to_the_nodes_own_deployments() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let actor = ConfigActor::Operator { id: "test".into() };
    let url = put_artifact_blob(&w.store, b"archive bytes").await.unwrap();
    let archive = url.strip_prefix("blob:sha256:").unwrap().to_string();
    add_plugin_version(
        &w.store,
        &actor,
        PluginVersion {
            plugin_key: PLUGIN.into(),
            version: "1.0.0".into(),
            manifest_id: "store".into(),
            manifest_toml: String::new(),
            settings: Default::default(),
            artifacts: vec![PluginArtifact {
                target: "any".into(),
                url: url.clone(),
                format: "tar.gz".into(),
                archive_root: ".".into(),
                archive_sha256: archive.clone(),
                payload_root_sha256: "ab".repeat(32),
                executable: "guest".into(),
            }],
            publisher_verified: false,
            grant_json: String::new(),
            coordinate: String::new(),
            installed_at: String::new(),
            installed_by: String::new(),
        },
    )
    .await
    .unwrap();
    activate_version(&w.store, &actor, PLUGIN, "1.0.0", HOST)
        .await
        .unwrap();
    let here = create_plugin_instance(&w.store, &actor, PLUGIN, "")
        .await
        .unwrap();
    let elsewhere = create_plugin_instance(&w.store, &actor, PLUGIN, "")
        .await
        .unwrap();
    let mine = ensure_plugin_deployment(&w.store, &actor, &here.id, HOST, DesiredState::Present)
        .await
        .unwrap();
    let theirs = ensure_plugin_deployment(
        &w.store,
        &actor,
        &elsewhere.id,
        "node-other",
        DesiredState::Present,
    )
    .await
    .unwrap();

    let listed = remote_deployments_for_node(&w.store, HOST).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].deployment.deployment_id, mine.deployment_id);
    assert_eq!(listed[0].version.as_ref().unwrap().version, "1.0.0");
    assert!(remote_instance_for_node(&w.store, HOST, here.id.as_str())
        .await
        .unwrap()
        .is_some_and(|instance| instance.trust != NodeTrust::All));
    assert!(
        remote_instance_for_node(&w.store, HOST, elsewhere.id.as_str())
            .await
            .unwrap()
            .is_none()
    );
    assert!(remote_instance_for_node(&w.store, HOST, "not an id")
        .await
        .unwrap()
        .is_none());
    assert!(artifact_served_to_node(&w.store, HOST, &archive)
        .await
        .unwrap());
    assert!(!artifact_served_to_node(&w.store, HOST, &"cd".repeat(32))
        .await
        .unwrap());
    let observation = |deployment_id, status| RemoteObservation {
        deployment_id,
        status,
        detail: "awaiting_host_consent",
        applied_config_revision: None,
    };
    assert!(record_remote_observation(
        &w.store,
        HOST,
        "inc",
        &observation(&mine.deployment_id, DeploymentStatus::Error)
    )
    .await
    .unwrap());
    assert!(!record_remote_observation(
        &w.store,
        HOST,
        "inc",
        &observation(&theirs.deployment_id, DeploymentStatus::Error)
    )
    .await
    .unwrap());
    assert!(
        !record_remote_observation(
            &w.store,
            HOST,
            "inc",
            &observation(&mine.deployment_id, DeploymentStatus::Healthy)
        )
        .await
        .unwrap(),
        "a host does not claim healthy"
    );

    node_credentials::Entity::update_many()
        .col_expr(
            node_credentials::Column::RevokedAt,
            Expr::value(Some(chrono::Utc::now().to_rfc3339())),
        )
        .filter(node_credentials::Column::NodeId.eq(HOST))
        .exec(w.store.db())
        .await
        .unwrap();
    assert!(remote_deployments_for_node(&w.store, HOST)
        .await
        .unwrap()
        .is_empty());
    assert!(remote_instance_for_node(&w.store, HOST, here.id.as_str())
        .await
        .unwrap()
        .is_none());
    assert!(!artifact_served_to_node(&w.store, HOST, &archive)
        .await
        .unwrap());
}

/// A store row for `account_id` as a guest's scan would produce it.
fn scanned(account_id: &str, product_id: &str) -> crate::store::NewBook {
    crate::store::NewBook {
        product_id: product_id.into(),
        plugin_key: "path:file:///tmp/other#other".into(),
        source: "spoofed".into(),
        account_id: account_id.into(),
        asin: None,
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
    }
}

/// The library row of `product_id` for `account_id`, if any.
async fn book_row(
    store: &LibraryStore,
    account_id: &str,
    product_id: &str,
) -> Option<crate::AcquireTitle> {
    store
        .all_acquire_titles(Some(account_id))
        .await
        .unwrap()
        .into_iter()
        .find(|book| book.product_id == product_id)
}

/// A Member's Host returns its scan's rows; the owner writes the rows for
/// the job's account (forcing the plugin and the account's label), and
/// refuses a whole batch carrying a row for another user's account, a
/// malformed row, or another plugin.
#[tokio::test]
async fn a_members_host_writes_scan_rows_only_for_its_own_accounts() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;

    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            vec![scanned("riley-acct", "p1")]
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 1 }
    );
    let row = book_row(&w.store, "riley-acct", "p1")
        .await
        .expect("written");
    assert_eq!(row.plugin_key, PLUGIN);
    assert_eq!(row.source, "test", "labelled from the account row");

    for (rows, reason) in [
        (
            vec![scanned("riley-acct", "p2"), scanned("sam-acct", "s1")],
            "account_not_in_job",
        ),
        (vec![scanned("", "p3")], "invalid_row"),
    ] {
        assert_eq!(
            accept_scan_results(&w.store, HOST, &job_id, fence, PLUGIN, rows)
                .await
                .unwrap(),
            ScanAccept::Refused(reason)
        );
    }
    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            fence,
            "path:file:///tmp/other#other",
            vec![scanned("riley-acct", "p4")]
        )
        .await
        .unwrap(),
        ScanAccept::Refused("plugin_not_in_job")
    );
    assert!(
        book_row(&w.store, "riley-acct", "p2").await.is_none(),
        "nothing of a refused batch is written"
    );
    assert!(book_row(&w.store, "sam-acct", "s1").await.is_none());

    // Unlinking Riley's account loses the job on the next batch.
    account_links::Entity::delete_many()
        .exec(w.store.db())
        .await
        .unwrap();
    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            vec![scanned("riley-acct", "p5")]
        )
        .await
        .unwrap(),
        ScanAccept::Lost,
        "trust is re-checked on every batch"
    );
    assert!(book_row(&w.store, "riley-acct", "p5").await.is_none());
}

/// A reading limit that hides every horror title from `user_id`.
async fn limit(store: &LibraryStore, user_id: i64) {
    let scope = crate::PatronScope {
        rules: vec![crate::ScopeRule {
            field: crate::ScopeField::Genre,
            value: "Horror".into(),
            effect: crate::RuleEffect::Exclude,
        }],
        explicit: Default::default(),
    };
    crate::set_patron_scope(store, user_id, Some(scope))
        .await
        .unwrap();
}

/// The branch of a patron with a reading limit reports no scan: a limit set
/// while it runs one loses the job, no later one goes to it, and the scan
/// that replaces it reads the account whole. Its acquires still run.
#[tokio::test]
async fn a_limited_patrons_host_reports_no_scan() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let report = |product: &str| {
        let rows = vec![scanned("riley-acct", product)];
        accept_scan_results(&w.store, HOST, &job_id, fence, PLUGIN, rows)
    };
    assert_eq!(
        report("p1").await.unwrap(),
        ScanAccept::Accepted { upserted: 1 }
    );
    let end = HandedPassEnd {
        account_id: "riley-acct",
        sync_token: "t1",
        complete: true,
        full: true,
    };
    accept_scan_pass_end(&w.store, HOST, &job_id, fence, PLUGIN, end)
        .await
        .unwrap();
    let handed = || handed_sync_token(&w.store, PLUGIN, "riley-acct");
    assert_eq!(handed().await.unwrap(), "t1");

    limit(&w.store, w.riley).await;
    assert_eq!(report("p2").await.unwrap(), ScanAccept::Lost);
    assert!(book_row(&w.store, "riley-acct", "p2").await.is_none());
    assert_eq!(handed().await.unwrap(), "", "the next pass is a full one");
    expire_lease(&w.store, &job_id).await;
    assert!(claim(&w.store).await.is_none(), "not theirs to scan");

    let acquire = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    assert_eq!(claim(&w.store).await.expect("an acquire").job.id, acquire);
}

/// A Member's branch that sends a row for a title the library confirmed ends
/// the confirmation before it writes, so a batch that fails after that row
/// leaves nothing confirmed.
#[tokio::test]
async fn a_failed_batch_leaves_no_rewritten_holding_confirmed() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let report = |rows: Vec<_>| accept_scan_results(&w.store, HOST, &job_id, fence, PLUGIN, rows);
    let confirmed = || async {
        crate::entities::holdings::Entity::find()
            .filter(crate::entities::holdings::Column::Vouched.eq(1))
            .all(w.store.db())
            .await
            .unwrap()
            .len()
    };
    let rows = vec![scanned("riley-acct", "p1"), scanned("riley-acct", "p2")];
    report(rows).await.unwrap();
    let listed = ["p1".to_string(), "p2".to_string()];
    let library = crate::Reporter::Library;
    w.store
        .mark_holdings_seen(PLUGIN, "riley-acct", "pass", &listed, library)
        .await
        .unwrap();
    assert_eq!(confirmed().await, 2);

    let mut broken = scanned("riley-acct", "p3");
    broken.title = String::new();
    let rows = vec![scanned("riley-acct", "p1"), broken];
    report(rows).await.unwrap_err();
    assert_eq!(confirmed().await, 1, "p2 was not in the batch");
}

/// A Member's branch may report a title the library already knows under any
/// words: the title keeps the library's. An Owner's branch speaks for the
/// library, so what it reports is the library's word.
#[tokio::test]
async fn a_members_host_changes_no_title_the_library_knows() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let known = |account: &str, product: &str| {
        let mut book = scanned(account, product);
        book.plugin_key = PLUGIN.into();
        book.title = "Known Book".into();
        book.authors = Some("Ann Known".into());
        book.isbn = Some("9780441013593".into());
        book
    };
    w.store.upsert_book(&known("sam-acct", "s1")).await.unwrap();
    let works = || async {
        crate::entities::works::Entity::find()
            .all(w.store.db())
            .await
            .unwrap()
    };
    let before = works().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let report = |rows: Vec<_>| accept_scan_results(&w.store, HOST, &job_id, fence, PLUGIN, rows);

    let mut renamed = known("riley-acct", "s1");
    renamed.title = "Other Name".into();
    renamed.categories = Some("Children".into());
    report(vec![renamed, scanned("riley-acct", "p1")])
        .await
        .unwrap();
    let after = works().await;
    assert_eq!(after.len(), 2);
    assert!(after.contains(&before[0]), "{after:#?}");
    let vouched = |title: &str| {
        let row = after.iter().find(|work| work.title == title);
        row.map(|work| work.vouched)
    };
    assert_eq!(vouched("Known Book"), Some(1));
    assert_eq!(vouched("Title p1"), Some(0), "only the branch named it");
    assert!(book_row(&w.store, "riley-acct", "s1").await.is_some());

    // The same rows from a branch confirmed as an Owner's are the library's.
    crate::entities::users::Entity::update_many()
        .col_expr(
            crate::entities::users::Column::Role,
            sea_orm::sea_query::Expr::value("owner"),
        )
        .filter(crate::entities::users::Column::Id.eq(w.riley))
        .exec(w.store.db())
        .await
        .unwrap();
    report(vec![scanned("riley-acct", "p2")]).await.unwrap();
    let named = works().await;
    let p2 = named.iter().find(|work| work.title == "Title p2").unwrap();
    assert_eq!(p2.vouched, 1);
}

/// A Host's pass reports go through the same checks as its rows: a
/// removals batch or pass end for another user's account, a malformed one,
/// or one under a stale fence changes nothing, while the job's own account
/// gets its removals, its token and, after a complete full pass, the prune
/// of what no row of this attempt listed.
#[tokio::test]
async fn a_hosts_pass_reports_keep_the_accounts_sync_state() {
    let _guard = master_key_test_lock_async().await;
    for profile in crate::test_support::Profile::ALL {
        pass_reports_keep_sync_state(profile_world(profile).await, profile.name()).await;
    }
}

/// [`a_hosts_pass_reports_keep_the_accounts_sync_state`] on one [`World`];
/// `name` labels its profile.
async fn pass_reports_keep_sync_state(w: World, name: &str) {
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let rows = ["p1", "p2", "p3", "p4"]
        .map(|p| scanned("riley-acct", p))
        .to_vec();
    accept_scan_results(&w.store, HOST, &job_id, fence, PLUGIN, rows)
        .await
        .unwrap();
    let end = |account_id, sync_token, complete, full| HandedPassEnd {
        account_id,
        sync_token,
        complete,
        full,
    };

    // Refused or lost: nothing changes.
    let ids = |list: &[&str]| list.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    for (account, product_ids, generation, answer) in [
        (
            "sam-acct",
            ids(&["p1"]),
            fence,
            ScanAccept::Refused("account_not_in_job"),
        ),
        (
            "riley-acct",
            ids(&[" "]),
            fence,
            ScanAccept::Refused("invalid_product_id"),
        ),
        ("riley-acct", ids(&["p1"]), fence + 1, ScanAccept::Lost),
    ] {
        assert_eq!(
            accept_scan_removed(
                &w.store,
                HOST,
                &job_id,
                generation,
                PLUGIN,
                account,
                &product_ids
            )
            .await
            .unwrap(),
            answer
        );
    }
    assert_eq!(
        accept_scan_pass_end(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            end("riley-acct", "bad\ntoken", true, true)
        )
        .await
        .unwrap(),
        ScanAccept::Refused("invalid_token")
    );
    assert_eq!(
        accept_scan_pass_end(
            &w.store,
            HOST,
            &job_id,
            fence,
            "path:file:///tmp/other#other",
            end("riley-acct", "t", true, true)
        )
        .await
        .unwrap(),
        ScanAccept::Refused("plugin_not_in_job")
    );
    assert!(w
        .store
        .scan_state(PLUGIN, "riley-acct")
        .await
        .unwrap()
        .is_none());

    // The job's account: one removal, then a delta pass end keeps the rest.
    assert_eq!(
        accept_scan_removed(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            "riley-acct",
            &ids(&["p3"])
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 1 }
    );
    assert_eq!(
        accept_scan_pass_end(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            end("riley-acct", "t1", false, false)
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 0 }
    );
    let state = w
        .store
        .scan_state(PLUGIN, "riley-acct")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.sync_token, "t1");
    assert!(state.last_complete_at.is_none());
    assert_eq!(
        handed_sync_token(&w.store, PLUGIN, "riley-acct")
            .await
            .unwrap(),
        "",
        "no complete pass yet, so the next Host pass is full"
    );

    // A complete full pass under a new fence that listed p1 as a row and
    // p2 as a record with no row prunes only p4.
    expire_lease(&w.store, &job_id).await;
    let next = claim(&w.store).await.unwrap().job.lease_generation;
    let sighting = |account_id: &str, product_id: &str| ScanSighting {
        account_id: account_id.into(),
        product_id: product_id.into(),
    };
    assert_eq!(
        accept_scan_rows(
            &w.store,
            HOST,
            &job_id,
            next,
            PLUGIN,
            Vec::<crate::store::NewBook>::new(),
            vec![sighting("sam-acct", "p2")],
        )
        .await
        .unwrap(),
        ScanAccept::Refused("account_not_in_job"),
        "{name}: a sighting passes the same account checks"
    );
    assert_eq!(
        accept_scan_rows(
            &w.store,
            HOST,
            &job_id,
            next,
            PLUGIN,
            vec![scanned("riley-acct", "p1")],
            vec![sighting("riley-acct", "p2")],
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 1 },
        "{name}"
    );
    assert_eq!(
        accept_scan_pass_end(
            &w.store,
            HOST,
            &job_id,
            next,
            PLUGIN,
            end("riley-acct", "t2", true, true)
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 1 }
    );
    assert_eq!(
        handed_sync_token(&w.store, PLUGIN, "riley-acct")
            .await
            .unwrap(),
        "t2"
    );
    assert_eq!(
        w.store
            .remove_account_holdings(PLUGIN, "riley-acct", crate::HoldingSelection::All)
            .await
            .unwrap(),
        2,
        "{name}: p1 and p2 are still held"
    );
}

/// A results batch or a copy offer under a fence that expired and was
/// reclaimed is refused, and writes nothing.
#[tokio::test]
async fn a_stale_fence_cannot_write_scan_rows_or_open_uploads() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let stale = claim(&w.store).await.unwrap().job.lease_generation;
    expire_lease(&w.store, &job_id).await;
    let fresh = claim(&w.store).await.unwrap().job.lease_generation;
    assert!(fresh > stale);
    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            stale,
            PLUGIN,
            vec![scanned("riley-acct", "late")]
        )
        .await
        .unwrap(),
        ScanAccept::Lost
    );
    assert!(book_row(&w.store, "riley-acct", "late").await.is_none());
    finish_remote_job(
        &w.store,
        HOST,
        &job_id,
        fresh,
        SETTINGS.limits,
        RemoteOutcome::Complete {
            detail: None,
            download_episodes: true,
        },
    )
    .await
    .unwrap();

    let acquire = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let stale = claim(&w.store).await.unwrap().job.lease_generation;
    expire_lease(&w.store, &acquire).await;
    assert!(matches!(
        grant_copy_offer(
            &w.store,
            HOST,
            &acquire,
            stale,
            "shared-node",
            &holding_of(&w.store, &book_uuid).await,
            &files,
        )
        .await
        .unwrap(),
        UploadGrant::Lost
    ));
}

/// Reports the acquire `job_id` complete under `fence` with `detail`, as a
/// branch does once it has delivered every title.
async fn complete(store: &LibraryStore, job_id: &str, fence: i64, detail: &str) -> RemoteFinish {
    finish_remote_job(
        store,
        HOST,
        job_id,
        fence,
        SETTINGS.limits,
        RemoteOutcome::Complete {
            detail: Some(detail),
            download_episodes: false,
        },
    )
    .await
    .unwrap()
}

/// The account holding of the books row `book_uuid` (the id an upload is
/// granted for); empty for a uuid with no holding, which no grant accepts.
async fn holding_of(store: &LibraryStore, book_uuid: &str) -> String {
    store
        .acquire_title_of_holding(book_uuid)
        .await
        .unwrap()
        .map(|title| title.holding_id)
        .unwrap_or_default()
}

/// Grants, receives and commits one title's copy offer, marking the
/// title acquired first as the library's take of it would.
async fn take_title(
    store: &LibraryStore,
    job_id: &str,
    fence: i64,
    book_uuid: &str,
    files: &[bookclerk_node_proto::OfferedFile],
) {
    let holding = holding_of(store, book_uuid).await;
    let UploadGrant::Granted { upload_id, .. } =
        grant_copy_offer(store, HOST, job_id, fence, "owner", &holding, files)
            .await
            .unwrap()
    else {
        panic!("granted");
    };
    for index in 0..files.len() {
        assert!(record_upload_file(store, &upload_id, index).await.unwrap());
    }
    let key = format!("Author/{book_uuid}/{}", files[0].name);
    store
        .set_holding_acquire_status(
            &holding,
            crate::models::AcquireStatus::Acquired,
            Some(&key),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        commit_copy_offer(store, &upload_id).await.unwrap(),
        UploadCommit::Committed
    );
}

/// The owner decides an acquire's success: `complete` is refused while a
/// title of the job is still unacquired (the job keeps running and its
/// permits), and completes the job once every title is.
#[tokio::test]
async fn an_acquire_completes_only_once_every_title_is_in() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (first, files) = riley_title(&w.store).await;
    let second = w
        .store
        .scope(PLUGIN, "test")
        .upsert_book(&crate::store::NewBook {
            ..scanned("riley-acct", "t2")
        })
        .await
        .unwrap()
        .holding_id;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    take_title(&w.store, &job_id, fence, &first, &files).await;
    assert_eq!(
        complete(&w.store, &job_id, fence, "all done").await,
        RemoteFinish::Refused("titles_remaining"),
        "the host's word is not enough"
    );
    let running = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(running.state, crate::models::JobState::Running);
    assert!(
        !live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "the job keeps its permits"
    );
    take_title(&w.store, &job_id, fence, &second, &files).await;
    assert_eq!(
        complete(&w.store, &job_id, fence, "all done").await,
        RemoteFinish::Done
    );
    assert_eq!(
        w.store.get_job(&job_id).await.unwrap().unwrap().state,
        crate::models::JobState::Succeeded
    );
}

/// True when `token` opens `upload_id`.
async fn token_opens(store: &LibraryStore, upload_id: &str, token: &str) -> bool {
    authorize_upload(store, upload_id, token, false)
        .await
        .unwrap()
        .is_some()
}

/// Sets every upload's token to have expired.
async fn expire_tokens(store: &LibraryStore) {
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5))
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    node_upload_sessions::Entity::update_many()
        .col_expr(node_upload_sessions::Column::ExpiresAt, Expr::value(past))
        .exec(store.db())
        .await
        .unwrap();
}

/// An upload's token lives on while its fence does: a renewal of the
/// job's lease and an accepted file each extend it, and once the fence is
/// lost a renewal extends nothing.
#[tokio::test]
async fn a_live_fence_keeps_its_upload_token_alive() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let UploadGrant::Granted {
        upload_id, token, ..
    } = grant_copy_offer(
        &w.store,
        HOST,
        &job_id,
        fence,
        "owner",
        &holding_of(&w.store, &book_uuid).await,
        &files,
    )
    .await
    .unwrap()
    else {
        panic!("granted");
    };
    expire_tokens(&w.store).await;
    assert!(
        !token_opens(&w.store, &upload_id, &token).await,
        "an expired token opens nothing"
    );
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );
    assert!(
        token_opens(&w.store, &upload_id, &token).await,
        "a renewal extends the token"
    );

    expire_tokens(&w.store).await;
    assert!(record_upload_file(&w.store, &upload_id, 0).await.unwrap());
    assert!(
        token_opens(&w.store, &upload_id, &token).await,
        "an accepted file extends the token"
    );

    expire_tokens(&w.store).await;
    expire_lease(&w.store, &job_id).await;
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Lost
    );
    assert!(
        !token_opens(&w.store, &upload_id, &token).await,
        "a lost fence extends nothing"
    );
}

/// Aborting an upload answers what it had received, so the receiving node
/// can delete those copies; a second abort answers nothing, and a job's
/// uploads are aborted by fence only for that node and generation.
#[tokio::test]
async fn an_abort_answers_the_files_it_had_received() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, mut files) = riley_title(&w.store).await;
    files.push(bookclerk_node_proto::OfferedFile {
        name: "cover.jpg".into(),
        role: bookclerk_node_proto::CopyRole::Cover,
        content_type: None,
        track: None,
        ..files[0].clone()
    });
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let holding = holding_of(&w.store, &book_uuid).await;
    let UploadGrant::Granted { upload_id, .. } =
        grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
            .await
            .unwrap()
    else {
        panic!("granted");
    };
    assert!(record_upload_file(&w.store, &upload_id, 0).await.unwrap());
    // Re-sending the title supersedes the open upload, receipts and all.
    let UploadGrant::Granted {
        upload_id: again,
        superseded,
        ..
    } = grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
        .await
        .unwrap()
    else {
        panic!("granted again");
    };
    assert_eq!(superseded.len(), 1);
    assert_eq!(superseded[0].upload_id, upload_id);
    assert_eq!(superseded[0].received, [0usize].into_iter().collect());
    assert!(
        !record_upload_file(&w.store, &upload_id, 1).await.unwrap(),
        "an aborted upload records no more files"
    );
    assert!(abort_upload(&w.store, &upload_id).await.unwrap().is_none());

    assert!(record_upload_file(&w.store, &again, 1).await.unwrap());
    assert!(abort_job_uploads(&w.store, "host-other", &job_id, fence)
        .await
        .unwrap()
        .is_empty());
    assert!(abort_job_uploads(&w.store, HOST, &job_id, fence + 1)
        .await
        .unwrap()
        .is_empty());
    let aborted = abort_job_uploads(&w.store, HOST, &job_id, fence)
        .await
        .unwrap();
    assert_eq!(aborted.len(), 1);
    assert_eq!(aborted[0].upload_id, again);
    assert_eq!(aborted[0].received, [1usize].into_iter().collect());
    assert_eq!(
        commit_copy_offer(&w.store, &again).await.unwrap(),
        UploadCommit::Refused("upload_aborted")
    );
}

/// A job's uploads supersede across nodes: when the job's lease moves
/// from one Host to another, the new holder's grant of a title replaces
/// the old holder's still-open upload of it and answers it as superseded.
#[tokio::test]
async fn a_moved_lease_supersedes_the_old_hosts_upload() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    const OTHER: &str = "host-riley-2";
    add_branch_node(&w.store, OTHER, w.riley).await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let holding = holding_of(&w.store, &book_uuid).await;
    let UploadGrant::Granted { upload_id, .. } =
        grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
            .await
            .unwrap()
    else {
        panic!("granted");
    };
    // The lease moves to the other Host under a new generation.
    let moved = fence + 1;
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::LeaseOwner,
            Expr::value(Some(remote_lease_owner(OTHER))),
        )
        .col_expr(jobs::Column::LeaseGeneration, Expr::value(moved))
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    let UploadGrant::Granted {
        upload_id: again,
        superseded,
        ..
    } = grant_copy_offer(&w.store, OTHER, &job_id, moved, "owner", &holding, &files)
        .await
        .unwrap()
    else {
        panic!("the new holder is granted");
    };
    assert_eq!(superseded.len(), 1, "the old Host's upload is superseded");
    assert_eq!(superseded[0].upload_id, upload_id);
    assert_ne!(again, upload_id);
    assert!(
        !record_upload_file(&w.store, &upload_id, 0).await.unwrap(),
        "the old Host's upload records no more files"
    );
    assert!(record_upload_file(&w.store, &again, 0).await.unwrap());
}

/// The title Riley's acquire offers, with its one file.
async fn riley_title(store: &LibraryStore) -> (String, Vec<bookclerk_node_proto::OfferedFile>) {
    let book = store
        .scope(PLUGIN, "test")
        .upsert_book(&crate::store::NewBook {
            ..scanned("riley-acct", "t1")
        })
        .await
        .unwrap();
    (book.holding_id, offered_audio())
}

/// How many downloads `account` has in its pace window now.
async fn ledger_len(store: &LibraryStore, account: &str) -> usize {
    store
        .account_pace_state(PLUGIN, account, chrono::Utc::now())
        .await
        .unwrap()
        .window
        .starts
        .len()
}

/// A title whose edition a sibling title acquired first is answered
/// `edition_acquired` rather than uploaded again (#689): it already reads
/// acquired through its edition, which stays with the sibling while that
/// title is still in the library.
#[tokio::test]
async fn an_upload_keeps_the_edition_with_the_title_that_acquired_it() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let sam_book = w
        .store
        .scope(PLUGIN, "test")
        .upsert_book(&crate::store::NewBook {
            ..scanned("sam-acct", "t1")
        })
        .await
        .unwrap();
    let edition = w
        .store
        .edition_of_holding(&book_uuid)
        .await
        .unwrap()
        .expect("the title has an edition");
    assert_eq!(
        w.store
            .edition_of_holding(&sam_book.holding_id)
            .await
            .unwrap(),
        Some(edition.clone()),
        "one product on two accounts is one edition"
    );
    w.store
        .set_acquire_status(
            &sam_book.holding_id,
            "sam-acct",
            crate::models::AcquireStatus::Acquired,
            Some("Sam/Title/Title.m4b"),
            None,
        )
        .await
        .unwrap();
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    assert!(matches!(
        grant_title(&w.store, &job_id, fence, &book_uuid, &files).await,
        UploadGrant::Refused("edition_acquired")
    ));
    let book = w
        .store
        .acquire_title_of_holding(&book_uuid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(book.status, crate::models::AcquireStatus::Acquired);
    let kept = w
        .store
        .edition_acquisition(&edition)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, crate::models::AcquireStatus::Acquired);
    let sam_holding = w
        .store
        .acquire_title_of_holding(&sam_book.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.holding_id, sam_holding.holding_id);
    assert_eq!(kept.storage_key.as_deref(), Some("Sam/Title/Title.m4b"));
}

/// H-2: a node-local instance deploys only to the node that owns it, is
/// never placed by the scheduler, and never pins an acquire to its node.
#[tokio::test]
async fn a_node_local_instance_runs_only_on_its_node() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let actor = ConfigActor::Operator { id: "test".into() };
    assert!(
        create_node_local_instance(&w.store, &actor, PLUGIN, "no-such-node", "Desk")
            .await
            .is_err(),
        "the node must exist"
    );
    let instance = create_node_local_instance(&w.store, &actor, PLUGIN, HOST, "Desk")
        .await
        .unwrap();
    assert_eq!(instance.owner_node_id.as_deref(), Some(HOST));
    assert!(
        ensure_plugin_deployment(
            &w.store,
            &actor,
            &instance.id,
            "other-node",
            DesiredState::Present
        )
        .await
        .is_err(),
        "another node may not run it"
    );
    ensure_plugin_deployment(&w.store, &actor, &instance.id, HOST, DesiredState::Present)
        .await
        .expect("its own node runs it");
    assert!(put_plugin_placement(
        &w.store,
        &actor,
        &instance.id,
        &PlacementSpec {
            replicas: Replicas::Count(1),
            constraints: Vec::new(),
        },
        None
    )
    .await
    .is_err());
    let library = create_plugin_instance(&w.store, &actor, PLUGIN, "Shared")
        .await
        .unwrap();
    assert_eq!(library.owner_node_id, None);
    ensure_plugin_deployment(&w.store, &actor, &library.id, HOST, DesiredState::Present)
        .await
        .unwrap();
    let bound: std::collections::BTreeSet<String> = [PLUGIN.to_string()].into();
    let requires =
        resolve_job_requirements(&w.store, JobKind::Acquire, &JobPayload::default(), &bound)
            .await
            .unwrap();
    assert_eq!(
        requires,
        vec![library.id.to_string()],
        "only the library instance binds an acquire"
    );
}

/// A scan's rows are accepted only as the job's source plugin: a plugin
/// the job merely requires (a destination or integration) is refused, even
/// for a Host trusted with every job.
#[tokio::test]
async fn scan_rows_are_accepted_only_as_the_jobs_source_plugin() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    const OTHER: &str = "path:file:///tmp/dest#dest";
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    // An administrator's Host may run jobs that require other plugins.
    let admin = w
        .store
        .create_user(UserRole::Administrator, Some("Admin"), None)
        .await
        .unwrap()
        .id;
    nodes::Entity::update_many()
        .col_expr(nodes::Column::OwnerUserId, Expr::value(Some(admin)))
        .filter(nodes::Column::NodeId.eq(HOST))
        .exec(w.store.db())
        .await
        .unwrap();
    let destination = uuid::Uuid::new_v4().hyphenated().to_string();
    crate::entities::plugin_instances::ActiveModel {
        plugin_instance_id: Set(destination.clone()),
        plugin_key: Set(OTHER.into()),
        display_name: Set(String::new()),
        created_at: Set(chrono::Utc::now().to_rfc3339()),
        created_by: Set("test".into()),
        owner_node_id: Set(None),
    }
    .insert(w.store.db())
    .await
    .unwrap();
    let mut payload = w.store.get_job(&job_id).await.unwrap().unwrap().payload;
    payload.requires = vec![destination];
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::Payload,
            Expr::value(serde_json::to_string(&payload).unwrap()),
        )
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert!(
        job_plugin_keys(&w.store, &job)
            .await
            .unwrap()
            .unwrap()
            .contains(OTHER),
        "the job runs the destination plugin too"
    );
    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            fence,
            OTHER,
            vec![scanned("riley-acct", "d1")]
        )
        .await
        .unwrap(),
        ScanAccept::Refused("plugin_not_in_job")
    );
    assert!(book_row(&w.store, "riley-acct", "d1").await.is_none());
    assert_eq!(
        accept_scan_results(
            &w.store,
            HOST,
            &job_id,
            fence,
            PLUGIN,
            vec![scanned("riley-acct", "d2")]
        )
        .await
        .unwrap(),
        ScanAccept::Accepted { upserted: 1 }
    );
}

/// A repeat of the `complete` that completed the job gives back any permit
/// the node still holds for it (as if the completion had stopped before its
/// own release) and answers `Done` again.
#[tokio::test]
async fn a_repeated_completion_gives_back_left_permits() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    take_title(&w.store, &job_id, fence, &book_uuid, &files).await;
    assert_eq!(
        complete(&w.store, &job_id, fence, "done").await,
        RemoteFinish::Done
    );
    let network = class_semaphore(JobResourceClass::Network);
    assert!(live_permits(&w.store, &network, 8)
        .await
        .unwrap()
        .is_empty());
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    let semaphores = job_semaphores(&w.store, &job, SETTINGS.limits)
        .await
        .unwrap();
    let holder = format!(
        "{}left",
        job_permit_holder_prefix(&remote_lease_owner(HOST), &job_id, fence)
    );
    assert!(matches!(
        acquire_permits(
            &w.store,
            &semaphores,
            &holder,
            std::time::Duration::from_secs(60)
        )
        .await
        .unwrap(),
        PermitAcquire::Granted(_)
    ));
    assert!(!live_permits(&w.store, &network, 8)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        complete(&w.store, &job_id, fence, "done").await,
        RemoteFinish::Done,
        "the repeat answers the completion again"
    );
    assert!(
        live_permits(&w.store, &network, 8)
            .await
            .unwrap()
            .is_empty(),
        "the repeat gives the left permit back"
    );
    assert_eq!(
        complete(&w.store, &job_id, fence, "done").await,
        RemoteFinish::Done,
        "giving back is idempotent"
    );
    assert_eq!(
        w.store
            .get_job(&job_id)
            .await
            .unwrap()
            .unwrap()
            .progress
            .as_deref(),
        Some("done")
    );
}

/// A job whose cancel was requested never succeeds on a Host's word: a
/// scan's or an acquire's `complete` ends it cancelled, even with every
/// title of the acquire delivered.
#[tokio::test]
async fn a_cancelled_remote_job_never_succeeds() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let scan = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    w.store.request_job_cancel(&scan).await.unwrap();
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &scan,
            fence,
            SETTINGS.limits,
            RemoteOutcome::Complete {
                detail: Some("partial"),
                download_episodes: true,
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    assert_eq!(
        w.store.get_job(&scan).await.unwrap().unwrap().state,
        crate::models::JobState::Cancelled
    );

    let acquire = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    take_title(&w.store, &acquire, fence, &book_uuid, &files).await;
    w.store.request_job_cancel(&acquire).await.unwrap();
    assert_eq!(
        complete(&w.store, &acquire, fence, "done").await,
        RemoteFinish::Done
    );
    assert_eq!(
        w.store.get_job(&acquire).await.unwrap().unwrap().state,
        crate::models::JobState::Cancelled
    );
}

/// The completion `complete` writes re-checks the cancel in its own
/// statement: a cancel requested after the owner read the job leaves it
/// running, so `finish_remote_job` ends it cancelled instead.
#[tokio::test]
async fn a_completion_racing_a_cancel_never_succeeds() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    w.store.request_job_cancel(&job_id).await.unwrap();
    let lease = remote_job_fence(HOST, &job_id, fence);
    assert!(!w
        .store
        .complete_live_job_unless_cancelled(&lease, Some("done"))
        .await
        .unwrap());
    assert_eq!(
        w.store.get_job(&job_id).await.unwrap().unwrap().state,
        crate::models::JobState::Running
    );
}

/// A lease that ran out before the completion lands leaves the job
/// running for the reclaim, so `finish_remote_job` answers `Lost`.
#[tokio::test]
async fn a_completion_after_the_lease_ran_out_never_succeeds() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let expired = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    // The lease runs out, but nothing has reclaimed the job yet.
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::LeaseExpiresAt, Expr::value(Some(past)))
        .filter(jobs::Column::Id.eq(&expired))
        .exec(w.store.db())
        .await
        .unwrap();
    let lease = remote_job_fence(HOST, &expired, fence);
    assert!(!w
        .store
        .complete_live_job_unless_cancelled(&lease, Some("done"))
        .await
        .unwrap());
    assert_eq!(
        w.store.get_job(&expired).await.unwrap().unwrap().state,
        crate::models::JobState::Running
    );
}

/// A secret created for the account after the handoff cannot be written back.
#[tokio::test]
async fn write_back_accepts_only_the_secrets_handed_under_that_fence() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;
    assert_eq!(claimed.secrets.len(), 1);

    // A second token is created for the same account after the handoff:
    // it is one of the account's secrets now, but the Host never got it.
    let late = JobSecretRef {
        name: "riley-acct.refresh".into(),
        ..w.riley_token.clone()
    };
    let record = build_sealed_record(
        b"late-v1",
        &late.kind,
        &late.provider,
        secret_account_type::INTEGRATION,
        &late.account_id,
        &late.name,
    )
    .unwrap();
    upsert_secret(w.store.db(), &record).await.unwrap();
    assert!(job_secret_refs(&w.store, &claimed.job)
        .await
        .unwrap()
        .contains(&late));

    assert_eq!(
        write_back_job_secret(&w.store, HOST, &job_id, fence, &late, b"overwritten")
            .await
            .unwrap(),
        WriteBack::Refused("secret_not_handed")
    );
    assert_eq!(read_token(&w.store, &late).await, "late-v1");
    assert_eq!(
        write_back_job_secret(&w.store, HOST, &job_id, fence, &w.riley_token, b"riley-v2")
            .await
            .unwrap(),
        WriteBack::Written
    );
}

/// A renewal that finds a permit taken over answers `Lost` without pushing
/// the job's reclaim out.
#[tokio::test]
async fn a_renewal_that_is_lost_does_not_extend_the_lease() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;

    // The lease is close to running out, and another holder took the
    // job's permits over.
    let soon = chrono::Utc::now() + chrono::Duration::seconds(5);
    jobs::Entity::update_many()
        .col_expr(
            jobs::Column::LeaseExpiresAt,
            Expr::value(Some(soon.to_rfc3339())),
        )
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    library_leases::Entity::update_many()
        .col_expr(library_leases::Column::Holder, Expr::value("someone-else"))
        .exec(w.store.db())
        .await
        .unwrap();

    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, SETTINGS, None)
            .await
            .unwrap(),
        RemoteRenew::Lost
    );
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert!(
        job.lease_expires_at.unwrap() <= soon,
        "a lost renewal must not push the reclaim out"
    );
}

/// A released claim is claimable again at once, with no attempt spent.
#[tokio::test]
async fn a_released_claim_is_given_back_unspent() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;

    assert_eq!(
        release_remote_job(&w.store, HOST, &job_id, fence, SETTINGS.limits)
            .await
            .unwrap(),
        RemoteFinish::Done
    );
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(job.state, crate::models::JobState::Pending);
    assert_eq!(job.attempt_count, 0, "no attempt is spent");
    assert!(
        live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "the permits are given back"
    );
    assert_eq!(
        write_back_job_secret(&w.store, HOST, &job_id, fence, &w.riley_token, b"late")
            .await
            .unwrap(),
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(
        release_remote_job(&w.store, HOST, &job_id, fence, SETTINGS.limits)
            .await
            .unwrap(),
        RemoteFinish::Lost,
        "a released fence is not live"
    );
    let again = claim(&w.store).await.expect("claimable again at once");
    assert!(again.job.lease_generation > fence);
}

/// A claim whose plugin keys cannot be read is given back unspent, with
/// its permits, rather than left `running` until its lease expires.
#[tokio::test]
async fn a_claim_whose_plugin_keys_cannot_be_read_is_given_back() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    // Only a privileged owner's Host may take a job that requires an
    // instance, the one input of the plugin-key lookup that the claim
    // itself never reads.
    w.store
        .set_user_role(w.riley, UserRole::Administrator)
        .await
        .unwrap();
    let actor = ConfigActor::Operator { id: "test".into() };
    let url = put_artifact_blob(&w.store, b"archive bytes").await.unwrap();
    let archive = url.strip_prefix("blob:sha256:").unwrap().to_string();
    add_plugin_version(
        &w.store,
        &actor,
        PluginVersion {
            plugin_key: PLUGIN.into(),
            version: "1.0.0".into(),
            manifest_id: "store".into(),
            manifest_toml: String::new(),
            settings: Default::default(),
            artifacts: vec![PluginArtifact {
                target: "any".into(),
                url,
                format: "tar.gz".into(),
                archive_root: ".".into(),
                archive_sha256: archive,
                payload_root_sha256: "ab".repeat(32),
                executable: "guest".into(),
            }],
            publisher_verified: false,
            grant_json: String::new(),
            coordinate: String::new(),
            installed_at: String::new(),
            installed_by: String::new(),
        },
    )
    .await
    .unwrap();
    activate_version(&w.store, &actor, PLUGIN, "1.0.0", HOST)
        .await
        .unwrap();
    let instance = create_plugin_instance(&w.store, &actor, PLUGIN, "")
        .await
        .unwrap();
    let deployment =
        ensure_plugin_deployment(&w.store, &actor, &instance.id, HOST, DesiredState::Present)
            .await
            .unwrap();
    upsert_observation(
        &w.store,
        &DeploymentObservation {
            deployment_id: deployment.deployment_id.clone(),
            node_id: HOST.into(),
            incarnation: "inc".into(),
            status: DeploymentStatus::Running,
            detail: String::new(),
            applied_config_revision: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
        },
    )
    .await
    .unwrap();
    let job_id = match w
        .store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload {
                account: Some("riley-acct".into()),
                requires: vec![instance.id.as_str().to_string()],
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
    };
    // The instance row no longer decodes (a value that is not UTF-8 text),
    // so reading the job's plugin keys fails after the claim was taken.
    let corrupt = format!(
        "UPDATE plugin_instances SET display_name = X'FF' WHERE plugin_instance_id = '{}'",
        instance.id.as_str()
    );
    bookclerk_db_exec::begin_gate::with_uncapped_reads(w.store.db().execute_unprepared(&corrupt))
        .await
        .unwrap();

    claim_remote_job(&w.store, HOST, JobResourceClass::Network, SETTINGS, None)
        .await
        .expect_err("the plugin-key lookup fails");
    let back = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(back.state, crate::models::JobState::Pending, "given back");
    assert_eq!(back.attempt_count, 0, "no attempt is spent");
    assert!(
        live_permits(&w.store, &class_semaphore(JobResourceClass::Network), 8)
            .await
            .unwrap()
            .is_empty(),
        "the permits are given back"
    );
    assert!(
        live_permits(&w.store, &instance_semaphore(instance.id.as_str()), 8)
            .await
            .unwrap()
            .is_empty(),
        "the instance permit is given back"
    );

    let repair = format!(
        "UPDATE plugin_instances SET display_name = '' WHERE plugin_instance_id = '{}'",
        instance.id.as_str()
    );
    w.store.db().execute_unprepared(&repair).await.unwrap();
    let again = claim(&w.store).await.expect("claimable again at once");
    assert_eq!(again.job.id, job_id);
    assert_eq!(again.plugin_keys, vec![PLUGIN.to_string()]);
}

/// Forgetting an earlier lease's handoffs keeps a successor claim's: a
/// release that runs after the job was claimed again does not cost the new
/// Host its write-back.
#[tokio::test]
async fn forgetting_an_earlier_lease_keeps_the_successors_handoffs() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let first = claim(&w.store).await.unwrap().job.lease_generation;
    assert_eq!(
        release_remote_job(&w.store, HOST, &job_id, first, SETTINGS.limits)
            .await
            .unwrap(),
        RemoteFinish::Done
    );
    let second = claim(&w.store).await.unwrap().job.lease_generation;
    assert!(second > first);

    // The first release's cleanup lands after the successor's handoff.
    remote_work::forget_handoffs(&w.store, &job_id, first)
        .await
        .unwrap();
    assert_eq!(
        write_back_job_secret(&w.store, HOST, &job_id, second, &w.riley_token, b"riley-v2")
            .await
            .unwrap(),
        WriteBack::Written
    );
}

/// Runs host batches on an open connection, as a guest that has no
/// interactive transactions (D1) does, first applying `before` once: a
/// write another node committed between the write-back's checks and its
/// batch.
struct RacingBatchExec {
    /// Same file the store already migrated.
    db: sea_orm::DatabaseConnection,
    /// SQL run once ahead of the next batch.
    before: Mutex<Option<&'static str>>,
    /// How many batches were sent.
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl crate::TypedAtomicExec for RacingBatchExec {
    async fn execute_typed(
        &self,
        envelope: bookclerk_db_exec::AdapterExecuteRequest,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>
    {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let before = self.before.lock().unwrap().take();
        if let Some(sql) = before {
            self.db
                .execute_unprepared(sql)
                .await
                .map_err(|err| bookclerk_plugin_abi::PluginError::internal(err.to_string()))?;
        }
        bookclerk_db_exec::execute_typed_on_open_connection(
            &self.db,
            &envelope,
            bookclerk_db_exec::ExecCaps::from(8u32),
            bookclerk_db_exec::AtomicSession::from_deadline(None),
        )
        .await
        .map_err(|err| bookclerk_plugin_abi::PluginError::unavailable(err.to_string()))
    }
}

/// Write-back runs as one host batch with no `BEGIN`, and its guards hold
/// inside that batch: a reclaim or a credential revocation committed after
/// the checks but before the write leaves the token untouched.
#[tokio::test]
async fn write_back_is_one_guarded_batch_without_begin() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;

    let calls = Arc::new(AtomicUsize::new(0));
    let exec = Arc::new(RacingBatchExec {
        db: w.store.db().clone(),
        before: Mutex::new(None),
        calls: calls.clone(),
    });
    let store = w.store.clone().with_typed_exec(exec.clone());
    crate::inject_begin_failures(8);
    let write = |value: &'static [u8]| {
        let store = store.clone();
        let job_id = job_id.clone();
        let secret = w.riley_token.clone();
        async move {
            write_back_job_secret(&store, HOST, &job_id, fence, &secret, value)
                .await
                .unwrap()
        }
    };

    assert_eq!(write(b"riley-token-v2").await, WriteBack::Written);
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v2");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The Host's credential is revoked just before the batch.
    *exec.before.lock().unwrap() =
        Some("UPDATE node_credentials SET revoked_at = '2026-01-01T00:00:00Z'");
    assert_eq!(
        write(b"riley-token-v3").await,
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v2");
    w.store
        .db()
        .execute_unprepared("UPDATE node_credentials SET revoked_at = NULL")
        .await
        .unwrap();

    // The job is reclaimed just before the batch.
    *exec.before.lock().unwrap() = Some(
        "UPDATE jobs SET state = 'pending', lease_owner = NULL, \
         lease_generation = lease_generation + 1",
    );
    assert_eq!(
        write(b"riley-token-v4").await,
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v2");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

/// The node's trust is checked inside the write-back batch too: an owner
/// disabled, or an account unlinked, after the checks but before the write
/// leaves the token untouched; an owner trusted with every job (an
/// Administrator) still writes back for an account they do not hold.
#[tokio::test]
async fn write_back_checks_the_nodes_trust_inside_the_batch() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.unwrap();
    let fence = claimed.job.lease_generation;

    let calls = Arc::new(AtomicUsize::new(0));
    let exec = Arc::new(RacingBatchExec {
        db: w.store.db().clone(),
        before: Mutex::new(None),
        calls: calls.clone(),
    });
    let store = w.store.clone().with_typed_exec(exec.clone());
    let write = |value: &'static [u8]| {
        let store = store.clone();
        let job_id = job_id.clone();
        let secret = w.riley_token.clone();
        async move {
            write_back_job_secret(&store, HOST, &job_id, fence, &secret, value)
                .await
                .unwrap()
        }
    };

    // The branch's owner is disabled just before the batch.
    *exec.before.lock().unwrap() = Some("UPDATE users SET status = 'disabled'");
    assert_eq!(
        write(b"riley-token-v2").await,
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v1");
    w.store
        .db()
        .execute_unprepared("UPDATE users SET status = 'active'")
        .await
        .unwrap();

    // The account is unlinked from the owner just before the batch.
    *exec.before.lock().unwrap() = Some("DELETE FROM account_links");
    assert_eq!(
        write(b"riley-token-v3").await,
        WriteBack::Refused("fence_not_live")
    );
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v1");

    // Promoted to Administrator (trusted with every job), the owner's
    // node writes back even though no link remains.
    w.store
        .db()
        .execute_unprepared(
            "UPDATE users SET role = 'administrator' WHERE id IN \
             (SELECT owner_user_id FROM nodes WHERE node_id = 'host-riley')",
        )
        .await
        .unwrap();
    assert_eq!(write(b"riley-token-v4").await, WriteBack::Written);
    assert_eq!(read_token(&w.store, &w.riley_token).await, "riley-token-v4");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

/// Permits taken under a higher limit are still found after the limit is
/// lowered (or on a shared node configured lower), so the fence stays live
/// and finishing gives them back.
#[tokio::test]
async fn permits_above_a_lowered_limit_are_still_held() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let semaphore = class_semaphore(JobResourceClass::Network);
    let far = chrono::Utc::now().timestamp_millis() + 3_600_000;
    for slot in 0..3 {
        library_leases::ActiveModel {
            name: Set(semaphore_slot_lease_name(&semaphore, slot)),
            holder: Set("someone-else".into()),
            token: Set(1),
            expires_at_ms: Set(far),
            renewed_at: Set(chrono::Utc::now().to_rfc3339()),
        }
        .insert(w.store.db())
        .await
        .unwrap();
    }
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let claimed = claim(&w.store).await.expect("a free slot above the others");
    let fence = claimed.job.lease_generation;

    let lowered = RemoteClaimSettings {
        limits: JobClaimLimits {
            class: 1,
            ..SETTINGS.limits
        },
        ..SETTINGS
    };
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, lowered, None)
            .await
            .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );
    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &job_id,
            fence,
            lowered.limits,
            RemoteOutcome::Complete {
                detail: None,
                download_episodes: true,
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    let live = live_permits(&w.store, &semaphore, MAX_SEMAPHORE_LIMIT)
        .await
        .unwrap();
    assert_eq!(live.len(), 3, "only the other holder's permits remain");
    assert!(live.iter().all(|p| p.lease.holder == "someone-else"));
}

/// The current row of the semaphore slot lease `name`.
async fn slot_lease(store: &LibraryStore, name: &str) -> LibraryLease {
    load_lease(store, name).await.unwrap().expect("slot row")
}

/// A still-live permit left over from an earlier claim of the same job by
/// the same Host (an older lease generation, in a low slot) is not taken for
/// the current claim's permit (in a slot above a lowered limit): renewing
/// extends the current permit and finishing frees its slot, while the
/// leftover is left to expire with its own lease.
#[tokio::test]
async fn a_leftover_permit_of_an_earlier_generation_is_not_the_claims() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let semaphore = class_semaphore(JobResourceClass::Network);
    let far = chrono::Utc::now().timestamp_millis() + 3_600_000;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    let leftover_holder = format!(
        "{}stale",
        job_permit_holder_prefix(&remote_lease_owner(HOST), &job_id, 0)
    );
    for (slot, holder) in [(0, leftover_holder.as_str()), (1, "someone-else")] {
        library_leases::ActiveModel {
            name: Set(semaphore_slot_lease_name(&semaphore, slot)),
            holder: Set(holder.into()),
            token: Set(1),
            expires_at_ms: Set(far),
            renewed_at: Set(chrono::Utc::now().to_rfc3339()),
        }
        .insert(w.store.db())
        .await
        .unwrap();
    }
    let claimed = claim(&w.store).await.expect("a free slot above the others");
    let fence = claimed.job.lease_generation;
    assert_eq!(fence, 1, "the claim runs one generation after the leftover");
    let current = semaphore_slot_lease_name(&semaphore, 2);
    let row = slot_lease(&w.store, &current).await;
    assert!(
        row.holder.starts_with(&job_permit_holder_prefix(
            &remote_lease_owner(HOST),
            &job_id,
            fence
        )),
        "the claim's permit is in the first free slot, bound to its generation"
    );
    // Bring the current permit close to expiry so a renewal is visible.
    let soon = chrono::Utc::now().timestamp_millis() + 1_000;
    library_leases::Entity::update_many()
        .col_expr(library_leases::Column::ExpiresAtMs, Expr::value(soon))
        .filter(library_leases::Column::Name.eq(current.as_str()))
        .exec(w.store.db())
        .await
        .unwrap();

    let lowered = RemoteClaimSettings {
        limits: JobClaimLimits {
            class: 1,
            ..SETTINGS.limits
        },
        ..SETTINGS
    };
    assert_eq!(
        renew_remote_job(&w.store, HOST, &job_id, fence, lowered, None)
            .await
            .unwrap(),
        RemoteRenew::Renewed { cancel: false }
    );
    assert!(
        slot_lease(&w.store, &current).await.expires_at_ms > soon + 30_000,
        "the renewal extends the current claim's permit"
    );
    let leftover = slot_lease(&w.store, &semaphore_slot_lease_name(&semaphore, 0)).await;
    assert_eq!(leftover.holder, leftover_holder);
    assert_eq!(leftover.expires_at_ms, far, "the leftover is not renewed");

    assert_eq!(
        finish_remote_job(
            &w.store,
            HOST,
            &job_id,
            fence,
            lowered.limits,
            RemoteOutcome::Complete {
                detail: None,
                download_episodes: true,
            }
        )
        .await
        .unwrap(),
        RemoteFinish::Done
    );
    let live = live_permits(&w.store, &semaphore, MAX_SEMAPHORE_LIMIT)
        .await
        .unwrap();
    let mut slots: Vec<u32> = live.iter().map(|p| p.slot).collect();
    slots.sort_unstable();
    assert_eq!(
        slots,
        vec![0, 1],
        "finishing frees the current slot; the leftover expires on its own"
    );
}

/// Queues a job of `kind` with `payload`.
async fn enqueue_payload(store: &LibraryStore, kind: JobKind, payload: JobPayload) -> String {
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

/// A title acquire reaches a Host only when it names an account of the
/// Host owner's, and is handed that account's secrets; one naming only a
/// title, or a forced one, is never handed out.
#[tokio::test]
async fn a_title_acquire_is_handed_its_named_accounts_secrets() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let scope = w.store.scope(PLUGIN, "test");
    for (account, product, asin) in [
        ("riley-acct", "r1", "B0RILEY"),
        ("sam-acct", "s1", "B0SAM"),
        ("riley-acct", "x1", "B0BOTH"),
        ("sam-acct", "x2", "B0BOTH"),
    ] {
        scope
            .upsert_book(&crate::store::NewBook {
                asin: Some(asin.into()),
                ..scanned(account, product)
            })
            .await
            .unwrap();
    }
    let title = |id: &str| JobPayload {
        title: Some(id.into()),
        ..Default::default()
    };
    enqueue_payload(&w.store, JobKind::Acquire, title("B0SAM")).await;
    enqueue_payload(&w.store, JobKind::Acquire, title("B0BOTH")).await;
    enqueue_payload(
        &w.store,
        JobKind::Acquire,
        JobPayload {
            force: true,
            ..title("B0RILEY")
        },
    )
    .await;
    enqueue_payload(&w.store, JobKind::Acquire, title("B0RILEY")).await;
    let riley_job = enqueue_payload(
        &w.store,
        JobKind::Acquire,
        JobPayload {
            account: Some("riley-acct".into()),
            ..title("B0RILEY")
        },
    )
    .await;

    let claimed = claim(&w.store).await.expect("Riley's title is claimed");
    assert_eq!(claimed.job.id, riley_job);
    assert_eq!(claimed.plugin_keys, vec![PLUGIN.to_string()]);
    assert_eq!(claimed.secrets.len(), 1);
    assert_eq!(claimed.secrets[0].secret_ref, w.riley_token);
    assert_eq!(claimed.secrets[0].value.as_slice(), b"riley-token-v1");
    assert!(
        claim(&w.store).await.is_none(),
        "a title alone, Sam's titles and a forced acquire are never handed"
    );
}

/// Grants an upload of `book_uuid` with `files` under `fence`, in the
/// `Author/Title` scope on `local`.
async fn grant_title(
    store: &LibraryStore,
    job_id: &str,
    fence: i64,
    book_uuid: &str,
    files: &[bookclerk_node_proto::OfferedFile],
) -> UploadGrant {
    grant_copy_offer(
        store,
        HOST,
        job_id,
        fence,
        "owner",
        &holding_of(store, book_uuid).await,
        files,
    )
    .await
    .unwrap()
}

/// A job naming its account by label, or by its id in another case,
/// covers that account's titles: `job_titles` (the plan and the scope of
/// `complete`) resolves the selector as the claim path does.
#[tokio::test]
async fn an_upload_job_naming_its_account_by_label_covers_its_titles() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    label_riley(&w.store).await;
    let (book_uuid, _) = riley_title(&w.store).await;
    for selector in ["riley books", "RILEY-ACCT", "riley-acct"] {
        let job_id = enqueue(&w.store, JobKind::Acquire, selector).await;
        let job = w.store.get_job(&job_id).await.unwrap().unwrap();
        let titles = job_titles(&w.store, HOST, &job).await.unwrap().unwrap();
        assert_eq!(
            titles
                .iter()
                .map(|t| t.holding_id.as_str())
                .collect::<Vec<_>>(),
            vec![book_uuid.as_str()],
            "{selector}"
        );
        jobs::Entity::delete_by_id(job_id)
            .exec(w.store.db())
            .await
            .unwrap();
    }
}

/// Labels Riley's account `Riley Books`.
async fn label_riley(store: &LibraryStore) {
    accounts::Entity::update_many()
        .col_expr(accounts::Column::Label, Expr::value(Some("Riley Books")))
        .filter(accounts::Column::AccountId.eq("riley-acct"))
        .exec(store.db())
        .await
        .unwrap();
}

/// A lease that ran out no longer owns its job, even before the reclaim
/// runs: no offer is granted under it and an open offer cannot commit.
#[tokio::test]
async fn an_expired_lease_neither_grants_nor_commits_an_offer() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let UploadGrant::Granted { upload_id, .. } =
        grant_title(&w.store, &job_id, fence, &book_uuid, &files).await
    else {
        panic!("granted");
    };
    assert!(record_upload_file(&w.store, &upload_id, 0).await.unwrap());
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::LeaseExpiresAt, Expr::value(Some(past)))
        .filter(jobs::Column::Id.eq(&job_id))
        .exec(w.store.db())
        .await
        .unwrap();
    assert!(matches!(
        grant_title(&w.store, &job_id, fence, &book_uuid, &files).await,
        UploadGrant::Lost
    ));
    let session = load_upload(&w.store, &upload_id).await.unwrap().unwrap();
    assert!(!upload_fence_live(&w.store, &session).await.unwrap());
    assert_eq!(
        commit_copy_offer(&w.store, &upload_id).await.unwrap(),
        UploadCommit::Lost
    );
    let book = w
        .store
        .acquire_title_of_holding(&book_uuid)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(book.status, crate::models::AcquireStatus::Acquired);
}

/// A scan job naming its account by label, or by its id in another case,
/// is handed with the account's canonical id (the host's credential lookup
/// and its rows use it), and the rows it returns for that id validate.
#[tokio::test]
async fn a_label_named_scans_results_validate_under_the_canonical_id() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    label_riley(&w.store).await;
    for (selector, product) in [("riley books", "p-label"), ("RILEY-ACCT", "p-case")] {
        let job_id = enqueue(&w.store, JobKind::Scan, selector).await;
        let claimed = claim(&w.store).await.expect("claimed");
        assert_eq!(claimed.job.id, job_id);
        assert_eq!(
            claimed.job.payload.account.as_deref(),
            Some("riley-acct"),
            "{selector}: handed with the canonical id"
        );
        let stored = w.store.get_job(&job_id).await.unwrap().unwrap();
        assert_eq!(stored.payload.account.as_deref(), Some(selector));
        assert_eq!(
            accept_scan_results(
                &w.store,
                HOST,
                &job_id,
                claimed.job.lease_generation,
                PLUGIN,
                vec![scanned("riley-acct", product)]
            )
            .await
            .unwrap(),
            ScanAccept::Accepted { upserted: 1 },
            "{selector}"
        );
        assert_eq!(
            accept_scan_results(
                &w.store,
                HOST,
                &job_id,
                claimed.job.lease_generation,
                PLUGIN,
                vec![scanned("sam-acct", product)]
            )
            .await
            .unwrap(),
            ScanAccept::Refused("account_not_in_job"),
            "{selector}: another account's row is still refused"
        );
        assert_eq!(
            finish_remote_job(
                &w.store,
                HOST,
                &job_id,
                claimed.job.lease_generation,
                SETTINGS.limits,
                RemoteOutcome::Complete {
                    detail: None,
                    download_episodes: true,
                }
            )
            .await
            .unwrap(),
            RemoteFinish::Done
        );
    }
}

/// Of two grants of one title, the newest wins: an older grant never
/// aborts a newer one. A grant that finds a newer open offer of the title
/// is refused `superseded` and leaves the newer offer open.
#[tokio::test]
async fn an_older_offer_grant_never_aborts_a_newer_one() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book_uuid, files) = riley_title(&w.store).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let UploadGrant::Granted {
        upload_id: newer, ..
    } = grant_title(&w.store, &job_id, fence, &book_uuid, &files).await
    else {
        panic!("granted");
    };
    // Stamp it as created after any grant this test makes next, as if
    // that grant had started first and was still claiming.
    node_upload_sessions::Entity::update_many()
        .col_expr(
            node_upload_sessions::Column::CreatedAt,
            Expr::value("9999-01-01T00:00:00.000000000Z"),
        )
        .filter(node_upload_sessions::Column::UploadId.eq(&newer))
        .exec(w.store.db())
        .await
        .unwrap();
    assert!(matches!(
        grant_title(&w.store, &job_id, fence, &book_uuid, &files).await,
        UploadGrant::Refused("superseded")
    ));
    assert_eq!(
        load_upload(&w.store, &newer).await.unwrap().unwrap().state,
        "open"
    );
}

/// An Administrator's branch takes only its owner's work unless its claim
/// asks for every member's: another member's job stays pending under
/// [`ClaimScope::Own`], is claimed under
/// [`ClaimScope::AllMembers`], and the owner's own job is claimed either
/// way. A job is the node owner's only when every account it touches is.
#[tokio::test]
async fn an_administrators_branch_takes_other_members_work_only_when_asked() {
    use crate::job_for_node_owner;
    use bookclerk_node_proto::ClaimScope;

    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(dir.path()).await;
    let alex = store
        .create_user(UserRole::Administrator, Some("Alex"), None)
        .await
        .unwrap()
        .id;
    let sam = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap()
        .id;
    add_account(&store, "alex-acct").await;
    add_account(&store, "sam-acct").await;
    link(&store, alex, "alex-acct").await;
    link(&store, sam, "sam-acct").await;
    add_host(&store, alex).await;
    save_token(&store, "alex-acct", "alex-token").await;
    save_token(&store, "sam-acct", "sam-token").await;
    let sams = enqueue(&store, JobKind::Scan, "sam-acct").await;

    let own = JobClaimFilter {
        scope: ClaimScope::Own,
        ..filter(&["scan"], &[PLUGIN])
    };
    assert!(claim_filtered(&store, &own).await.is_none());
    let sams_job = store.get_job(&sams).await.unwrap().unwrap();
    assert!(!job_for_node_owner(&store, HOST, &sams_job).await.unwrap());

    let alexs = enqueue(&store, JobKind::Scan, "alex-acct").await;
    let claimed = claim_filtered(&store, &own)
        .await
        .expect("the owner's own job is claimed");
    assert_eq!(claimed.job.id, alexs);
    assert!(job_for_node_owner(&store, HOST, &claimed.job)
        .await
        .unwrap());

    let claimed = claim_filtered(&store, &filter(&["scan"], &[PLUGIN]))
        .await
        .expect("asked for, another member's job is claimed");
    assert_eq!(claimed.job.id, sams);

    // The owner's pinned job, or one with requirements, is still the
    // owner's work: an Own claim keeps it, where a Member's Host could not.
    // It is judged within the pinned plugin: Sam's account of the same
    // name on another store does not make it Sam's, though it does for an
    // unpinned job, and a pin this library does not know is no one's.
    let actor = ConfigActor::Operator { id: "test".into() };
    let instance = create_plugin_instance(&store, &actor, PLUGIN, "Pinned")
        .await
        .unwrap();
    store
        .upsert_account("other-store", "alex-acct", "us", None, true, "test")
        .await
        .unwrap();
    let sams_identity = store.ensure_local_portal_identity(sam, None).await.unwrap();
    store
        .link_account(sams_identity.id, "other-store", "alex-acct", "test")
        .await
        .unwrap();
    let mut pinned = claimed.job.clone();
    pinned.payload.account = Some("alex-acct".into());
    pinned.payload.requires = vec![instance.id.to_string()];
    pinned.payload.plugin_instance_id = Some(instance.id.to_string());
    let mut unpinned = pinned.clone();
    unpinned.payload.requires.clear();
    unpinned.payload.plugin_instance_id = None;
    let mut unknown_pin = pinned.clone();
    unknown_pin.payload.plugin_instance_id = Some("no-such-instance".into());
    for (scope, job, expected) in [
        (ClaimScope::Own, &pinned, true),
        (ClaimScope::AllMembers, &pinned, true),
        (ClaimScope::Own, &unpinned, false),
        (ClaimScope::Own, &unknown_pin, false),
        (ClaimScope::Own, &claimed.job, false),
    ] {
        let may = crate::node_may_claim_job_in_scope(&store, HOST, Claimant::Remote, scope, job)
            .await
            .unwrap();
        assert_eq!(may, expected, "{scope:?} {:?}", job.payload);
    }
    assert!(job_for_node_owner(&store, HOST, &pinned).await.unwrap());
    assert!(!job_for_node_owner(&store, HOST, &unpinned).await.unwrap());
}

/// A job whose stored token no longer unseals is not handed to the branch
/// node: the claim answers nothing, and the attempt fails as
/// `secrets_unavailable` with the reason a branch node operator reads.
#[tokio::test]
async fn a_token_that_does_not_unseal_fails_the_attempt() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Scan, "riley-acct").await;
    // The sealed token is damaged at rest, so it no longer opens.
    w.store
        .db()
        .execute_unprepared("UPDATE encrypted_secrets SET ciphertext = X'00'")
        .await
        .unwrap();

    let claim = claim_remote_job(&w.store, HOST, JobResourceClass::Network, SETTINGS, None)
        .await
        .unwrap();
    assert!(
        matches!(&claim, RemoteClaim::Failed { job_id: id } if *id == job_id),
        "nothing is handed out, and the caller learns which job: {claim:?}"
    );
    let job = w.store.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(job.error_kind.as_deref(), Some(SECRETS_UNAVAILABLE));
    assert_eq!(
        job.error_message.as_deref(),
        Some("the job's secrets could not be unsealed for a branch node")
    );
}

/// One offered primary audio file.
fn offered_audio() -> Vec<bookclerk_node_proto::OfferedFile> {
    vec![bookclerk_node_proto::OfferedFile {
        name: "Title.m4b".into(),
        role: bookclerk_node_proto::CopyRole::Audio,
        size: 4,
        sha256: "a".repeat(64),
        content_type: Some("audio/mp4".into()),
        probe: None,
        track: Some(1),
        chapters: Vec::new(),
    }]
}

/// A host's copy offer is granted under the job's live fence for one of
/// its titles, supersedes the title's earlier offer, and commits through
/// `commit_copy_offer`, which records the account's download once.
#[tokio::test]
async fn a_copy_offer_is_granted_and_committed() {
    let _guard = master_key_test_lock_async().await;
    let w = world().await;
    let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
    let (book, _) = riley_title(&w.store).await;
    let holding = holding_of(&w.store, &book).await;
    let fence = claim(&w.store).await.unwrap().job.lease_generation;
    let files = offered_audio();

    // A malformed offer and an unknown title are refused.
    assert!(matches!(
        grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &[])
            .await
            .unwrap(),
        UploadGrant::Refused("invalid_files")
    ));
    assert!(matches!(
        grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", "nope", &files)
            .await
            .unwrap(),
        UploadGrant::Refused("unknown_title")
    ));
    // A stale fence is lost.
    assert!(matches!(
        grant_copy_offer(
            &w.store,
            HOST,
            &job_id,
            fence + 1,
            "owner",
            &holding,
            &files
        )
        .await
        .unwrap(),
        UploadGrant::Lost
    ));

    let UploadGrant::Granted {
        upload_id: first, ..
    } = grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
        .await
        .unwrap()
    else {
        panic!("offer granted");
    };
    let UploadGrant::Granted {
        upload_id: second,
        superseded,
        ..
    } = grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
        .await
        .unwrap()
    else {
        panic!("offer granted again");
    };
    assert_eq!(
        superseded
            .iter()
            .map(|s| s.upload_id.as_str())
            .collect::<Vec<_>>(),
        [first.as_str()],
        "the newer offer supersedes the older"
    );
    let session = load_upload(&w.store, &second).await.unwrap().unwrap();
    assert_eq!(session.files, files);

    assert!(record_upload_file(&w.store, &second, 0).await.unwrap());
    // A take that wrote its copy and then failed records the download
    // without committing, once however often, and an unknown offer
    // records nothing.
    record_offer_download(&w.store, "no-such-offer")
        .await
        .unwrap();
    assert_eq!(ledger_len(&w.store, "riley-acct").await, 0);
    for _ in 0..2 {
        record_offer_download(&w.store, &second).await.unwrap();
    }
    assert_eq!(ledger_len(&w.store, "riley-acct").await, 1);
    assert_eq!(
        load_upload(&w.store, &second).await.unwrap().unwrap().state,
        "open"
    );
    assert_eq!(
        commit_copy_offer(&w.store, &first).await.unwrap(),
        UploadCommit::Refused("upload_aborted")
    );
    for _ in 0..2 {
        assert_eq!(
            commit_copy_offer(&w.store, &second).await.unwrap(),
            UploadCommit::Committed
        );
    }
    assert_eq!(
        load_upload(&w.store, &second).await.unwrap().unwrap().state,
        "committed"
    );
    // Each take's store download counts toward the account's pace once,
    // however often its commit is repeated, and also when a newer grant
    // aborted its offer first (the acquire already downloaded).
    assert_eq!(ledger_len(&w.store, "riley-acct").await, 2);
}

/// A commit of a taken offer and a reclaim of its job order themselves on
/// the job's row on PostgreSQL (`READ COMMITTED`): a commit that waited for
/// a reclaim answers `Lost`, and one whose lease ran out while it waited,
/// with nothing reclaiming the job, still commits (#1603).
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_an_offer_commit_orders_with_a_reclaim_of_its_job() {
    use sea_orm::{ConnectionTrait as _, TransactionTrait as _};
    if !super::tests::postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    for (reclaimed, expected) in [(true, UploadCommit::Lost), (false, UploadCommit::Committed)] {
        let (store, other) = super::tests::postgres_stores().await;
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        let w = world_on(dir, store).await;
        let job_id = enqueue(&w.store, JobKind::Acquire, "riley-acct").await;
        let (book_uuid, files) = riley_title(&w.store).await;
        let fence = claim(&w.store).await.unwrap().job.lease_generation;
        let holding = holding_of(&w.store, &book_uuid).await;
        let UploadGrant::Granted { upload_id, .. } =
            grant_copy_offer(&w.store, HOST, &job_id, fence, "owner", &holding, &files)
                .await
                .unwrap()
        else {
            panic!("granted");
        };
        // The lease outlives the commit's first look, not its wait below.
        let expires = chrono::Utc::now() + chrono::Duration::seconds(5);
        jobs::Entity::update_many()
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                Expr::value(Some(expires.to_rfc3339())),
            )
            .filter(jobs::Column::Id.eq(&job_id))
            .exec(w.store.db())
            .await
            .unwrap();
        #[allow(clippy::disallowed_methods)]
        let holder = other.db().begin().await.unwrap();
        holder
            .execute_unprepared(&format!(
                "SELECT 1 FROM jobs WHERE id = '{job_id}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let commit = {
            let (store, upload_id) = (w.store.clone(), upload_id.clone());
            bookclerk_config::task::spawn(
                async move { commit_copy_offer(&store, &upload_id).await },
            )
        };
        // Until the commit's batch waits on the job's row; the lease runs
        // out during that wait.
        loop {
            holder
                .execute_unprepared("SELECT pg_stat_clear_snapshot()")
                .await
                .unwrap();
            let waiting: i64 = holder
                .query_one_raw(sea_orm::Statement::from_string(
                    holder.get_database_backend(),
                    "SELECT count(*)::bigint AS waiting FROM pg_stat_activity \
                     WHERE datname = current_database() AND pid <> pg_backend_pid() \
                     AND wait_event_type = 'Lock'",
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get("", "waiting")
                .unwrap();
            if waiting >= 1 {
                break;
            }
            assert!(chrono::Utc::now() < expires, "the commit never waited");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        while chrono::Utc::now() <= expires {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if reclaimed {
            holder
                .execute_unprepared(&format!(
                    "UPDATE jobs SET state = 'pending', lease_owner = NULL, \
                       lease_expires_at = NULL WHERE id = '{job_id}'"
                ))
                .await
                .unwrap();
        }
        holder.commit().await.unwrap();
        assert_eq!(commit.await.unwrap().unwrap(), expected, "{reclaimed}");
    }
}

/// The two owners a running job can have tell the node back; an owner that
/// carries no node, such as an earlier build's, names none.
#[test]
fn a_lease_owner_names_its_node() {
    assert_eq!(lease_owner_node(&remote_lease_owner(HOST)), Some(HOST));
    for node_id in [HOST, "odd/id"] {
        let owner = local_lease_owner(node_id, "network-0-1f2e");
        assert_eq!(lease_owner_node(&owner), Some(node_id));
    }
    for owner in [
        local_lease_owner("", "network-0-1f2e").as_str(),
        remote_lease_owner("").as_str(),
        "network-0-1f2e",
        "node:no-worker",
        "",
    ] {
        assert_eq!(lease_owner_node(owner), None, "{owner}");
    }
}
