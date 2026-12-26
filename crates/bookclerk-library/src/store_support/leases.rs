//! Named library leases: singletons over the shared database.
//!
//! A lease is one `library_leases` row: a holder (a node id, or a process
//! id for schema migration), a fencing token, and an expiry in Unix
//! milliseconds. Acquiring a free or expired lease bumps the token (even
//! for the holder that let it expire); renewing a held one keeps it. Every
//! write is a compare-and-swap on `(name, holder, token)`, so two
//! contenders never both win.
//!
//! A lease only says who *should* act. A holder that stalls past its expiry
//! can still be running, so destructive work checks the lease first with
//! [`renew_lease`] (or a [`LeaseFence`]): that write succeeds only while the
//! row still names this holder and token and has not expired, and it
//! extends the expiry. A holder that lost the lease is refused there.
//!
//! [`SingletonDuty`] turns a lease into "one live node runs this every
//! interval": every daemon ticks it, only the holder is told to run, the
//! holder reruns once its interval has passed, and a new holder runs at
//! once. A dead holder's lease expires and the next node to tick takes it.
//!
//! Expiry is compared against each node's wall clock; nodes are assumed to
//! keep their clocks within a small fraction of the lease TTL.

use std::time::Duration;

use chrono::Utc;
use sea_orm::{EntityTrait, QueryOrder};

use crate::entities::library_leases;
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

use bookclerk_library_schema::leases::lease_from_row;
pub use bookclerk_library_schema::leases::{
    acquire_lease_on, load_lease_on, release_lease_on, renew_lease_on, LibraryLease,
    ENTITY_RECONCILE_LEASE, EVENT_RETENTION_LEASE, JOB_RETENTION_LEASE, KV_EXPIRY_LEASE,
    MIGRATION_LEASE, RECORD_RETENTION_LEASE, SESSION_EXPIRY_LEASE,
};

/// Acquires or renews `name` for `holder` for `ttl`.
///
/// Returns `None` when another holder's lease has not expired, or when a
/// concurrent acquire won. Renewing an unexpired lease keeps the token;
/// taking an expired (or released) lease bumps it, even when `holder` is
/// the one that held it.
///
/// # Errors
///
/// Returns an error when the read or write fails.
pub async fn acquire_lease(
    store: &LibraryStore,
    name: &str,
    holder: &str,
    ttl: Duration,
) -> Result<Option<LibraryLease>> {
    acquire_lease_on(store.db(), name, holder, ttl).await
}

/// Fencing check: extends a lease this holder still holds.
///
/// Succeeds only while the row names `lease.holder` and `lease.token` and
/// has not expired. Returns the extended lease, or `None` when the lease
/// expired or another holder took it; the caller must then stop before any
/// further destructive work.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn renew_lease(
    store: &LibraryStore,
    lease: &LibraryLease,
    ttl: Duration,
) -> Result<Option<LibraryLease>> {
    renew_lease_on(store.db(), lease, ttl).await
}

/// Gives up a held lease so another holder may take it at once.
///
/// The row stays (holder and token remain visible to status reads) with an
/// expiry of zero.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn release_lease(store: &LibraryStore, lease: &LibraryLease) -> Result<()> {
    release_lease_on(store.db(), lease).await
}

/// The current row of lease `name`, held or expired.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn load_lease(store: &LibraryStore, name: &str) -> Result<Option<LibraryLease>> {
    load_lease_on(store.db(), name).await
}

/// Every lease row, held or expired, by name.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn list_leases(store: &LibraryStore) -> Result<Vec<LibraryLease>> {
    Ok(library_leases::Entity::find()
        .order_by_asc(library_leases::Column::Name)
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .into_iter()
        .map(lease_from_row)
        .collect())
}

/// Proof, checked against the database, that this holder still holds a
/// lease. Call [`LeaseFence::check`] before each destructive step.
#[derive(Debug)]
pub struct LeaseFence<'a> {
    /// Store the lease lives in.
    store: &'a LibraryStore,
    /// The lease as of the last successful check.
    lease: LibraryLease,
    /// How far each check extends the lease.
    ttl: Duration,
}

impl<'a> LeaseFence<'a> {
    /// A fence for a lease acquired with `ttl`.
    #[must_use]
    pub fn new(store: &'a LibraryStore, lease: LibraryLease, ttl: Duration) -> Self {
        Self { store, lease, ttl }
    }

    /// The lease as of the last successful check.
    #[must_use]
    pub fn lease(&self) -> &LibraryLease {
        &self.lease
    }

    /// Renews the lease, or fails when this holder no longer holds it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Conflict`] when the lease expired or another
    /// holder took it, or the write error.
    pub async fn check(&mut self) -> Result<()> {
        match renew_lease(self.store, &self.lease, self.ttl).await? {
            Some(lease) => {
                self.lease = lease;
                Ok(())
            }
            None => Err(LibraryError::Conflict(format!(
                "lease `{}` (token {}) is no longer held by `{}`",
                self.lease.name, self.lease.token, self.lease.holder
            ))),
        }
    }
}

/// One periodic duty that exactly one live node runs per interval.
///
/// Every node keeps one per duty and calls [`SingletonDuty::poll`] more
/// often than the lease TTL. `poll` acquires or renews the lease and hands
/// back a [`LeaseFence`] only when this node holds it and the duty is due:
/// at once after taking the lease, then every `interval`.
#[derive(Debug, Clone)]
pub struct SingletonDuty {
    /// Lease the duty runs under.
    lease_name: String,
    /// This node's holder id.
    holder: String,
    /// Lease TTL; poll more often than this.
    ttl: Duration,
    /// Time between runs on the holder.
    interval: Duration,
    /// Token of the lease this node last held, if it holds it.
    held_token: Option<i64>,
    /// When this node last ran the duty under `held_token`.
    last_run_ms: Option<i64>,
}

impl SingletonDuty {
    /// A duty under lease `lease_name` for `holder`.
    #[must_use]
    pub fn new(
        lease_name: impl Into<String>,
        holder: impl Into<String>,
        ttl: Duration,
        interval: Duration,
    ) -> Self {
        Self {
            lease_name: lease_name.into(),
            holder: holder.into(),
            ttl,
            interval,
            held_token: None,
            last_run_ms: None,
        }
    }

    /// The lease name.
    #[must_use]
    pub fn lease_name(&self) -> &str {
        &self.lease_name
    }

    /// Takes or renews the lease; returns a fence when the duty should run
    /// now on this node.
    ///
    /// # Errors
    ///
    /// Returns an error when the lease read or write fails.
    pub async fn poll<'a>(&mut self, store: &'a LibraryStore) -> Result<Option<LeaseFence<'a>>> {
        let Some(lease) = acquire_lease(store, &self.lease_name, &self.holder, self.ttl).await?
        else {
            self.held_token = None;
            self.last_run_ms = None;
            return Ok(None);
        };
        if self.held_token != Some(lease.token) {
            // Newly taken (or retaken after losing it): run at once.
            self.held_token = Some(lease.token);
            self.last_run_ms = None;
        }
        let now_ms = Utc::now().timestamp_millis();
        let interval_ms = i64::try_from(self.interval.as_millis()).unwrap_or(i64::MAX);
        let due = self
            .last_run_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= interval_ms);
        if !due {
            return Ok(None);
        }
        Ok(Some(LeaseFence::new(store, lease, self.ttl)))
    }

    /// Records that the duty ran (successfully or not) so the next run waits
    /// a full interval.
    pub fn mark_ran(&mut self) {
        self.last_run_ms = Some(Utc::now().timestamp_millis());
    }
}
