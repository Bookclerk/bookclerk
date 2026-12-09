//! The store: receives batches, pages them out, keeps retention and answers
//! queries.
//!
//! One [`Store`] lives for the guest process and survives a re-open, so the
//! rows in memory are not lost when the host opens the entrypoints again;
//! the host keeps a store resident for the same reason. A background tick
//! (see [`spawn_ticker`]) pages out rows that have waited long enough and
//! deletes files past retention once an hour.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bookclerk_plugin_sdk::{
    Destination, HealthOk, ListOptions, ObservabilityBatch, ObservabilityDestination,
    ObservabilityEncoding, ObservabilityOutcome, ObservabilityQuery, ObservabilityRows,
    PluginError, PluginErrorCode, WriteOptions, MAX_OBSERVABILITY_MESSAGE_BYTES,
    MAX_OBSERVABILITY_QUERY_ROWS, MAX_OBSERVABILITY_QUERY_SQL_BYTES,
};
use bytes::Bytes;
use datafusion::arrow::record_batch::RecordBatch;
use tokio::io::AsyncReadExt;

use crate::decode::decode;
use crate::files::{
    day_prefixes, file_key, filter_range, parse_key, read_parquet, split_by_hour, write_parquet,
    DAY_NS,
};
use crate::hot::HotTable;
use crate::query;
use crate::schema::Table;
use crate::settings::StoreSettings;

/// How often the background tick runs.
pub const TICK: Duration = Duration::from_secs(30);
/// How often retention runs, in milliseconds.
const RETENTION_EVERY_MS: u64 = 3_600_000;
/// Most compressed file bytes one query may read.
pub const MAX_QUERY_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Most decoded bytes of file rows one query may hold before it runs:
/// compressed files can expand many times over, and DataFusion's memory
/// cap does not count its inputs.
pub const MAX_QUERY_DECODED_BYTES: usize = 256 * 1024 * 1024;
/// How often [`Store::flush`] looks again while a page-out is in flight.
const FLUSH_POLL: Duration = Duration::from_millis(20);
/// Longest a query may run, inside the host's 30-second call deadline, so
/// a runaway query stops rather than hold up the batches behind it.
pub const QUERY_DEADLINE: Duration = Duration::from_secs(25);
/// Keys asked for per list call.
const LIST_PAGE: u32 = 1_000;
/// The content type of every file.
const PARQUET_TYPE: &str = "application/vnd.apache.parquet";

/// Milliseconds since the Unix epoch now.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Milliseconds as nanoseconds, saturating.
fn ms_to_ns(ms: u64) -> i64 {
    i64::try_from(ms.saturating_mul(1_000_000)).unwrap_or(i64::MAX)
}

/// A local observability store.
pub struct Store {
    /// The `FILES` bucket; `None` when the host granted none.
    bucket: RefCell<Option<Rc<dyn Destination>>>,
    /// The settings in effect.
    settings: Cell<StoreSettings>,
    /// Rows in memory, per table.
    hot: RefCell<BTreeMap<Table, HotTable>>,
    /// This process's writer id in file keys: its start time.
    writer: u64,
    /// The next file sequence number.
    seq: Cell<u64>,
    /// When retention last ran, in milliseconds since the epoch.
    last_retention_ms: Cell<u64>,
    /// Why the last page-out failed; cleared by the next that succeeds.
    last_error: RefCell<Option<String>>,
}

impl Store {
    /// A store over `bucket` with `settings`, writing as `writer`.
    #[must_use]
    pub fn new(bucket: Option<Box<dyn Destination>>, settings: StoreSettings, writer: u64) -> Self {
        Self {
            bucket: RefCell::new(bucket.map(Rc::from)),
            settings: Cell::new(settings),
            hot: RefCell::new(
                Table::ALL
                    .into_iter()
                    .map(|t| (t, HotTable::default()))
                    .collect(),
            ),
            writer,
            seq: Cell::new(0),
            last_retention_ms: Cell::new(0),
            last_error: RefCell::new(None),
        }
    }

