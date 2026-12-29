//! Singleton maintenance: periodic library-wide cleanup, one node per duty.
//!
//! Every daemon ticks each duty every [`MAINTENANCE_TICK`], starting
//! [`MAINTENANCE_STARTUP_DELAY`] after it starts. A duty runs
//! under its own library lease ([`Duty::lease`]); only the holder runs it,
//! at once when it takes the lease and then every [`MAINTENANCE_INTERVAL`].
//! The holder renews on every tick, so a daemon that stops ticking loses the
//! lease after [`MAINTENANCE_LEASE_TTL`] and the next daemon to tick takes
//! over with a larger fencing token. Each destructive step checks the lease
//! first, so a holder that stalled past its expiry is refused before it
//! deletes anything.
//!
//! Node-local cleanup (scratch directories, this node's leases) is not
//! here: it stays with the job and event workers on every node.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_control_plane::{
    current_process_incarnation, load_or_create_node_identity, LeaseFence, SingletonDuty,
    ENTITY_RECONCILE_LEASE, EVENT_RETENTION_LEASE, JOB_RETENTION_LEASE, KV_EXPIRY_LEASE,
    RECORD_RETENTION_LEASE, SESSION_EXPIRY_LEASE,
};
use bookclerk_library::{EventPruneStep, LibraryStore, RecordPruneStep};
use tokio::time::MissedTickBehavior;
use tracing::{debug, warn};

use crate::api::AppState;

/// How often every daemon polls its maintenance duties. Well inside
/// [`MAINTENANCE_LEASE_TTL`] so the holder keeps its leases.
pub const MAINTENANCE_TICK: Duration = Duration::from_secs(60);

/// How long a daemon waits after it starts before its first maintenance
/// tick.
///
/// The duties are hourly cleanup, but the first pass after a start runs
/// every one of them back to back. On a small host (the hosted demo has a
/// quarter of a CPU) that pass competed with startup and the first sign-in
/// for the database for about ten seconds. Each duty runs hourly anyway,
/// so a restart only moves its next run this much later.
pub const MAINTENANCE_STARTUP_DELAY: Duration = Duration::from_secs(300);

/// How long a maintenance lease lasts without renewal.
pub const MAINTENANCE_LEASE_TTL: Duration = Duration::from_secs(180);

/// How often the holder runs each duty.
pub const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(3600);

/// One library-wide maintenance duty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duty {
    /// Terminal jobs past `jobs.retention_days`.
    JobRetention,
    /// Terminal deliveries, empty events, and stale subscriber catalog rows
    /// past the `events` retention windows.
    EventRetention,
    /// Expired plugin KV rows (they already read as missing).
    KvExpiry,
    /// Expired operator sessions, OIDC RP states, and WebAuthn challenges.
    SessionExpiry,
    /// Every [`RecordPruneStep`]: expired OIDC codes and refresh tokens,
    /// portal sessions, spent claim tickets, invites and enrollment links,
    /// finished uploads, abandoned storage-scan inventories, audit rows and
    /// notifications past their windows; then chapter lists nothing names
    /// and expired replay receipts, both in bounded steps.
    RecordRetention,
    /// People, series and books held in several rows, joined into one
    /// ([`LibraryStore::reconcile_entities_under`]).
    EntityReconcile,
}

impl Duty {
    /// Every duty, in the order a pass runs them.
    pub const ALL: [Duty; 6] = [
        Duty::JobRetention,
        Duty::EventRetention,
        Duty::KvExpiry,
        Duty::SessionExpiry,
        Duty::RecordRetention,
        Duty::EntityReconcile,
    ];

    /// The library lease this duty runs under.
    #[must_use]
    pub fn lease(self) -> &'static str {
        match self {
            Duty::JobRetention => JOB_RETENTION_LEASE,
            Duty::EventRetention => EVENT_RETENTION_LEASE,
            Duty::KvExpiry => KV_EXPIRY_LEASE,
            Duty::SessionExpiry => SESSION_EXPIRY_LEASE,
            Duty::RecordRetention => RECORD_RETENTION_LEASE,
            Duty::EntityReconcile => ENTITY_RECONCILE_LEASE,
        }
    }
}

