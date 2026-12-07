//! Connection budget of one node's PostgreSQL guest.
//!
//! Every server connection the guest opens comes out of one
//! [`ConnectionBudget`], sized by `[database.postgres.connections]`
//! ([`PostgresConnectionBudget`]):
//!
//! - The library pool holds `library` connections for the guest's life.
//! - `maintenance` connections are set aside for provisioning, dropping and
//!   staging restores; maintenance may also borrow unused binding room.
//! - `listener` connections are set aside for long-lived notification
//!   listeners ([`ConnectionBudget::try_listener_slot`]).
//! - Plugin database bindings share the rest ([`PostgresConnectionBudget::binding_room`]).
//!   Each binding's pool is opened lazily ([`BindingPool::lease`]) with up to
//!   `per_binding` connections, fewer when the room is short. A binding pool
//!   with no lease, no checked-out connection and no open handle can be
//!   closed to make room for another binding, and reopens on its next use.
//!
//! Because each pool's `max_connections` is the number of budget permits it
//! holds, the guest never has more than `max` server connections open, and a
//! binding waiting for room never waits on a connection held by its own
//! caller. Waits are bounded by `acquire_timeout_secs` (or the request's
//! deadline when that comes first) and fail with
//! [`DbErr::ConnectionAcquire`].

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bookclerk_db_guest::ConnectionLanes;
use bookclerk_plugin_abi::PostgresConnectionBudget;
use sea_orm::{ConnAcquireErr, ConnectOptions, Database, DatabaseConnection, DbErr};
use tokio::sync::{Notify, OwnedRwLockReadGuard, OwnedSemaphorePermit, RwLock, Semaphore};
use tokio::time::Instant;

/// How often a caller waiting for budget room looks again for a binding
/// pool that went idle (a returned connection wakes nobody by itself).
const RESCAN_INTERVAL: Duration = Duration::from_millis(100);

/// `application_name` the guest's connections report when the URL sets none,
/// so operators can count them in `pg_stat_activity`.
pub const DEFAULT_APPLICATION_NAME: &str = "bookclerk";

/// Connection budget shared by every pool one guest process opens.
pub struct ConnectionBudget {
    /// Validated settings the budget was built from.
    settings: PostgresConnectionBudget,
    /// `application_name` set on connections whose URL names none.
    application_name: String,
    /// Room shared by binding pools (and borrowed by maintenance): one
    /// permit per server connection.
    shared: Arc<Semaphore>,
    /// Connections set aside for maintenance.
    maintenance: Arc<Semaphore>,
    /// Connections set aside for notification listeners.
    listener: Arc<Semaphore>,
    /// Binding pools opened from this budget, for eviction (dead entries are
    /// pruned as they are found).
    bindings: Mutex<Vec<Weak<BindingSlot>>>,
    /// Woken when a binding lease ends, so waiters look for an idle pool.
    released: Notify,
}

impl std::fmt::Debug for ConnectionBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionBudget")
            .field("settings", &self.settings)
            .field("binding_room_free", &self.shared.available_permits())
            .finish_non_exhaustive()
    }
}

impl ConnectionBudget {
    /// Builds a budget from validated settings.
    ///
    /// # Arguments
    ///
    /// * `settings` - The node's `[database.postgres.connections]`.
    /// * `application_name` - Name set on connections whose URL names none
    ///   (normally [`DEFAULT_APPLICATION_NAME`]).
    ///
    /// # Errors
    ///
    /// Returns [`DbErr::Custom`] when the settings fail
    /// [`PostgresConnectionBudget::validate`].
    pub fn new(
        settings: PostgresConnectionBudget,
        application_name: impl Into<String>,
    ) -> Result<Arc<Self>, DbErr> {
        settings
            .validate()
            .map_err(|err| DbErr::Custom(format!("[database.postgres] {err}")))?;
        Ok(Arc::new(Self {
            shared: Arc::new(Semaphore::new(permits(settings.binding_room()))),
            maintenance: Arc::new(Semaphore::new(permits(settings.maintenance))),
            listener: Arc::new(Semaphore::new(permits(settings.listener))),
            settings,
            application_name: application_name.into(),
            bindings: Mutex::new(Vec::new()),
            released: Notify::new(),
        }))
    }

    /// The settings this budget enforces.
    #[must_use]
    pub fn settings(&self) -> &PostgresConnectionBudget {
        &self.settings
    }

