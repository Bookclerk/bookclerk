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

use bookclerk_library::commit_signal::{self, CommitTopics};
use bookclerk_plugin_abi::db_notify::MAX_NOTIFICATION_WAIT_MS;
use bookclerk_plugin_abi::{DbSubscriptionId, SubscriptionChannel};

use crate::rpc_session::PluginSession;
use crate::PluginError;

/// First pause before subscribing again after a failed call.
const RETRY_MIN: Duration = Duration::from_millis(500);

/// Longest pause between attempts to subscribe again.
const RETRY_MAX: Duration = Duration::from_secs(30);

/// Starts the commit feed on the library database `session`. The feed ends
/// when the session is dropped, or at once when the database does not
/// offer native subscriptions.
pub(crate) fn spawn(session: Weak<PluginSession>) {
    bookclerk_config::task::spawn_service("commit_feed", run(session));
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
async fn run(session: Weak<PluginSession>) {
    match session.upgrade() {
        None => return,
        Some(live) => match live.db_capabilities().await {
            Ok(caps) if caps.native_subscriptions => {}
            Ok(_) => {
                tracing::debug!(
                    "the library database offers no native subscriptions; other nodes' work is found by the workers' backstop"
                );
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not read the library database's capabilities; the commit feed does not start");
                return;
            }
        },
    }
    let channels = commit_signal::topic_channels();
    let mut pause = RETRY_MIN;
    loop {
        match follow(&session, &channels, &mut pause).await {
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
async fn follow(
    session: &Weak<PluginSession>,
    channels: &[SubscriptionChannel],
    pause: &mut Duration,
) -> Ended {
    let Some(live) = session.upgrade() else {
        return Ended::Stop;
    };
    let subscription = match live.db_subscribe(channels.to_vec()).await {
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
    commit_signal::signal(CommitTopics::all());
    let ended = listen(session, &subscription, channels).await;
    if let Some(live) = session.upgrade() {
        // Best effort: a lost listener already forgot the subscription.
        if let Err(err) = live.db_unsubscribe(&subscription).await {
            tracing::debug!(error = %err, "could not release a commit-hint subscription");
        }
    }
    ended
}

/// Waits for hints on `subscription` and signals what it hears until a call
/// fails or the session goes away.
async fn listen(
    session: &Weak<PluginSession>,
    subscription: &DbSubscriptionId,
    channels: &[SubscriptionChannel],
) -> Ended {
    loop {
        let Some(live) = session.upgrade() else {
            return Ended::Stop;
        };
        let heard = live
            .db_await_notifications(subscription, MAX_NOTIFICATION_WAIT_MS)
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
            commit_signal::signal(CommitTopics::all());
        } else {
            commit_signal::signal_channels(&heard.channels);
        }
    }
}

#[cfg(test)]
mod tests {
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
        tokio::time::timeout(Duration::from_secs(5), run(Weak::new()))
            .await
            .expect("ends at once");
        let channels = commit_signal::topic_channels();
        let mut pause = RETRY_MAX;
        assert!(matches!(
            follow(&Weak::new(), &channels, &mut pause).await,
            Ended::Stop
        ));
        let subscription = DbSubscriptionId("s".into());
        assert!(matches!(
            listen(&Weak::new(), &subscription, &channels).await,
            Ended::Stop
        ));
    }
}
