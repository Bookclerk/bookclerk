//! The store end to end over an in-memory bucket.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::pin::Pin;
use std::rc::Rc;

use async_trait::async_trait;
use bookclerk_plugin_abi::observability::{checked_query_rows, QueryCell};
use bookclerk_plugin_sdk::{
    ByteRange, CopyResult, Destination, ListOptions, ListPage, ObjectInfo, ObjectMetadata,
    ObservabilityBatch, ObservabilityDestination, ObservabilityEncoding, ObservabilityHotReply,
    ObservabilityHotRequest, ObservabilityOutcome, ObservabilityQuery, PluginError,
    PluginErrorCode, PutResult, ReadResult, WriteOptions,
};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::decode::tests::{logs_request, metrics_request, spans_request};
use crate::files::{parse_key, Level, DAY_NS};
use crate::schema::Table;
use crate::settings::StoreSettings;
use crate::store::{inputs_outlive_cover, Store, StoreEntrypoint};

/// 2026-12-09T10:00:00Z in milliseconds.
const NOW_MS: u64 = 1_796_810_400_000;
/// The same instant in nanoseconds.
const NOW_NS: u64 = NOW_MS * 1_000_000;
/// [`maintenance::COVERED_GRACE_NS`] in milliseconds.
const GRACE_MS: u64 = 600_000;
/// Past the grace by more than a pass can take: each pass adds its own
/// elapsed time to the clock it is given, so a pass exactly `GRACE_MS`
/// after another may still fall short of the grace.
const PAST_GRACE_MS: u64 = GRACE_MS + 60_000;

/// What [`Objects::after_change`] runs: it is handed the objects, the key
/// that changed, and whether it was put rather than deleted.
type Hook = Box<dyn FnMut(&mut BTreeMap<String, Vec<u8>>, &str, bool)>;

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
    /// Whether every put keeps the object but reports one byte fewer than
    /// it was sent.
    short_puts: Cell<bool>,
    /// Whether a listing yields once before answering, so another task can
    /// run in the middle of a query.
    yield_on_list: Cell<bool>,
    /// Whether a put yields once before writing, so another task can run
    /// while a page-out is in flight.
    yield_on_put: Cell<bool>,
    /// A key listings leave out until the next put, as a listing paged
    /// through while files land can miss one.
    hidden_until_put: RefCell<Option<String>>,
    /// Every listing fails once this many more puts have landed, as a
    /// bucket that goes down in the middle of a merge; 0 for never.
    lists_fail_after_puts: Cell<usize>,
    /// The one key whose delete fails, when set.
    keep: RefCell<Option<String>>,
    /// Runs after each put and delete, as another store's work that lands
    /// in between.
    after_change: RefCell<Option<Hook>>,
    /// Whether the last of `lists_fail_after_puts` has landed.
    lists_fail: Cell<bool>,
}

impl Objects {
    /// Runs the hook after `key` was put or deleted.
    fn changed(&self, key: &str, put: bool) {
        if let Some(hook) = self.after_change.borrow_mut().as_mut() {
            hook(&mut self.map.borrow_mut(), key, put);
        }
    }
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
        if self.0.lists_fail.get() {
            return Err(PluginError::unavailable("bucket down"));
        }
        let map = self.0.map.borrow();
        let after = options.cursor.unwrap_or_default();
        let mut objects: Vec<ObjectInfo> = map
            .iter()
            .filter(|(key, _)| key.starts_with(&options.prefix) && key.as_str() > after.as_str())
            .filter(|(key, _)| self.0.hidden_until_put.borrow().as_ref() != Some(*key))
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
        self.0.hidden_until_put.borrow_mut().take();
        if let Some(left) = self.0.puts_left.get() {
            if left == 0 {
                return Err(PluginError::unavailable("bucket full"));
            }
            self.0.puts_left.set(Some(left - 1));
        }
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).await.expect("read body");
        if self.0.short_puts.get() {
            // The write stops one byte short, and what arrived stays.
            bytes.pop();
        }
        let written = u64::try_from(bytes.len()).expect("size");
        self.0.map.borrow_mut().insert(key.into(), bytes);
        self.0.changed(key, true);
        let puts = &self.0.lists_fail_after_puts;
        if puts.get() == 1 {
            self.0.lists_fail.set(true);
        }
        puts.set(puts.get().saturating_sub(1));
        Ok(PutResult {
            key: key.into(),
            bytes_written: written,
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult, PluginError> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, key: &str) -> Result<(), PluginError> {
        if self.0.fail_deletes.get() || self.0.keep.borrow().as_deref() == Some(key) {
            return Err(PluginError::unavailable("delete refused"));
        }
        self.0.map.borrow_mut().remove(key);
        self.0.changed(key, false);
        Ok(())
    }
}

/// A store over a fresh bucket, and the bucket's objects.
fn store() -> (Store, Rc<Objects>) {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    (
        Store::new(Some(bucket), StoreSettings::default(), 0xab, None),
        objects,
    )
}

/// The stored size of `key`.
fn size_of(objects: &Objects, key: &str) -> u64 {
    u64::try_from(objects.map.borrow()[key].len()).expect("size")
}

/// Overwrites `key` with as many bytes of garbage, so its length still
/// matches its key.
fn spoil(objects: &Objects, key: &str) {
    let mut map = objects.map.borrow_mut();
    let bytes = map.get_mut(key).expect("spoiled key");
    bytes.fill(b'x');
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
        ..ObservabilityQuery::default()
    }
}