    /// Longest any caller waits for a connection or budget room.
    #[must_use]
    pub fn acquire_timeout(&self) -> Duration {
        Duration::from_secs(self.settings.acquire_timeout_secs)
    }

    /// When a wait that starts now must give up: after
    /// [`Self::acquire_timeout`], or at `deadline_unix_ms` (Unix ms, `0` for
    /// none) when that comes first.
    #[must_use]
    pub fn deadline(&self, deadline_unix_ms: u64) -> Instant {
        let mut wait = self.acquire_timeout();
        if deadline_unix_ms != 0 {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let left = u128::from(deadline_unix_ms).saturating_sub(now_ms);
            wait = wait.min(Duration::from_millis(
                u64::try_from(left).unwrap_or(u64::MAX),
            ));
        }
        Instant::now() + wait
    }

    /// Pool options for a pool of `max` connections at the mediated `url`.
    fn options(&self, url: String, max: u32) -> ConnectOptions {
        let names_itself = url::Url::parse(&url)
            .map(|u| u.query_pairs().any(|(k, _)| k == "application_name"))
            .unwrap_or(false);
        let mut options = ConnectOptions::new(url);
        options
            .max_connections(max)
            .min_connections(0)
            .acquire_timeout(self.acquire_timeout())
            .connect_timeout(self.acquire_timeout())
            .idle_timeout(match self.settings.idle_timeout_secs {
                0 => None,
                secs => Some(Duration::from_secs(secs)),
            });
        if !names_itself {
            options.set_application_name(self.application_name.clone());
        }
        options
    }

    /// Connects the library pool: `library` connections, opened as needed.
    ///
    /// # Errors
    ///
    /// Returns when the URL cannot be mediated or the first connection fails.
    pub async fn connect_library(&self, url: &str) -> Result<DatabaseConnection, DbErr> {
        let url = crate::socket_mediate::mediated_connect_url(url).await?;
        Database::connect(self.options(url, self.settings.library)).await
    }