    /// Takes the bucket and settings of a new open, keeping the rows.
    pub fn rebind(&self, bucket: Option<Box<dyn Destination>>, settings: StoreSettings) {
        *self.bucket.borrow_mut() = bucket.map(Rc::from);
        self.settings.set(settings);
    }

    /// The bucket, cloned out so no borrow is held across an await.
    fn bucket(&self) -> Result<Rc<dyn Destination>, String> {
        self.bucket
            .borrow()
            .clone()
            .ok_or_else(|| "no FILES bucket is granted".to_string())
    }

    /// Takes one batch of `table`'s signal that arrived at `now`.
    pub async fn receive(
        &self,
        table: Table,
        batch: &ObservabilityBatch,
        now: u64,
    ) -> ObservabilityOutcome {
        if batch.encoding != ObservabilityEncoding::OtlpProtobuf {
            return ObservabilityOutcome::Failed("the store reads otlp-protobuf batches".into());
        }
        let rows = match decode(table, &batch.body) {
            Ok(rows) => rows,
            Err(err) => return ObservabilityOutcome::Failed(message(&err.to_string())),
        };
        let cap = self.settings.get().memory_bytes();
        let full = {
            let mut hot = self.hot.borrow_mut();
            let entry = hot.entry(table).or_default();
            entry.push(rows, now);
            entry.bytes() > cap
        };
        if full {
            // Write early rather than drop; drop the oldest only if that fails.
            let _ = self.page_out(table, now).await;
            if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
                entry.shed_to(cap);
            }
        }
        ObservabilityOutcome::Ok
    }

    /// Writes `table`'s pending rows, one file per hour. A file that was
    /// written stays and its rows leave memory; the rows of the files that
    /// were not written stay in memory for the next try. Nothing is deleted,
    /// so a row is never both in memory and in a file.
    ///
    /// # Errors
    ///
    /// Why some rows could not be written.
    pub async fn page_out(&self, table: Table, now: u64) -> Result<(), String> {
        let Some(batches) = self
            .hot
            .borrow_mut()
            .get_mut(&table)
            .and_then(HotTable::begin_paging)
        else {
            return Ok(());
        };
        let (result, unwritten) = match self.write_files(table, &batches).await {
            Ok(()) => (Ok(()), Vec::new()),
            Err((err, unwritten)) => (Err(err), unwritten),
        };
        if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
            entry.end_paging(unwritten, now);
        }
        match &result {
            Ok(()) => *self.last_error.borrow_mut() = None,
            Err(err) => *self.last_error.borrow_mut() = Some(err.clone()),
        }
        result
    }

    /// Writes `batches` of `table` as one file per hour, oldest first.
    ///
    /// # Errors
    ///
    /// Why a file could not be written, with the rows of every file not
    /// written (all of `batches` when none was).
    async fn write_files(
        &self,
        table: Table,
        batches: &[RecordBatch],
    ) -> Result<(), (String, Vec<RecordBatch>)> {
        let fail = |err: String| (err, batches.to_vec());
        let bucket = self.bucket().map_err(fail)?;
        let hours = split_by_hour(table, batches).map_err(|err| fail(err.to_string()))?;
        let mut files = Vec::with_capacity(hours.len());
        for rows in hours {
            let seq = self.seq.get();
            self.seq.set(seq.saturating_add(1));
            let key = file_key(table, &rows, self.writer, seq);
            let bytes = write_parquet(&rows.batch).map_err(|err| fail(err.to_string()))?;
            files.push((key, bytes, rows.batch));
        }
        if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
            entry.set_paging_keys(files.iter().map(|(key, _, _)| key.clone()).collect());
        }
        let mut files = files.into_iter();
        while let Some((key, bytes, rows)) = files.next() {
            let options = WriteOptions {
                content_type: Some(PARQUET_TYPE.into()),
                content_length: u64::try_from(bytes.len()).ok(),
                ..WriteOptions::default()
            };
            let body = Box::pin(std::io::Cursor::new(bytes));
            if let Err(err) = bucket.put(&key, body, options).await {
                let mut unwritten = vec![rows];
                unwritten.extend(files.map(|(_, _, rows)| rows));
                return Err((format!("could not write {key}: {err}"), unwritten));
            }
        }
        Ok(())
    }

    /// Pages out what is due at `now` and runs retention when an hour has
    /// passed since it last ran.
    pub async fn tick(&self, now: u64) {
        let settings = self.settings.get();
        let max_age = settings.page_out_seconds.saturating_mul(1_000);
        let soft_cap = settings.memory_bytes() / 4 * 3;
        for table in Table::ALL {
            let due = self
                .hot
                .borrow()
                .get(&table)
                .is_some_and(|hot| hot.due(now, max_age, soft_cap));
            if due {
                let _ = self.page_out(table, now).await;
            }
            if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
                entry.shed_to(settings.memory_bytes());
            }
        }
        if now.saturating_sub(self.last_retention_ms.get()) >= RETENTION_EVERY_MS {
            self.last_retention_ms.set(now);
            let _ = self.retention(now).await;
        }
    }

    /// Deletes every file whose newest row is older than its table's
    /// retention at `now`.
    ///
    /// # Errors
    ///
    /// Why listing or deleting failed; the next run tries again.
    pub async fn retention(&self, now: u64) -> Result<usize, String> {
        let bucket = self.bucket()?;
        let settings = self.settings.get();
        let mut deleted = 0;
        for table in Table::ALL {
            let days = i64::try_from(settings.retention_days(table)).unwrap_or(i64::MAX);
            let cutoff = ms_to_ns(now).saturating_sub(days.saturating_mul(DAY_NS));
            let keys = list_keys(bucket.as_ref(), &format!("{}/", table.name())).await?;
            for (key, _) in keys {
                let old = parse_key(&key).is_some_and(|name| name.last_ns < cutoff);
                if old {
                    bucket
                        .delete(&key)
                        .await
                        .map_err(|err| format!("could not delete {key}: {err}"))?;
                    deleted += 1;
                }
            }
        }
        Ok(deleted)
    }

    /// Answers `request` at `now`.
    ///
    /// # Errors
    ///
    /// `invalid_params` for a bad request or query, or one that would read
    /// more than [`MAX_QUERY_FILE_BYTES`]; `unavailable` when the bucket
    /// cannot be read.
    pub async fn query(
        &self,
        request: &ObservabilityQuery,
        now: u64,
    ) -> Result<ObservabilityRows, PluginError> {
        let sql_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_SQL_BYTES).unwrap_or(usize::MAX);
        if request.sql.trim().is_empty() || request.sql.len() > sql_cap {
            return Err(PluginError::invalid_params(format!(
                "a query is 1 to {sql_cap} bytes of SQL"
            )));
        }
        if request.max_rows == 0 || request.max_rows > MAX_OBSERVABILITY_QUERY_ROWS {
            return Err(PluginError::invalid_params(format!(
                "maxRows is 1 to {MAX_OBSERVABILITY_QUERY_ROWS}"
            )));
        }
        let start = i64::try_from(request.start_time_unix_nano).unwrap_or(i64::MAX);
        let end = match request.end_time_unix_nano {
            0 => i64::MAX,
            end => i64::try_from(end).unwrap_or(i64::MAX),
        };
        if start >= end {
            return Err(PluginError::invalid_params(
                "the range's start must come before its end",
            ));
        }
        let mut tables = BTreeMap::new();
        let mut budget = ReadBudget::default();
        for table in query::referenced_tables(&request.sql)? {
            let rows = self.table_rows(table, start, end, now, &mut budget).await?;
            tables.insert(table, rows);
        }
        let max_rows = usize::try_from(request.max_rows).unwrap_or(usize::MAX);
        tokio::time::timeout(QUERY_DEADLINE, query::run(&request.sql, tables, max_rows))
            .await
            .unwrap_or_else(|_| {
                Err(PluginError::new(
                    PluginErrorCode::DeadlineExceeded,
                    "the query ran past its deadline; narrow it",
                ))
            })
    }

    /// The rows of `table` in `[start, end)`, from memory and files.
    async fn table_rows(
        &self,
        table: Table,
        start: i64,
        end: i64,
        now: u64,
        budget: &mut ReadBudget,
    ) -> Result<Vec<RecordBatch>, PluginError> {
        let snapshot = self
            .hot
            .borrow()
            .get(&table)
            .map(HotTable::snapshot)
            .unwrap_or_default();
        // Files this process starts after the snapshot hold rows the snapshot
        // already has (or rows newer than it), so the listing skips them.
        let next_seq = self.seq.get();
        let mut rows = Vec::new();
        for batch in &snapshot.batches {
            rows.push(filter(table, batch, start, end)?);
        }
        let Ok(bucket) = self.bucket() else {
            return Ok(rows);
        };
        let days = i64::try_from(self.settings.get().retention_days(table)).unwrap_or(i64::MAX);
        let now_ns = ms_to_ns(now);
        let list_start = start.max(now_ns.saturating_sub(days.saturating_mul(DAY_NS)));
        let list_end = end.min(now_ns.saturating_add(DAY_NS));
        let mut wanted = Vec::new();
        for prefix in day_prefixes(table, list_start, list_end) {
            let keys = list_keys(bucket.as_ref(), &prefix)
                .await
                .map_err(PluginError::unavailable)?;
            for (key, size) in keys {
                let wanted_file = parse_key(&key).is_some_and(|name| {
                    name.overlaps(start, end)
                        && !(name.writer == self.writer && name.seq >= next_seq)
                });
                if wanted_file && !snapshot.paging_keys.contains(&key) {
                    budget.file_bytes = budget.file_bytes.saturating_add(size);
                    wanted.push(key);
                }
            }
        }
        if budget.file_bytes > MAX_QUERY_FILE_BYTES {
            return Err(PluginError::invalid_params(format!(
                "the range holds more than {} MiB of files; narrow it",
                MAX_QUERY_FILE_BYTES / (1024 * 1024)
            )));
        }
        for key in wanted {
            let bytes = read_object(bucket.as_ref(), &key)
                .await
                .map_err(PluginError::unavailable)?;
            let batches = read_parquet(table, &key, bytes)
                .map_err(|err| PluginError::internal(err.to_string()))?;
            for batch in &batches {
                let kept = filter(table, batch, start, end)?;
                budget.decoded_bytes = budget
                    .decoded_bytes
                    .saturating_add(kept.get_array_memory_size());
                rows.push(kept);
            }
            if budget.decoded_bytes > MAX_QUERY_DECODED_BYTES {
                return Err(PluginError::invalid_params(format!(
                    "the range's files decode to more than {} MiB; narrow it",
                    MAX_QUERY_DECODED_BYTES / (1024 * 1024)
                )));
            }
        }
        Ok(rows)
    }

    /// Pages out every table, as the guest stops: waits for a page-out
    /// already in flight, then writes what is still pending, until nothing
    /// is left or a write fails. The caller bounds how long this may take.
    pub async fn flush(&self, now: u64) {
        for table in Table::ALL {
            loop {
                let (paging, pending) = self
                    .hot
                    .borrow()
                    .get(&table)
                    .map_or((false, false), |hot| (hot.is_paging(), hot.has_pending()));
                if paging {
                    tokio::time::sleep(FLUSH_POLL).await;
                } else if !pending || self.page_out(table, now).await.is_err() {
                    break;
                }
            }
        }
    }

    /// The store's health: whether files can be written, and what is held.
    #[must_use]
    pub fn health(&self) -> HealthOk {
        let mut hot = self.hot.borrow_mut();
        let bytes: usize = hot.values().map(HotTable::bytes).sum();
        let dropped: u64 = hot.values_mut().map(HotTable::take_dropped).sum();
        let mut detail = format!("{} KiB in memory", bytes / 1024);
        if dropped > 0 {
            detail.push_str(&format!(
                "; {dropped} records dropped while files could not be written"
            ));
        }
        let error = self.last_error.borrow().clone();
        let bucket = self.bucket.borrow().is_some();
        if !bucket {
            detail = format!("no FILES bucket is granted; {detail}");
        } else if let Some(error) = &error {
            detail = format!("{error}; {detail}");
        }
        HealthOk {
            ok: bucket && error.is_none(),
            detail: message(&detail),
        }
    }
}