/// The checked rows of `sql`.
async fn rows(store: &Store, sql: &str) -> Vec<Vec<QueryCell>> {
    let answer = store.query(&query(sql), NOW_MS).await.expect("query");
    checked_query_rows(&answer, 100).expect("accepted").rows
}

/// Whether `key` is a published merged file of `level`.
fn is_merged(key: &str, level: Level) -> bool {
    parse_key(key).is_some_and(|name| name.level == level && !name.pending)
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
    let store = Store::new(Some(bucket), settings, 1, None);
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
    let report = store.maintain(NOW_MS).await.expect("maintain");
    assert_eq!((report.deleted, report.merged), (1, 1), "{report:?}");
    let left = keys(&objects);
    // The stray key, the metrics file and its hourly rollup.
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(left.iter().any(|k| is_merged(k, Level::Hourly)));
    assert_eq!(rows(&store, "SELECT name FROM metrics").await.len(), 4);
    // The next pass notes the file the rollup covers, and one past the
    // grace deletes it.
    let report = store.maintain(NOW_MS + 2).await.expect("maintain");
    assert_eq!((report.deleted, report.merged), (0, 0), "{report:?}");
    assert_eq!(
        i64::try_from(GRACE_MS * 1_000_000).expect("ns"),
        crate::maintenance::COVERED_GRACE_NS
    );
    let later = NOW_MS + 2 + PAST_GRACE_MS;
    let report = store.maintain(later).await.expect("maintain");
    assert_eq!((report.deleted, report.merged), (1, 0), "{report:?}");
    assert_eq!(keys(&objects).len(), 2);
    // The tick runs a pass, then none until an hour has passed.
    store.tick(later + 1).await;
    store.tick(later + 2).await;
    assert_eq!(keys(&objects).len(), 2);
}

#[tokio::test]
async fn merged_files_answer_the_same_rows_and_replace_theirs_a_pass_later() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    for (at, body) in [(NOW_NS - 2 * hour, "a"), (NOW_NS - 2 * hour + 5, "b")] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, body)])), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
    assert_eq!(keys(&objects).len(), 2);
    let sql = "SELECT body FROM logs ORDER BY body";
    let before = rows(&store, sql).await;
    let report = store.maintain(NOW_MS).await.expect("maintain");
    assert_eq!((report.deleted, report.merged), (0, 1));
    assert_eq!(keys(&objects).len(), 3);
    assert_eq!(
        rows(&store, sql).await,
        before,
        "the merged file covers its inputs"
    );
    // A pass notes the covered files; one past the grace deletes them.
    let report = store.maintain(NOW_MS + 1).await.expect("maintain");
    assert_eq!((report.deleted, report.merged), (0, 0));
    let report = store
        .maintain(NOW_MS + 1 + PAST_GRACE_MS)
        .await
        .expect("maintain");
    assert_eq!((report.deleted, report.merged), (2, 0));
    let left = keys(&objects);
    assert_eq!(left.len(), 1);
    assert!(is_merged(&left[0], Level::Compacted), "{left:?}");
    assert_eq!(rows(&store, sql).await, before);
}

#[tokio::test]
async fn a_merge_that_missed_a_file_is_taken_back() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    for (at, body) in [
        (NOW_NS - 2 * hour, "a"),
        (NOW_NS - 2 * hour + 5, "b"),
        (NOW_NS - 2 * hour + 9, "c"),
    ] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, body)])), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
    let sql = "SELECT body FROM logs ORDER BY body";
    let before = rows(&store, sql).await;
    let raw = keys(&objects);
    assert_eq!(raw.len(), 3);
    // The pass's listing misses the first file; the merge of the other two
    // would cover it without its row, so it is taken back.
    *objects.hidden_until_put.borrow_mut() = Some(raw[0].clone());
    let report = store.maintain(NOW_MS).await.expect("maintain");
    assert_eq!((report.merged, report.skipped), (0, 1), "{report:?}");
    assert_eq!(keys(&objects), raw);
    assert_eq!(rows(&store, sql).await, before);
    // A pass that sees all three merges them.
    let report = store.maintain(NOW_MS + 1).await.expect("maintain");
    assert_eq!(report.merged, 1, "{report:?}");
    assert_eq!(keys(&objects).len(), 4);
    assert_eq!(rows(&store, sql).await, before);
}

#[tokio::test]
async fn a_merge_that_could_not_be_checked_covers_nothing() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    for (at, body) in [(NOW_NS - 2 * hour, "a"), (NOW_NS - 2 * hour + 5, "b")] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, body)])), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
    let sql = "SELECT body FROM logs ORDER BY body";
    let before = rows(&store, sql).await;
    let raw = keys(&objects);
    // The bucket goes down once the merge is written under its pending
    // key, so the hour cannot be listed again: the merge stays pending.
    objects.lists_fail_after_puts.set(1);
    assert!(store.maintain(NOW_MS).await.is_err());
    let left = keys(&objects);
    assert_eq!(left.len(), 3, "{left:?}");
    let pending: Vec<&String> = left.iter().filter(|key| !raw.contains(key)).collect();
    let name = parse_key(pending[0]).expect("pending key");
    assert!(name.pending && !name.is_complete(name.bytes), "{name:?}");
    objects.lists_fail.set(false);
    // Every file is still read, and the pending one is not.
    assert_eq!(rows(&store, sql).await, before);
    // A pass after the grace deletes the pending file. Writes fail in both
    // passes, so no merge they try can stand in for the grace.
    objects.fail_puts.set(true);
    let _ = store.maintain(NOW_MS + 1).await;
    assert!(keys(&objects).contains(pending[0]), "the grace has to pass");
    let _ = store.maintain(NOW_MS + PAST_GRACE_MS + 2).await;
    assert_eq!(keys(&objects), raw);
    assert_eq!(rows(&store, sql).await, before);
    // With writes back, the hour merges.
    objects.fail_puts.set(false);
    store
        .maintain(NOW_MS + PAST_GRACE_MS + 3)
        .await
        .expect("maintain");
    assert!(keys(&objects)
        .iter()
        .any(|key| parse_key(key)
            .is_some_and(|name| name.level == Level::Compacted && !name.pending)));
    assert_eq!(rows(&store, sql).await, before);
}