    /// Opens a one-connection maintenance pool at `url`, held until the
    /// returned value is dropped.
    ///
    /// Takes a maintenance connection, or borrows binding room (closing an
    /// idle binding pool if it must) when every maintenance connection is in
    /// use.
    ///
    /// # Arguments
    ///
    /// * `url` - Server URL (mediated here).
    /// * `search_path` - Schema search path for the connection, if any.
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] when no room frees up within
    /// [`Self::acquire_timeout`] (or at once when the budget has no room for
    /// maintenance at all), and connect errors.
    pub async fn maintenance(
        self: &Arc<Self>,
        url: &str,
        search_path: Option<String>,
    ) -> Result<MaintenanceConnection, DbErr> {
        let deadline = Instant::now() + self.acquire_timeout();
        let permit = self
            .acquire(1, Some(&self.maintenance), deadline, "maintenance")
            .await?;
        let url = crate::socket_mediate::mediated_connect_url(url).await?;
        let mut options = self.options(url, 1);
        if let Some(path) = search_path {
            options.set_schema_search_path(path);
        }
        let conn = Database::connect(options).await?;
        Ok(MaintenanceConnection {
            conn,
            _permit: permit,
        })
    }

    /// Takes a listener connection's place in the budget, if one is free.
    ///
    /// The permit stands for one long-lived connection outside every pool;
    /// hold it for as long as that connection is open.
    #[must_use]
    pub fn try_listener_slot(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.listener).try_acquire_owned().ok()
    }

    /// A lazily opened pool for the binding database at `url`.
    ///
    /// Nothing connects until the first [`BindingPool::lease`].
    #[must_use]
    pub fn binding(self: &Arc<Self>, url: String) -> BindingPool {
        let slot = Arc::new(BindingSlot {
            url,
            open: Arc::new(RwLock::new(None)),
            last_used: Mutex::new(Instant::now()),
        });
        let mut bindings = lock(&self.bindings);
        bindings.retain(|weak| weak.strong_count() > 0);
        bindings.push(Arc::downgrade(&slot));
        BindingPool {
            budget: Arc::clone(self),
            slot,
        }
    }

    /// Takes `want` connections of room (fewer, but at least one, when the
    /// room is short), from `reserve` first when given.
    ///
    /// Tries, in order: the reserve; all `want` from the shared room;
    /// closing an idle binding pool and trying again; whatever shared room
    /// is free. Then waits for any of them until `deadline`.
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] when nothing frees up by `deadline`, or
    /// at once when neither the shared room nor `reserve` has any capacity.
    async fn acquire(
        &self,
        want: u32,
        reserve: Option<&Arc<Semaphore>>,
        deadline: Instant,
        purpose: &str,
    ) -> Result<OwnedSemaphorePermit, DbErr> {
        let reserve_capacity = match reserve {
            Some(_) => self.settings.maintenance,
            None => 0,
        };
        if self.settings.binding_room() == 0 && reserve_capacity == 0 {
            return Err(exhausted(format!(
                "[database.postgres.connections] leaves no connections for {purpose}; \
                 raise max"
            )));
        }
        let want = want.clamp(1, self.settings.binding_room().max(1));
        loop {
            let notified = self.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(reserve) = reserve {
                if let Ok(permit) = Arc::clone(reserve).try_acquire_owned() {
                    return Ok(permit);
                }
            }
            if let Ok(permit) = Arc::clone(&self.shared).try_acquire_many_owned(want) {
                return Ok(permit);
            }
            if self.evict_idle_binding().await {
                continue;
            }
            let free = u32::try_from(self.shared.available_permits()).unwrap_or(u32::MAX);
            if free > 0 {
                if let Ok(permit) = Arc::clone(&self.shared).try_acquire_many_owned(free.min(want))
                {
                    return Ok(permit);
                }
            }
            let from_reserve = async {
                match reserve {
                    Some(reserve) => Arc::clone(reserve).acquire_owned().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep(RESCAN_INTERVAL) => {}
                permit = Arc::clone(&self.shared).acquire_owned() => {
                    return permit.map_err(|_| closed());
                }
                permit = from_reserve => return permit.map_err(|_| closed()),
                () = tokio::time::sleep_until(deadline) => {
                    return Err(DbErr::ConnectionAcquire(ConnAcquireErr::Timeout));
                }
            }
        }
    }

    /// Closes the least recently used binding pool that nothing is using,
    /// returning its room to the budget.
    ///
    /// A pool is in use while a lease is held on it or any of its connections
    /// is checked out (a running batch, an open transaction or read view).
    ///
    /// # Returns
    ///
    /// `true` when a pool was closed.
    async fn evict_idle_binding(&self) -> bool {
        let mut candidates: Vec<(Instant, Arc<BindingSlot>)> = {
            let mut bindings = lock(&self.bindings);
            bindings.retain(|weak| weak.strong_count() > 0);
            bindings
                .iter()
                .filter_map(Weak::upgrade)
                .map(|slot| {
                    let used = *lock(&slot.last_used);
                    (used, slot)
                })
                .collect()
        };
        candidates.sort_by_key(|(used, _)| *used);
        for (_, slot) in candidates {
            let Ok(mut open) = Arc::clone(&slot.open).try_write_owned() else {
                continue;
            };
            let idle = open.as_ref().is_some_and(|pool| {
                let sqlx = pool.conn.get_postgres_connection_pool();
                usize::try_from(sqlx.size()).is_ok_and(|size| size == sqlx.num_idle())
            });
            if !idle {
                continue;
            }
            if let Some(pool) = open.take() {
                drop(open);
                let OpenPool {
                    conn,
                    lanes,
                    permit,
                } = pool;
                drop(lanes);
                let _ = conn.close().await;
                drop(permit);
                tracing::debug!(
                    plugin = "postgres",
                    "closed an idle binding pool to make room in the connection budget"
                );
                return true;
            }
        }
        false
    }
}

/// A one-connection pool held out of the budget until it is dropped.
pub struct MaintenanceConnection {
    /// The connection pool (one connection at most).
    conn: DatabaseConnection,
    /// Budget room it holds.
    _permit: OwnedSemaphorePermit,
}

impl MaintenanceConnection {
    /// The connection.
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        &self.conn
    }

    /// Closes the connection and returns its room to the budget.
    pub async fn close(self) {
        let Self { conn, _permit } = self;
        let _ = conn.close().await;
    }
}

/// One binding database's pool, opened on first use and closed when the
/// budget needs its room back.
#[derive(Clone)]
pub struct BindingPool {
    /// Budget the pool's room comes from.
    budget: Arc<ConnectionBudget>,
    /// The pool's shared state.
    slot: Arc<BindingSlot>,
}

