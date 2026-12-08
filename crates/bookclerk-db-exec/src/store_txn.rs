//! The connection a named store transaction's body runs on.
//!
//! It lives here, beside the canonical transport, because forwarding
//! SeaORM's `ConnectionTrait` names the connection's backend, which
//! `bookclerk-library` production code never does.

use async_trait::async_trait;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, ExecResult,
    QueryResult, Statement,
};

/// The connection a store operation's body runs its statements on: a
/// SeaORM connection bound to one adapter transaction.
pub enum StoreTransaction {
    /// The host's proxy, pinned to an adapter transaction handle: every
    /// statement runs inside that transaction, in order.
    Adapter(DatabaseConnection),
    /// A native SeaORM transaction (in-process engine and tests).
    Native(DatabaseTransaction),
}

impl std::fmt::Debug for StoreTransaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Adapter(_) => f.write_str("StoreTransaction::Adapter"),
            Self::Native(_) => f.write_str("StoreTransaction::Native"),
        }
    }
}

#[async_trait]
impl ConnectionTrait for StoreTransaction {
    fn get_database_backend(&self) -> DbBackend {
        match self {
            Self::Adapter(conn) => conn.get_database_backend(),
            Self::Native(txn) => txn.get_database_backend(),
        }
    }

    async fn execute_raw(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        match self {
            Self::Adapter(conn) => conn.execute_raw(stmt).await,
            Self::Native(txn) => txn.execute_raw(stmt).await,
        }
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        match self {
            Self::Adapter(conn) => conn.execute_unprepared(sql).await,
            Self::Native(txn) => txn.execute_unprepared(sql).await,
        }
    }

    async fn query_one_raw(
        &self,
        stmt: Statement,
    ) -> std::result::Result<Option<QueryResult>, DbErr> {
        match self {
            Self::Adapter(conn) => conn.query_one_raw(stmt).await,
            Self::Native(txn) => txn.query_one_raw(stmt).await,
        }
    }

    async fn query_all_raw(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        match self {
            Self::Adapter(conn) => conn.query_all_raw(stmt).await,
            Self::Native(txn) => txn.query_all_raw(stmt).await,
        }
    }

    fn support_returning(&self) -> bool {
        match self {
            Self::Adapter(conn) => conn.support_returning(),
            Self::Native(txn) => txn.support_returning(),
        }
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

    use super::StoreTransaction;

    /// Both variants forward every statement to the connection they wrap.
    #[tokio::test]
    async fn both_variants_forward_statements() {
        let (adapter_db, adapter_log) =
            crate::test_proxy::scripted(DbBackend::Postgres, None).await;
        let (native_db, native_log) = crate::test_proxy::scripted(DbBackend::Sqlite, None).await;
        let native_txn = native_db.begin().await.expect("begin");
        for (txn, name, backend) in [
            (
                StoreTransaction::Adapter(adapter_db),
                "StoreTransaction::Adapter",
                DbBackend::Postgres,
            ),
            (
                StoreTransaction::Native(native_txn),
                "StoreTransaction::Native",
                DbBackend::Sqlite,
            ),
        ] {
            assert_eq!(format!("{txn:?}"), name);
            assert_eq!(txn.get_database_backend(), backend);
            let _ = txn.support_returning();
            txn.execute_raw(Statement::from_string(backend, "UPDATE a SET b = 1"))
                .await
                .expect("execute");
            txn.execute_unprepared("DELETE FROM a")
                .await
                .expect("unprepared");
            assert!(txn
                .query_one_raw(Statement::from_string(backend, "SELECT 1"))
                .await
                .expect("one")
                .is_none());
            assert!(txn
                .query_all_raw(Statement::from_string(backend, "SELECT 2"))
                .await
                .expect("all")
                .is_empty());
        }
        for log in [adapter_log, native_log] {
            assert_eq!(
                *log.lock().unwrap(),
                [
                    "UPDATE a SET b = 1",
                    "DELETE FROM a",
                    "SELECT 1",
                    "SELECT 2"
                ]
            );
        }
    }
}
