//! The store end to end over an in-memory bucket.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::pin::Pin;
use std::rc::Rc;

use async_trait::async_trait;
use bookclerk_plugin_abi::observability::{checked_query_rows, QueryCell};
use bookclerk_plugin_sdk::{
    ByteRange, CopyResult, Destination, ListOptions, ListPage, ObjectInfo, ObjectMetadata,
    ObservabilityBatch, ObservabilityEncoding, ObservabilityOutcome, ObservabilityQuery,
    PluginError, PluginErrorCode, PutResult, ReadResult, WriteOptions,
};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::decode::tests::{logs_request, metrics_request, spans_request};
use crate::files::{parse_key, DAY_NS};
use crate::schema::Table;
use crate::settings::StoreSettings;
use crate::store::Store;

/// 2026-12-09T10:00:00Z in milliseconds.
const NOW_MS: u64 = 1_796_810_400_000;
/// The same instant in nanoseconds.
const NOW_NS: u64 = NOW_MS * 1_000_000;

/// Objects shared between a test and the bucket it hands the store.
#[derive(Default)]
struct Objects {
    /// Stored objects by key.
    map: RefCell<BTreeMap<String, Vec<u8>>>,
    /// Whether every put fails.
    fail_puts: Cell<bool>,
    /// Puts that succeed before the rest fail; `None` for no limit.
    puts_left: Cell<Option<usize>>,
    /// Whether every delete fails.
    fail_deletes: Cell<bool>,
    /// Whether a listing yields once before answering, so another task can
    /// run in the middle of a query.
    yield_on_list: Cell<bool>,
    /// Whether a put yields once before writing, so another task can run
    /// while a page-out is in flight.
    yield_on_put: Cell<bool>,
}

/// An in-memory bucket that lists two keys a page.
struct MemoryBucket(Rc<Objects>);

#[async_trait(?Send)]
impl Destination for MemoryBucket {
    async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>, PluginError> {
        Ok(self.0.map.borrow().get(key).map(|bytes| ObjectMetadata {
            key: key.into(),
            size: u64::try_from(bytes.len()).expect("size"),
            ..ObjectMetadata::default()
        }))
    }

    async fn list(&self, options: ListOptions) -> Result<ListPage, PluginError> {
        if self.0.yield_on_list.get() {
            tokio::task::yield_now().await;
        }
        let map = self.0.map.borrow();
        let after = options.cursor.unwrap_or_default();
        let mut objects: Vec<ObjectInfo> = map
            .iter()
            .filter(|(key, _)| key.starts_with(&options.prefix) && key.as_str() > after.as_str())
            .take(2)
            .map(|(key, bytes)| ObjectInfo {
                key: key.clone(),
                size: u64::try_from(bytes.len()).expect("size"),
                ..ObjectInfo::default()
            })
            .collect();
        objects.truncate(2);
        let next_cursor = (objects.len() == 2).then(|| objects[1].key.clone());
        Ok(ListPage {
            objects,
            next_cursor,
            ..ListPage::default()
        })
    }

    async fn get(&self, key: &str, _range: Option<ByteRange>) -> Result<ReadResult, PluginError> {
        let bytes = self
            .0
            .map
            .borrow()
            .get(key)
            .cloned()
            .ok_or_else(|| PluginError::not_found(key))?;
        Ok(ReadResult {
            meta: ObjectMetadata::default(),
            body: Box::pin(std::io::Cursor::new(bytes)),
        })
    }

    async fn put(
        &self,
        key: &str,
        mut body: Pin<Box<dyn AsyncRead + Send>>,
        _options: WriteOptions,
    ) -> Result<PutResult, PluginError> {
        if self.0.yield_on_put.get() {
            tokio::task::yield_now().await;
        }
        if self.0.fail_puts.get() {
            return Err(PluginError::unavailable("bucket down"));
        }
        if let Some(left) = self.0.puts_left.get() {
            if left == 0 {
                return Err(PluginError::unavailable("bucket full"));
            }
            self.0.puts_left.set(Some(left - 1));
        }
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).await.expect("read body");
        self.0.map.borrow_mut().insert(key.into(), bytes);
        Ok(PutResult::default())
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult, PluginError> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, key: &str) -> Result<(), PluginError> {
        if self.0.fail_deletes.get() {
            return Err(PluginError::unavailable("delete refused"));
        }
        self.0.map.borrow_mut().remove(key);
        Ok(())
    }
}

/// A store over a fresh bucket, and the bucket's objects.
fn store() -> (Store, Rc<Objects>) {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    (
        Store::new(Some(bucket), StoreSettings::default(), 0xab),
        objects,
    )
}

/// A protobuf batch with `body`.
fn batch(body: Vec<u8>) -> ObservabilityBatch {
    ObservabilityBatch {
        encoding: ObservabilityEncoding::OtlpProtobuf,
        body,
        ..ObservabilityBatch::default()
    }
}