/// What one query has read so far, against its caps.
#[derive(Default)]
struct ReadBudget {
    /// Compressed bytes of the files it will read.
    file_bytes: u64,
    /// Decoded bytes of the file rows it keeps.
    decoded_bytes: usize,
}

/// Keeps the rows of a batch in range, as a plugin error on failure.
fn filter(
    table: Table,
    batch: &RecordBatch,
    start: i64,
    end: i64,
) -> Result<RecordBatch, PluginError> {
    filter_range(table, batch, start, end).map_err(|err| PluginError::internal(err.to_string()))
}

/// Text cut to the ABI's message cap on a character boundary.
fn message(text: &str) -> String {
    let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX);
    if text.len() <= cap {
        return text.to_string();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Every key under `prefix`, with its size.
async fn list_keys(bucket: &dyn Destination, prefix: &str) -> Result<Vec<(String, u64)>, String> {
    let mut keys = Vec::new();
    let mut cursor = None;
    loop {
        let page = bucket
            .list(ListOptions {
                prefix: prefix.to_string(),
                cursor: cursor.take(),
                limit: LIST_PAGE,
                ..ListOptions::default()
            })
            .await
            .map_err(|err| format!("could not list {prefix}: {err}"))?;
        keys.extend(
            page.objects
                .into_iter()
                .map(|object| (object.key, object.size)),
        );
        match page.next_cursor {
            Some(next) if !next.is_empty() => cursor = Some(next),
            _ => return Ok(keys),
        }
    }
}

/// Reads a whole object.
async fn read_object(bucket: &dyn Destination, key: &str) -> Result<Bytes, String> {
    let mut read = bucket
        .get(key, None)
        .await
        .map_err(|err| format!("could not read {key}: {err}"))?;
    let mut bytes = Vec::new();
    read.body
        .read_to_end(&mut bytes)
        .await
        .map_err(|err| format!("could not read {key}: {err}"))?;
    Ok(Bytes::from(bytes))
}

/// Runs [`Store::tick`] every [`TICK`] until the store is dropped.
pub fn spawn_ticker(store: Weak<Store>) {
    tokio::task::spawn_local(async move {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let Some(store) = store.upgrade() else {
                return;
            };
            store.tick(now_ms()).await;
        }
    });
}

/// The `observabilityDestination` entrypoint over a store.
pub struct StoreEntrypoint(pub Rc<Store>);

#[async_trait(?Send)]
impl ObservabilityDestination for StoreEntrypoint {
    async fn health(&self) -> Result<HealthOk, PluginError> {
        Ok(self.0.health())
    }

    async fn logs(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome, PluginError> {
        Ok(self.0.receive(Table::Logs, &batch, now_ms()).await)
    }

    async fn traces(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome, PluginError> {
        Ok(self.0.receive(Table::Spans, &batch, now_ms()).await)
    }

    async fn metrics(
        &self,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        Ok(self.0.receive(Table::Metrics, &batch, now_ms()).await)
    }

    async fn query(&self, request: ObservabilityQuery) -> Result<ObservabilityRows, PluginError> {
        self.0.query(&request, now_ms()).await
    }
}