#[tokio::test]
async fn the_cache_answers_without_the_bucket() {
    let tmp = crate::test_dir::TempDir::new();
    let dir = tmp.path().join("cache");
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let store = Store::new(
        Some(bucket),
        StoreSettings::default(),
        0xab,
        Some(dir.clone()),
    );
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, "cached")])),
            NOW_MS,
        )
        .await;
    store.flush(NOW_MS).await;
    let key = keys(&objects).pop().expect("key");
    // Spoil the bucket's copy: the query reads the cached one.
    spoil(&objects, &key);
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 1);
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
    let mut cases = vec![query(""), query(r#"SELECT * FROM "Users""#)];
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
    let store = Store::new(None, StoreSettings::default(), 1, None);
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, "kept")])),
            NOW_MS,
        )
        .await;
    assert!(store.page_out(Table::Logs, NOW_MS).await.is_err());
    assert!(store.maintain(NOW_MS).await.is_err());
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

#[tokio::test]
async fn memory_only_keeps_the_newest_rows_writes_nothing_and_is_healthy() {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        memory_mib: 1,
        page_out_seconds: 10,
        memory_only: true,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1, None);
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
    store.tick(NOW_MS + 3_600_000).await;
    store.flush(NOW_MS + 3_600_000).await;
    assert!(keys(&objects).is_empty(), "memory only writes nothing");
    let held = rows(&store, "SELECT count(*) FROM logs").await;
    let QueryCell::Number(held) = &held[0][0] else {
        panic!("count");
    };
    let held = held.as_u64().expect("whole");
    assert!(held > 0 && held < 40, "{held}");
    let health = store.health();
    assert!(health.ok, "{}", health.detail);
    assert!(
        health.detail.starts_with("memory only"),
        "{}",
        health.detail
    );
    assert!(
        health.detail.contains("oldest records dropped"),
        "{}",
        health.detail
    );
    // Without a bucket too.
    let bare = Store::new(None, settings, 1, None);
    assert!(bare.health().ok);
}

#[tokio::test]
async fn a_query_past_its_memory_setting_is_refused() {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1, None);
    let big = "x".repeat(512 * 1024);
    for i in 0..24 {
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS + i, &big)])),
                NOW_MS,
            )
            .await;
        store.page_out(Table::Logs, NOW_MS).await.expect("written");
    }
    let err = store
        .query(&query("SELECT count(*) FROM logs"), NOW_MS)
        .await
        .expect_err("past 8 MiB of rows");
    assert!(err.message.contains("more than 8 MiB"), "{}", err.message);
}

/// A `hotRows` request for every table, of `max_bytes`.
fn hot(max_bytes: u32) -> ObservabilityHotRequest {
    ObservabilityHotRequest {
        tables: vec!["logs".into(), "spans".into(), "metrics".into()],
        max_bytes,
        ..ObservabilityHotRequest::default()
    }
}

