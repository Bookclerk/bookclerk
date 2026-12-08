//! Commit-hint subscriptions on the library database (`subscribe` /
//! `awaitNotifications` / `unsubscribe`), served by one PostgreSQL
//! `LISTEN` connection per guest process.
//!
//! The connection lives outside every pool, in the budget's listener
//! reserve ([`ConnectionBudget::listener`]). One task owns it: it runs
//! `LISTEN` for every channel any subscription names, and folds each
//! notification it hears into the pending set of the subscriptions that
//! name its channel. A notification whose payload is this process's own
//! origin ([`notify_origin`]) is the echo of a commit this process made,
//! which already woke its own workers, and is dropped.
//!
//! Hints are never messages. A subscription keeps a set of channels, not a
//! queue, so a burst of commits folds into one hint per channel and memory
//! stays bounded. When the connection is lost the task reconnects (with a
//! growing pause) and marks every subscription `resynced`, so each
//! subscriber re-reads the database: notifications sent while the
//! connection was down are gone.
//!
//! Channels stay `LISTEN`ed after their last subscription ends; the set is
//! small (the host's handful of topics) and `UNLISTEN` would race a new
//! subscription to the same channel.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookclerk_db_exec::notify::{channel_from_engine, engine_channel, notify_origin};
use bookclerk_plugin_abi::{DbNotifications, DbSubscriptionId, PluginError, SubscriptionChannel};
use sea_orm::sqlx::postgres::PgListener;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::budget::{ConnectionBudget, ListenerConnection};

/// Most subscriptions one guest process keeps at once. The host opens one
/// per library session; the bound keeps a misbehaving caller from growing
/// the registry without end.
pub const MAX_SUBSCRIPTIONS: usize = 64;

/// First pause before reconnecting a lost listener; doubled after each
/// failed attempt up to [`MAX_RECONNECT_PAUSE`].
const FIRST_RECONNECT_PAUSE: Duration = Duration::from_millis(250);

/// Longest pause between reconnect attempts.
const MAX_RECONNECT_PAUSE: Duration = Duration::from_secs(30);

/// The open subscriptions by id, shared by the guest's sessions and the
/// listener task.
type Registry = Arc<Mutex<HashMap<String, Arc<Subscription>>>>;

/// One subscription's state.
struct Subscription {
    /// Channels it listens on.
    channels: Vec<SubscriptionChannel>,
    /// Channels heard since the last answer (a set: repeats fold).
    pending: Mutex<BTreeSet<SubscriptionChannel>>,
    /// Hints may have been missed since the last answer.
    resynced: AtomicBool,
    /// Woken when `pending` or `resynced` changes.
    wake: Notify,
}

impl Subscription {
    /// Takes what is pending, or `None` when nothing is.
    fn take(&self) -> Option<DbNotifications> {
        let mut pending = lock(&self.pending);
        let resynced = self.resynced.swap(false, Ordering::SeqCst);
        if pending.is_empty() && !resynced {
            return None;
        }
        Some(DbNotifications {
            channels: std::mem::take(&mut *pending).into_iter().collect(),
            resynced,
        })
    }
}

/// A request to the listener task.
enum Command {
    /// `LISTEN` on these channels (already-listened ones are skipped), then
    /// answer.
    Listen {
        /// Channels to listen on.
        channels: Vec<SubscriptionChannel>,
        /// Answered once every channel is listened, or with the failure.
        done: oneshot::Sender<Result<(), PluginError>>,
    },
}

/// Every subscription of the guest process and the task that feeds them.
pub struct Subscriptions {
    /// Budget the listener connection comes out of.
    budget: Arc<ConnectionBudget>,
    /// Library server URL (mediated when the listener connects).
    url: String,
    /// Subscriptions by id.
    subscriptions: Registry,
    /// The listener task's request channel, once it started.
    task: tokio::sync::Mutex<Option<mpsc::Sender<Command>>>,
}

impl Subscriptions {
    /// Subscriptions on the library at `url`, listening through a
    /// connection from `budget`'s listener reserve. Nothing connects until
    /// the first [`Self::subscribe`].
    #[must_use]
    pub fn new(budget: Arc<ConnectionBudget>, url: String) -> Self {
        Self {
            budget,
            url,
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
            task: tokio::sync::Mutex::new(None),
        }
    }

    /// Whether this guest can serve subscriptions at all (its budget sets a
    /// listener connection aside).
    #[must_use]
    pub fn available(&self) -> bool {
        self.budget.settings().listener > 0
    }