impl std::fmt::Debug for BindingPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The URL carries credentials: never print it.
        let open = self
            .slot
            .open
            .try_read()
            .map(|open| open.as_ref().map(OpenPool::size));
        f.debug_struct("BindingPool")
            .field("open_size", &open.ok().flatten())
            .finish_non_exhaustive()
    }
}

/// State of one [`BindingPool`] shared with its budget.
struct BindingSlot {
    /// Unmediated URL of the binding database.
    url: String,
    /// The open pool, or `None` before first use and after eviction. Leases
    /// hold a read guard; eviction takes the write side only when nobody
    /// holds one.
    open: Arc<RwLock<Option<OpenPool>>>,
    /// When a lease was last taken.
    last_used: Mutex<Instant>,
}

/// An open binding pool and the budget room it holds.
pub struct OpenPool {
    /// The pool; its `max_connections` is the number of permits held.
    conn: DatabaseConnection,
    /// Lanes sized to the pool.
    lanes: ConnectionLanes,
    /// Budget room the pool holds.
    permit: OwnedSemaphorePermit,
}

impl OpenPool {
    /// The pool.
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        &self.conn
    }

    /// Lanes sized to the pool.
    #[must_use]
    pub fn lanes(&self) -> &ConnectionLanes {
        &self.lanes
    }

    /// How many connections the pool may hold.
    #[must_use]
    pub fn size(&self) -> u32 {
        u32::try_from(self.permit.num_permits()).unwrap_or(u32::MAX)
    }
}

impl BindingPool {
    /// The pool, opening it first when it is closed.
    ///
    /// While the returned lease is held the pool stays open. Opening takes
    /// room from the budget (closing idle binding pools if it must), then
    /// connects, pings and checks the server like the library open does.
    ///
    /// # Arguments
    ///
    /// * `deadline` - When to give up waiting (see [`ConnectionBudget::deadline`]).
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] when the pool cannot open by `deadline`,
    /// and connect or readiness errors.
    pub async fn lease(&self, deadline: Instant) -> Result<BindingLease, DbErr> {
        let timeout = |_| DbErr::ConnectionAcquire(ConnAcquireErr::Timeout);
        let read = tokio::time::timeout_at(deadline, Arc::clone(&self.slot.open).read_owned())
            .await
            .map_err(timeout)?;
        let guard = if read.is_some() {
            read
        } else {
            drop(read);
            let mut write =
                tokio::time::timeout_at(deadline, Arc::clone(&self.slot.open).write_owned())
                    .await
                    .map_err(timeout)?;
            if write.is_none() {
                *write = Some(self.open_pool(deadline).await?);
            }
            write.downgrade()
        };
        *lock(&self.slot.last_used) = Instant::now();
        Ok(BindingLease {
            guard,
            budget: Arc::clone(&self.budget),
        })
    }

    /// Opens the pool on budget room taken by `deadline`.
    async fn open_pool(&self, deadline: Instant) -> Result<OpenPool, DbErr> {
        let budget = &self.budget;
        let permit = budget
            .acquire(
                budget.settings.per_binding,
                None,
                deadline,
                "plugin database bindings",
            )
            .await?;
        let size = u32::try_from(permit.num_permits()).unwrap_or(1);
        let url = crate::socket_mediate::mediated_connect_url(&self.slot.url).await?;
        let conn = Database::connect(budget.options(url, size)).await?;
        conn.ping().await?;
        crate::postgres::require_postgres_readiness(&conn).await?;
        let lanes = ConnectionLanes::for_connection(&conn);
        Ok(OpenPool {
            conn,
            lanes,
            permit,
        })
    }
}

/// Keeps a binding pool open while held.
pub struct BindingLease {
    /// Read side of the pool's slot (always `Some`).
    guard: OwnedRwLockReadGuard<Option<OpenPool>>,
    /// Budget to wake when the lease ends.
    budget: Arc<ConnectionBudget>,
}

impl std::ops::Deref for BindingLease {
    type Target = OpenPool;

    #[allow(clippy::expect_used)]
    fn deref(&self) -> &OpenPool {
        // `lease` returns only after storing an open pool, and eviction
        // cannot take it while this read guard is held.
        self.guard
            .as_ref()
            .expect("a binding lease always holds an open pool")
    }
}

impl Drop for BindingLease {
    fn drop(&mut self) {
        self.budget.released.notify_waiters();
    }
}

/// Semaphore permits for a connection count.
fn permits(count: u32) -> usize {
    usize::try_from(count).unwrap_or(usize::MAX)
}

