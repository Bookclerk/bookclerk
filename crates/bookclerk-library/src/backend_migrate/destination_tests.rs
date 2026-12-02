//! Transactional migration through a destination that enforces its advertised write limits.

use std::sync::{Arc, Mutex};

use bookclerk_plugin_abi::{DbCapabilities, LimitExceeded};
use bookclerk_plugin_database_sqlite::sqlite::SqliteProxy;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, Database, DbBackend, DbErr, EntityTrait, Iterable,
    ProxyDatabaseTrait, ProxyExecResult, ProxyRow, QueryOrder, Statement,
};

use super::{migrate_with_access, BackendMigrateOptions, WriterAccess};
use crate::entities::{event_outbox_stats, works};
use crate::test_support::Profile;
use crate::LibraryStore;

/// One submitted `works` insert, including attempts the adapter refused.
#[derive(Clone, Debug)]
struct Attempt {
    /// Bind values in the submitted INSERT.
    binds: usize,
    /// Bytes of SQL plus the JSON bind array.
    payload_bytes: usize,
}

/// Enforces request limits on the real SQLite proxy while allowing its actual
/// transactions to commit or roll back. The ordinary external profile fixture
/// intentionally refuses interactive transactions before the copy can start.
#[derive(Debug)]
struct WriteLimits {
    /// Transaction-capable engine executing accepted statements.
    sqlite: SqliteProxy,
    /// Retain the SQLite file and its journal directory while the proxy is open.
    _directory: tempfile::TempDir,
    /// Request limits advertised to the migration planner.
    caps: DbCapabilities,
    /// Submitted work-row insertions, in execution order.
    inserts: Arc<Mutex<Vec<Attempt>>>,
}