#[tokio::test]
async fn another_stores_memory_joins_a_query_or_pages_out() {
    let objects = Rc::new(Objects::default());
    let bucket = |objects: &Rc<Objects>| -> Box<dyn Destination> {
        Box::new(MemoryBucket(Rc::clone(objects)))
    };
    let here = Store::new(Some(bucket(&objects)), StoreSettings::default(), 1, None);
    let there = Store::new(Some(bucket(&objects)), StoreSettings::default(), 2, None);
    here.receive(
        Table::Logs,
        &batch(logs_request(&[(NOW_NS, "here")])),
        NOW_MS,
    )
    .await;
    there
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS + 1, "there")])),
            NOW_MS,
        )
        .await;
    let sql = "SELECT body FROM logs ORDER BY body";
    assert_eq!(
        rows(&here, sql).await.len(),
        1,
        "the other store's rows are in its memory"
    );

    let ObservabilityHotReply::Rows(handed) =
        there.hot_rows(&hot(40_960), NOW_MS).await.expect("rows")
    else {
        panic!("rows expected");
    };
    assert_eq!(handed.tables.len(), 1, "only tables holding rows");
    let mut request = query(sql);
    request.extra_rows = handed.tables;
    request.skip_keys = handed.skip_keys;
    let answer = here.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("checked");
    assert_eq!(checked.rows.len(), 2);

    // The other store writes the same rows out before this one reads the
    // bucket: the answer's mark skips that file, so nothing counts twice.
    there.flush(NOW_MS).await;
    assert_eq!(keys(&objects).len(), 1);
    let answer = here.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("checked");
    assert_eq!(checked.rows.len(), 2, "the paged-out copy is skipped");
    assert_eq!(rows(&here, sql).await.len(), 2, "and read without the mark");

    // Too little room: the other store pages out, and its file answers.
    there
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS + 2, "there again")])),
            NOW_MS,
        )
        .await;
    let ObservabilityHotReply::PagedOutFiles(files) =
        there.hot_rows(&hot(60), NOW_MS).await.expect("paged")
    else {
        panic!("named files expected");
    };
    assert_eq!(files.keys, ["after:0000000000000002-1"]);
    // No room even to name them.
    assert_eq!(
        there.hot_rows(&hot(10), NOW_MS).await.expect("paged"),
        ObservabilityHotReply::PagedOut
    );
    assert_eq!(keys(&objects).len(), 2);
    assert_eq!(rows(&here, sql).await.len(), 3);

    let mut bad = hot(10);
    bad.tables = vec!["users".into()];
    assert_eq!(
        there.hot_rows(&bad, NOW_MS).await.expect_err("table").code,
        PluginErrorCode::InvalidParams
    );
    let mut backwards = hot(10);
    backwards.start_time_unix_nano = 5;
    backwards.end_time_unix_nano = 1;
    assert!(there.hot_rows(&backwards, NOW_MS).await.is_err());
    let mut junk = query(sql);
    junk.extra_rows = vec![bookclerk_plugin_sdk::ObservabilityHotTable {
        table: "logs".into(),
        parquet: b"PAR1nopePAR1".to_vec(),
    }];
    let refused = here.query(&junk, NOW_MS).await.expect_err("junk");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    assert!(
        refused
            .message
            .starts_with(bookclerk_plugin_sdk::EXTRA_ROWS_REFUSED),
        "{}",
        refused.message
    );
    junk.extra_rows[0].table = "users".into();
    assert!(here.query(&junk, NOW_MS).await.is_err());
    let mut many = query(sql);
    many.skip_keys = vec!["k".into(); 513];
    assert!(here.query(&many, NOW_MS).await.is_err());
    let mut named = query(sql);
    named.paged_out_keys = vec!["k".into(); 513];
    assert!(here.query(&named, NOW_MS).await.is_err());

    // A store without a bucket cannot page out.
    let lost = Store::new(None, StoreSettings::default(), 3, None);
    lost.receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "x")])), NOW_MS)
        .await;
    assert_eq!(
        lost.hot_rows(&hot(10), NOW_MS)
            .await
            .expect_err("no bucket")
            .code,
        PluginErrorCode::Unavailable
    );
}

#[tokio::test]
async fn a_merge_after_an_answer_does_not_count_its_rows_twice() {
    let objects = Rc::new(Objects::default());
    let bucket = |objects: &Rc<Objects>| -> Box<dyn Destination> {
        Box::new(MemoryBucket(Rc::clone(objects)))
    };
    let here = Store::new(Some(bucket(&objects)), StoreSettings::default(), 1, None);
    let there = Store::new(Some(bucket(&objects)), StoreSettings::default(), 2, None);
    // One row already written, one only in memory when the answer goes out.
    there
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS + 1, "written")])),
            NOW_MS,
        )
        .await;
    there.flush(NOW_MS).await;
    there
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS + 2, "in memory")])),
            NOW_MS,
        )
        .await;
    let ObservabilityHotReply::Rows(handed) =
        there.hot_rows(&hot(40_960), NOW_MS).await.expect("rows")
    else {
        panic!("rows expected");
    };
    // Then the replica writes that row and merges the hour before this
    // store reads the bucket.
    there.flush(NOW_MS).await;
    let report = there
        .maintain(NOW_MS + 2 * 3_600_000)
        .await
        .expect("maintain");
    assert_eq!(report.merged, 1);
    assert_eq!(keys(&objects).len(), 3, "two raw files and their merge");

    let mut request = query("SELECT body FROM logs ORDER BY body");
    request.extra_rows = handed.tables;
    request.skip_keys = handed.skip_keys;
    let answer = here.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("checked");
    let both = [
        [QueryCell::Text("in memory".into())],
        [QueryCell::Text("written".into())],
    ];
    assert_eq!(checked.rows, both);
    assert_eq!(
        rows(&here, "SELECT body FROM logs ORDER BY body").await,
        both,
        "without the answer the merged file alone answers"
    );
}

#[tokio::test]
async fn a_short_write_is_a_failed_write() {
    let (store, objects) = store();
    objects.short_puts.set(true);
    store
        .receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "x")])), NOW_MS)
        .await;
    let err = store
        .page_out(Table::Logs, NOW_MS)
        .await
        .expect_err("short");
    assert!(err.contains("took"), "{err}");
    assert!(keys(&objects).is_empty(), "the short file is deleted");
    assert!(!store.health().ok);
    objects.short_puts.set(false);
    store.flush(NOW_MS).await;
    assert_eq!(keys(&objects).len(), 1);
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 1);
    assert!(store.health().ok);
}

