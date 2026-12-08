//! The commit feed: other nodes' commits, heard through the library
//! database's native subscriptions, handed to this process's commit
//! signals ([`bookclerk_library::commit_signal`]).
//!
//! A database that advertises `native_subscriptions` (PostgreSQL with a
//! listener connection) publishes a topic's channel when a transaction
//! that wrote the topic's tables commits; the host attaches those hints to
//! its own writes (see [`commit_signal::commit_notices`]). This feed is the
//! other half: it subscribes to every topic's channel and wakes this node's
//! workers for what it hears, as it does for a local write.
//!
//! # Losing nothing
//!
//! A hint is never the work itself: a woken worker re-reads the database.
//! So the feed only has to make sure no commit goes unnoticed for longer
//! than it must:
//!
//! 1. It subscribes before it reconciles: once the subscription answers,
//!    every topic is signalled, so a commit made before the subscription
//!    was listening is picked up by the pass that signal starts.
//! 2. When the adapter reports `resynced` (its listener reconnected, so
//!    hints may have been missed), every topic is signalled again.
//! 3. When a call fails, the feed subscribes again after a growing pause
//!    and reconciles once more.
//!
//! The workers' one-minute backstop stays as the safety sweep for anything
//! none of this reaches.

use std::sync::Weak;
use std::time::Duration;

use tracing::Instrument;

use bookclerk_library::commit_signal::{self, CommitTopics};
use bookclerk_plugin_abi::db_notify::MAX_NOTIFICATION_WAIT_MS;
use bookclerk_plugin_abi::{DbNotifications, DbSubscriptionId, SubscriptionChannel};

use crate::rpc_session::PluginSession;
use crate::PluginError;

/// First pause before subscribing again after a failed call.
const RETRY_MIN: Duration = Duration::from_millis(500);

/// Longest pause between attempts to subscribe again.
const RETRY_MAX: Duration = Duration::from_secs(30);

/// Starts the commit feed on the library database `session`. The feed ends
/// once the session is dropped (after its wait in progress answers, at most
/// `maxNotificationWaitMs`), or at once when the database does not offer
/// native subscriptions. A failed capabilities read is retried.
pub(crate) fn spawn(session: Weak<PluginSession>) {
    bookclerk_config::task::spawn_service("commit_feed", async move {
        run(session, &wake_workers).await;
    });
}

/// The library database calls the feed makes: the plugin session in the
/// daemon, a script in the tests.
#[async_trait::async_trait]
trait HintSource: Send + Sync {
    /// Whether the database offers native subscriptions.
    ///
    /// # Errors
    ///
    /// When the capabilities cannot be read.
    async fn native_subscriptions(&self) -> Result<bool, PluginError>;

    /// Subscribes to `channels` (`subscribe`).
    ///
    /// # Errors
    ///
    /// When the adapter refuses or the session is closed.
    async fn subscribe(
        &self,
        channels: Vec<SubscriptionChannel>,
    ) -> Result<DbSubscriptionId, PluginError>;

    /// Waits up to `wait_ms` for hints (`awaitNotifications`).
    ///
    /// # Errors
    ///
    /// When the adapter refuses or the session is closed.
    async fn await_notifications(
        &self,
        subscription: &DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<DbNotifications, PluginError>;

    /// Ends a subscription (`unsubscribe`).
    ///
    /// # Errors
    ///
    /// When the adapter cannot release it.
    async fn unsubscribe(&self, subscription: &DbSubscriptionId) -> Result<(), PluginError>;
}

#[async_trait::async_trait]
impl HintSource for PluginSession {
    async fn native_subscriptions(&self) -> Result<bool, PluginError> {
        Ok(self.db_capabilities().await?.native_subscriptions)
    }

    async fn subscribe(
        &self,
        channels: Vec<SubscriptionChannel>,
    ) -> Result<DbSubscriptionId, PluginError> {
        self.db_subscribe(channels).await
    }

