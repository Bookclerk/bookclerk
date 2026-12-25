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

use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bookclerk_db_exec::pg_transport::{PgTls, PgTransport};
use bookclerk_db_guest::ConnectionLanes;
use bookclerk_plugin_abi::{PostgresConnectionBudget, MIN_POOL_CONNECTIONS};
use sea_orm::sqlx::{self, PgConnection, Row};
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

    /// Opens a pool of up to `max` connections at `url`. Every connection
    /// the guest makes goes through here.
    ///
    /// The transport follows [`PgTransport`] (TLS except to loopback) and
    /// the socket gateway when the guest runs behind one. Each connection
    /// gets its [`SessionSettings`] before anything runs on it.
    ///
    /// # Arguments
    ///
    /// * `url` - Server URL as configured.
    /// * `max` - Most connections the pool holds.
    /// * `session` - Settings for each connection.
    /// * `keep_idle` - Never close an idle connection.
    ///
    /// # Errors
    ///
    /// Returns when the URL is refused or cannot be mediated, or the first
    /// connection fails.
    async fn connect(
        &self,
        url: &str,
        max: u32,
        session: SessionSettings,
        keep_idle: bool,
    ) -> Result<DatabaseConnection, DbErr> {
        let transport = PgTransport::from_url(url)?;
        let socket_dir = crate::socket_mediate::mediated_socket_dir(&transport).await?;
        let mut options = self.options(&transport, socket_dir, max);
        if keep_idle {
            options.idle_timeout(None);
        }
        options.map_sqlx_postgres_pool_opts(move |pool| {
            let session = session.clone();
            pool.after_connect(move |conn, _| {
                let session = session.clone();
                Box::pin(async move { session.apply(conn).await })
            })
        });
        Database::connect(options)
            .await
            .map_err(|err| transport.explain(err))
    }

    /// Pool options for a pool of `max` connections over `transport`,
    /// through the local socket in `socket_dir` when there is one.
    fn options(
        &self,
        transport: &PgTransport,
        socket_dir: Option<PathBuf>,
        max: u32,
    ) -> ConnectOptions {
        let names_itself = url::Url::parse(transport.url())
            .map(|u| u.query_pairs().any(|(k, _)| k == "application_name"))
            .unwrap_or(false);
        let mut options = ConnectOptions::new(transport.url());
        let transport = transport.clone();
        options.map_sqlx_postgres_opts(move |pg| transport.apply(pg, socket_dir.as_deref()));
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
    /// Returns when the URL is refused or cannot be mediated, or the first
    /// connection fails.
    pub async fn connect_library(&self, url: &str) -> Result<DatabaseConnection, DbErr> {
        if PgTransport::from_url(url)?.tls() == PgTls::Unverified {
            tracing::warn!(
                plugin = "postgres",
                "sslmode=require encrypts the PostgreSQL connection but accepts any certificate; \
                 use sslmode=verify-full, with sslrootcert for a private authority"
            );
        }
        self.connect(
            url,
            self.settings.library,
            SessionSettings::default(),
            false,
        )
        .await
    }

    /// Opens a maintenance pool of `size` connections at `url`, held until
    /// the returned value is dropped.
    ///
    /// Takes a maintenance connection, or borrows binding room (closing an
    /// idle binding pool if it must) when every maintenance connection is in
    /// use.
    ///
    /// # Arguments
    ///
    /// * `url` - Server URL as configured.
    /// * `schema` - The one schema the connection resolves unqualified
    ///   names in, if not the role's own search path.
    /// * `size` - Connections the pool may hold: 1 for one statement at a
    ///   time, [`MIN_POOL_CONNECTIONS`] for a pool that runs batches.
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] when no room frees up within
    /// [`Self::acquire_timeout`] (or at once when the budget has no room for
    /// maintenance at all), and connect errors.
    pub async fn maintenance(
        self: &Arc<Self>,
        url: &str,
        schema: Option<String>,
        size: u32,
    ) -> Result<MaintenanceConnection, DbErr> {
        let deadline = Instant::now() + self.acquire_timeout();
        let permit = self
            .acquire(size, size, Some(&self.maintenance), deadline, "maintenance")
            .await?;
        let conn = self
            .connect(url, size, SessionSettings { schema }, false)
            .await?;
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

    /// Opens the long-lived listener connection: one server connection
    /// outside every pool, held in the budget's listener reserve until the
    /// returned value is dropped.
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] at once when the listener reserve is
    /// empty (`listener = 0`, or the one connection is already open), and
    /// connect errors.
    pub async fn listener(&self, url: &str) -> Result<ListenerConnection, DbErr> {
        let Some(permit) = self.try_listener_slot() else {
            return Err(DbErr::ConnectionAcquire(ConnAcquireErr::Timeout));
        };
        // The listener holds its connection checked out for good; an idle
        // timeout would only close it between reconnects.
        let conn = self
            .connect(url, 1, SessionSettings::default(), true)
            .await?;
        Ok(ListenerConnection {
            conn,
            _permit: permit,
        })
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

    /// Takes `want` connections of room (fewer, but never below `min`, when
    /// the room is short), from `reserve` first when given.
    ///
    /// Tries, in order: `min` from the reserve; all `want` from the shared
    /// room; closing an idle binding pool and trying again; whatever shared
    /// room is free when that is at least `min`. Then waits for `min` from
    /// either until `deadline`.
    ///
    /// # Errors
    ///
    /// [`DbErr::ConnectionAcquire`] when nothing frees up by `deadline`, or
    /// [`DbErr::Custom`] at once when neither the shared room nor `reserve`
    /// can ever hold `min` connections.
    async fn acquire(
        &self,
        want: u32,
        min: u32,
        reserve: Option<&Arc<Semaphore>>,
        deadline: Instant,
        purpose: &str,
    ) -> Result<OwnedSemaphorePermit, DbErr> {
        let room = self.settings.binding_room();
        let reserve_capacity = reserve.map_or(0, |_| self.settings.maintenance);
        if room < min && reserve_capacity < min {
            return Err(exhausted(format!(
                "[database.postgres.connections] leaves fewer than {min} connections for \
                 {purpose}; raise max"
            )));
        }
        let want = want.max(min).min(room.max(min));
        loop {
            let notified = self.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(reserve) = reserve {
                if let Ok(permit) = Arc::clone(reserve).try_acquire_many_owned(min) {
                    return Ok(permit);
                }
            }
            if room >= min {
                if let Ok(permit) = Arc::clone(&self.shared).try_acquire_many_owned(want) {
                    return Ok(permit);
                }
                if self.evict_idle_binding().await {
                    continue;
                }
                let free = u32::try_from(self.shared.available_permits()).unwrap_or(u32::MAX);
                if free >= min {
                    if let Ok(permit) =
                        Arc::clone(&self.shared).try_acquire_many_owned(free.min(want))
                    {
                        return Ok(permit);
                    }
                }
            }
            let from_reserve = async {
                match reserve {
                    Some(reserve) if reserve_capacity >= min => {
                        Arc::clone(reserve).acquire_many_owned(min).await
                    }
                    _ => std::future::pending().await,
                }
            };
            let from_shared = async {
                if room >= min {
                    Arc::clone(&self.shared).acquire_many_owned(min).await
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep(RESCAN_INTERVAL) => {}
                permit = from_shared => return permit.map_err(|_| closed()),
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

/// A maintenance pool held out of the budget until it is dropped.
pub struct MaintenanceConnection {
    /// The connection pool.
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

/// The listener's one-connection pool, held in the listener reserve until
/// it is dropped.
pub struct ListenerConnection {
    /// The one-connection pool the listener takes its connection from (and
    /// reconnects through).
    conn: DatabaseConnection,
    /// Listener reserve it holds.
    _permit: OwnedSemaphorePermit,
}

impl ListenerConnection {
    /// The one-connection pool the listener connects and reconnects
    /// through; the reserve permit stays held while this value lives.
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        &self.conn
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
                // Connecting, pinging and the readiness checks count against
                // the same deadline as the waits before them.
                let pool = tokio::time::timeout_at(deadline, self.open_pool(deadline))
                    .await
                    .map_err(timeout)??;
                *write = Some(pool);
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
                MIN_POOL_CONNECTIONS,
                None,
                deadline,
                "plugin database bindings",
            )
            .await?;
        let size = u32::try_from(permit.num_permits()).unwrap_or(1);
        let conn = budget
            .connect(&self.slot.url, size, SessionSettings::default(), false)
            .await?;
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

/// What every connection of a pool is set to before it runs anything.
#[derive(Debug, Clone, Default)]
struct SessionSettings {
    /// The one schema unqualified names resolve in; `None` keeps the role's
    /// own search path.
    schema: Option<String>,
}

impl SessionSettings {
    /// Applies the settings to a new connection.
    ///
    /// `standard_conforming_strings` is always turned on. A server, database
    /// or role can turn it off, and PostgreSQL then reads `\'` inside a
    /// string literal as an escaped quote. The host's SQL gate reads a
    /// backslash as an ordinary character, so a plugin could hide SQL from
    /// the gate inside what it takes for one literal.
    ///
    /// # Errors
    ///
    /// Returns when a setting cannot be made or does not take effect; the
    /// connection is then closed unused.
    async fn apply(&self, conn: &mut PgConnection) -> Result<(), sqlx::Error> {
        let strings: String = sqlx::raw_sql(
            "SELECT pg_catalog.set_config('standard_conforming_strings', 'on', false)",
        )
        .fetch_one(&mut *conn)
        .await?
        .try_get(0)?;
        if strings != "on" {
            return Err(sqlx::Error::Configuration(
                "the PostgreSQL server did not turn standard_conforming_strings on".into(),
            ));
        }
        if let Some(schema) = &self.schema {
            sqlx::query("SELECT pg_catalog.set_config('search_path', $1, false)")
                .bind(schema)
                .execute(conn)
                .await?;
        }
        Ok(())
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
    async fn maintenance_and_bindings_fail_at_once_when_the_budget_leaves_no_room() {
        let b = budget(PostgresConnectionBudget {
            max: 3,
            library: 2,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let err = b
            .acquire(1, 2, Some(&b.maintenance), far, "maintenance")
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("fewer than 2 connections"),
            "{err}"
        );
        let err = b.acquire(2, 2, None, far, "bindings").await.unwrap_err();
        assert!(err.to_string().contains("for bindings"), "{err}");
        let one = b.acquire(1, 1, Some(&b.maintenance), far, "admin").await;
        assert_eq!(one.unwrap().num_permits(), 1, "one statement fits the room");
    }

    #[tokio::test]
    async fn maintenance_borrows_binding_room_then_waits_until_the_deadline() {
        let b = budget(PostgresConnectionBudget {
            max: 7,
            library: 2,
            per_binding: 3,
            maintenance: 1,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let reserved = b
            .acquire(1, 1, Some(&b.maintenance), far, "m")
            .await
            .unwrap();
        let borrowed = b
            .acquire(1, 1, Some(&b.maintenance), far, "m")
            .await
            .unwrap();
        let rest = b.acquire(3, 2, None, far, "b").await.unwrap();
        assert_eq!(rest.num_permits(), 3, "a full grant while room lasts");
        let started = Instant::now();
        let err = b
            .acquire(3, 2, None, Instant::now() + Duration::from_millis(150), "b")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
        assert!(started.elapsed() >= Duration::from_millis(150));
        drop(borrowed);
        assert_eq!(
            b.shared.available_permits(),
            1,
            "one free is below the minimum"
        );
        drop(rest);
        let again = b.acquire(3, 2, None, far, "b").await.unwrap();
        assert_eq!(again.num_permits(), 3);
        let short = b.acquire(3, 2, None, Instant::now() + Duration::from_millis(50), "b");
        assert!(short.await.is_err(), "one free connection is not a pool");
        drop((reserved, again));
        assert_eq!(b.shared.available_permits(), 4);
        assert_eq!(b.maintenance.available_permits(), 1);
    }

    #[tokio::test]
    async fn short_room_grants_less_but_never_below_the_minimum() {
        let b = budget(PostgresConnectionBudget {
            max: 7,
            library: 2,
            per_binding: 4,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let first = b.acquire(4, 2, None, far, "b").await.unwrap();
        assert_eq!(first.num_permits(), 4);
        let err = b
            .acquire(4, 2, None, Instant::now() + Duration::from_millis(50), "b")
            .await;
        assert!(err.is_err(), "one free connection is below the minimum");
        drop(first);
        let held = b.acquire(3, 2, None, far, "b").await.unwrap();
        let second = b.acquire(4, 2, None, far, "b").await.unwrap();
        assert_eq!(second.num_permits(), 2, "the short room is granted");
        drop((held, second));
    }

    #[tokio::test]
    async fn a_waiter_wakes_when_room_is_returned() {
        let b = budget(PostgresConnectionBudget {
            max: 4,
            library: 2,
            per_binding: 2,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let far = Instant::now() + Duration::from_secs(5);
        let held = b.acquire(2, 2, None, far, "b").await.unwrap();
        let waiter = {
            let b = Arc::clone(&b);
            tokio::spawn(async move {
                b.acquire(2, 2, None, far, "b")
                    .await
                    .map(|p| p.num_permits())
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(held);
        assert_eq!(waiter.await.unwrap().unwrap(), 2);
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
        let b = budget(PostgresConnectionBudget {
            listener: 1,
            ..PostgresConnectionBudget::default()
        });
        let slot = b.try_listener_slot().expect("one listener slot");
        assert!(b.try_listener_slot().is_none());
        drop(slot);
        assert!(b.try_listener_slot().is_some());
    }

    /// A listener asked for while the reserve is taken fails at once,
    /// before any connection is tried.
    #[tokio::test]
    async fn a_taken_listener_reserve_refuses_another_listener() {
        let b = budget(PostgresConnectionBudget {
            listener: 1,
            ..PostgresConnectionBudget::default()
        });
        let _slot = b.try_listener_slot().expect("one listener slot");
        let Err(err) = b.listener("postgres://u@127.0.0.1:1/db").await else {
            panic!("the reserve is taken");
        };
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
    }

    /// The transport of a test URL.
    fn transport(url: &str) -> PgTransport {
        PgTransport::from_url(url).expect("test URL")
    }

    #[test]
    fn pool_options_name_the_connection_unless_the_url_does() {
        let b = budget(PostgresConnectionBudget::default());
        let named = b.options(
            &transport("postgres://u@h/db?application_name=mine"),
            None,
            3,
        );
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
        .options(&transport("postgres://u@h/db"), None, 1);
        assert_eq!(keep.get_idle_timeout(), Some(None));
    }

    /// A URL nothing listens on (port 1 refuses at once).
    const UNREACHABLE: &str = "postgres://bc@127.0.0.1:1/none";

    /// Opens `pool` without a server: a lazy sqlx pool (nothing connects
    /// until a query) on budget room, as `open_pool` would leave it.
    async fn install_lazy_pool(pool: &BindingPool) {
        let far = Instant::now() + Duration::from_secs(5);
        let permit = pool
            .budget
            .acquire(2, 2, None, far, "test")
            .await
            .expect("room for the pool");
        let mut options = pool.budget.options(&transport(UNREACHABLE), None, 2);
        options.connect_lazy(true);
        let conn = Database::connect(options).await.expect("lazy pool");
        let lanes = ConnectionLanes::for_connection(&conn);
        *pool.slot.open.write().await = Some(OpenPool {
            conn,
            lanes,
            permit,
        });
    }

    #[tokio::test]
    async fn idle_binding_pools_make_room_and_leased_ones_do_not() {
        let b = budget(PostgresConnectionBudget {
            max: 6,
            library: 2,
            per_binding: 2,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        });
        let (a, busy) = (b.binding(UNREACHABLE.into()), b.binding(UNREACHABLE.into()));
        let closed = b.binding(UNREACHABLE.into());
        install_lazy_pool(&a).await;
        install_lazy_pool(&busy).await;
        assert_eq!(b.shared.available_permits(), 0, "both pools hold room");
        assert!(format!("{a:?}").contains("open_size: Some(2)"), "{a:?}");
        assert!(!format!("{a:?}").contains("127.0.0.1"), "the URL stays out");
        assert!(format!("{b:?}").contains("binding_room_free: 0"), "{b:?}");

        // An open pool is leased without connecting.
        let lease = busy.lease(b.deadline(0)).await.expect("lease busy");
        assert_eq!(lease.size(), 2);
        drop(lease.lanes().enter(0).await.expect("a lane"));
        let _ = lease.connection();

        // `a` is idle and least recently used: its room goes to a new pool.
        let far = Instant::now() + Duration::from_secs(5);
        let room = b.acquire(2, 2, None, far, "b").await.expect("room from a");
        assert!(a.slot.open.read().await.is_none(), "a was closed");
        assert!(busy.slot.open.read().await.is_some(), "busy stays open");

        // Nothing else is idle: the leased pool and the never-opened one
        // give nothing, so the wait runs to its deadline.
        let short = Instant::now() + Duration::from_millis(120);
        let err = b.acquire(2, 2, None, short, "b").await.unwrap_err();
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
        assert!(closed.slot.open.read().await.is_none());

        // Once the lease ends the busy pool is idle and closes for a waiter.
        drop(lease);
        let again = b
            .acquire(2, 2, None, far, "b")
            .await
            .expect("room from busy");
        assert!(busy.slot.open.read().await.is_none());
        drop((room, again));

        // Dropped pools leave the eviction list on the next registration.
        drop((a, busy, closed));
        let _fresh = b.binding(UNREACHABLE.into());
        assert_eq!(lock(&b.bindings).len(), 1);
    }

    #[tokio::test]
    async fn a_lease_gives_up_when_another_caller_holds_the_pool_past_the_deadline() {
        let b = budget(PostgresConnectionBudget::default());
        let pool = b.binding(UNREACHABLE.into());
        let writer = Arc::clone(&pool.slot.open).write_owned().await;
        let Err(err) = pool.lease(Instant::now() + Duration::from_millis(30)).await else {
            panic!("the lease waited past its deadline");
        };
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
        drop(writer);
        install_lazy_pool(&pool).await;
        let reader = Arc::clone(&pool.slot.open).read_owned().await;
        let lease = pool.lease(b.deadline(0)).await.expect("shared read");
        drop((reader, lease));
    }

    #[tokio::test]
    async fn opening_a_pool_on_a_silent_server_stops_at_the_lease_deadline() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = silent.local_addr().expect("addr").port();
        let b = budget(PostgresConnectionBudget::default());
        let pool = b.binding(format!("postgres://bc@127.0.0.1:{port}/none"));
        let started = Instant::now();
        let Err(err) = pool
            .lease(Instant::now() + Duration::from_millis(200))
            .await
        else {
            panic!("a silent server never opens");
        };
        assert!(matches!(
            err,
            DbErr::ConnectionAcquire(ConnAcquireErr::Timeout)
        ));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "not the 30 s timeout"
        );
        assert!(pool.slot.open.try_write().is_ok(), "the slot is free again");
        assert_eq!(b.shared.available_permits(), 7, "the room came back");
        drop(silent);
    }

    #[tokio::test]
    async fn opening_against_an_unreachable_server_fails_and_returns_the_room() {
        let b = budget(PostgresConnectionBudget {
            acquire_timeout_secs: 1,
            ..PostgresConnectionBudget::default()
        });
        let started = Instant::now();
        assert!(b.connect_library(UNREACHABLE).await.is_err());
        let Err(err) = b.maintenance(UNREACHABLE, Some("s".into()), 1).await else {
            panic!("nothing listens there");
        };
        assert!(!err.to_string().is_empty());
        let pool = b.binding(UNREACHABLE.into());
        assert!(pool.lease(b.deadline(0)).await.is_err());
        assert!(pool.slot.open.read().await.is_none(), "nothing stays open");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(b.shared.available_permits(), 7, "every permit came back");
        assert_eq!(b.maintenance.available_permits(), 2);
    }
}