#[tokio::test]
async fn a_short_merge_that_cannot_be_deleted_is_never_read() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    for (at, body) in [(NOW_NS - 2 * hour, "a"), (NOW_NS - 2 * hour + 5, "b")] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, body)])), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
    let sql = "SELECT body FROM logs ORDER BY body";
    let before = rows(&store, sql).await;
    // The merge's file (written under its pending key first) comes back
    // short and stays in the bucket.
    objects.short_puts.set(true);
    objects.fail_deletes.set(true);
    assert!(store.maintain(NOW_MS).await.is_err());
    let short = keys(&objects)
        .into_iter()
        .find(|k| parse_key(k).is_some_and(|name| name.pending))
        .expect("the short merge stays");
    assert_eq!(
        rows(&store, sql).await,
        before,
        "the short file is not read"
    );
    // Its length is in its key, so another store, or this one after a
    // restart, leaves it out too, and deletes nothing it would cover.
    let other = Store::new(
        Some(Box::new(MemoryBucket(Rc::clone(&objects)))),
        StoreSettings::default(),
        0xcd,
        None,
    );
    assert_eq!(rows(&other, sql).await, before, "another store");
    let _ = other.maintain(NOW_MS + 1).await;
    // Its own attempt at the merge comes back short too, at another key.
    assert_eq!(keys(&objects).len(), 4);
    // Its inputs are not taken as covered, so nothing is deleted. Writes
    // fail in this pass, or it would leave another short file: every
    // attempt at a merge writes a key of its own.
    objects.fail_puts.set(true);
    let _ = store.maintain(NOW_MS + 1).await;
    assert_eq!(keys(&objects).len(), 4);
    assert_eq!(rows(&store, sql).await, before);
    // Once deletes work again, a pass past the grace deletes it. Writes
    // still fail, so nothing but the grace removes the file.
    objects.fail_deletes.set(false);
    let _ = store.maintain(NOW_MS + 1 + PAST_GRACE_MS).await;
    objects.fail_puts.set(false);
    let left = keys(&objects);
    assert!(!left.contains(&short), "{left:?}");
    assert_eq!(left.len(), 2, "the raw files stay: {left:?}");
    assert_eq!(rows(&store, sql).await, before);
    // With whole writes, the merge lands under a key of its own.
    objects.short_puts.set(false);
    store
        .maintain(NOW_MS + 2 + PAST_GRACE_MS)
        .await
        .expect("maintain");
    let left = keys(&objects);
    let unchecked = short.replace("p.parquet", ".parquet");
    assert!(!left.contains(&unchecked), "{left:?}");
    assert!(
        left.iter().any(|k| is_merged(k, Level::Compacted)),
        "{left:?}"
    );
    assert!(
        left.iter()
            .all(|k| parse_key(k).expect("key").is_complete(size_of(&objects, k))),
        "{left:?}"
    );
    assert_eq!(rows(&store, sql).await, before);
}

#[tokio::test]
async fn a_cancelled_page_out_hands_its_rows_back() {
    let (store, objects) = store();
    objects.yield_on_put.set(true);
    store
        .receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "x")])), NOW_MS)
        .await;
    // The page-out stops at its first write and is dropped there, as a
    // cancelled call drops it.
    tokio::select! {
        biased;
        _ = store.page_out(Table::Logs, NOW_MS) => panic!("the put yields first"),
        () = std::future::ready(()) => {}
    }
    assert!(keys(&objects).is_empty());
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 1);
    // Not left paging: a flush writes the rows.
    store.flush(NOW_MS).await;
    assert_eq!(keys(&objects).len(), 1);
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 1);
}

#[tokio::test]
async fn an_ask_given_up_on_still_finishes_its_page_out() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (store, objects) = store();
            objects.yield_on_put.set(true);
            let entry = StoreEntrypoint(Rc::new(store));
            let now = crate::store::now_ms();
            entry
                .0
                .receive(
                    Table::Logs,
                    &batch(logs_request(&[(now * 1_000_000, "x")])),
                    now,
                )
                .await;
            // Dropped while the put is under way, as the asker's deadline
            // drops it.
            let asked = entry.hot_rows(hot(10));
            tokio::select! {
                biased;
                _ = asked => panic!("the put yields first"),
                () = tokio::task::yield_now() => {}
            }
            assert!(keys(&objects).is_empty(), "the write is under way");
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            assert_eq!(keys(&objects).len(), 1);
            let ObservabilityHotReply::Rows(left) =
                entry.hot_rows(hot(40_960)).await.expect("rows")
            else {
                panic!("rows expected");
            };
            assert!(left.tables.is_empty(), "no row is both held and written");
        })
        .await;
}

#[tokio::test]
async fn one_tables_failure_leaves_the_others_maintained() {
    let (store, objects) = store();
    let hour = 3_600_000_000_000;
    for at in [NOW_NS - 2 * hour, NOW_NS - 2 * hour + 5] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, "l")])), NOW_MS)
            .await;
        store
            .receive(Table::Spans, &batch(spans_request(at, 1)), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
    // Spoil one log file: its merge fails, the spans still merge.
    let spoiled = keys(&objects)
        .into_iter()
        .find(|k| k.starts_with("logs/"))
        .expect("log file");
    spoil(&objects, &spoiled);
    store.tick(NOW_MS).await;
    assert!(!store.health().ok, "the failure shows");
    let left = keys(&objects);
    assert!(
        left.iter()
            .any(|k| k.starts_with("spans/") && is_merged(k, Level::Compacted)),
        "{left:?}"
    );
    assert!(!left
        .iter()
        .any(|k| k.starts_with("logs/") && is_merged(k, Level::Compacted)));
    // The failure clears once the next pass succeeds.
    let logs: Vec<String> = left
        .into_iter()
        .filter(|k| k.starts_with("logs/"))
        .collect();
    for key in logs {
        objects.map.borrow_mut().remove(&key);
    }
    store.tick(NOW_MS + 3_600_000).await;
    assert!(store.health().ok, "{}", store.health().detail);
}