/// A query of the whole past.
fn query(sql: &str) -> ObservabilityQuery {
    ObservabilityQuery {
        sql: sql.into(),
        start_time_unix_nano: 0,
        end_time_unix_nano: 0,
        max_rows: 100,
    }
}

/// The checked rows of `sql`.
async fn rows(store: &Store, sql: &str) -> Vec<Vec<QueryCell>> {
    let answer = store.query(&query(sql), NOW_MS).await.expect("query");
    checked_query_rows(&answer, 100).expect("accepted").rows
}

/// Keys in the bucket.
fn keys(objects: &Objects) -> Vec<String> {
    objects.map.borrow().keys().cloned().collect()
}

#[tokio::test]
async fn rows_are_queryable_in_memory_and_after_page_out() {
    let (store, objects) = store();
    let outcome = store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 10, "a"), (NOW_NS - 5, "b")])),
            NOW_MS,
        )
        .await;
    assert_eq!(outcome, ObservabilityOutcome::Ok);
    store
        .receive(Table::Spans, &batch(spans_request(NOW_NS - 3, 9)), NOW_MS)
        .await;
    store
        .receive(Table::Metrics, &batch(metrics_request(NOW_NS - 1)), NOW_MS)
        .await;
    let sql = "SELECT body FROM logs ORDER BY time";
    assert_eq!(
        rows(&store, sql).await,
        [[QueryCell::Text("a".into())], [QueryCell::Text("b".into())]]
    );
    assert!(keys(&objects).is_empty());

    // Not due yet; then due after five minutes.
    store.tick(NOW_MS + 1_000).await;
    assert!(keys(&objects).iter().all(|k| !k.starts_with("logs/")));
    store.tick(NOW_MS + 300_000).await;
    let written = keys(&objects);
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(written.iter().all(|k| parse_key(k).is_some()));
    assert_eq!(rows(&store, sql).await.len(), 2);

    // Rows from memory and files together, joined across tables.
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 1, "c")])),
            NOW_MS,
        )
        .await;
    assert_eq!(rows(&store, sql).await.len(), 3);
    let joined = rows(
        &store,
        "SELECT count(*) FROM spans s JOIN metrics m ON s.service = m.service",
    )
    .await;
    assert_eq!(joined, [[QueryCell::Number(4.into())]]);
    assert!(store.health().ok);
}

#[tokio::test]
async fn ranges_skip_rows_and_files_outside_them() {
    let (store, _) = store();
    let old = NOW_NS - 2 * 3_600_000_000_000;
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(old, "old"), (NOW_NS - 1, "new")])),
            NOW_MS,
        )
        .await;
    store.page_out(Table::Logs, NOW_MS).await.expect("page out");
    let mut request = query("SELECT body FROM logs");
    request.start_time_unix_nano = NOW_NS - 1_000;
    let answer = store.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("accepted");
    assert_eq!(checked.rows, [[QueryCell::Text("new".into())]]);
    // The end is exclusive.
    request.end_time_unix_nano = NOW_NS - 1;
    let answer = store.query(&request, NOW_MS).await.expect("query");
    assert_eq!(answer.rows, b"[]");
}

#[tokio::test]
async fn a_failed_page_out_keeps_written_files_and_only_the_unwritten_rows() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - hour, "earlier"), (NOW_NS, "now")])),
            NOW_MS,
        )
        .await;
    // The first hour's file is written, the second's fails, and nothing may
    // be deleted: each row must still be counted once.
    objects.puts_left.set(Some(1));
    objects.fail_deletes.set(true);
    let err = store
        .page_out(Table::Logs, NOW_MS)
        .await
        .expect_err("fails");
    assert!(err.contains("bucket full"), "{err}");
    assert_eq!(keys(&objects).len(), 1);
    let sql = "SELECT body FROM logs ORDER BY time";
    assert_eq!(
        rows(&store, sql).await,
        [
            [QueryCell::Text("earlier".into())],
            [QueryCell::Text("now".into())]
        ]
    );
    let health = store.health();
    assert!(!health.ok);
    assert!(health.detail.contains("bucket full"));
    objects.puts_left.set(None);
    store.page_out(Table::Logs, NOW_MS).await.expect("retry");
    assert_eq!(keys(&objects).len(), 2);
    assert_eq!(rows(&store, sql).await.len(), 2);
    assert!(store.health().ok);
}