    async fn await_notifications(
        &self,
        subscription: &DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<DbNotifications, PluginError> {
        self.db_await_notifications(subscription, wait_ms).await
    }

    async fn unsubscribe(&self, subscription: &DbSubscriptionId) -> Result<(), PluginError> {
        self.db_unsubscribe(subscription).await
    }
}

/// What the feed wakes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wake<'a> {
    /// Every topic (a reconcile).
    All,
    /// The topics behind these channels.
    Channels(&'a [SubscriptionChannel]),
}

/// Something that wakes workers: [`wake_workers`] in the daemon, a recorder
/// in the tests.
type Waker = dyn Fn(Wake<'_>) + Send + Sync;

/// Wakes this process's workers through the commit signals.
fn wake_workers(wake: Wake<'_>) {
    match wake {
        Wake::All => commit_signal::signal(CommitTopics::all()),
        Wake::Channels(channels) => commit_signal::signal_channels(channels),
    }
}

/// Whether `err` says the database has no subscriptions at all, so asking
/// again cannot help.
fn is_unsupported(err: &PluginError) -> bool {
    matches!(err, PluginError::Abi { code, .. } if code == "unsupported")
}

/// What ended one subscription.
enum Ended {
    /// The session is gone, or the database offers no subscriptions: the
    /// feed stops.
    Stop,
    /// A call failed: subscribe again after a pause.
    Retry,
}

/// The feed: subscribes, reconciles, and hands heard topics to the commit
/// signals until the session goes away.
async fn run<S: HintSource + ?Sized>(session: Weak<S>, wake: &Waker) {
    let mut pause = RETRY_MIN;
    loop {
        let Some(live) = session.upgrade() else {
            return;
        };
        match live.native_subscriptions().await {
            Ok(true) => break,
            Ok(false) => {
                tracing::debug!(
                    "the library database offers no native subscriptions; other nodes' work is found by the workers' backstop"
                );
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not read the library database's capabilities; trying again");
            }
        }
        drop(live);
        tokio::time::sleep(pause).await;
        pause = pause.saturating_mul(2).min(RETRY_MAX);
    }
    let channels = commit_signal::topic_channels();
    pause = RETRY_MIN;
    loop {
        // Each subscription is one unit of work with a trace id of its own.
        let span = bookclerk_config::task::pass_span("commit_feed");
        let ended = follow(&session, &channels, &mut pause, wake)
            .instrument(span)
            .await;
        match ended {
            Ended::Stop => return,
            Ended::Retry => {
                tokio::time::sleep(pause).await;
                pause = pause.saturating_mul(2).min(RETRY_MAX);
            }
        }
    }
}

/// One subscription: subscribes to `channels`, reconciles, then waits for
/// hints until a call fails. `pause` is reset once the subscription is
/// listening.
async fn follow<S: HintSource + ?Sized>(
    session: &Weak<S>,
    channels: &[SubscriptionChannel],
    pause: &mut Duration,
    wake: &Waker,
) -> Ended {
    let Some(live) = session.upgrade() else {
        return Ended::Stop;
    };
    let subscription = match live.subscribe(channels.to_vec()).await {
        Ok(subscription) => subscription,
        Err(err) if is_unsupported(&err) => return Ended::Stop,
        Err(err) => {
            tracing::warn!(error = %err, "could not subscribe to the library database's commit hints; trying again");
            return Ended::Retry;
        }
    };
    drop(live);
    *pause = RETRY_MIN;
    // Subscribed first, so nothing committed from here on is missed; now
    // the reconcile pass picks up what came before.
    wake(Wake::All);
    let ended = listen(session, &subscription, channels, wake).await;
    if let Some(live) = session.upgrade() {
        // Best effort: a lost listener already forgot the subscription.
        if let Err(err) = live.unsubscribe(&subscription).await {
            tracing::debug!(error = %err, "could not release a commit-hint subscription");
        }
    }
    ended
}

/// Waits for hints on `subscription` and signals what it hears until a call
/// fails or the session goes away.
async fn listen<S: HintSource + ?Sized>(
    session: &Weak<S>,
    subscription: &DbSubscriptionId,
    channels: &[SubscriptionChannel],
    wake: &Waker,
) -> Ended {
    loop {
        let Some(live) = session.upgrade() else {
            return Ended::Stop;
        };
        let heard = live
            .await_notifications(subscription, MAX_NOTIFICATION_WAIT_MS)
            .await;
        drop(live);
        let heard = match heard
            .and_then(|answer| answer.admit(channels).map_err(PluginError::from_abi_error))
        {
            Ok(heard) => heard,
            Err(err) if is_unsupported(&err) => return Ended::Stop,
            Err(err) => {
                tracing::warn!(error = %err, "lost the library database's commit hints; subscribing again");
                return Ended::Retry;
            }
        };
        if heard.resynced {
            tracing::debug!("the library database's listener reconnected; reconciling every topic");
            wake(Wake::All);
        } else {
            wake(Wake::Channels(&heard.channels));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use bookclerk_library::commit_signal::CommitTopic;

    use super::*;

    #[test]
    fn only_unsupported_stops_the_feed() {
        assert!(is_unsupported(&PluginError::from_abi(
            Some("unsupported"),
            "no subscriptions"
        )));
        assert!(!is_unsupported(&PluginError::unavailable("listener lost")));
        assert!(!is_unsupported(&PluginError::from_abi(
            Some("not_found"),
            "unknown subscription"
        )));
    }

    #[tokio::test]
    async fn a_dropped_session_ends_the_feed() {
        let none = Weak::<PluginSession>::new;
        tokio::time::timeout(Duration::from_secs(5), run(none(), &wake_workers))
            .await
            .expect("ends at once");
        let channels = commit_signal::topic_channels();
        let mut pause = RETRY_MAX;
        assert!(matches!(
            follow(&none(), &channels, &mut pause, &wake_workers).await,
            Ended::Stop
        ));
        let subscription = DbSubscriptionId("s".into());
        assert!(matches!(
            listen(&none(), &subscription, &channels, &wake_workers).await,
            Ended::Stop
        ));
    }

    /// One answer a scripted call gives.
    type Answer<T> = Result<T, PluginError>;

    /// A database that answers each call from a script and records the
    /// subscriptions released.
    struct Script {
        /// Capabilities answers, in order.
        native: Mutex<VecDeque<Answer<bool>>>,
        /// `subscribe` answers, in order.
        subscribes: Mutex<VecDeque<Answer<DbSubscriptionId>>>,
        /// `awaitNotifications` answers, in order.
        answers: Mutex<VecDeque<Answer<DbNotifications>>>,
        /// Subscriptions released, in order.
        released: Mutex<Vec<String>>,
    }

    impl Script {
        fn new(
            native: Vec<Answer<bool>>,
            subscribes: Vec<Answer<DbSubscriptionId>>,
            answers: Vec<Answer<DbNotifications>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                native: Mutex::new(native.into()),
                subscribes: Mutex::new(subscribes.into()),
                answers: Mutex::new(answers.into()),
                released: Mutex::new(Vec::new()),
            })
        }
    }

    fn unsupported() -> PluginError {
        PluginError::from_abi(Some("unsupported"), "no subscriptions")
    }

    #[async_trait::async_trait]
    impl HintSource for Script {
        async fn native_subscriptions(&self) -> Result<bool, PluginError> {
            self.native
                .lock()
                .expect("lock")
                .pop_front()
                .expect("a scripted capabilities answer")
        }

        async fn subscribe(
            &self,
            _channels: Vec<SubscriptionChannel>,
        ) -> Result<DbSubscriptionId, PluginError> {
            self.subscribes
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_else(|| Err(unsupported()))
        }

        async fn await_notifications(
            &self,
            _subscription: &DbSubscriptionId,
            wait_ms: u32,
        ) -> Result<DbNotifications, PluginError> {
            assert_eq!(wait_ms, MAX_NOTIFICATION_WAIT_MS);
            self.answers
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_else(|| Err(unsupported()))
        }

        async fn unsubscribe(&self, subscription: &DbSubscriptionId) -> Result<(), PluginError> {
            self.released
                .lock()
                .expect("lock")
                .push(subscription.as_str().to_string());
            Err(PluginError::unavailable("already gone"))
        }
    }

    /// What the feed woke, as `None` for every topic or the channel names.
    type Woken = Arc<Mutex<Vec<Option<Vec<String>>>>>;

    /// Runs the feed on `script` to its end and returns what it woke.
    async fn run_script(script: &Arc<Script>) -> Vec<Option<Vec<String>>> {
        let woken: Woken = Arc::default();
        let record = Arc::clone(&woken);
        let wake = move |wake: Wake<'_>| {
            record.lock().expect("lock").push(match wake {
                Wake::All => None,
                Wake::Channels(channels) => Some(
                    channels
                        .iter()
                        .map(|channel| channel.as_str().to_string())
                        .collect(),
                ),
            });
        };
        let session = Arc::downgrade(script);
        tokio::time::timeout(Duration::from_secs(20), run(session, &wake))
            .await
            .expect("the feed ends");
        let woken = woken.lock().expect("lock").clone();
        woken
    }

    fn heard(channels: &[SubscriptionChannel], resynced: bool) -> Answer<DbNotifications> {
        Ok(DbNotifications {
            channels: channels.to_vec(),
            resynced,
        })
    }

    /// The feed reconciles after each subscribe and each resync, wakes the
    /// topics it hears, subscribes again after a failed call or a stray
    /// answer (releasing the old subscription), and stops on `unsupported`.
    #[tokio::test]
    async fn the_feed_reconciles_wakes_and_resubscribes() {
        let jobs = CommitTopic::Jobs.channel();
        let stray = SubscriptionChannel::parse("stray").expect("channel");
        let script = Script::new(
            vec![Err(PluginError::unavailable("guest starting")), Ok(true)],
            vec![
                Err(PluginError::unavailable("listener connecting")),
                Ok(DbSubscriptionId("s1".into())),
                Ok(DbSubscriptionId("s2".into())),
                Ok(DbSubscriptionId("s3".into())),
            ],
            vec![
                heard(std::slice::from_ref(&jobs), false),
                heard(&[], true),
                Err(PluginError::unavailable("listener lost")),
                heard(&[stray], false),
            ],
        );
        let woken = run_script(&script).await;
        let jobs_woken = Some(vec![jobs.as_str().to_string()]);
        assert_eq!(woken, [None, jobs_woken, None, None, None]);
        assert_eq!(*script.released.lock().expect("lock"), ["s1", "s2", "s3"]);
    }

    /// A database without subscriptions never gets a subscribe; one that
    /// refuses subscribing stops the feed at once.
    #[tokio::test]
    async fn the_feed_does_not_start_without_subscriptions() {
        let script = Script::new(
            vec![Ok(false)],
            vec![Ok(DbSubscriptionId("s".into()))],
            vec![],
        );
        assert!(run_script(&script).await.is_empty());
        assert_eq!(script.subscribes.lock().expect("lock").len(), 1);
        let script = Script::new(vec![Ok(true)], vec![Err(unsupported())], vec![]);
        assert!(run_script(&script).await.is_empty());
    }
}