    /// Subscribes to `channels`, answering once each is `LISTEN`ed.
    ///
    /// # Errors
    ///
    /// `unsupported` when the budget has no listener connection,
    /// `unavailable` when [`MAX_SUBSCRIPTIONS`] are open or the listener
    /// cannot connect.
    pub async fn subscribe(
        &self,
        channels: &[SubscriptionChannel],
    ) -> Result<DbSubscriptionId, PluginError> {
        if !self.available() {
            return Err(PluginError::unsupported(
                "subscriptions need a listener connection ([database.postgres.connections] listener)",
            ));
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        {
            let mut subscriptions = lock(&self.subscriptions);
            if subscriptions.len() >= MAX_SUBSCRIPTIONS {
                return Err(PluginError::unavailable(format!(
                    "at most {MAX_SUBSCRIPTIONS} database subscriptions may be open"
                )));
            }
            // Registered before `LISTEN` runs: a hint heard in between is
            // extra, never missing.
            subscriptions.insert(
                id.clone(),
                Arc::new(Subscription {
                    channels: channels.to_vec(),
                    pending: Mutex::new(BTreeSet::new()),
                    resynced: AtomicBool::new(false),
                    wake: Notify::new(),
                }),
            );
        }
        if let Err(err) = self.listen(channels.to_vec()).await {
            lock(&self.subscriptions).remove(&id);
            return Err(err);
        }
        Ok(DbSubscriptionId(id))
    }

    /// Has the listener task `LISTEN` on `channels`, starting it first if
    /// it is not running.
    ///
    /// # Errors
    ///
    /// `unavailable` when the listener cannot connect or has stopped.
    async fn listen(&self, channels: Vec<SubscriptionChannel>) -> Result<(), PluginError> {
        let (done, answer) = oneshot::channel();
        let mut task = self.task.lock().await;
        let sender = match task.as_ref().filter(|sender| !sender.is_closed()) {
            Some(sender) => sender.clone(),
            None => {
                let connection = self.budget.listener(&self.url).await.map_err(|err| {
                    PluginError::unavailable(format!("database listener cannot connect: {err}"))
                })?;
                let sender = start(connection, Arc::clone(&self.subscriptions)).await?;
                *task = Some(sender.clone());
                sender
            }
        };
        drop(task);
        sender
            .send(Command::Listen { channels, done })
            .await
            .map_err(|_| PluginError::unavailable("database listener stopped"))?;
        answer
            .await
            .map_err(|_| PluginError::unavailable("database listener stopped"))?
    }

    /// Waits up to `wait` for hints on `id`, answering at once when some
    /// are pending.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown subscription.
    pub async fn wait(
        &self,
        id: &DbSubscriptionId,
        wait: Duration,
    ) -> Result<DbNotifications, PluginError> {
        let subscription = lock(&self.subscriptions)
            .get(id.as_str())
            .cloned()
            .ok_or_else(|| PluginError::not_found("unknown database subscription"))?;
        let notified = subscription.wake.notified();
        tokio::pin!(notified);
        // Armed before looking, so a hint that lands in between still wakes.
        notified.as_mut().enable();
        if let Some(answer) = subscription.take() {
            return Ok(answer);
        }
        let _ = tokio::time::timeout(wait, notified).await;
        Ok(subscription.take().unwrap_or_default())
    }

    /// Ends subscription `id`; unknown ids are success.
    pub fn unsubscribe(&self, id: &DbSubscriptionId) {
        if let Some(subscription) = lock(&self.subscriptions).remove(id.as_str()) {
            // A waiter answers at once (with nothing) rather than at its
            // timeout.
            subscription.wake.notify_waiters();
        }
    }
}

/// Connects the `PgListener` on `connection` and starts the task that owns
/// it.
///
/// # Errors
///
/// `unavailable` when the listener cannot take its connection.
async fn start(
    connection: ListenerConnection,
    subscriptions: Registry,
) -> Result<mpsc::Sender<Command>, PluginError> {
    let listener = connect(&connection).await?;
    let (sender, commands) = mpsc::channel(MAX_SUBSCRIPTIONS);
    tokio::spawn(run(connection, listener, commands, subscriptions));
    Ok(sender)
}

/// A `PgListener` on the listener pool.
///
/// # Errors
///
/// `unavailable` when no connection can be taken.
async fn connect(connection: &ListenerConnection) -> Result<PgListener, PluginError> {
    PgListener::connect_with(connection.connection().get_postgres_connection_pool())
        .await
        .map_err(|err| PluginError::unavailable(format!("database listener cannot connect: {err}")))
}

/// The listener task: serves `LISTEN` requests and dispatches what it
/// hears until every [`Subscriptions`] handle is gone.
async fn run(
    connection: ListenerConnection,
    listener: PgListener,
    mut commands: mpsc::Receiver<Command>,
    subscriptions: Registry,
) {
    let mut listened: BTreeSet<SubscriptionChannel> = BTreeSet::new();
    let mut listener = Some(listener);
    let mut pause = FIRST_RECONNECT_PAUSE;
    loop {
        let Some(active) = listener.as_mut() else {
            // Lost: answer requests with `unavailable` while waiting to
            // reconnect, then reconnect with every channel listened.
            tokio::select! {
                command = commands.recv() => {
                    let Some(Command::Listen { done, .. }) = command else {
                        break;
                    };
                    let _ = done.send(Err(PluginError::unavailable(
                        "database listener is reconnecting",
                    )));
                }
                () = tokio::time::sleep(pause) => {
                    match reconnect(&connection, &listened).await {
                        Ok(fresh) => {
                            listener = Some(fresh);
                            pause = FIRST_RECONNECT_PAUSE;
                            // Whatever was sent while it was down is lost.
                            resync(&subscriptions);
                        }
                        Err(err) => {
                            pause = (pause * 2).min(MAX_RECONNECT_PAUSE);
                            tracing::debug!(
                                plugin = "postgres",
                                error = %err,
                                "database listener reconnect failed"
                            );
                        }
                    }
                }
            }
            continue;
        };
        tokio::select! {
            command = commands.recv() => {
                let Some(Command::Listen { channels, done }) = command else {
                    break;
                };
                let _ = done.send(listen_new(active, &mut listened, channels).await);
            }
            // `PgListener::try_recv` is cancel safe: a request that wins the
            // race loses no notification.
            heard = active.try_recv() => match heard {
                Ok(Some(notification)) => {
                    if notification.payload() != notify_origin() {
                        if let Some(channel) = channel_from_engine(notification.channel()) {
                            dispatch(&subscriptions, &channel);
                        }
                    }
                }
                // The connection dropped and was re-established, with every
                // channel listened again; whatever was sent meanwhile is lost.
                Ok(None) => resync(&subscriptions),
                Err(err) => {
                    tracing::warn!(
                        plugin = "postgres",
                        error = %err,
                        "database listener lost its connection; reconnecting"
                    );
                    // Dropped first, so its pooled connection is free for
                    // the reconnect.
                    listener = None;
                    resync(&subscriptions);
                }
            },
        }
    }
}

/// `LISTEN`s on each of `channels` not yet in `listened`.
///
/// # Errors
///
/// `unavailable` when a `LISTEN` fails; channels listened before it stay
/// recorded.
async fn listen_new(
    listener: &mut PgListener,
    listened: &mut BTreeSet<SubscriptionChannel>,
    channels: Vec<SubscriptionChannel>,
) -> Result<(), PluginError> {
    for channel in channels {
        if listened.contains(&channel) {
            continue;
        }
        listener
            .listen(&engine_channel(&channel))
            .await
            .map_err(|err| {
                PluginError::unavailable(format!("database listener cannot LISTEN: {err}"))
            })?;
        listened.insert(channel);
    }
    Ok(())
}

/// A fresh `PgListener` listening on every channel of `listened`.
///
/// # Errors
///
/// `unavailable` when it cannot connect or `LISTEN`.
async fn reconnect(
    connection: &ListenerConnection,
    listened: &BTreeSet<SubscriptionChannel>,
) -> Result<PgListener, PluginError> {
    let mut listener = connect(connection).await?;
    let names: Vec<String> = listened.iter().map(engine_channel).collect();
    if !names.is_empty() {
        listener
            .listen_all(names.iter().map(String::as_str))
            .await
            .map_err(|err| {
                PluginError::unavailable(format!("database listener cannot LISTEN: {err}"))
            })?;
    }
    Ok(listener)
}

/// Folds a hint on `channel` into every subscription that names it.
fn dispatch(
    subscriptions: &Mutex<HashMap<String, Arc<Subscription>>>,
    channel: &SubscriptionChannel,
) {
    for subscription in lock(subscriptions).values() {
        if subscription.channels.contains(channel) {
            lock(&subscription.pending).insert(channel.clone());
            subscription.wake.notify_waiters();
        }
    }
}

/// Marks every subscription `resynced`.
fn resync(subscriptions: &Mutex<HashMap<String, Arc<Subscription>>>) {
    for subscription in lock(subscriptions).values() {
        subscription.resynced.store(true, Ordering::SeqCst);
        subscription.wake.notify_waiters();
    }
}

/// Locks a std mutex, recovering from poisoning (every critical section
/// leaves its data consistent).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(name: &str) -> SubscriptionChannel {
        SubscriptionChannel::parse(name).expect("channel")
    }

    fn registry_with(id: &str, channels: &[&str]) -> (Registry, Arc<Subscription>) {
        let subscription = Arc::new(Subscription {
            channels: channels.iter().map(|c| ch(c)).collect(),
            pending: Mutex::new(BTreeSet::new()),
            resynced: AtomicBool::new(false),
            wake: Notify::new(),
        });
        let registry = Arc::new(Mutex::new(HashMap::from([(
            id.to_string(),
            Arc::clone(&subscription),
        )])));
        (registry, subscription)
    }

    #[test]
    fn hints_fold_per_channel_and_skip_other_channels() {
        let (registry, subscription) = registry_with("a", &["jobs", "events"]);
        assert_eq!(subscription.take(), None);
        dispatch(&registry, &ch("jobs"));
        dispatch(&registry, &ch("jobs"));
        dispatch(&registry, &ch("links"));
        assert_eq!(
            subscription.take(),
            Some(DbNotifications {
                channels: vec![ch("jobs")],
                resynced: false,
            })
        );
        assert_eq!(subscription.take(), None);
    }

    #[test]
    fn a_resync_reaches_every_subscription_once() {
        let (registry, subscription) = registry_with("a", &["jobs"]);
        resync(&registry);
        resync(&registry);
        assert_eq!(
            subscription.take(),
            Some(DbNotifications {
                channels: vec![],
                resynced: true,
            })
        );
        assert_eq!(subscription.take(), None);
    }

    fn budget(listener: u32) -> Arc<ConnectionBudget> {
        ConnectionBudget::new(
            bookclerk_plugin_abi::PostgresConnectionBudget {
                listener,
                ..Default::default()
            },
            "test",
        )
        .expect("budget")
    }

    #[tokio::test]
    async fn without_a_listener_connection_subscribing_is_unsupported() {
        let subs = Subscriptions::new(budget(0), "postgres://u@127.0.0.1:1/db".into());
        assert!(!subs.available());
        let err = subs.subscribe(&[ch("jobs")]).await.expect_err("refused");
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unsupported);
    }

    #[tokio::test]
    async fn an_unreachable_server_leaves_no_subscription_behind() {
        let subs = Subscriptions::new(budget(1), "postgres://u@127.0.0.1:1/db".into());
        let err = subs.subscribe(&[ch("jobs")]).await.expect_err("no server");
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
        assert!(lock(&subs.subscriptions).is_empty());
        let err = subs
            .wait(&DbSubscriptionId("nope".into()), Duration::ZERO)
            .await
            .expect_err("unknown");
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::NotFound);
        subs.unsubscribe(&DbSubscriptionId("nope".into()));
    }

    #[tokio::test]
    async fn a_wait_answers_at_once_when_pending_and_empty_at_its_timeout() {
        let (registry, subscription) = registry_with("a", &["jobs"]);
        let subs = Subscriptions {
            budget: budget(1),
            url: String::new(),
            subscriptions: Arc::clone(&registry),
            task: tokio::sync::Mutex::new(None),
        };
        let id = DbSubscriptionId("a".into());
        let answer = subs
            .wait(&id, Duration::from_millis(20))
            .await
            .expect("wait");
        assert_eq!(answer, DbNotifications::default());
        dispatch(&registry, &ch("jobs"));
        let answer = subs.wait(&id, Duration::from_secs(5)).await.expect("wait");
        assert_eq!(answer.channels, vec![ch("jobs")]);
        // A hint that lands during the wait ends it early.
        let waker = Arc::clone(&registry);
        let started = tokio::time::Instant::now();
        let (answer, ()) = tokio::join!(subs.wait(&id, Duration::from_secs(30)), async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            dispatch(&waker, &ch("jobs"));
        });
        assert_eq!(answer.expect("wait").channels, vec![ch("jobs")]);
        assert!(started.elapsed() < Duration::from_secs(25));
        drop(subscription);
    }
}
