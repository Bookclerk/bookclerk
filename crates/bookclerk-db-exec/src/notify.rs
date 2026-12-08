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

    /// A connection that records each statement and fails it, so a test
    /// sees what would be sent without a server.
    struct Recorder {
        /// Backend it claims to be.
        backend: DbBackend,
        /// Statements sent, as SQL and values.
        sent: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ConnectionTrait for Recorder {
        fn get_database_backend(&self) -> DbBackend {
            self.backend
        }

        async fn execute_raw(&self, stmt: Statement) -> Result<sea_orm::ExecResult, DbErr> {
            self.sent
                .lock()
                .expect("lock")
                .push(format!("{} {:?}", stmt.sql, stmt.values));
            Err(DbErr::Custom("recorded".into()))
        }

        async fn execute_unprepared(&self, _sql: &str) -> Result<sea_orm::ExecResult, DbErr> {
            Err(DbErr::Custom("unused".into()))
        }

        async fn query_one_raw(
            &self,
            _stmt: Statement,
        ) -> Result<Option<sea_orm::QueryResult>, DbErr> {
            Err(DbErr::Custom("unused".into()))
        }

        async fn query_all_raw(
            &self,
            _stmt: Statement,
        ) -> Result<Vec<sea_orm::QueryResult>, DbErr> {
            Err(DbErr::Custom("unused".into()))
        }
    }

    /// PostgreSQL publishes each fired notice with this process's origin
    /// (a failure is the caller's to roll back); a notice whose statements
    /// changed nothing, an empty list and other backends send nothing.
    #[tokio::test]
    async fn only_fired_notices_on_postgres_are_published() {
        let notices = [
            DbCommitNotice {
                channel: SubscriptionChannel::parse("jobs").expect("channel"),
                statements: vec![0],
            },
            DbCommitNotice {
                channel: SubscriptionChannel::parse("links").expect("channel"),
                statements: vec![1],
            },
        ];
        let results = [
            StatementResult::default(),
            StatementResult {
                rows_affected: 2,
                ..StatementResult::default()
            },
        ];
        let recorder = |backend| Recorder {
            backend,
            sent: std::sync::Mutex::new(Vec::new()),
        };

        let pg = recorder(DbBackend::Postgres);
        let err = publish_commit_notices(&pg, DbBackend::Postgres, &notices, &results)
            .await
            .expect_err("the recorder fails the send");
        assert!(err.to_string().contains("recorded"), "{err}");
        let sent = pg.sent.lock().expect("lock").clone();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].starts_with("SELECT pg_notify($1, $2)"), "{sent:?}");
        assert!(sent[0].contains("bookclerk_links"), "{sent:?}");
        assert!(sent[0].contains(notify_origin()), "{sent:?}");

        publish_commit_notices(&pg, DbBackend::Postgres, &notices[..1], &results)
            .await
            .expect("nothing fired");
        publish_commit_notices(&pg, DbBackend::Postgres, &[], &results)
            .await
            .expect("no notices");
        let sqlite = recorder(DbBackend::Sqlite);
        publish_commit_notices(&sqlite, DbBackend::Sqlite, &notices, &results)
            .await
            .expect("SQLite publishes nothing");
        assert_eq!(pg.sent.lock().expect("lock").len(), 1);
        assert!(sqlite.sent.lock().expect("lock").is_empty());
    }

    #[test]
    fn the_origin_is_stable_within_a_process() {
        assert_eq!(notify_origin(), notify_origin());
        assert_eq!(notify_origin().len(), 32);
    }
}
