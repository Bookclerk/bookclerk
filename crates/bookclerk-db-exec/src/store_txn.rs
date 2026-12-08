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
