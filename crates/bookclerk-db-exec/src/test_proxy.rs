//! A scripted engine stand-in for unit tests: a SeaORM proxy that records
//! every statement it receives and answers each query with the rows it was
//! given.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sea_orm::{
    Database, DatabaseConnection, DbBackend, DbErr, ProxyDatabaseTrait, ProxyExecResult, ProxyRow,
    Statement, Value,
};

/// The SQL text of every statement the stand-in received, in order.
pub(crate) type SqlLog = Arc<Mutex<Vec<String>>>;

/// Records statements and answers every query with `row` (when set).
#[derive(Debug)]
struct Scripted {
    /// Statements seen so far.
    log: SqlLog,
    /// The one row each query answers, or `None` for no rows.
    row: Option<BTreeMap<String, Value>>,
}

#[async_trait]
impl ProxyDatabaseTrait for Scripted {
    async fn query(&self, statement: Statement) -> Result<Vec<ProxyRow>, DbErr> {
        self.log.lock().unwrap().push(statement.sql);
        Ok(self
            .row
            .clone()
            .map(|values| vec![ProxyRow { values }])
            .unwrap_or_default())
    }

    async fn execute(&self, statement: Statement) -> Result<ProxyExecResult, DbErr> {
        self.log.lock().unwrap().push(statement.sql);
        Ok(ProxyExecResult::default())
    }

    async fn ping(&self) -> Result<(), DbErr> {
        Ok(())
    }
}

/// A `backend` connection whose every query answers `row` (`None` = no
/// rows), with the log of the statements it receives.
pub(crate) async fn scripted(
    backend: DbBackend,
    row: Option<&[(&str, Value)]>,
) -> (DatabaseConnection, SqlLog) {
    let log = SqlLog::default();
    let row = row.map(|cells| {
        cells
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect()
    });
    let proxy = Scripted {
        log: Arc::clone(&log),
        row,
    };
    let db = Database::connect_proxy(backend, Arc::new(Box::new(proxy)))
        .await
        .expect("scripted proxy connects");
    (db, log)
}
