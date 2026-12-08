//! Publishing commit notices (`AdapterExecuteRequest.commitNotices`) on the
//! engine: PostgreSQL `NOTIFY` inside the request's own transaction, so the
//! server delivers it only if that transaction commits.
//!
//! Each published notice names an engine channel built from the portable
//! channel ([`engine_channel`]) and carries this process's
//! [`notify_origin`] as its payload, so the process's own listener can drop
//! the echo of its own commits (they already woke its workers locally).
//! Other engines publish nothing here: SQLite serves one process, whose
//! commits wake its workers in process.

use std::sync::LazyLock;

use bookclerk_plugin_abi::{DbCommitNotice, StatementResult, SubscriptionChannel};
use sea_orm::{ConnectionTrait, DbBackend, DbErr, Statement};

/// Prefix of every engine channel a portable channel maps to, so Bookclerk
/// channels never collide with anyone else's on a shared server.
pub const ENGINE_CHANNEL_PREFIX: &str = "bookclerk_";

/// This process's notice origin: a random id sent as the payload of every
/// notice it publishes.
static ORIGIN: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string());

/// The engine channel `channel` is published and listened on.
#[must_use]
pub fn engine_channel(channel: &SubscriptionChannel) -> String {
    format!("{ENGINE_CHANNEL_PREFIX}{}", channel.as_str())
}

/// The portable channel behind an engine channel name, or `None` for a
/// name that is not one of [`engine_channel`]'s.
#[must_use]
pub fn channel_from_engine(name: &str) -> Option<SubscriptionChannel> {
    name.strip_prefix(ENGINE_CHANNEL_PREFIX)
        .and_then(|rest| SubscriptionChannel::parse(rest).ok())
}

/// This process's notice origin (the payload of the notices it publishes).
#[must_use]
pub fn notify_origin() -> &'static str {
    ORIGIN.as_str()
}

/// Publishes the notices of `notices` that fire for `results` on the open
/// transaction `conn` (PostgreSQL only; other backends publish nothing).
///
/// # Errors
///
/// Returns the engine error of a failed `pg_notify`; the caller rolls back.
pub(crate) async fn publish_commit_notices<C>(
    conn: &C,
    backend: DbBackend,
    notices: &[DbCommitNotice],
    results: &[StatementResult],
) -> Result<(), DbErr>
where
    C: ConnectionTrait,
{
    if backend != DbBackend::Postgres || notices.is_empty() {
        return Ok(());
    }
    for channel in bookclerk_plugin_abi::db_notify::fired_channels(notices, results) {
        conn.execute_raw(Statement::from_sql_and_values(
            backend,
            "SELECT pg_notify($1, $2)",
            [
                engine_channel(channel).into(),
                notify_origin().to_string().into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_channels_round_trip_and_reject_strangers() {
        let jobs = SubscriptionChannel::parse("jobs").expect("channel");
        assert_eq!(engine_channel(&jobs), "bookclerk_jobs");
        assert_eq!(channel_from_engine("bookclerk_jobs"), Some(jobs));
        assert_eq!(channel_from_engine("jobs"), None);
        assert_eq!(channel_from_engine("bookclerk_"), None);
        assert_eq!(channel_from_engine("bookclerk_Jobs"), None);
    }

    #[test]
    fn the_origin_is_stable_within_a_process() {
        assert_eq!(notify_origin(), notify_origin());
        assert_eq!(notify_origin().len(), 32);
    }
}