/// This node's view of every duty.
#[derive(Debug)]
pub struct Maintenance {
    /// Each duty with its lease state on this node.
    duties: Vec<(Duty, SingletonDuty)>,
}

impl Maintenance {
    /// Duties for `node_id` with the given lease TTL and run interval.
    #[must_use]
    pub fn new(node_id: &str, ttl: Duration, interval: Duration) -> Self {
        Self {
            duties: Duty::ALL
                .into_iter()
                .map(|duty| {
                    (
                        duty,
                        SingletonDuty::new(duty.lease(), node_id, ttl, interval),
                    )
                })
                .collect(),
        }
    }

    /// One tick: renews or takes each lease and runs the duties that are due
    /// here. Returns the duties this node ran.
    pub async fn pass(&mut self, state: &AppState) -> Vec<Duty> {
        let library = state.library_snapshot().await;
        let (job_days, event_days, dead_letter_days) = {
            let cfg = state.config.read().await;
            (
                cfg.jobs.retention_days,
                cfg.events.retention_days,
                cfg.events.dead_letter_retention_days,
            )
        };
        let windows = Windows {
            job_days,
            event_days,
            dead_letter_days,
        };
        let mut ran = Vec::new();
        for (duty, singleton) in &mut self.duties {
            let mut fence = match singleton.poll(&library).await {
                Ok(Some(fence)) => fence,
                Ok(None) => continue,
                Err(err) => {
                    warn!(error = %err, lease = duty.lease(), "maintenance lease unavailable");
                    continue;
                }
            };
            match run_duty(*duty, &library, &mut fence, windows).await {
                Ok(removed) => {
                    debug!(
                        lease = duty.lease(),
                        token = fence.lease().token,
                        removed,
                        "maintenance ran"
                    );
                }
                Err(err) => warn!(error = %err, lease = duty.lease(), "maintenance duty failed"),
            }
            singleton.mark_ran();
            ran.push(*duty);
        }
        ran
    }
}

/// Retention windows read from configuration for one pass.
#[derive(Debug, Clone, Copy)]
struct Windows {
    /// `jobs.retention_days`.
    job_days: u64,
    /// `events.retention_days`.
    event_days: u64,
    /// `events.dead_letter_retention_days`.
    dead_letter_days: u64,
}

/// Runs one duty, checking the lease before each destructive step.
async fn run_duty(
    duty: Duty,
    library: &LibraryStore,
    fence: &mut LeaseFence<'_>,
    windows: Windows,
) -> bookclerk_library::Result<u64> {
    fence.check().await?;
    match duty {
        Duty::JobRetention => library.prune_terminal_jobs(windows.job_days).await,
        Duty::EventRetention => {
            let mut removed = 0;
            for (index, step) in EventPruneStep::ALL.into_iter().enumerate() {
                if index > 0 {
                    fence.check().await?;
                }
                removed += library
                    .prune_event_step(step, windows.event_days, windows.dead_letter_days)
                    .await?;
            }
            Ok(removed)
        }
        Duty::KvExpiry => library.kv_prune_expired().await,
        Duty::SessionExpiry => {
            let mut removed = library.prune_expired_operator_sessions().await?;
            fence.check().await?;
            removed += library.prune_expired_oidc_rp_states().await?;
            fence.check().await?;
            removed += library.prune_expired_webauthn_challenges().await?;
            fence.check().await?;
            // An abandoned join sign-in is otherwise purged only when the
            // next one starts.
            removed += bookclerk_control_plane::purge_expired_pending_joins(library).await?;
            Ok(removed)
        }
        Duty::RecordRetention => {
            let now = chrono::Utc::now();
            let mut removed = 0;
            for (index, step) in RecordPruneStep::ALL.into_iter().enumerate() {
                if index > 0 {
                    fence.check().await?;
                }
                removed += library.prune_record_step(step, now).await?;
            }
            removed += prune_chapter_lists(library, fence).await?;
            removed += prune_receipts(library, fence, now).await?;
            Ok(removed)
        }
        Duty::EntityReconcile => {
            let joined = library.reconcile_entities_under(fence).await?;
            Ok(u64::try_from(joined.total()).unwrap_or(u64::MAX))
        }
    }
}

