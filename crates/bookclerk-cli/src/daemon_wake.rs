//! Waking this machine's `bookclerkd` after the CLI writes work it waits
//! for.
//!
//! The daemon's workers sleep until a commit signal for their tables
//! ([`bookclerk_library::commit_signal`]) or a backstop of about a minute.
//! The CLI commits from its own process, so its writes signal nothing in
//! the daemon. After a write, [`flush`] drains the topics this process's
//! commits signalled and sends them to the daemon's loopback wake route
//! (`POST /api/local/wake`) with the operator token, and the daemon wakes
//! the matching workers at once.
//!
//! The wake is best effort and only a hint: a daemon that is down, on
//! another library, or listening off loopback refuses or misses it, the
//! command still succeeds, and the daemon finds the work on its next
//! backstop pass. The token travels only in the `Authorization` header and
//! is never logged. It goes only to a loopback address the daemon listens
//! on, straight to the socket, after the daemon there has proven itself
//! ([`crate::daemon_identity`]): the wake agent ignores proxy settings, and
//! a daemon that listens only on other addresses gets no wake at all.

use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use bookclerk_config::Config;
use bookclerk_library::commit_signal::{self, CommitTopic, CommitTopics};
use bookclerk_library::{resolve_operator_token, LibraryStore};
use bookclerk_tls::ureq;

use crate::daemon_identity::with_operator_token_within;

/// How long the CLI waits for the daemon to answer a wake. A daemon that
/// is not running refuses the connection at once; this bounds a hung one.
const WAKE_TIMEOUT: Duration = Duration::from_secs(2);

/// The daemon's operator token, kept out of `Debug` output.
#[derive(Clone)]
struct Bearer(
    /// The token as the daemon checks it.
    String,
);

impl fmt::Debug for Bearer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bearer(<redacted>)")
    }
}

/// Where and how this process wakes the daemon.
#[derive(Debug, Clone)]
struct WakeTarget {
    /// `POST` URL of the daemon's wake route on loopback.
    url: String,
    /// The operator token, or `None` when operator authentication is off.
    bearer: Option<Bearer>,
}

/// The wake target, decided when the CLI first opens the library: `None`
/// inside when no wake can be authenticated (auth on, no token found).
static TARGET: OnceLock<Option<WakeTarget>> = OnceLock::new();

/// The wake route under the daemon's base URL.
fn wake_url(base: &str) -> String {
    format!("{}/api/local/wake", base.trim_end_matches('/'))
}

/// The agent wakes go through: the same settings as every CLI call to the
/// daemon ([`crate::commands::daemon_cmd::build_daemon_agent`]: no proxy,
/// no redirects) plus the wake timeout.
fn wake_agent() -> ureq::Agent {
    /// The agent, built on first use.
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| crate::commands::daemon_cmd::build_daemon_agent(Some(WAKE_TIMEOUT)))
        .clone()
}

/// Records where to wake the daemon, reading the operator token from the
/// library `store` just opened. Only the first call in a process does
/// anything.
///
/// A token that cannot be read leaves the CLI without a wake (its writes
/// then wait for the daemon's backstop); it never fails the command.
///
/// # Arguments
///
/// * `config` - The CLI's configuration: the daemon's listen addresses
///   (see [`bookclerk_config::ListenAddrs::loopback_addr`]) and whether
///   operator authentication is on.
/// * `store` - The library the command opened, where the token is sealed.
pub(crate) async fn remember(config: &Config, store: &LibraryStore) {
    if TARGET.get().is_some() {
        return;
    }
    let Some(addr) = config.daemon.listen.loopback_addr() else {
        tracing::debug!("the daemon listens on no loopback address; CLI writes will not wake it");
        let _ = TARGET.set(None);
        return;
    };
    let bearer = if config.daemon.auth.enabled {
        match resolve_operator_token(config, store.db(), false).await {
            Ok(Some((token, _))) => Some(Bearer(token)),
            Ok(None) => {
                tracing::debug!("no operator token yet; CLI writes will not wake the daemon");
                let _ = TARGET.set(None);
                return;
            }
            Err(err) => {
                tracing::debug!(error = %err, "operator token unreadable; CLI writes will not wake the daemon");
                let _ = TARGET.set(None);
                return;
            }
        }
    } else {
        None
    };
    let _ = TARGET.set(Some(WakeTarget {
        url: wake_url(&format!("http://{addr}")),
        bearer,
    }));
}

/// Sends the daemon the topics this process's commits signalled since the
/// last flush, if there are any and a wake target was recorded. Never
/// fails: a refused or unanswered wake is logged at debug level and left
/// to the daemon's backstop.
pub(crate) async fn flush() {
    let topics = commit_signal::take_local_commits();
    if topics.is_empty() {
        return;
    }
    let Some(Some(target)) = TARGET.get() else {
        return;
    };
    let target = target.clone();
    let sent = bookclerk_config::task::spawn_blocking(move || send(&target, topics)).await;
    match sent {
        Ok(Ok(())) => tracing::debug!("daemon woken for this command's writes"),
        Ok(Err(err)) => tracing::debug!(error = %err, "daemon wake not delivered"),
        Err(err) => tracing::debug!(error = %err, "daemon wake task failed"),
    }
}

/// The request body for `topics`.
fn wake_body(topics: CommitTopics) -> serde_json::Value {
    let names: Vec<&str> = topics.iter().map(CommitTopic::as_str).collect();
    serde_json::json!({ "topics": names })
}

/// Posts one wake and waits at most [`WAKE_TIMEOUT`] for the answer, once
/// the daemon there has proven itself in as much time.
///
/// # Errors
///
/// Returns the transport error, the daemon's refusal (`401`, `403`), or why
/// the token was not sent.
fn send(target: &WakeTarget, topics: CommitTopics) -> anyhow::Result<()> {
    let mut req = crate::cli_trace::traced(wake_agent().post(&target.url))
        .header("Content-Type", "application/json");
    if let Some(Bearer(token)) = &target.bearer {
        req = with_operator_token_within(req, token, WAKE_TIMEOUT)?;
    }
    req.send_json(wake_body(topics))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wake_url_sits_under_the_base() {
        assert_eq!(
            wake_url("http://localhost:8787"),
            "http://localhost:8787/api/local/wake"
        );
        assert_eq!(
            wake_url("http://localhost:8787/"),
            "http://localhost:8787/api/local/wake"
        );
    }

    #[test]
    fn the_body_names_each_topic_once() {
        let mut topics = CommitTopics::default();
        topics.insert(CommitTopic::Jobs);
        topics.insert(CommitTopic::Control);
        topics.insert(CommitTopic::Jobs);
        assert_eq!(
            wake_body(topics),
            serde_json::json!({ "topics": ["jobs", "control"] })
        );
    }

    #[test]
    fn the_token_never_shows_in_debug_output() {
        let target = WakeTarget {
            url: wake_url("http://localhost:8787"),
            bearer: Some(Bearer("secret-operator-token".to_owned())),
        };
        assert!(!format!("{target:?}").contains("secret-operator-token"));
    }

    #[test]
    fn a_wake_to_a_stopped_daemon_fails_quietly_and_fast() {
        // Port 9 (discard) on loopback is closed in test environments, so
        // the connection is refused at once.
        let target = WakeTarget {
            url: wake_url("http://127.0.0.1:9"),
            bearer: None,
        };
        let mut topics = CommitTopics::default();
        topics.insert(CommitTopic::Jobs);
        let started = std::time::Instant::now();
        assert!(send(&target, topics).is_err());
        assert!(started.elapsed() <= WAKE_TIMEOUT + Duration::from_secs(1));
    }
}
