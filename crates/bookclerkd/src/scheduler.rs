//! Periodic scan / auto-acquire / listening-sync / copy-retry /
//! destination-sync / quality-upgrade / intake-sweep / edition-lookup-sweep /
//! passage-lookup-sweep / person-lookup-sweep and edition-match-sweep
//! scheduler (queue producers).

use bookclerk_config::task::{fail_pass, pass_span};
use std::sync::Arc;
use std::time::Duration;
use tracing::Instrument as _;

use bookclerk_control_plane::ScanRequester;
use bookclerk_library::JobTrigger;
use tracing::{info, warn};

use crate::api::AppState;
use crate::job_worker::jittered_delay;
use crate::jobs::{enqueue_acquire, enqueue_listen_sync, enqueue_scan};

/// Spawn periodic library scan and optional listening-sync loops.
pub fn spawn_scheduler(state: Arc<AppState>) {
    spawn_scan_loop(state.clone());
    spawn_listen_sync_loop(state.clone());
    spawn_copy_retry_loop(state.clone());
    crate::destination_sync::spawn_destination_sync_loop(state.clone());
    crate::quality_upgrades::spawn_quality_upgrade_loop(state.clone());
    crate::webhooks::spawn_origin_publisher(state.clone());
    crate::plugin_library::install(&state);
    spawn_intake_sweep_loop(state.clone());
    spawn_edition_lookup_sweep_loop(state.clone());
    spawn_passage_lookup_sweep_loop(state.clone());
    spawn_person_lookup_sweep_loop(state.clone());
    spawn_price_watch_sweep_loop(state.clone());
    spawn_edition_match_sweep_loop(state.clone());
    crate::catalog_fill::spawn_fill_loop(state.clone());
    spawn_discover_refresh_loop(state);
}

/// How often due copy retries are looked for. A copy's first retry is due
/// five minutes after it failed (`bookclerk_library::COPY_RETRY_BASE_DELAY`).
const COPY_RETRY_CHECK: Duration = Duration::from_secs(5 * 60);

/// Every few minutes, queues an acquire for each edition whose failed copy
/// on some destination is due for another attempt.
fn spawn_copy_retry_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.copy_retry", async move {
        loop {
            tokio::time::sleep(jittered_delay(COPY_RETRY_CHECK)).await;
            copy_retry_pass(&state)
                .instrument(pass_span("scheduler.copy_retry"))
                .await;
        }
    });
}

/// Every few minutes, admits an intake drain when wishes' store lookups
/// are waiting without one.
fn spawn_intake_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.intake_sweep", async move {
        loop {
            tokio::time::sleep(jittered_delay(crate::wish_intake::INTAKE_SWEEP)).await;
            async {
                match crate::wish_intake::sweep_intake(&state).await {
                    Ok(false) => {}
                    Ok(true) => info!("intake drain enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "intake sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.intake_sweep"))
            .await;
        }
    });
}

/// Every few minutes, admits an edition lookup when ISBNs of store feed
/// entries are due and a metadata provider is deployed.
fn spawn_edition_lookup_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.edition_lookup_sweep", async move {
        loop {
            tokio::time::sleep(jittered_delay(crate::edition_lookup::LOOKUP_SWEEP)).await;
            async {
                match crate::edition_lookup::sweep_edition_lookups(&state).await {
                    Ok(false) => {}
                    Ok(true) => info!("edition lookup enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "edition lookup sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.edition_lookup_sweep"))
            .await;
        }
    });
}

/// Every half hour, admits a passage lookup on this node when works are
/// due for their plot summaries, a metadata provider is deployed and this
/// node serves a text embedding model.
fn spawn_passage_lookup_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.passage_lookup_sweep", async move {
        loop {
            tokio::time::sleep(jittered_delay(crate::passage_lookup::PASSAGE_SWEEP)).await;
            async {
                match crate::passage_lookup::sweep_passage_lookups(&state).await {
                    Ok(false) => {}
                    Ok(true) => info!("passage lookup enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "passage lookup sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.passage_lookup_sweep"))
            .await;
        }
    });
}

/// Every few hours, admits a price watch on this node when a store deployed
/// here is due to be asked about a wished or recommended book.
fn spawn_price_watch_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.price_watch_sweep", async move {
        loop {
            tokio::time::sleep(jittered_delay(crate::price_watch::PRICE_SWEEP)).await;
            async {
                match crate::price_watch::sweep_price_watch(&state).await {
                    Ok(false) => {}
                    Ok(true) => info!("price watch enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "price watch sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.price_watch_sweep"))
            .await;
        }
    });
}