#[tokio::test]
async fn a_page_out_during_a_query_does_not_count_rows_twice() {
    let (store, objects) = store();
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 2, "a"), (NOW_NS - 1, "b")])),
            NOW_MS,
        )
        .await;
    // The query snapshots memory, then yields while listing; the page-out
    // runs in that gap and writes the snapshotted rows to a file.
    objects.yield_on_list.set(true);
    let request = query("SELECT count(*) FROM logs");
    let (answer, paged) = tokio::join!(store.query(&request, NOW_MS), async {
        store.page_out(Table::Logs, NOW_MS).await
    });
    paged.expect("page out");
    assert_eq!(keys(&objects).len(), 1);
    let checked = checked_query_rows(&answer.expect("query"), 100).expect("accepted");
    assert_eq!(checked.rows, [[QueryCell::Number(2.into())]]);
    // A later query reads the file.
    assert_eq!(
        rows(&store, "SELECT count(*) FROM logs").await,
        [[QueryCell::Number(2.into())]]
    );
}

#[tokio::test]
async fn a_flush_waits_for_a_page_out_in_flight_and_writes_what_came_after() {
    let (store, objects) = store();
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 3, "a")])),
            NOW_MS,
        )
        .await;
    // The tick's page-out is writing when the stop arrives, and more rows
    // came in meanwhile.
    objects.yield_on_put.set(true);
    let (paged, ()) = tokio::join!(store.page_out(Table::Logs, NOW_MS), async {
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS - 2, "b"), (NOW_NS - 1, "c")])),
                NOW_MS,
            )
            .await;
        store.flush(NOW_MS).await;
    });
    paged.expect("page out");
    assert_eq!(keys(&objects).len(), 2, "both page-outs wrote a file");
    assert_eq!(
        rows(&store, "SELECT count(*) FROM logs").await,
        [[QueryCell::Number(3.into())]]
    );
}

#[tokio::test]
async fn a_full_memory_drops_the_oldest_when_files_cannot_be_written() {
    let objects = Rc::new(Objects::default());
    objects.fail_puts.set(true);
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        memory_mib: 1,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1);
    let big = "x".repeat(64 * 1024);
    for i in 0..40 {
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS + i, &big)])),
                NOW_MS,
            )
            .await;
    }
    let held = rows(&store, "SELECT count(*) FROM logs").await;
    let QueryCell::Number(held) = &held[0][0] else {
        panic!("count");
    };
    let held = held.as_u64().expect("whole");
    assert!(held > 0 && held < 40, "{held}");
    let health = store.health();
    assert!(
        health.detail.contains("records dropped"),
        "{}",
        health.detail
    );
}

#[tokio::test]
async fn retention_deletes_files_past_their_days() {
    let (store, objects) = store();
    let day = u64::try_from(DAY_NS).expect("day");
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 8 * day, "stale")])),
            NOW_MS,
        )
        .await;
    store
        .receive(
            Table::Metrics,
            &batch(metrics_request(NOW_NS - 8 * day)),
            NOW_MS,
        )
        .await;
    store.flush(NOW_MS).await;
    assert_eq!(keys(&objects).len(), 2);
    objects
        .map
        .borrow_mut()
        .insert("logs/notes.txt".into(), b"not ours".to_vec());
    assert_eq!(store.retention(NOW_MS).await.expect("retention"), 1);
    let left = keys(&objects);
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().any(|k| k.starts_with("metrics/")));
    // The tick runs retention at most once an hour.
    store.tick(NOW_MS + 1).await;
}

#[tokio::test]
async fn bad_batches_and_requests_are_refused() {
    let (store, _) = store();
    let json = ObservabilityBatch {
        encoding: ObservabilityEncoding::OtlpJson,
        ..ObservabilityBatch::default()
    };
    assert!(matches!(
        store.receive(Table::Logs, &json, NOW_MS).await,
        ObservabilityOutcome::Failed(_)
    ));
    assert!(matches!(
        store
            .receive(Table::Logs, &batch(vec![0xff; 4]), NOW_MS)
            .await,
        ObservabilityOutcome::Failed(_)
    ));
    let mut cases = vec![query(""), query("SELECT * FROM users")];
    let mut zero = query("SELECT 1");
    zero.max_rows = 0;
    cases.push(zero);
    let mut backwards = query("SELECT 1");
    backwards.start_time_unix_nano = 10;
    backwards.end_time_unix_nano = 5;
    cases.push(backwards);
    cases.push(query(&"x".repeat(20_000)));
    for case in cases {
        let err = store.query(&case, NOW_MS).await.expect_err("refused");
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }
}

#[tokio::test]
async fn without_a_bucket_rows_stay_in_memory_and_health_says_so() {
    let store = Store::new(None, StoreSettings::default(), 1);
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, "kept")])),
            NOW_MS,
        )
        .await;
    assert!(store.page_out(Table::Logs, NOW_MS).await.is_err());
    assert!(store.retention(NOW_MS).await.is_err());
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 1);
    let health = store.health();
    assert!(!health.ok);
    assert!(health.detail.starts_with("no FILES bucket"));
    let objects = Rc::new(Objects::default());
    store.rebind(
        Some(Box::new(MemoryBucket(Rc::clone(&objects)))),
        StoreSettings::default(),
    );
    store.flush(NOW_MS).await;
    assert_eq!(keys(&objects).len(), 1);
}