#[test]
fn a_query_past_its_deadline_says_to_narrow_it() {
    let err = crate::store::past_deadline();
    assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
    assert!(err.message.contains("narrow it"), "{}", err.message);
}

#[tokio::test]
async fn rows_in_memory_count_against_the_query_memory_setting() {
    let settings = StoreSettings {
        memory_mib: 32,
        query_memory_mib: 8,
        memory_only: true,
        ..StoreSettings::default()
    };
    let store = Store::new(None, settings, 1, None);
    let big = "x".repeat(512 * 1024);
    for i in 0..24 {
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS + i, &big)])),
                NOW_MS,
            )
            .await;
    }
    let err = store
        .query(&query("SELECT count(*) FROM logs"), NOW_MS)
        .await
        .expect_err("past 8 MiB of rows held in memory");
    assert!(err.message.contains("more than 8 MiB"), "{}", err.message);
}

#[tokio::test]
async fn a_narrow_query_reads_a_file_larger_than_the_query_memory_setting() {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        memory_mib: 64,
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1, None);
    // About 16 MiB of log bodies in one hour, each body its own text so
    // the file cannot shrink them to one dictionary entry.
    for i in 0..32 {
        let body = format!("{i:04}").repeat(128 * 1024);
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS - 100 + i, &body)])),
                NOW_MS,
            )
            .await;
    }
    store.page_out(Table::Logs, NOW_MS).await.expect("page out");
    assert_eq!(keys(&objects).len(), 1, "one file for the hour");
    let mut request = query("SELECT count(*) FROM logs");
    request.start_time_unix_nano = NOW_NS - 100;
    request.end_time_unix_nano = NOW_NS - 99;
    let answer = store.query(&request, NOW_MS).await.expect("one row fits");
    let checked = checked_query_rows(&answer, 100).expect("accepted");
    assert_eq!(checked.rows, [[QueryCell::Number(1.into())]]);
    // The whole hour still does not fit.
    let err = store
        .query(&query("SELECT count(*) FROM logs"), NOW_MS)
        .await
        .expect_err("past 8 MiB of rows");
    assert!(err.message.contains("more than 8 MiB"), "{}", err.message);
}

#[tokio::test]
async fn a_few_large_rows_among_many_small_ones_get_row_groups_of_their_own() {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        memory_mib: 64,
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1, None);
    // Many small rows first, so the average row is small, then twelve
    // rows of about 1 MiB each: grouped by the average they would share
    // one row group far past 8 MiB.
    let small: Vec<(u64, String)> = (0..4_000)
        .map(|i| (NOW_NS - 10_000 + i, format!("small {i}")))
        .collect();
    let small: Vec<(u64, &str)> = small.iter().map(|(t, b)| (*t, b.as_str())).collect();
    store
        .receive(Table::Logs, &batch(logs_request(&small)), NOW_MS)
        .await;
    for i in 0..12 {
        let body = format!("{i:04}").repeat(256 * 1024);
        store
            .receive(
                Table::Logs,
                &batch(logs_request(&[(NOW_NS - 100 + i, &body)])),
                NOW_MS,
            )
            .await;
    }
    store.page_out(Table::Logs, NOW_MS).await.expect("page out");
    assert_eq!(keys(&objects).len(), 1, "one file for the hour");
    let mut request = query("SELECT length(body) FROM logs");
    request.start_time_unix_nano = NOW_NS - 95;
    request.end_time_unix_nano = NOW_NS - 94;
    let answer = store.query(&request, NOW_MS).await.expect("one row fits");
    let checked = checked_query_rows(&answer, 100).expect("accepted");
    assert_eq!(checked.rows, [[QueryCell::Number((1024 * 1024).into())]]);
}

#[tokio::test]
async fn a_memory_only_store_refuses_to_page_out_rows_that_do_not_fit() {
    let objects = Rc::new(Objects::default());
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
    let settings = StoreSettings {
        memory_only: true,
        ..StoreSettings::default()
    };
    let store = Store::new(Some(bucket), settings, 1, None);
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, "kept in memory")])),
            NOW_MS,
        )
        .await;
    let err = store
        .hot_rows(&hot(10), NOW_MS)
        .await
        .expect_err("too big to answer");
    assert_eq!(err.code, PluginErrorCode::Unavailable);
    assert!(keys(&objects).is_empty(), "memory only writes nothing");
    let held = rows(&store, "SELECT count(*) FROM logs").await;
    assert_eq!(held[0][0], QueryCell::Number(1.into()));
}

/// `kib` KiB of text that barely compresses, different for each `seed`.
fn noise(seed: u64, kib: usize) -> String {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..kib * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(b'!' + u8::try_from(state % 90).expect("printable"))
        })
        .collect()
}

/// A store that keeps at most 1 MiB of logs, over `objects`.
fn capped(objects: &Rc<Objects>, writer: u64) -> Store {
    let settings = StoreSettings {
        logs_max_mib: 1,
        ..StoreSettings::default()
    };
    let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(objects)));
    Store::new(Some(bucket), settings, writer, None)
}

/// Writes one file of `store` per entry of `bodies`, two hours ago.
async fn write_old_hour(store: &Store, bodies: &[&str]) {
    for (at, body) in (NOW_NS - 2 * 3_600_000_000_000..).zip(bodies) {
        store
            .receive(Table::Logs, &batch(logs_request(&[(at, body)])), NOW_MS)
            .await;
        store.flush(NOW_MS).await;
    }
}

