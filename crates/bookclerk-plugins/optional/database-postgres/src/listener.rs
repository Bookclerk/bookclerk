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
//! The task reads a `Feed` that a `Connect` opens: a `PgListener` in
//! the guest, a scripted feed in the tests, so the reconnect and resync
//! paths are tested without a server.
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

/// How long a subscription nobody waits on is kept. A subscriber waits
/// again within moments of each answer, so one idle this long lost its
/// caller (a reply lost on the way, an `unsubscribe` that never arrived)
/// and is dropped when the next subscription is made, before the
/// [`MAX_SUBSCRIPTIONS`] bound is checked.
const IDLE_EXPIRY: Duration = Duration::from_secs(120);

/// First pause before reconnecting a lost listener; doubled after each
/// failed attempt up to [`MAX_RECONNECT_PAUSE`].
const FIRST_RECONNECT_PAUSE: Duration = Duration::from_millis(250);

/// Longest pause between reconnect attempts.
const MAX_RECONNECT_PAUSE: Duration = Duration::from_secs(30);

/// One notification a [`Feed`] heard.
#[derive(Debug)]
struct Heard {
    /// The engine channel name (`bookclerk_<channel>`).
    channel: String,
    /// The payload: the origin of the process that published it.
    payload: String,
}

/// A source of notifications on one listening connection.
#[async_trait::async_trait]
trait Feed: Send {
    /// `LISTEN`s on the engine channel `name`.
    ///
    /// # Errors
    ///
    /// The engine's error text when the `LISTEN` fails.
    async fn listen(&mut self, name: &str) -> Result<(), String>;

    /// The next notification. Cancel safe: a call dropped before it answers
    /// loses nothing.
    ///
    /// # Returns
    ///
    /// `Ok(None)` when the connection dropped and was re-established with
    /// every channel listened again, so notifications may have been missed.
    ///
    /// # Errors
    ///
    /// The error text when the connection is lost for good.
    async fn recv(&mut self) -> Result<Option<Heard>, String>;
}

/// Opens [`Feed`]s on the listener connection, first and after a loss.
#[async_trait::async_trait]
trait Connect: Send + Sync {
    /// A fresh feed listening on nothing.
    ///
    /// # Errors
    ///
    /// `unavailable` when no connection can be taken.
    async fn connect(&self) -> Result<Box<dyn Feed>, PluginError>;
}

/// Takes the listener connection itself, once per listener task.
#[async_trait::async_trait]
trait Open: Send + Sync {
    /// The connector for a new listener task.
    ///
    /// # Errors
    ///
    /// `unavailable` when the listener reserve has no room or the server
    /// cannot be reached.
    async fn open(&self) -> Result<Box<dyn Connect>, PluginError>;
}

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
    /// When it was made or last waited on ([`IDLE_EXPIRY`]).
    seen: Mutex<std::time::Instant>,
}

impl Subscription {
    /// A subscription to `channels` with nothing pending, seen now.
    fn new(channels: Vec<SubscriptionChannel>) -> Self {
        Self {
            channels,
            pending: Mutex::new(BTreeSet::new()),
            resynced: AtomicBool::new(false),
            wake: Notify::new(),
            seen: Mutex::new(std::time::Instant::now()),
        }
    }

    /// Records that a caller is using it.
    fn touch(&self) {
        *lock(&self.seen) = std::time::Instant::now();
    }

