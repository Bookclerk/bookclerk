//! Adapter side of named transaction locks and skip-locked claims
//! (`AdapterExecuteRequest.locks` / `skipLockedStatements`, see
//! [`bookclerk_plugin_abi::db_locks`]).
//!
//! PostgreSQL takes each lock with `pg_advisory_xact_lock` on the name's
//! engine key, in ascending key order, inside the request's transaction, so
//! the lock is released when that transaction ends. SQLite has one writer:
//! every batch and transaction handle begins with `BEGIN IMMEDIATE`, which
//! already excludes every other writer for the whole transaction, so a lock
//! needs no statement there.
//!
//! A skip-locked claim gets `FOR UPDATE SKIP LOCKED` on its candidate
//! subquery on PostgreSQL; SQLite runs it as written.

use bookclerk_plugin_abi::db_locks::{ordered_lock_keys, postgres_skip_locked_claim};
use bookclerk_plugin_abi::TxnLockName;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, DbErr,
    IsolationLevel, Statement, TransactionTrait,
};

/// The statement that takes `locks` on PostgreSQL, or `None` when there is
/// nothing to take or the engine needs no statement.
///
/// One `SELECT` takes every lock left to right in ascending key order, so a
/// request costs one round trip however many locks it names. The keys are
/// integers the host derived, written as literals (no binds to plan).
#[must_use]
pub fn lock_statement(backend: DatabaseBackend, locks: &[TxnLockName]) -> Option<String> {
    if locks.is_empty() || backend != DatabaseBackend::Postgres {
        return None;
    }
    let calls: Vec<String> = ordered_lock_keys(locks)
        .into_iter()
        .map(|key| format!("pg_advisory_xact_lock({key})"))
        .collect();
    Some(format!("SELECT {}", calls.join(", ")))
}

/// Takes `locks` inside the transaction `conn` runs on.
///
/// The wait counts against the transaction's `statement_timeout` (set from
/// the request deadline), so it is bounded like any statement; a deadlock is
/// the engine's `40P01`, a confirmed abort the caller may retry.
///
/// # Errors
///
/// Returns the engine's error when a lock cannot be taken.
pub async fn acquire_txn_locks<C: ConnectionTrait>(
    conn: &C,
    locks: &[TxnLockName],
) -> Result<(), DbErr> {
    let backend = conn.get_database_backend();
    if let Some(sql) = lock_statement(backend, locks) {
        conn.execute_raw(Statement::from_string(backend, sql))
            .await?;
    }
    Ok(())
}

/// Begins a transaction on `db` that may take named locks after reads: on
/// PostgreSQL it runs `READ COMMITTED` whatever the database's default, so
/// every statement after a lock reads what committed before it started;
/// other engines begin as usual.
///
/// For the host's in-process fallbacks, which take their locks partway
/// through a transaction they began themselves.
///
/// # Errors
///
/// Returns the engine's error when the transaction cannot begin.
pub async fn begin_for_locks(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
    if db.get_database_backend() == DatabaseBackend::Postgres {
        db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
    } else {
        db.begin().await
    }
}

/// `lowered` with the skip-locked clause a claim gets on `backend`: the
/// candidate subquery locks the rows it picks and passes over rows another
/// transaction holds on PostgreSQL; other engines run it unchanged.
///
/// # Errors
///
/// [`DbErr::Custom`] when `lowered` is not of the claim shape (the request
/// was checked on decode, so this is a lowering that broke the shape).
pub fn lower_skip_locked(backend: DatabaseBackend, lowered: String) -> Result<String, DbErr> {
    if backend != DatabaseBackend::Postgres {
        return Ok(lowered);
    }
    postgres_skip_locked_claim(&lowered).map_err(|err| DbErr::Custom(err.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn name(n: &str) -> TxnLockName {
        TxnLockName::parse(n).unwrap()
    }

    #[test]
    fn postgres_takes_every_lock_in_one_ordered_statement() {
        assert!(lock_statement(DatabaseBackend::Postgres, &[]).is_none());
        assert!(lock_statement(DatabaseBackend::Sqlite, &[name("a")]).is_none());
        let sql = lock_statement(DatabaseBackend::Postgres, &[name("b"), name("a")]).unwrap();
        let mut keys = [name("a").engine_key(), name("b").engine_key()];
        keys.sort_unstable();
        assert_eq!(
            sql,
            format!(
                "SELECT pg_advisory_xact_lock({}), pg_advisory_xact_lock({})",
                keys[0], keys[1]
            )
        );
    }

    #[tokio::test]
    async fn acquire_sends_the_statement_only_on_postgres() {
        let (pg, pg_log) = crate::test_proxy::scripted(DatabaseBackend::Postgres, None).await;
        acquire_txn_locks(&pg, &[name("a")]).await.unwrap();
        acquire_txn_locks(&pg, &[]).await.unwrap();
        assert_eq!(pg_log.lock().unwrap().len(), 1);
        assert!(pg_log.lock().unwrap()[0].starts_with("SELECT pg_advisory_xact_lock("));
        let (lite, lite_log) = crate::test_proxy::scripted(DatabaseBackend::Sqlite, None).await;
        acquire_txn_locks(&lite, &[name("a")]).await.unwrap();
        assert!(lite_log.lock().unwrap().is_empty());
    }

    #[test]
    fn claims_lower_only_on_postgres() {
        let sql = "UPDATE t SET a = $1 WHERE id IN (SELECT id FROM t LIMIT 1)".to_string();
        assert_eq!(
            lower_skip_locked(DatabaseBackend::Sqlite, sql.clone()).unwrap(),
            sql
        );
        assert!(lower_skip_locked(DatabaseBackend::Postgres, sql)
            .unwrap()
            .ends_with("LIMIT 1 FOR UPDATE SKIP LOCKED)"));
        assert!(lower_skip_locked(DatabaseBackend::Postgres, "UPDATE t SET a = 1".into()).is_err());
    }
}