/// Most chapter-list steps one pass runs; a larger backlog waits for the
/// next pass.
const CHAPTER_LIST_PRUNE_STEPS: u32 = 20;

/// Deletes chapter lists that nothing names any more in steps of
/// [`bookclerk_library::CHAPTER_LIST_PRUNE_BATCH`], checking the lease
/// before each, until a step finds less than a full batch or
/// [`CHAPTER_LIST_PRUNE_STEPS`] have run. Returns how many lists it
/// removed.
async fn prune_chapter_lists(
    library: &LibraryStore,
    fence: &mut LeaseFence<'_>,
) -> bookclerk_library::Result<u64> {
    let mut removed = 0;
    for _ in 0..CHAPTER_LIST_PRUNE_STEPS {
        fence.check().await?;
        let step = library
            .prune_chapter_lists(bookclerk_library::CHAPTER_LIST_PRUNE_BATCH)
            .await?;
        removed += step.deleted;
        if step.found < u64::from(bookclerk_library::CHAPTER_LIST_PRUNE_BATCH) {
            break;
        }
    }
    Ok(removed)
}

/// Most bounded receipt-expiry steps one pass runs; a larger backlog
/// waits for the next pass.
const RECEIPT_PRUNE_STEPS: u32 = 20;

/// Removes expired replay receipts in bounded steps of
/// [`bookclerk_library::RECEIPT_PRUNE_BATCH`], checking the lease before
/// each, until a step finds less than a full batch or
/// [`RECEIPT_PRUNE_STEPS`] have run.
///
/// No batch prunes receipts any longer, so this is the library's receipt
/// expiry. Plugin database bindings prune their own when they open (see
/// `bookclerk_plugin_host`'s binding sessions).
async fn prune_receipts(
    library: &LibraryStore,
    fence: &mut LeaseFence<'_>,
    now: chrono::DateTime<chrono::Utc>,
) -> bookclerk_library::Result<u64> {
    let mut removed = 0;
    for _ in 0..RECEIPT_PRUNE_STEPS {
        fence.check().await?;
        let step = library
            .prune_expired_receipts(now, bookclerk_library::RECEIPT_PRUNE_BATCH)
            .await?;
        removed += step;
        if step < u64::from(bookclerk_library::RECEIPT_PRUNE_BATCH) {
            break;
        }
    }
    Ok(removed)
}

/// The maintenance loop's ticks: the first [`MAINTENANCE_STARTUP_DELAY`]
/// from now, then every [`MAINTENANCE_TICK`], delayed rather than bunched
/// when one runs late.
fn maintenance_ticks() -> tokio::time::Interval {
    let mut tick = tokio::time::interval_at(
        tokio::time::Instant::now() + MAINTENANCE_STARTUP_DELAY,
        MAINTENANCE_TICK,
    );
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick
}

