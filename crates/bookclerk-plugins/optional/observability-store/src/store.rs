//! The store: receives batches, pages them out, keeps retention and answers
//! queries.
//!
//! One [`Store`] lives for the guest process and survives a re-open, so the
//! rows in memory are not lost when the host opens the entrypoints again;
//! the host keeps a store resident for the same reason. A background tick
//! (see [`spawn_ticker`]) pages out rows that have waited long enough and
//! deletes files past retention once an hour.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bookclerk_plugin_sdk::{
    Destination, HealthOk, ListOptions, ObservabilityBatch, ObservabilityDestination,
    ObservabilityEncoding, ObservabilityHotReply, ObservabilityHotRequest, ObservabilityHotRows,
    ObservabilityHotTable, ObservabilityOutcome, ObservabilityQuery, ObservabilityRows,
    PluginError, PluginErrorCode, WriteOptions, EXTRA_ROWS_REFUSED, HOT_ROWS_AFTER_PREFIX,
    MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_HOT_SKIP_KEYS,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_QUERY_EXTRA_TABLES,
    MAX_OBSERVABILITY_QUERY_ROWS, MAX_OBSERVABILITY_QUERY_SKIP_KEYS,
    MAX_OBSERVABILITY_QUERY_SQL_BYTES,
};
use bytes::Bytes;
use datafusion::arrow::record_batch::RecordBatch;
use tokio::io::AsyncReadExt;

use crate::cache::FileCache;
use crate::decode::decode;
use crate::files::{
    day_prefixes, file_key, filter_range, live_files, parse_key, read_parquet, split_by_hour,
    write_parquet, FileName, HourRows, Level, DAY_NS,
};
use crate::hot::HotTable;
use crate::maintenance::{self, Listed, Merge};
use crate::query;
use crate::schema::Table;
use crate::settings::StoreSettings;

/// How often the background tick runs.
pub const TICK: Duration = Duration::from_secs(30);
/// How often the maintenance pass (retention, size caps, merges) runs, in
/// milliseconds.
const MAINTENANCE_EVERY_MS: u64 = 3_600_000;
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
    /// When the maintenance pass last ran, in milliseconds since the epoch.
    last_maintenance_ms: Cell<u64>,
    /// Per table, the keys the last pass found covered by a merged file;
    /// the next pass deletes those still covered.
    covered: RefCell<BTreeMap<Table, BTreeSet<String>>>,
    /// Copies of recent files on local disk.
    cache: FileCache,
    /// Why the last page-out failed; cleared by the next that succeeds.
    last_error: RefCell<Option<String>>,
}