/// Every half hour, admits a person lookup when authors or narrators of held
/// works are due for their biographies and pictures and a metadata provider
/// is deployed.
fn spawn_person_lookup_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.person_lookup_sweep", async move {
        loop {
            tokio::time::sleep(jittered_delay(crate::person_lookup::PERSON_SWEEP)).await;
            async {
                match crate::person_lookup::sweep_person_lookups(&state).await {
                    Ok(false) => {}
                    Ok(true) => info!("person lookup enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "person lookup sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.person_lookup_sweep"))
            .await;
        }
    });
}

/// Every few minutes, admits an edition match when the node's metadata
/// providers changed or a day has passed since the last one. It needs no
/// store account and no scan.
fn spawn_edition_match_sweep_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.edition_match_sweep", async move {
        let mut sweep = crate::edition_match::MatchSweep::default();
        loop {
            tokio::time::sleep(jittered_delay(crate::edition_match::MATCH_SWEEP)).await;
            async {
                match sweep.pass(&state, std::time::Instant::now()).await {
                    Ok(false) => {}
                    Ok(true) => info!("edition match enqueued by the sweep"),
                    Err(err) => {
                        fail_pass();
                        warn!(error = %err, "edition match sweep failed");
                    }
                }
            }
            .instrument(pass_span("scheduler.edition_match_sweep"))
            .await;
        }
    });
}

/// How often stored Discover data is checked for the daily refresh.
const DISCOVER_REFRESH_CHECK: Duration = Duration::from_secs(60 * 60);

/// Hourly, queues a candidate fetch for every subject with a stored feed
/// whose candidates are older than a day (prices and deals drift).
fn spawn_discover_refresh_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.discover_refresh", async move {
        loop {
            tokio::time::sleep(jittered_delay(DISCOVER_REFRESH_CHECK)).await;
            crate::discover_jobs::queue_daily_refresh(&state)
                .instrument(pass_span("scheduler.discover_refresh"))
                .await;
        }
    });
}

/// Periodically admits a library scan (and optional auto-acquire) with jitter.
fn spawn_scan_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.scan", async move {
        loop {
            let interval_mins = {
                let cfg = state.config.read().await;
                cfg.library.scan_interval_minutes
            };
            if interval_mins == 0 {
                info!("scan scheduler disabled (scan_interval_minutes = 0)");
                tokio::time::sleep(Duration::from_secs(300)).await;
                continue;
            }

            let sleep_for = jittered_delay(Duration::from_secs(interval_mins.saturating_mul(60)));
            info!(?sleep_for, "scheduler sleeping until next scan");
            tokio::time::sleep(sleep_for).await;

            scan_pass(&state)
                .instrument(pass_span("scheduler.scan"))
                .await;
        }
    });
}

/// Periodically admits a listening-progress sync with jitter.
fn spawn_listen_sync_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.listen_sync", async move {
        loop {
            let interval_mins = {
                let cfg = state.config.read().await;
                cfg.discovery.listen_sync_interval_minutes
            };
            if interval_mins == 0 {
                info!("listening sync scheduler disabled (listen_sync_interval_minutes = 0)");
                tokio::time::sleep(Duration::from_secs(300)).await;
                continue;
            }

            let sleep_for = jittered_delay(Duration::from_secs(interval_mins.saturating_mul(60)));
            info!(?sleep_for, "scheduler sleeping until next listening sync");
            tokio::time::sleep(sleep_for).await;

            listen_sync_pass(&state)
                .instrument(pass_span("scheduler.listen_sync"))
                .await;
        }
    });
}

/// One copy-retry pass: queues an acquire for each due failed copy.
///
/// # Arguments
///
/// * `state` - The daemon state whose library is checked.
async fn copy_retry_pass(state: &Arc<AppState>) {
    match crate::jobs::queue_copy_retries(state.clone()).await {
        Ok(0) => {}
        Ok(queued) => info!(queued, "copy retries enqueued"),
        Err(err) => {
            fail_pass();
            warn!(error = %err, "copy retry enqueue failed");
        }
    }
}

/// Whether the job queue refused any of a pass's admissions because it
/// was full. A duplicate is not a refusal: equivalent work is already
/// pending or running.
///
/// # Arguments
///
/// * `admit` - The admissions the pass got back.
fn queue_refused(admit: &[crate::jobs::AdmitJob]) -> bool {
    admit
        .iter()
        .any(|a| matches!(a, crate::jobs::AdmitJob::QueueFull))
}