#[tokio::test]
async fn a_merge_whose_input_was_evicted_is_not_kept() {
    // The input goes once the pending file is written, then once the final
    // one is, as another store's size cap deletes it.
    for puts in [1, 2] {
        let (store, objects) = store();
        write_old_hour(&store, &["a", "b"]).await;
        let raw = keys(&objects);
        let gone = raw[0].clone();
        let mut left = puts;
        *objects.after_change.borrow_mut() = Some(Box::new(move |map, _, put| {
            if put {
                left -= 1;
                if left == 0 {
                    map.remove(&gone);
                }
            }
        }));
        let report = store.maintain(NOW_MS).await.expect("maintain");
        assert_eq!((report.merged, report.skipped), (0, 1), "after {puts}");
        assert_eq!(keys(&objects), raw[1..], "after {puts}");
        assert_eq!(
            rows(&store, "SELECT body FROM logs").await,
            [[QueryCell::Text("b".into())]]
        );
    }
}

#[tokio::test]
async fn a_merge_that_cannot_be_checked_is_not_kept() {
    let (store, objects) = store();
    write_old_hour(&store, &["a", "b"]).await;
    let raw = keys(&objects);
    // The bucket stops listing once the final file is written.
    objects.lists_fail_after_puts.set(2);
    assert!(store.maintain(NOW_MS).await.is_err());
    assert_eq!(keys(&objects), raw);
    objects.lists_fail.set(false);
    assert_eq!(rows(&store, "SELECT body FROM logs").await.len(), 2);
}

#[tokio::test]
async fn the_size_cap_keeps_a_merged_file_while_an_input_stays() {
    let objects = Rc::new(Objects::default());
    let store = capped(&objects, 1);
    write_old_hour(&store, &[&noise(1, 500), &noise(2, 500)]).await;
    let raw = keys(&objects);
    let report = store.maintain(NOW_MS).await.expect("maintain");
    assert_eq!((report.merged, report.deleted), (1, 0), "{report:?}");
    let merged = keys(&objects)
        .into_iter()
        .find(|key| is_merged(key, Level::Compacted))
        .expect("merged");
    // A newer file takes the table past its cap, so the old hour goes, but
    // one of the files the merge covers cannot be deleted.
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, &noise(3, 600))])),
            NOW_MS,
        )
        .await;
    store.flush(NOW_MS).await;
    *objects.keep.borrow_mut() = Some(raw[0].clone());
    assert!(store.maintain(NOW_MS + 1).await.is_err());
    let left = keys(&objects);
    assert!(left.contains(&raw[0]) && left.contains(&merged), "{left:?}");
    assert!(!left.contains(&raw[1]), "{left:?}");
    let count = "SELECT count(*) FROM logs";
    assert_eq!(
        rows(&store, count).await,
        [[QueryCell::Number(3.into())]],
        "the merged file still answers for both"
    );
    *objects.keep.borrow_mut() = None;
    store.maintain(NOW_MS + 2).await.expect("maintain");
    assert_eq!(keys(&objects).len(), 1, "{:?}", keys(&objects));
    assert_eq!(rows(&store, count).await, [[QueryCell::Number(1.into())]]);
}

#[tokio::test]
async fn the_size_cap_deletes_a_merge_published_while_it_ran() {
    let objects = Rc::new(Objects::default());
    let writer = capped(&objects, 1);
    write_old_hour(&writer, &[&noise(1, 500), &noise(2, 500)]).await;
    writer.maintain(NOW_MS).await.expect("maintain");
    let merged = keys(&objects)
        .into_iter()
        .find(|key| is_merged(key, Level::Compacted))
        .expect("merged");
    let bytes = objects.map.borrow_mut().remove(&merged).expect("bytes");
    // The merged file lands again as the other store's first delete does.
    let store = capped(&objects, 2);
    store
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS, &noise(3, 600))])),
            NOW_MS,
        )
        .await;
    store.flush(NOW_MS).await;
    let mut late = Some((merged, bytes));
    *objects.after_change.borrow_mut() = Some(Box::new(move |map, _, put| {
        if !put {
            map.extend(late.take());
        }
    }));
    store.maintain(NOW_MS).await.expect("maintain");
    let left = keys(&objects);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(parse_key(&left[0]).expect("key").writer, 2);
}

#[tokio::test]
async fn rows_a_replica_would_leave_out_by_its_own_clock_are_handed_over() {
    let (there, _) = store();
    let day = u64::try_from(DAY_NS).expect("day");
    there
        .receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS - 6 * day, "edge")])),
            NOW_MS,
        )
        .await;
    // Its clock runs three days ahead, so the row is past its retention;
    // the asker's clock decides.
    let ObservabilityHotReply::Rows(handed) = there
        .hot_rows(&hot(40_960), NOW_MS + 3 * 86_400_000)
        .await
        .expect("rows")
    else {
        panic!("rows expected");
    };
    assert_eq!(handed.tables.len(), 1);
    // A range that leaves the row out hands over nothing.
    let mut narrow = hot(40_960);
    narrow.start_time_unix_nano = NOW_NS;
    let ObservabilityHotReply::Rows(none) = there.hot_rows(&narrow, NOW_MS).await.expect("rows")
    else {
        panic!("rows expected");
    };
    assert!(none.tables.is_empty());
}