/// Locks a std mutex, recovering from poisoning (the guarded data stays
/// consistent: every critical section is a single assignment or scan).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Error for a budget that can never satisfy a request.
fn exhausted(message: String) -> DbErr {
    DbErr::Custom(message)
}

/// Error for a budget semaphore that was closed (never happens: the budget
/// never closes them).
fn closed() -> DbErr {
    DbErr::ConnectionAcquire(ConnAcquireErr::ConnectionClosed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(settings: PostgresConnectionBudget) -> Arc<ConnectionBudget> {
        ConnectionBudget::new(settings, DEFAULT_APPLICATION_NAME).unwrap()
    }

    #[test]
    fn invalid_settings_are_refused() {
        let err = ConnectionBudget::new(
            PostgresConnectionBudget {
                max: 3,
                ..PostgresConnectionBudget::default()
            },
            DEFAULT_APPLICATION_NAME,
        )
        .unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }

    #[tokio::test]
    async fn maintenance_fails_at_once_when_the_budget_leaves_no_room() {
        let b = budget(PostgresConnectionBudget {
            max: 1,
            library: 1,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let err = b
            .acquire(
                1,
                Some(&b.maintenance),
                Instant::now() + Duration::from_secs(5),
                "maintenance",
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("no connections for maintenance"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn maintenance_borrows_binding_room_then_waits_until_the_deadline() {
        let b = budget(PostgresConnectionBudget {
            max: 4,
            library: 1,
            per_binding: 2,
            maintenance: 1,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let reserved = b.acquire(1, Some(&b.maintenance), far, "m").await.unwrap();
        let borrowed = b.acquire(1, Some(&b.maintenance), far, "m").await.unwrap();
        let rest = b.acquire(2, None, far, "b").await.unwrap();
        assert_eq!(rest.num_permits(), 1, "short room grants what is left");
        let started = Instant::now();
        let err = b
            .acquire(1, None, Instant::now() + Duration::from_millis(150), "b")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
        assert!(started.elapsed() >= Duration::from_millis(150));
        drop(borrowed);
        let again = b.acquire(1, None, far, "b").await.unwrap();
        assert_eq!(again.num_permits(), 1);
        drop((reserved, rest, again));
        assert_eq!(b.shared.available_permits(), 2);
        assert_eq!(b.maintenance.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_waiter_wakes_when_room_is_returned() {
        let b = budget(PostgresConnectionBudget {
            max: 2,
            library: 1,
            per_binding: 1,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let held = b.acquire(1, None, far, "b").await.unwrap();
        let waiter = {
            let b = Arc::clone(&b);
            tokio::spawn(async move { b.acquire(1, None, far, "b").await.map(|p| p.num_permits()) })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(held);
        assert_eq!(waiter.await.unwrap().unwrap(), 1);
    }

    #[test]
    fn deadlines_take_the_earlier_of_the_request_and_the_acquire_timeout() {
        let b = budget(PostgresConnectionBudget::default());
        let now = Instant::now();
        assert!(b.deadline(0) >= now + Duration::from_secs(29));
        let soon = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            + 500;
        let soon = u64::try_from(soon).unwrap();
        assert!(b.deadline(soon) <= Instant::now() + Duration::from_millis(600));
        assert!(b.deadline(1) <= Instant::now() + Duration::from_millis(5));
    }

    #[test]
    fn listener_slots_are_counted() {
        let b = budget(PostgresConnectionBudget::default());
        let slot = b.try_listener_slot().expect("one listener slot by default");
        assert!(b.try_listener_slot().is_none());
        drop(slot);
        assert!(b.try_listener_slot().is_some());
    }

    #[test]
    fn pool_options_name_the_connection_unless_the_url_does() {
        let b = budget(PostgresConnectionBudget::default());
        let named = b.options("postgres://u@h/db?application_name=mine".into(), 3);
        assert_eq!(named.get_max_connections(), Some(3));
        assert_eq!(named.get_min_connections(), Some(0));
        assert_eq!(
            named.get_idle_timeout(),
            Some(Some(Duration::from_secs(300)))
        );
        assert_eq!(named.get_acquire_timeout(), Some(Duration::from_secs(30)));
        let keep = budget(PostgresConnectionBudget {
            idle_timeout_secs: 0,
            ..PostgresConnectionBudget::default()
        })
        .options("postgres://u@h/db".into(), 1);
        assert_eq!(keep.get_idle_timeout(), Some(None));
    }
}
