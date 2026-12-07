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

/// The bind values of every statement the stand-in received, in order.
pub(crate) type ValueLog = Arc<Mutex<Vec<Vec<Value>>>>;

/// Records statements and answers every query with `row` (when set).
#[derive(Debug)]
struct Scripted {
    /// Statements seen so far.
    log: SqlLog,
    /// Their bind values, statement by statement.
    values: ValueLog,
    /// The one row each query answers, or `None` for no rows.
    row: Option<BTreeMap<String, Value>>,
}

impl Scripted {
    /// Logs one statement's SQL and bind values.
    fn record(&self, statement: Statement) {
        let values = statement.values.map(|values| values.0).unwrap_or_default();
        self.values.lock().unwrap().push(values);
        self.log.lock().unwrap().push(statement.sql);
    }
}

#[async_trait]
impl ProxyDatabaseTrait for Scripted {
    async fn query(&self, statement: Statement) -> Result<Vec<ProxyRow>, DbErr> {
        self.record(statement);
        Ok(self
            .row
            .clone()
            .map(|values| vec![ProxyRow { values }])
            .unwrap_or_default())
    }

    async fn execute(&self, statement: Statement) -> Result<ProxyExecResult, DbErr> {
        self.record(statement);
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
    let (db, log, _values) = scripted_with_values(backend, row).await;
    (db, log)
}

/// [`scripted`], also returning the log of each statement's bind values.
pub(crate) async fn scripted_with_values(
    backend: DbBackend,
    row: Option<&[(&str, Value)]>,
) -> (DatabaseConnection, SqlLog, ValueLog) {
    let log = SqlLog::default();
    let values = ValueLog::default();
    let row = row.map(|cells| {
        cells
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect()
    });
    let proxy = Scripted {
        log: Arc::clone(&log),
        values: Arc::clone(&values),
        row,
    };
    let db = Database::connect_proxy(backend, Arc::new(Box::new(proxy)))
        .await
        .expect("scripted proxy connects");
    (db, log, values)
}