impl Store {
    /// A store over `bucket` with `settings`, writing as `writer` and
    /// caching files in `cache_dir` (`None` for no cache).
    #[must_use]
    pub fn new(
        bucket: Option<Box<dyn Destination>>,
        settings: StoreSettings,
        writer: u64,
        cache_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            cache: FileCache::open(cache_dir, settings.cache_bytes()),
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
            last_maintenance_ms: Cell::new(0),
            covered: RefCell::new(BTreeMap::new()),
            last_error: RefCell::new(None),
        }
    }

    /// Takes the bucket and settings of a new open, keeping the rows.
    pub fn rebind(&self, bucket: Option<Box<dyn Destination>>, settings: StoreSettings) {
        *self.bucket.borrow_mut() = bucket.map(Rc::from);
        self.settings.set(settings);
        self.cache.set_cap(settings.cache_bytes());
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
            let key = file_key(table, &rows, self.writer, seq, Level::Raw);
            let bytes = write_parquet(&rows.batch).map_err(|err| fail(err.to_string()))?;
            files.push((key, bytes, rows.batch));
        }
        if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
            entry.set_paging_keys(files.iter().map(|(key, _, _)| key.clone()).collect());
        }
        let mut files = files.into_iter();
        while let Some((key, bytes, rows)) = files.next() {
            if let Err(err) = self.put_file(bucket.as_ref(), &key, bytes).await {
                let mut unwritten = vec![rows];
                unwritten.extend(files.map(|(_, _, rows)| rows));
                return Err((err, unwritten));
            }
        }
        Ok(())
    }

    /// Writes one file to the bucket, keeping a copy in the cache.
    ///
    /// # Errors
    ///
    /// Why the bucket refused it.
    async fn put_file(
        &self,
        bucket: &dyn Destination,
        key: &str,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        self.cache.put(key, &bytes);
        let options = WriteOptions {
            content_type: Some(PARQUET_TYPE.into()),
            content_length: u64::try_from(bytes.len()).ok(),
            ..WriteOptions::default()
        };
        let body = Box::pin(std::io::Cursor::new(bytes));
        bucket.put(key, body, options).await.map_err(|err| {
            self.cache.remove(key);
            format!("could not write {key}: {err}")
        })?;
        Ok(())
    }

    /// Reads one file, from the cache when it has a copy.
    ///
    /// # Errors
    ///
    /// Why the bucket could not be read.
    async fn read_file(&self, bucket: &dyn Destination, key: &str) -> Result<Bytes, String> {
        if let Some(bytes) = self.cache.get(key) {
            return Ok(bytes);
        }
        let bytes = read_object(bucket, key).await?;
        self.cache.put(key, &bytes);
        Ok(bytes)
    }

    /// Deletes one file and its cached copy.
    ///
    /// # Errors
    ///
    /// Why the bucket refused.
    async fn delete_file(&self, bucket: &dyn Destination, key: &str) -> Result<(), String> {
        self.cache.remove(key);
        bucket
            .delete(key)
            .await
            .map_err(|err| format!("could not delete {key}: {err}"))
    }

    /// Pages out what is due at `now` and runs the maintenance pass when an
    /// hour has passed since it last ran.
    pub async fn tick(&self, now: u64) {
        self.page_out_due(now).await;
        if now.saturating_sub(self.last_maintenance_ms.get()) >= MAINTENANCE_EVERY_MS {
            self.last_maintenance_ms.set(now);
            if let Err(err) = self.maintain(now).await {
                *self.last_error.borrow_mut() = Some(err);
            }
        }
    }

    /// Pages out each table that is due at `now` (old enough or past its
    /// soft memory cap), then sheds what is still past the hard cap.
    async fn page_out_due(&self, now: u64) {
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
    }

    /// The maintenance pass at `now`: deletes files past retention, past a
    /// table's size cap or covered by a merged file since the last pass,
    /// then merges small files of closed hours and rolls old metrics up
    /// (see [`maintenance`]).
    ///
    /// # Errors
    ///
    /// Why listing, reading, writing or deleting failed; the next pass
    /// tries again.
    pub async fn maintain(&self, now: u64) -> Result<MaintenanceReport, String> {
        let bucket = self.bucket()?;
        let settings = self.settings.get();
        let now_ns = ms_to_ns(now);
        let mut report = MaintenanceReport::default();
        for table in Table::ALL {
            let listed: Vec<Listed> = list_keys(bucket.as_ref(), &format!("{}/", table.name()))
                .await?
                .into_iter()
                .filter_map(|(key, size)| {
                    let name = parse_key(&key)?;
                    (name.table == table).then_some(Listed { key, name, size })
                })
                .collect();
            let before = self
                .covered
                .borrow()
                .get(&table)
                .cloned()
                .unwrap_or_default();
            let plan = maintenance::plan(table, &listed, now_ns, &settings, &before);
            let mut covered = plan.covered;
            for key in &plan.delete {
                self.delete_file(bucket.as_ref(), key).await?;
                report.deleted += 1;
            }
            for merge in &plan.merges {
                if self.merge(bucket.as_ref(), table, merge).await? {
                    covered.extend(merge.keys.iter().cloned());
                    report.merged += 1;
                }
                // A pass can take a while; new records keep paging out.
                self.page_out_due(now).await;
            }
            self.covered.borrow_mut().insert(table, covered);
        }
        Ok(report)
    }

    /// Runs one merge: reads its files, rolls metrics up when it writes an
    /// hourly file, and writes the covering file. The files it read stay
    /// until a later pass deletes them. Returns whether it wrote the file
    /// (not when the rows fall outside the merge's hour).
    ///
    /// # Errors
    ///
    /// Why a file could not be read, decoded or written.
    async fn merge(
        &self,
        bucket: &dyn Destination,
        table: Table,
        merge: &Merge,
    ) -> Result<bool, String> {
        let mut batches = Vec::new();
        for key in &merge.keys {
            let bytes = self.read_file(bucket, key).await?;
            batches.extend(read_parquet(table, key, bytes).map_err(|err| err.to_string())?);
        }
        let batch = match merge.level {
            Level::Hourly => maintenance::rollup_metrics(batches)
                .await
                .map_err(|err| err.message)?,
            Level::Raw | Level::Compacted => {
                datafusion::arrow::compute::concat_batches(&table.schema(), &batches)
                    .map_err(|err| err.to_string())?
            }
        };
        // Every page-out splits rows by hour, so this holds unless a file
        // was written by something else; such a group stays as it is.
        let Some(rows) = hour_rows(table, merge.hour_ns, batch) else {
            return Ok(false);
        };
        let key = file_key(table, &rows, merge.writer, merge.seq, merge.level);
        let bytes = write_parquet(&rows.batch).map_err(|err| err.to_string())?;
        self.put_file(bucket, &key, bytes).await?;
        Ok(true)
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
        let extra_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_EXTRA_TABLES).unwrap_or(0);
        let skip_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_SKIP_KEYS).unwrap_or(0);
        if request.extra_rows.len() > extra_cap || request.skip_keys.len() > skip_cap {
            return Err(PluginError::invalid_params(format!(
                "a query carries at most {extra_cap} extraRows and {skip_cap} skipKeys"
            )));
        }
        let skip: BTreeSet<&str> = request.skip_keys.iter().map(String::as_str).collect();
        let mut tables = BTreeMap::new();
        let mut budget = ReadBudget::default();
        for table in query::referenced_tables(&request.sql)? {
            let mut rows = self
                .table_rows(table, start, end, now, &skip, &mut budget)
                .await?;
            rows.extend(extra_rows(
                table,
                &request.extra_rows,
                start,
                end,
                &mut budget,
            )?);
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
        skip: &BTreeSet<&str>,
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
        let after = after_marks(skip);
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
            let listed: Vec<(String, u64, FileName)> = list_keys(bucket.as_ref(), &prefix)
                .await
                .map_err(PluginError::unavailable)?
                .into_iter()
                .filter_map(|(key, size)| parse_key(&key).map(|name| (key, size, name)))
                .collect();
            // Files whose rows this query already has from memory: this
            // store's own files written after the snapshot or still being
            // written, files another replica named, and that replica's
            // files from its mark on.
            let held = |key: &str, name: &FileName| {
                (name.writer == self.writer && name.seq >= next_seq)
                    || snapshot.paging_keys.iter().any(|k| k == key)
                    || skip.contains(key)
                    || after
                        .get(&name.writer)
                        .is_some_and(|&from| name.seq >= from)
            };
            let held_raw: Vec<&FileName> = listed
                .iter()
                .filter(|(key, _, name)| name.level == Level::Raw && held(key, name))
                .map(|(_, _, name)| name)
                .collect();
            // A merged file that covers one of them holds those rows too, so
            // it is left out and the older files it covers answer instead
            // (they stay in the bucket until a later pass).
            let candidates: Vec<&(String, u64, FileName)> = listed
                .iter()
                .filter(|(key, _, name)| {
                    !held(key, name)
                        && !(name.level != Level::Raw
                            && held_raw.iter().any(|raw| {
                                raw.writer == name.writer
                                    && raw.hour_ns() == name.hour_ns()
                                    && raw.seq <= name.seq
                            }))
                })
                .collect();
            let names: Vec<FileName> = candidates.iter().map(|(_, _, name)| name.clone()).collect();
            for index in live_files(&names).live {
                let (key, size, name) = candidates[index];
                let wanted_file = name.table == table && name.overlaps(start, end);
                if wanted_file {
                    budget.file_bytes = budget.file_bytes.saturating_add(*size);
                    wanted.push(key.clone());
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
            let bytes = self
                .read_file(bucket.as_ref(), &key)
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

    /// Hands over the rows held in memory for `request` at `now`, as one
    /// Parquet file per table, with the keys of files being written whose
    /// rows they hold. When they do not fit `max_bytes` (or too many files
    /// are in flight) the store pages the tables out instead and answers
    /// [`ObservabilityHotReply::PagedOut`].
    ///
    /// # Errors
    ///
    /// `invalid_params` for an unknown table or a range that ends before it
    /// starts; `unavailable` when the rows had to be paged out and could
    /// not be written.
    pub async fn hot_rows(
        &self,
        request: &ObservabilityHotRequest,
        now: u64,
    ) -> Result<ObservabilityHotReply, PluginError> {
        let mut wanted = BTreeSet::new();
        for name in &request.tables {
            let table = Table::from_name(name).ok_or_else(|| {
                PluginError::invalid_params(format!(
                    "no table `{name}`; the store keeps logs, spans and metrics"
                ))
            })?;
            wanted.insert(table);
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
        let cap =
            usize::try_from(request.max_bytes.min(MAX_OBSERVABILITY_HOT_ROWS_BYTES)).unwrap_or(0);
        let key_cap = usize::try_from(MAX_OBSERVABILITY_HOT_SKIP_KEYS).unwrap_or(0);
        // Rows paged out after this answer go to files with this sequence or
        // later, which the asker must skip: the answer already carries them.
        let mut skip_keys = vec![format!(
            "{HOT_ROWS_AFTER_PREFIX}{:016x}-{}",
            self.writer,
            self.seq.get()
        )];
        let mut tables = Vec::new();
        let mut total = 0usize;
        let mut fits = true;
        for &table in &wanted {
            let snapshot = self
                .hot
                .borrow()
                .get(&table)
                .map(HotTable::snapshot)
                .unwrap_or_default();
            let mut kept = Vec::new();
            for batch in &snapshot.batches {
                let rows = filter(table, batch, start, end)?;
                if rows.num_rows() > 0 {
                    kept.push(rows);
                }
            }
            skip_keys.extend(snapshot.paging_keys);
            if kept.is_empty() {
                continue;
            }
            let all = datafusion::arrow::compute::concat_batches(&table.schema(), &kept)
                .map_err(|err| PluginError::internal(err.to_string()))?;
            let parquet =
                write_parquet(&all).map_err(|err| PluginError::internal(err.to_string()))?;
            total = total.saturating_add(parquet.len());
            if total > cap {
                fits = false;
                break;
            }
            tables.push(ObservabilityHotTable {
                table: table.name().into(),
                parquet,
            });
        }
        if fits && skip_keys.len() <= key_cap {
            return Ok(ObservabilityHotReply::Rows(ObservabilityHotRows {
                tables,
                skip_keys,
            }));
        }
        for table in wanted {
            self.flush_table(table, now)
                .await
                .map_err(PluginError::unavailable)?;
        }
        Ok(ObservabilityHotReply::PagedOut)
    }

    /// Pages out every table, as the guest stops: waits for a page-out
    /// already in flight, then writes what is still pending, until nothing
    /// is left or a write fails. The caller bounds how long this may take.
    pub async fn flush(&self, now: u64) {
        for table in Table::ALL {
            let _ = self.flush_table(table, now).await;
        }
    }

    /// Pages out all of `table`: waits for a page-out in flight, then
    /// writes what is pending, until nothing is left.
    ///
    /// # Errors
    ///
    /// Why a write failed; the rows stay in memory.
    async fn flush_table(&self, table: Table, now: u64) -> Result<(), String> {
        loop {
            let (paging, pending) = self
                .hot
                .borrow()
                .get(&table)
                .map_or((false, false), |hot| (hot.is_paging(), hot.has_pending()));
            if paging {
                tokio::time::sleep(FLUSH_POLL).await;
            } else if !pending {
                return Ok(());
            } else {
                self.page_out(table, now).await?;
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

/// What one maintenance pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceReport {
    /// Files deleted.
    pub deleted: usize,
    /// Merged files written.
    pub merged: usize,
}

/// The rows of `table` other stores handed over (`extraRows`), kept to
/// `[start, end)` and counted against `budget`.
///
/// # Errors
///
/// `invalid_params` when an entry names an unknown table or is not a
/// Parquet file in the table's columns, or the rows pass the decoded cap.
fn extra_rows(
    table: Table,
    extra: &[ObservabilityHotTable],
    start: i64,
    end: i64,
    budget: &mut ReadBudget,
) -> Result<Vec<RecordBatch>, PluginError> {
    let mut rows = Vec::new();
    for entry in extra {
        let named = Table::from_name(&entry.table).ok_or_else(|| {
            PluginError::invalid_params(format!(
                "{EXTRA_ROWS_REFUSED} names no table `{}`",
                entry.table
            ))
        })?;
        if named != table {
            continue;
        }
        let batches = read_parquet(table, "extraRows", Bytes::from(entry.parquet.clone()))
            .map_err(|err| PluginError::invalid_params(format!("{EXTRA_ROWS_REFUSED}: {err}")))?;
        for batch in &batches {
            let kept = filter(table, batch, start, end)?;
            budget.decoded_bytes = budget
                .decoded_bytes
                .saturating_add(kept.get_array_memory_size());
            rows.push(kept);
        }
        if budget.decoded_bytes > MAX_QUERY_DECODED_BYTES {
            return Err(PluginError::invalid_params(format!(
                "the range's rows decode to more than {} MiB; narrow it",
                MAX_QUERY_DECODED_BYTES / (1024 * 1024)
            )));
        }
    }
    Ok(rows)
}

/// The `after:<writer>-<seq>` marks among a query's skip keys: from which
/// sequence on each writer's unmerged files hold rows another replica
/// already handed over. Keys that are not marks are ignored here.
fn after_marks(skip: &BTreeSet<&str>) -> BTreeMap<u64, u64> {
    let mut marks = BTreeMap::new();
    for key in skip {
        let Some((writer, seq)) = key
            .strip_prefix(HOT_ROWS_AFTER_PREFIX)
            .and_then(|rest| rest.split_once('-'))
        else {
            continue;
        };
        let (Ok(writer), Ok(seq)) = (u64::from_str_radix(writer, 16), seq.parse::<u64>()) else {
            continue;
        };
        let from = marks.entry(writer).or_insert(seq);
        *from = (*from).min(seq);
    }
    marks
}

/// One hour's `batch` with its row range, `None` when it holds no rows.
fn hour_rows(table: Table, hour_ns: i64, batch: RecordBatch) -> Option<HourRows> {
    let mut hours = split_by_hour(table, &[batch]).ok()?.into_iter();
    let rows = hours.next()?;
    // A merge reads one hour's files, so every row falls in that hour.
    (rows.hour_ns == hour_ns && hours.next().is_none()).then_some(rows)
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

    async fn hot_rows(
        &self,
        request: ObservabilityHotRequest,
    ) -> Result<ObservabilityHotReply, PluginError> {
        self.0.hot_rows(&request, now_ms()).await
    }
}