#[tokio::test]
async fn files_a_replica_wrote_for_a_query_are_left_out_when_they_do_not_fit() {
    let objects = Rc::new(Objects::default());
    let settings = StoreSettings {
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let open = |writer| {
        let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
        Store::new(Some(bucket), settings, writer, None)
    };
    let (here, big, small) = (open(1), open(2), open(3));
    let text = "x".repeat(512 * 1024);
    for i in 0..24 {
        big.receive(
            Table::Logs,
            &batch(logs_request(&[(NOW_NS + i, &text)])),
            NOW_MS,
        )
        .await;
    }
    for store in [&here, &small] {
        store
            .receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "x")])), NOW_MS)
            .await;
    }
    let mut request = query("SELECT count(*) FROM logs");
    for store in [&big, &small] {
        let ObservabilityHotReply::PagedOutFiles(files) =
            store.hot_rows(&hot(30), NOW_MS).await.expect("paged")
        else {
            panic!("named files expected");
        };
        request.paged_out_keys.extend(files.keys);
    }
    let answer = here.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("checked");
    assert_eq!(checked.omitted_keys, request.paged_out_keys[..1]);
    assert_eq!(
        checked.rows,
        [[QueryCell::Number(2.into())]],
        "the small replica's file still counts"
    );
    // The same files, not named, refuse the query.
    let refused = here
        .query(&query("SELECT count(*) FROM logs"), NOW_MS)
        .await
        .expect_err("past 8 MiB of rows");
    assert!(refused.message.contains("more than 8 MiB"));
}

#[tokio::test]
async fn a_replicas_file_merged_since_is_left_out_when_it_does_not_fit() {
    let objects = Rc::new(Objects::default());
    let settings = StoreSettings {
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let open = |writer| {
        let bucket: Box<dyn Destination> = Box::new(MemoryBucket(Rc::clone(&objects)));
        Store::new(Some(bucket), settings, writer, None)
    };
    let (here, late) = (open(1), open(2));
    // Late records of an hour that has closed, so the files merge at once.
    let text = "x".repeat(512 * 1024);
    let bodies = vec![text.as_str(); 24];
    write_old_hour(&late, &bodies).await;
    let raw = keys(&objects);
    late.maintain(NOW_MS).await.expect("maintain");
    let merged = keys(&objects)
        .into_iter()
        .find(|key| is_merged(key, Level::Compacted))
        .expect("merged");
    let last = raw.last().expect("a file").clone();
    for named in ["after:0000000000000002-0".to_string(), last, merged] {
        let mut request = query("SELECT count(*) FROM logs");
        request.paged_out_keys = vec![named.clone()];
        let answer = here.query(&request, NOW_MS).await.expect("query");
        let checked = checked_query_rows(&answer, 100).expect("checked");
        assert_eq!(checked.omitted_keys, [named]);
        assert_eq!(checked.rows, [[QueryCell::Number(0.into())]]);
    }
    // A mark from past the merged file does not name it.
    let mut request = query("SELECT count(*) FROM logs");
    request.paged_out_keys = vec!["after:0000000000000002-99".into()];
    let refused = here.query(&request, NOW_MS).await.expect_err("too much");
    assert!(refused.message.contains("more than 8 MiB"));
}

#[test]
fn a_merged_file_may_be_taken_back_only_within_the_grace() {
    use std::time::Duration;
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let grace = Duration::from_millis(GRACE_MS);
    let within = |now| inputs_outlive_cover(start, now);
    assert!(within(start));
    assert!(within(start + grace - Duration::from_millis(1)));
    assert!(!within(start + grace));
    assert!(!within(start - Duration::from_secs(1)), "a clock set back");
}

#[tokio::test]
async fn a_page_out_in_flight_is_named_from_its_first_file() {
    let (store, objects) = store();
    store
        .receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "a")])), NOW_MS)
        .await;
    objects.yield_on_put.set(true);
    let (paged, reply) = tokio::join!(store.page_out(Table::Logs, NOW_MS), async {
        store
            .receive(Table::Logs, &batch(logs_request(&[(NOW_NS, "b")])), NOW_MS)
            .await;
        store.hot_rows(&hot(30), NOW_MS).await
    });
    paged.expect("page out");
    let ObservabilityHotReply::PagedOutFiles(files) = reply.expect("paged") else {
        panic!("named files expected");
    };
    assert_eq!(files.keys, ["after:00000000000000ab-0"]);
    assert_eq!(keys(&objects).len(), 2);
}

#[tokio::test]
async fn only_the_rows_in_range_of_an_answer_count_against_the_query() {
    let settings = StoreSettings {
        query_memory_mib: 8,
        ..StoreSettings::default()
    };
    let here = Store::new(None, settings, 1, None);
    let text = "x".repeat(512 * 1024);
    let records: Vec<(u64, &str)> = (0..24).map(|i| (NOW_NS + i, text.as_str())).collect();
    let rows = crate::decode::decode(Table::Logs, &logs_request(&records)).expect("decode");
    let mut request = query("SELECT count(*) FROM logs");
    request.extra_rows = vec![bookclerk_plugin_sdk::ObservabilityHotTable {
        table: "logs".into(),
        parquet: crate::files::write_parquet(&rows).expect("parquet"),
    }];
    let refused = here.query(&request, NOW_MS).await.expect_err("all of it");
    assert!(refused
        .message
        .starts_with(bookclerk_plugin_sdk::EXTRA_ROWS_REFUSED));
    request.start_time_unix_nano = NOW_NS + 20;
    let answer = here.query(&request, NOW_MS).await.expect("query");
    let checked = checked_query_rows(&answer, 100).expect("checked");
    assert_eq!(checked.rows, [[QueryCell::Number(4.into())]]);
}