/// Starts this daemon's maintenance loop.
pub fn spawn_maintenance(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("maintenance", async move {
        let mut tick = maintenance_ticks();
        let mut maintenance = None;
        loop {
            tick.tick().await;
            if maintenance.is_none() {
                let files_dir = state.config.read().await.paths().files_dir.clone();
                match load_or_create_node_identity(&files_dir) {
                    Ok(identity) => {
                        // Two processes can share a files directory (and so a
                        // node id) during an overlapping restart; the holder
                        // must tell them apart, or the second would renew the
                        // first's live lease with the same token.
                        let holder =
                            format!("{}/{}", identity.node_id, current_process_incarnation());
                        maintenance = Some(Maintenance::new(
                            &holder,
                            MAINTENANCE_LEASE_TTL,
                            MAINTENANCE_INTERVAL,
                        ));
                    }
                    Err(err) => {
                        warn!(error = %err, "node identity unavailable; maintenance idle");
                        continue;
                    }
                }
            }
            if let Some(maintenance) = maintenance.as_mut() {
                maintenance.pass(&state).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use bookclerk_config::Config;
    use bookclerk_control_plane::load_lease;

    use super::{
        maintenance_ticks, Duty, Maintenance, MAINTENANCE_STARTUP_DELAY, MAINTENANCE_TICK,
    };

    #[tokio::test(start_paused = true)]
    async fn the_first_tick_waits_out_the_startup_delay() {
        let start = tokio::time::Instant::now();
        let mut ticks = maintenance_ticks();
        assert_eq!(ticks.tick().await - start, MAINTENANCE_STARTUP_DELAY);
        assert_eq!(
            ticks.tick().await - start,
            MAINTENANCE_STARTUP_DELAY + MAINTENANCE_TICK
        );
    }

    /// Moves a lease's expiry into the past, as if its holder had stalled
    /// past the TTL.
    ///
    /// # Panics
    ///
    /// Panics when the lease row does not exist or the update fails.
    async fn lapse_lease(store: &bookclerk_library::LibraryStore, name: &str) {
        use bookclerk_library::entities::library_leases::{Column, Entity};
        use sea_orm::sea_query::Expr;
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

        let now_ms = chrono::Utc::now().timestamp_millis();
        let res = Entity::update_many()
            .col_expr(Column::ExpiresAtMs, Expr::value(now_ms - 1))
            .filter(Column::Name.eq(name))
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(res.rows_affected, 1, "lease `{name}` exists");
    }

    async fn state_on(
        db_path: &std::path::Path,
        files: &std::path::Path,
    ) -> (bookclerk_library::LibraryStore, Arc<crate::api::AppState>) {
        std::fs::write(files.join("config.toml"), "").unwrap();
        let db = bookclerk_plugin_database_sqlite::open_migrated(db_path)
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        let store = bookclerk_library::LibraryStore::from_connection(db);
        let config =
            Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
        let state = Arc::new(crate::config_authority::control_plane_test_state(
            store.clone(),
            config,
        ));
        (store, state)
    }

    #[tokio::test]
    async fn one_daemon_runs_each_duty_and_another_takes_over_on_expiry() {
        let shared = tempfile::tempdir().unwrap();
        let files_a = tempfile::tempdir().unwrap();
        let files_b = tempfile::tempdir().unwrap();
        let db_path = shared.path().join("library.db");
        let (store, state_a) = state_on(&db_path, files_a.path()).await;
        let (_, state_b) = state_on(&db_path, files_b.path()).await;
        // The TTL is far longer than any pass, so no lease lapses while a
        // loaded runner pauses the test; node A's stall is simulated with
        // `lapse_lease` instead of sleeping past a short TTL (a 3 s TTL
        // lapsed mid-test on Windows runners whose passes took longer).
        let ttl = Duration::from_secs(3600);
        let hour = Duration::from_secs(3600);
        let mut a = Maintenance::new("node-a", ttl, hour);
        let mut b = Maintenance::new("node-b", ttl, hour);

        assert_eq!(a.pass(&state_a).await, Duty::ALL.to_vec());
        assert!(b.pass(&state_b).await.is_empty());
        // Both keep ticking within the interval: nobody reruns.
        assert!(a.pass(&state_a).await.is_empty());
        assert!(b.pass(&state_b).await.is_empty());
        for duty in Duty::ALL {
            let lease = load_lease(&store, duty.lease()).await.unwrap().unwrap();
            assert_eq!((lease.holder.as_str(), lease.token), ("node-a", 1));
        }

        // Node A stops ticking; once its leases expire node B takes every
        // duty with a larger token and runs it at once.
        for duty in Duty::ALL {
            lapse_lease(&store, duty.lease()).await;
        }
        assert_eq!(b.pass(&state_b).await, Duty::ALL.to_vec());
        assert!(a.pass(&state_a).await.is_empty());
        for duty in Duty::ALL {
            let lease = load_lease(&store, duty.lease()).await.unwrap().unwrap();
            assert_eq!((lease.holder.as_str(), lease.token), ("node-b", 2));
        }
    }
}