impl WriteLimits {
    /// Count SQL and the encoded JSON bind array as the adapter does.
    fn admit(&self, statement: &Statement) -> Result<(), DbErr> {
        let values = statement
            .values
            .as_ref()
            .map(|values| values.0.as_slice())
            .unwrap_or_default();
        let binds = values.len();
        let json_bytes = 2
            + binds.saturating_sub(1)
            + values
                .iter()
                .map(bookclerk_db_exec::sea_value_json_len)
                .sum::<usize>();
        let payload_bytes = statement.sql.len() + json_bytes;
        if statement.sql.starts_with("INSERT INTO \"works\"") {
            self.inserts.lock().unwrap().push(Attempt {
                binds,
                payload_bytes,
            });
        }
        for (name, cap, used) in [
            ("maxBinds", self.caps.max_binds, binds),
            (
                "maxPayloadBytes",
                self.caps.max_payload_bytes,
                payload_bytes,
            ),
        ] {
            if used > usize::try_from(cap).unwrap() {
                return Err(DbErr::Custom(
                    LimitExceeded::new(name, u64::from(cap), u64::try_from(used).unwrap())
                        .to_message(),
                ));
            }
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl ProxyDatabaseTrait for WriteLimits {
    async fn query(&self, statement: Statement) -> Result<Vec<ProxyRow>, DbErr> {
        self.admit(&statement)?;
        self.sqlite.query(statement).await
    }
    async fn execute(&self, statement: Statement) -> Result<ProxyExecResult, DbErr> {
        self.admit(&statement)?;
        self.sqlite.execute(statement).await
    }
    async fn begin(&self) {
        self.sqlite.begin().await;
    }
    async fn commit(&self) {
        self.sqlite.commit().await;
    }
    async fn rollback(&self) {
        self.sqlite.rollback().await;
    }
    fn start_rollback(&self) {
        self.sqlite.start_rollback();
    }
    async fn ping(&self) -> Result<(), DbErr> {
        self.sqlite.ping().await
    }
}

/// Apply schema before adding the request limits, just as an external adapter
/// opens its own database before the host starts writing through it.
async fn destination(
    profile: Profile,
    backend: DbBackend,
) -> (LibraryStore, Arc<Mutex<Vec<Attempt>>>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let db = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    crate::apply_host_schema(&db).await.unwrap();
    drop(db);
    let inserts = Arc::new(Mutex::new(Vec::new()));
    let caps = profile.capabilities();
    let sqlite = SqliteProxy::new(rusqlite::Connection::open(&path).unwrap()).unwrap();
    let proxy = WriteLimits {
        sqlite,
        _directory: dir,
        caps: caps.clone(),
        inserts: Arc::clone(&inserts),
    };
    let db = Database::connect_proxy(backend, Arc::new(Box::new(proxy)))
        .await
        .unwrap();
    (
        LibraryStore::from_connection(db).with_db_capabilities(caps),
        inserts,
    )
}

/// Seed plain works, ordered by ID. Divide each payload between title and
/// description so the source can return each cell, even when that row's
/// combined values exceed the destination's statement payload limit.
async fn source(payload_sizes: &[usize]) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .unwrap();
    crate::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    for (i, &size) in payload_sizes.iter().enumerate() {
        let id = format!("w{i:04}");
        let sql = "INSERT INTO works \
            (id, kind, title, match_key, description, created_at, updated_at) \
            VALUES (?, 'book', ?, ?, ?, '2026-01-01', '2026-01-01')";
        let values = [
            id.clone().into(),
            "t".repeat(size / 2).into(),
            id.into(),
            "x".repeat(size - size / 2).into(),
        ];
        bookclerk_db_exec::execute_canonical(store.db(), sql, values)
            .await
            .unwrap();
    }
    store
}

/// Each database profile's bind budget selects the initial batch. Two rows
/// individually fit the payload budget but cannot be sent together.
#[tokio::test]
async fn destination_copy_enforces_bind_and_payload_limits_and_retries() {
    let width = works::Column::iter().count();
    for profile in Profile::ALL {
        let caps = profile.capabilities();
        let payload = usize::try_from(caps.max_payload_bytes).unwrap();
        let max_binds = usize::try_from(caps.max_binds).unwrap();
        let mut descriptions = [17; 12];
        descriptions[..2].fill(payload * 3 / 5);
        let source = source(&descriptions).await;
        let (dest, inserts) = destination(profile, DbBackend::Sqlite).await;
        let opts = BackendMigrateOptions {
            dry_run: false,
            force: false,
        };
        let tally = migrate_with_access(&source, &dest, &opts, WriterAccess::IsolatedFixture)
            .await
            .unwrap();
        assert_eq!(tally.tables["works"], descriptions.len(), "{profile:?}");
        let rows = works::Entity::find().order_by_asc(works::Column::Id);
        assert_eq!(
            rows.clone().all(source.db()).await.unwrap(),
            rows.all(dest.db()).await.unwrap(),
            "{profile:?}"
        );
        let log = inserts.lock().unwrap();
        assert_eq!(
            log[0].binds,
            width * descriptions.len().min(max_binds / width),
            "{profile:?}: {log:?}"
        );
        assert!(
            log.iter().all(|a| a.binds <= max_binds),
            "{profile:?}: {log:?}"
        );
        assert!(log[0].payload_bytes > payload, "{profile:?}: {log:?}");
        assert!(log[1].binds < log[0].binds, "{profile:?}: {log:?}");
        assert_eq!(
            log.iter()
                .filter(|a| a.payload_bytes <= payload)
                .map(|a| a.binds)
                .sum::<usize>(),
            width * descriptions.len()
        );
    }
}

/// A singleton the adapter cannot accept aborts the whole row transaction,
/// including removal of a destination-only counter and an accepted work insert.
#[tokio::test]
async fn destination_copy_rolls_back_when_a_single_row_exceeds_the_payload_limit() {
    let width = works::Column::iter().count();
    for profile in Profile::ALL {
        let cap = usize::try_from(profile.capabilities().max_payload_bytes).unwrap();
        let source = source(&[7, cap + 1]).await;
        let (dest, inserts) = destination(profile, DbBackend::Sqlite).await;
        // Both schemas create this singleton. Only the destination should
        // have it when the copy starts, with a recognizable nondefault value.
        event_outbox_stats::Entity::delete_by_id(1)
            .exec(source.db())
            .await
            .unwrap();
        let original_stats = event_outbox_stats::ActiveModel {
            id: Set(1),
            retries_total: Set(17),
            ..Default::default()
        }
        .update(dest.db())
        .await
        .unwrap();
        let opts = BackendMigrateOptions {
            dry_run: false,
            force: false,
        };
        let err = migrate_with_access(&source, &dest, &opts, WriterAccess::IsolatedFixture)
            .await
            .unwrap_err();
        assert_eq!(
            err.limit().as_ref().map(|limit| limit.limit.as_str()),
            Some("maxPayloadBytes"),
            "{profile:?}: {err}"
        );
        assert!(
            works::Entity::find()
                .all(dest.db())
                .await
                .unwrap()
                .is_empty(),
            "{profile:?}"
        );
        let stats = event_outbox_stats::Entity::find_by_id(1)
            .one(dest.db())
            .await
            .unwrap();
        assert_eq!(
            stats,
            Some(original_stats),
            "{profile:?}: destination stats"
        );
        let log = inserts.lock().unwrap();
        assert_eq!(
            log.iter()
                .map(|a| (a.binds, a.payload_bytes <= cap))
                .collect::<Vec<_>>(),
            [(2 * width, false), (width, true), (width, false)],
            "{profile:?}"
        );
    }
}