    /// Whether nobody has used it for [`IDLE_EXPIRY`].
    fn expired(&self) -> bool {
        lock(&self.seen).elapsed() >= IDLE_EXPIRY
    }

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
    /// The budget sets a listener connection aside.
    available: bool,
    /// Takes the listener connection when the task starts.
    open: Box<dyn Open>,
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
        let available = budget.settings().listener > 0;
        Self::with_open(available, Box::new(PgOpen { budget, url }))
    }

    /// Subscriptions whose listener task starts through `open`.
    fn with_open(available: bool, open: Box<dyn Open>) -> Self {
        Self {
            available,
            open,
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
            task: tokio::sync::Mutex::new(None),
        }
    }

    /// Whether this guest can serve subscriptions at all (its budget sets a
    /// listener connection aside).
    #[must_use]
    pub fn available(&self) -> bool {
        self.available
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
            subscriptions.retain(|_, subscription| !subscription.expired());
            if subscriptions.len() >= MAX_SUBSCRIPTIONS {
                return Err(PluginError::unavailable(format!(
                    "at most {MAX_SUBSCRIPTIONS} database subscriptions may be open"
                )));
            }
            // Registered before `LISTEN` runs: a hint heard in between is
            // extra, never missing.
            subscriptions.insert(id.clone(), Arc::new(Subscription::new(channels.to_vec())));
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
                let connector = self.open.open().await?;
                let sender = start(connector, Arc::clone(&self.subscriptions)).await?;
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
        subscription.touch();
        let notified = subscription.wake.notified();
        tokio::pin!(notified);
        // Armed before looking, so a hint that lands in between still wakes.
        notified.as_mut().enable();
        if let Some(answer) = subscription.take() {
            return Ok(answer);
        }
        let _ = tokio::time::timeout(wait, notified).await;
        subscription.touch();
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

/// Takes the listener connection from the budget's reserve.
struct PgOpen {
    /// Budget the listener connection comes out of.
    budget: Arc<ConnectionBudget>,
    /// Library server URL (mediated when the listener connects).
    url: String,
}

#[async_trait::async_trait]
impl Open for PgOpen {
    async fn open(&self) -> Result<Box<dyn Connect>, PluginError> {
        let connection = self.budget.listener(&self.url).await.map_err(|err| {
            PluginError::unavailable(format!("database listener cannot connect: {err}"))
        })?;
        Ok(Box::new(PgConnect(connection)))
    }
}

/// Opens `PgListener`s on the listener pool.
struct PgConnect(
    /// The listener connection, held for the task's life.
    ListenerConnection,
);

#[async_trait::async_trait]
impl Connect for PgConnect {
    async fn connect(&self) -> Result<Box<dyn Feed>, PluginError> {
        let listener = PgListener::connect_with(self.0.connection().get_postgres_connection_pool())
            .await
            .map_err(|err| {
                PluginError::unavailable(format!("database listener cannot connect: {err}"))
            })?;
        Ok(Box::new(PgFeed(listener)))
    }
}

/// A [`Feed`] over a `PgListener`.
struct PgFeed(
    /// The PostgreSQL listener connection, `LISTEN`ing on every channel
    /// the task has listened so far.
    PgListener,
);

#[async_trait::async_trait]
impl Feed for PgFeed {
    async fn listen(&mut self, name: &str) -> Result<(), String> {
        self.0.listen(name).await.map_err(|err| err.to_string())
    }

    async fn recv(&mut self) -> Result<Option<Heard>, String> {
        // `PgListener::try_recv` is cancel safe.
        self.0
            .try_recv()
            .await
            .map(|heard| {
                heard.map(|notification| Heard {
                    channel: notification.channel().to_string(),
                    payload: notification.payload().to_string(),
                })
            })
            .map_err(|err| err.to_string())
    }
}

/// Opens the first feed through `connector` and starts the task that owns
/// it.
///
/// # Errors
///
/// `unavailable` when the first feed cannot connect.
async fn start(
    connector: Box<dyn Connect>,
    subscriptions: Registry,
) -> Result<mpsc::Sender<Command>, PluginError> {
    let feed = connector.connect().await?;
    let (sender, commands) = mpsc::channel(MAX_SUBSCRIPTIONS);
    tokio::spawn(run(connector, feed, commands, subscriptions));
    Ok(sender)
}

/// The listener task: serves `LISTEN` requests and dispatches what it
/// hears until every [`Subscriptions`] handle is gone.
async fn run(
    connector: Box<dyn Connect>,
    feed: Box<dyn Feed>,
    mut commands: mpsc::Receiver<Command>,
    subscriptions: Registry,
) {
    let mut listened: BTreeSet<SubscriptionChannel> = BTreeSet::new();
    let mut feed = Some(feed);
    let mut pause = FIRST_RECONNECT_PAUSE;
    loop {
        let Some(active) = feed.as_mut() else {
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
                    match reconnect(connector.as_ref(), &listened).await {
                        Ok(fresh) => {
                            feed = Some(fresh);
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
                let _ = done.send(listen_new(active.as_mut(), &mut listened, channels).await);
            }
            // `Feed::recv` is cancel safe: a request that wins the race
            // loses no notification.
            heard = active.recv() => match heard {
                Ok(Some(heard)) => {
                    if heard.payload != notify_origin() {
                        if let Some(channel) = channel_from_engine(&heard.channel) {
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
                    feed = None;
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
    feed: &mut dyn Feed,
    listened: &mut BTreeSet<SubscriptionChannel>,
    channels: Vec<SubscriptionChannel>,
) -> Result<(), PluginError> {
    for channel in channels {
        if listened.contains(&channel) {
            continue;
        }
        feed.listen(&engine_channel(&channel))
            .await
            .map_err(|err| {
                PluginError::unavailable(format!("database listener cannot LISTEN: {err}"))
            })?;
        listened.insert(channel);
    }
    Ok(())
}

/// A fresh feed listening on every channel of `listened`.
///
/// # Errors
///
/// `unavailable` when it cannot connect or `LISTEN`.
async fn reconnect(
    connector: &dyn Connect,
    listened: &BTreeSet<SubscriptionChannel>,
) -> Result<Box<dyn Feed>, PluginError> {
    let mut feed = connector.connect().await?;
    for channel in listened {
        feed.listen(&engine_channel(channel)).await.map_err(|err| {
            PluginError::unavailable(format!("database listener cannot LISTEN: {err}"))
        })?;
    }
    Ok(feed)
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
        let subscription = Arc::new(Subscription::new(channels.iter().map(|c| ch(c)).collect()));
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
        let quick = ConnectionBudget::new(
            bookclerk_plugin_abi::PostgresConnectionBudget {
                listener: 1,
                acquire_timeout_secs: 1,
                ..Default::default()
            },
            "test",
        )
        .expect("budget");
        let subs = Subscriptions::new(quick, "postgres://u@127.0.0.1:1/db".into());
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
            subscriptions: Arc::clone(&registry),
            ..Subscriptions::new(budget(1), String::new())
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

    /// What a scripted feed answers to `recv`.
    type Script = mpsc::UnboundedSender<Result<Option<Heard>, String>>;

    /// A feed that answers `recv` from a channel and records its `LISTEN`s.
    struct ScriptedFeed {
        /// Answers to `recv`, in order; a closed channel never answers.
        heard: mpsc::UnboundedReceiver<Result<Option<Heard>, String>>,
        /// Engine channels listened, across every feed of the test.
        listens: Arc<Mutex<Vec<String>>>,
        /// An engine channel whose `LISTEN` fails.
        refuse: Option<String>,
    }

    #[async_trait::async_trait]
    impl Feed for ScriptedFeed {
        async fn listen(&mut self, name: &str) -> Result<(), String> {
            if self.refuse.as_deref() == Some(name) {
                return Err("permission denied".into());
            }
            lock(&self.listens).push(name.to_string());
            Ok(())
        }

        async fn recv(&mut self) -> Result<Option<Heard>, String> {
            match self.heard.recv().await {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        }
    }

    /// Hands out scripted feeds in order; once they run out, fails.
    struct ScriptedConnect(Mutex<std::collections::VecDeque<Option<ScriptedFeed>>>);

    #[async_trait::async_trait]
    impl Connect for ScriptedConnect {
        async fn connect(&self) -> Result<Box<dyn Feed>, PluginError> {
            match lock(&self.0).pop_front().flatten() {
                Some(feed) => Ok(Box::new(feed)),
                None => Err(PluginError::unavailable("no server")),
            }
        }
    }

    /// Opens the scripted connector once.
    struct ScriptedOpen(Mutex<Option<ScriptedConnect>>);

    #[async_trait::async_trait]
    impl Open for ScriptedOpen {
        async fn open(&self) -> Result<Box<dyn Connect>, PluginError> {
            lock(&self.0)
                .take()
                .map(|connect| Box::new(connect) as Box<dyn Connect>)
                .ok_or_else(|| PluginError::unavailable("opened twice"))
        }
    }

    /// A scripted feed, the script that drives it, and the shared `LISTEN`
    /// record.
    fn feed(listens: &Arc<Mutex<Vec<String>>>, refuse: Option<&str>) -> (ScriptedFeed, Script) {
        let (script, heard) = mpsc::unbounded_channel();
        let feed = ScriptedFeed {
            heard,
            listens: Arc::clone(listens),
            refuse: refuse.map(str::to_string),
        };
        (feed, script)
    }

    fn heard(channel: &str, payload: &str) -> Result<Option<Heard>, String> {
        Ok(Some(Heard {
            channel: channel.into(),
            payload: payload.into(),
        }))
    }

    /// Subscribes, dispatches what the feed hears (dropping this process's
    /// echo and foreign channels), resyncs on a re-established connection,
    /// refuses work while reconnecting, reconnects after a failed attempt
    /// with every channel listened again, and refuses a channel whose
    /// `LISTEN` fails without keeping its subscription.
    #[tokio::test]
    async fn the_listener_task_dispatches_resyncs_and_reconnects() {
        let listens = Arc::new(Mutex::new(Vec::new()));
        let (first, script) = feed(&listens, None);
        let (second, rescript) = feed(&listens, Some("bookclerk_links"));
        let connect = ScriptedConnect(Mutex::new([Some(first), None, Some(second)].into()));
        let subs =
            Subscriptions::with_open(true, Box::new(ScriptedOpen(Mutex::new(Some(connect)))));
        let short = Duration::from_millis(30);
        let long = Duration::from_secs(10);

        let jobs = subs.subscribe(&[ch("jobs")]).await.expect("subscribe");
        let both = subs
            .subscribe(&[ch("jobs"), ch("events")])
            .await
            .expect("second subscribe");
        assert_eq!(*lock(&listens), ["bookclerk_jobs", "bookclerk_events"]);

        script
            .send(heard("bookclerk_events", "elsewhere"))
            .expect("script");
        let answer = subs.wait(&both, long).await.expect("wait");
        assert_eq!(answer.channels, vec![ch("events")]);
        assert_eq!(
            subs.wait(&jobs, short).await.expect("wait"),
            DbNotifications::default()
        );

        script
            .send(heard("bookclerk_jobs", notify_origin()))
            .expect("script");
        script.send(heard("not_ours", "elsewhere")).expect("script");
        assert_eq!(
            subs.wait(&jobs, short).await.expect("wait"),
            DbNotifications::default()
        );

        script.send(Ok(None)).expect("script");
        assert!(subs.wait(&jobs, long).await.expect("wait").resynced);
        assert!(subs.wait(&both, long).await.expect("wait").resynced);

        script.send(Err("connection reset".into())).expect("script");
        assert!(subs.wait(&jobs, long).await.expect("wait").resynced);
        let err = subs
            .subscribe(&[ch("jobs")])
            .await
            .expect_err("reconnecting");
        assert!(err.message.contains("reconnecting"), "{err}");
        assert_eq!(lock(&subs.subscriptions).len(), 2);

        // The first reconnect fails; the second listens on both channels
        // again and resyncs.
        assert!(subs.wait(&jobs, long).await.expect("wait").resynced);
        assert_eq!(
            lock(&listens)[2..],
            ["bookclerk_events".to_string(), "bookclerk_jobs".to_string()]
        );
        rescript
            .send(heard("bookclerk_jobs", "elsewhere"))
            .expect("script");
        assert_eq!(
            subs.wait(&jobs, long).await.expect("wait").channels,
            vec![ch("jobs")]
        );

        let err = subs.subscribe(&[ch("links")]).await.expect_err("refused");
        assert!(err.message.contains("cannot LISTEN"), "{err}");
        assert_eq!(lock(&subs.subscriptions).len(), 2);
        drop(script);
    }

    /// A full registry refuses another subscription, and a connector that
    /// cannot open its first feed leaves none behind.
    #[tokio::test]
    async fn a_full_registry_or_a_failed_first_feed_refuses_subscribing() {
        let connect = ScriptedConnect(Mutex::new([None].into()));
        let subs =
            Subscriptions::with_open(true, Box::new(ScriptedOpen(Mutex::new(Some(connect)))));
        let err = subs.subscribe(&[ch("jobs")]).await.expect_err("no feed");
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
        assert!(lock(&subs.subscriptions).is_empty());

        for i in 0..MAX_SUBSCRIPTIONS {
            let (_, subscription) = registry_with("x", &["jobs"]);
            lock(&subs.subscriptions).insert(format!("s{i}"), subscription);
        }
        let err = subs.subscribe(&[ch("jobs")]).await.expect_err("full");
        assert!(err.message.contains("at most"), "{err}");

        // Subscriptions nobody waited on for the idle expiry are dropped
        // before the bound is checked.
        let long_ago = std::time::Instant::now()
            .checked_sub(IDLE_EXPIRY)
            .expect("the clock reaches back two minutes");
        for subscription in lock(&subs.subscriptions).values() {
            *lock(&subscription.seen) = long_ago;
        }
        let err = subs
            .subscribe(&[ch("jobs")])
            .await
            .expect_err("opened twice");
        assert!(!err.message.contains("at most"), "{err}");
        assert!(lock(&subs.subscriptions).is_empty());
    }
}