/// One scheduled scan pass: admits a library scan, then an auto-acquire
/// when `library.auto_acquire` is on.
///
/// # Arguments
///
/// * `state` - The daemon state whose library is scanned.
async fn scan_pass(state: &Arc<AppState>) {
    match enqueue_scan(
        state.clone(),
        ScanRequester::Operator,
        None,
        None,
        JobTrigger::Scheduler,
    )
    .await
    {
        Ok(admit) if queue_refused(&admit) => {
            fail_pass();
            warn!(?admit, "scheduled scan refused: the job queue is full");
        }
        Ok(admit) => info!(?admit, "scheduled scan enqueued"),
        Err(err) => {
            fail_pass();
            warn!(error = %err, "scheduled scan enqueue failed");
        }
    }
    let auto = {
        let cfg = state.config.read().await;
        cfg.library.auto_acquire
    };
    if !auto {
        return;
    }
    match enqueue_acquire(
        state.clone(),
        ScanRequester::Operator,
        // Auto-acquire: every download waits for its account's pace.
        crate::jobs::AcquireAsk {
            paced: true,
            convert: None,
            copies_only: false,
            ..crate::jobs::AcquireAsk::default()
        },
        JobTrigger::Scheduler,
    )
    .await
    {
        Ok(admit) if queue_refused(&admit) => {
            fail_pass();
            warn!(
                ?admit,
                "scheduled auto-acquire refused: the job queue is full"
            );
        }
        Ok(admit) => info!(?admit, "scheduled auto-acquire enqueued"),
        Err(err) => {
            fail_pass();
            warn!(error = %err, "scheduled auto-acquire enqueue failed");
        }
    }
}

/// One scheduled listening-progress sync pass.
///
/// # Arguments
///
/// * `state` - The daemon state whose accounts are synced.
async fn listen_sync_pass(state: &Arc<AppState>) {
    match enqueue_listen_sync(state.clone(), JobTrigger::Scheduler).await {
        Ok(crate::jobs::AdmitJob::QueueFull) => {
            fail_pass();
            warn!("scheduled listening sync refused: the job queue is full");
        }
        Ok(admit) => info!(?admit, "scheduled listening sync enqueued"),
        Err(err) => {
            fail_pass();
            warn!(error = %err, "scheduled listening sync enqueue failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::jobs::AdmitJob;
    use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore};

    #[test]
    fn only_a_full_queue_fails_a_pass() {
        assert!(!super::queue_refused(&[]));
        assert!(!super::queue_refused(&[
            AdmitJob::Created("a".into()),
            AdmitJob::Duplicate("b".into()),
        ]));
        assert!(super::queue_refused(&[
            AdmitJob::Created("a".into()),
            AdmitJob::QueueFull,
        ]));
    }

    #[tokio::test]
    async fn scheduler_helpers_enqueue_rather_than_run() {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let first = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Scan,
                payload: JobPayload {
                    account: None,
                    title: None,
                    trigger: JobTrigger::Scheduler,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = first else {
            panic!("expected created");
        };
        let again = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Scan,
                payload: JobPayload {
                    account: None,
                    title: None,
                    trigger: JobTrigger::Scheduler,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        assert_eq!(AdmitJob::from(again), AdmitJob::Duplicate(id));
    }

    /// Each scheduler pass queues its job inside a pass span of its own,
    /// so its log lines carry trace ids.
    #[tokio::test]
    async fn scheduler_passes_queue_their_jobs() {
        let files = tempfile::tempdir().unwrap();
        let (state, store) =
            crate::test_support::test_state_with(&files, "[library]\nauto_acquire = true\n").await;
        use tracing::Instrument;
        super::copy_retry_pass(&state)
            .instrument(bookclerk_config::task::pass_span("scheduler.copy_retry"))
            .await;
        super::scan_pass(&state)
            .instrument(bookclerk_config::task::pass_span("scheduler.scan"))
            .await;
        super::listen_sync_pass(&state)
            .instrument(bookclerk_config::task::pass_span("scheduler.listen_sync"))
            .await;
        let jobs = store.list_jobs(50).await.unwrap();
        assert!(jobs.iter().any(|job| job.kind == JobKind::Scan), "{jobs:?}");
    }
}
