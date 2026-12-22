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
    ObservabilityHotTable, ObservabilityOutcome, ObservabilityPagedOutFiles, ObservabilityQuery,
    ObservabilityRows, PluginError, PluginErrorCode, WriteOptions, EXTRA_ROWS_REFUSED,
    HOT_ROWS_AFTER_PREFIX, MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_HOT_SKIP_KEYS,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_QUERY_EXTRA_TABLES,
    MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS, MAX_OBSERVABILITY_QUERY_ROWS,
    MAX_OBSERVABILITY_QUERY_SKIP_KEYS, MAX_OBSERVABILITY_QUERY_SQL_BYTES,
};
use bytes::Bytes;
use datafusion::arrow::record_batch::RecordBatch;
use tokio::io::AsyncReadExt;

use crate::cache::FileCache;
use crate::decode::decode;
use crate::files::{
    covers, day_prefixes, file_key, filter_range, live_files, parse_key, pending_key,
    read_parquet_in, split_by_hour, split_for_files, write_parquet, write_parquet_within,
    FileError, FileName, HourRows, Level, DAY_NS,
};
use crate::hot::HotTable;
use crate::maintenance::{self, Eviction, Limit, Listed, Merge};
use crate::query;
use crate::schema::Table;
use crate::settings::StoreSettings;

/// How often the background tick runs.
pub const TICK: Duration = Duration::from_secs(30);
/// How often the maintenance pass (retention, size caps, merges) runs, in
/// milliseconds.
const MAINTENANCE_EVERY_MS: u64 = 3_600_000;
/// Most compressed file bytes one query may read. Files another replica
/// wrote its rows to for this query are left out when they would pass it;
/// any other file refuses the query.
pub const MAX_QUERY_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Most decoded bytes of rows one merge may hold, and so the most one
/// written file decodes to: the merge holds them twice (as read and
/// merged), so this is half of the largest query budget. A query's own
/// budget is the `query_memory_mib` setting (compressed files can expand
/// many times over, and DataFusion's memory cap does not count its
/// inputs).
pub const MAX_MERGE_DECODED_BYTES: usize = 128 * 1024 * 1024;
/// While a page-out is in flight, a table may hold this many times its
/// memory cap before the oldest pending rows are dropped anyway.
const HARD_CAP_FACTOR: usize = 4;
/// How often [`Store::flush`] looks again while a page-out is in flight.
const FLUSH_POLL: Duration = Duration::from_millis(20);
/// Longest a query may run, inside the host's 30-second call deadline, so
/// a runaway query stops rather than hold up the batches behind it.
pub const QUERY_DEADLINE: Duration = Duration::from_secs(25);
/// The answer to a query that ran past [`QUERY_DEADLINE`].
pub(crate) fn past_deadline() -> PluginError {
    PluginError::new(
        PluginErrorCode::DeadlineExceeded,
        "the query ran past its deadline; narrow it",
    )
}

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

/// A fresh id for file keys: 64 random bits, so two replicas that start in
/// the same instant still write and mark their files apart (a writer's id),
/// and no two attempts at a merge write the same key. The bits come from
/// the standard library's per-process hash keys, which it seeds from the
/// operating system's random source.
#[must_use]
pub fn random_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(now_ms());
    hasher.write_u32(std::process::id());
    hasher.finish()
}

/// The length of `bytes`, as a file key names it.
fn length(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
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
    /// This process's writer id in file keys: random, see
    /// [`random_id`].
    writer: u64,
    /// The next file sequence number.
    seq: Cell<u64>,
    /// When the maintenance pass last ran, in milliseconds since the epoch.
    last_maintenance_ms: Cell<u64>,
    /// Per table, the keys the last pass found covered by a merged file (or
    /// short), with when a pass first did; a later pass deletes those still
    /// so once the grace has passed ([`maintenance::COVERED_GRACE_NS`]).
    covered: RefCell<BTreeMap<Table, maintenance::Seen>>,
    /// Copies of recent files on local disk.
    cache: FileCache,
    /// Why the last page-out failed; cleared by the next that succeeds.
    page_out_error: RefCell<Option<String>>,
    /// Why the last maintenance pass failed; cleared by the next that
    /// succeeds.
    maintenance_error: RefCell<Option<String>>,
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
            page_out_error: RefCell::new(None),
            maintenance_error: RefCell::new(None),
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
        let settings = self.settings.get();
        let cap = settings.memory_bytes();
        let full = {
            let mut hot = self.hot.borrow_mut();
            let entry = hot.entry(table).or_default();
            entry.push(rows, now);
            entry.bytes() > cap
        };
        if full && settings.memory_only {
            // Nothing is written: past the cap the oldest rows go.
            if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
                entry.shed_to(cap);
            }
        } else if full {
            // Write early rather than drop; drop the oldest only if that
            // fails. While a page-out is already in flight its outcome is
            // not known yet, so the rows stay (up to a hard ceiling): a
            // handoff waiting on that write must find them.
            let busy = self
                .hot
                .borrow()
                .get(&table)
                .is_some_and(HotTable::is_paging);
            let shed_to = if busy {
                Some(cap.saturating_mul(HARD_CAP_FACTOR))
            } else {
                self.page_out(table, now).await.err().map(|_| cap)
            };
            if let Some(limit) = shed_to {
                if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
                    entry.shed_to(limit);
                }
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
        let mut paging = Paging {
            store: self,
            table,
            now,
            unwritten: Some(batches),
        };
        let result = self.write_files(table, &mut paging).await;
        paging.end();
        *self.page_out_error.borrow_mut() = result.as_ref().err().cloned();
        result
    }

    /// Writes the rows `paging` holds as one file of `table` per hour,
    /// oldest first, leaving in `paging` the rows of the files not written
    /// yet.
    ///
    /// # Errors
    ///
    /// Why a file could not be written.
    async fn write_files(&self, table: Table, paging: &mut Paging<'_>) -> Result<(), String> {
        let batches = paging.unwritten.clone().unwrap_or_default();
        let bucket = self.bucket()?;
        // Each file must decode within what a merge, and so a query, may
        // hold, however much memory the table was given.
        let hours = split_for_files(table, &batches, MAX_MERGE_DECODED_BYTES)
            .map_err(|err| err.to_string())?;
        let mut files = Vec::with_capacity(hours.len());
        for rows in hours {
            let seq = self.seq.get();
            self.seq.set(seq.saturating_add(1));
            let bytes = write_parquet(&rows.batch).map_err(|err| err.to_string())?;
            let key = file_key(
                table,
                &rows,
                self.writer,
                seq,
                Level::Raw,
                0,
                length(&bytes),
            );
            files.push((key, bytes, rows.batch));
        }
        if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
            entry.set_paging_keys(files.iter().map(|(key, _, _)| key.clone()).collect());
        }
        // From here on the rows wait file by file: each leaves as its file
        // is written.
        paging.unwritten = Some(files.iter().map(|(_, _, rows)| rows.clone()).collect());
        for (key, bytes, _) in files {
            self.put_file(bucket.as_ref(), &key, bytes).await?;
            if let Some(unwritten) = &mut paging.unwritten {
                if !unwritten.is_empty() {
                    unwritten.remove(0);
                }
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
        let expected = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let body = Box::pin(std::io::Cursor::new(bytes));
        let written = bucket.put(key, body, options).await.map_err(|err| {
            self.cache.remove(key);
            format!("could not write {key}: {err}")
        })?;
        if written.bytes_written != expected {
            // The key names the full length, so a short object left behind
            // is read by nothing and the maintenance pass removes it; delete
            // it now when the bucket lets us.
            self.cache.remove(key);
            let deleted = match bucket.delete(key).await {
                Ok(()) => String::new(),
                Err(err) => format!(", and could not delete it: {err}"),
            };
            return Err(format!(
                "the bucket took {} of {expected} bytes of {key}{deleted}",
                written.bytes_written
            ));
        }
        Ok(())
    }

    /// Reads and decodes one file of `table`, keeping the rows in `keep`
    /// ([`read_parquet_in`]), from the cache when it has a good copy.
    ///
    /// A copy is cached only once it decodes (or is refused only for its
    /// size, which says nothing against the bytes), and a cached copy that
    /// does not decode is dropped and the bucket read instead, so one bad
    /// read never sticks.
    ///
    /// # Errors
    ///
    /// [`ReadError::Bucket`] when the bucket could not be read,
    /// [`ReadError::File`] when the file does not decode within `budget`.
    async fn read_rows(
        &self,
        bucket: &dyn Destination,
        table: Table,
        key: &str,
        budget: &mut usize,
        keep: Option<(i64, i64)>,
    ) -> Result<Vec<RecordBatch>, ReadError> {
        if let Some(bytes) = self.cache.get(key) {
            let mut left = *budget;
            match read_parquet_in(table, key, bytes, &mut left, keep) {
                Ok(batches) => {
                    *budget = left;
                    return Ok(batches);
                }
                Err(err) if err.is_too_large() => return Err(ReadError::File(err)),
                Err(_) => self.cache.remove(key),
            }
        }
        let bytes = read_object(bucket, key).await.map_err(ReadError::Bucket)?;
        let read = read_parquet_in(table, key, bytes.clone(), budget, keep);
        if read.as_ref().map_or_else(FileError::is_too_large, |_| true) {
            self.cache.put(key, &bytes);
        }
        read.map_err(ReadError::File)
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
        if self.settings.get().memory_only {
            // Nothing to write or tidy: `receive` keeps memory under its cap.
            return;
        }
        self.page_out_due(now).await;
        if now.saturating_sub(self.last_maintenance_ms.get()) >= MAINTENANCE_EVERY_MS {
            self.last_maintenance_ms.set(now);
            let result = self.maintain(now).await;
            *self.maintenance_error.borrow_mut() = result.err();
            // Merges read whole hours: hand their memory back too.
            crate::memory::release_freed();
        }
    }

    /// Pages out each table that is due at `now` (old enough or past its
    /// soft memory cap). When that write fails, what is past the memory cap
    /// is dropped; while another page-out is in flight, only what is past
    /// [`HARD_CAP_FACTOR`] times it.
    async fn page_out_due(&self, now: u64) {
        let settings = self.settings.get();
        let cap = settings.memory_bytes();
        let max_age = settings.page_out_seconds.saturating_mul(1_000);
        let soft_cap = cap / 4 * 3;
        for table in Table::ALL {
            let due = self
                .hot
                .borrow()
                .get(&table)
                .is_some_and(|hot| hot.due(now, max_age, soft_cap));
            let failed = due && self.page_out(table, now).await.is_err();
            let busy = self
                .hot
                .borrow()
                .get(&table)
                .is_some_and(HotTable::is_paging);
            let limit = if failed && !busy {
                cap
            } else {
                cap.saturating_mul(HARD_CAP_FACTOR)
            };
            if let Some(entry) = self.hot.borrow_mut().get_mut(&table) {
                entry.shed_to(limit);
            }
        }
    }

    /// The maintenance pass at `now`: deletes files past retention, past a
    /// table's size cap, or covered by a merged file (or short) since a pass
    /// at least [`maintenance::COVERED_GRACE_NS`] earlier,
    /// then merges small files of closed hours and rolls old metrics up
    /// (see [`maintenance`]).
    ///
    /// # Errors
    ///
    /// Why listing, reading, writing or deleting failed; the next pass
    /// tries again.
    pub async fn maintain(&self, now: u64) -> Result<MaintenanceReport, String> {
        let bucket = self.bucket()?;
        let mut report = MaintenanceReport::default();
        let mut errors = Vec::new();
        let started = std::time::Instant::now();
        for table in Table::ALL {
            // One table's failure leaves the others to run.
            if let Err(err) = self
                .maintain_table(bucket.as_ref(), table, now, started, &mut report)
                .await
            {
                errors.push(err);
            }
        }
        if errors.is_empty() {
            Ok(report)
        } else {
            Err(errors.join("; "))
        }
    }

    /// The maintenance pass over one table, adding what it did to
    /// `report`. A merge or delete that fails leaves the rest to run; the
    /// files a failed merge read stay live. `now` is when the pass
    /// started (`started` on this process's monotonic clock); the plan
    /// takes the time its listing finished, so a slow earlier table does
    /// not shorten the grace of what this listing first sees.
    ///
    /// # Errors
    ///
    /// Why listing failed, or the first delete or merge that failed.
    async fn maintain_table(
        &self,
        bucket: &dyn Destination,
        table: Table,
        now: u64,
        started: std::time::Instant,
        report: &mut MaintenanceReport,
    ) -> Result<(), String> {
        let settings = self.settings.get();
        let mut first_error = None;
        let prefix = format!("{}/", table.name());
        let listed: Vec<Listed> = list_keys(bucket, &prefix)
            .await?
            .into_iter()
            .filter_map(|(key, size)| {
                let name = parse_key(&key)?;
                (name.table == table).then_some(Listed { key, name, size })
            })
            .collect();
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let now_ns = ms_to_ns(now.saturating_add(elapsed_ms));
        let before = self
            .covered
            .borrow()
            .get(&table)
            .cloned()
            .unwrap_or_default();
        let plan = maintenance::plan(table, &listed, now_ns, &settings, &before);
        // The inputs of this pass's merges are noted by the next pass's
        // listing, which comes after their covering file was published, so
        // the grace before they go counts from then.
        let mut covered = plan.covered;
        for key in &plan.delete {
            match self.delete_file(bucket, key).await {
                Ok(()) => report.deleted += 1,
                Err(err) => {
                    // A cleanup that failed keeps when it was first seen,
                    // so the next pass retries it rather than wait again.
                    if let Some(&seen) = before.get(key) {
                        covered.insert(key.clone(), seen);
                    }
                    first_error.get_or_insert(err);
                }
            }
        }
        for eviction in &plan.evict {
            if let Err(err) = self.evict(bucket, eviction, report).await {
                // The files of it that were covered keep their notes too.
                covered.extend(eviction.files.iter().filter_map(|file| {
                    let noted = before.get(&file.key)?;
                    Some((file.key.clone(), *noted))
                }));
                first_error.get_or_insert(err);
            }
        }
        for merge in &plan.merges {
            match self.merge(bucket, table, merge).await {
                Ok(true) => report.merged += 1,
                Ok(false) => report.skipped += 1,
                Err(err) => {
                    first_error.get_or_insert(err);
                }
            }
            // A pass can take a while; new records keep paging out.
            self.page_out_due(now).await;
        }
        self.covered.borrow_mut().insert(table, covered);
        first_error.map_or(Ok(()), Err)
    }

    /// Deletes the files of `eviction`, one writer's of one hour, covered
    /// files first. A merged file stays when a file it covers could not be
    /// deleted, so the rows of that one are not read again; the next pass
    /// tries both.
    ///
    /// After files went to the size cap the hour is listed once more: a
    /// merge another store ran meanwhile may have read them before they
    /// were deleted and written its file since, which would bring the hour
    /// back. A merge that ends later still finds its inputs gone and takes
    /// its own file back ([`Self::merge`]). Files past retention need no
    /// such look: a merged file of such an hour is past it too, or a query
    /// leaves its old rows out. When such a merged file cannot be deleted,
    /// the hour stays until the cap is passed again: the next pass counts
    /// that file, and the oldest hour goes first.
    ///
    /// # Errors
    ///
    /// The first delete that failed, or why the hour could not be listed.
    async fn evict(
        &self,
        bucket: &dyn Destination,
        eviction: &Eviction,
        report: &mut MaintenanceReport,
    ) -> Result<(), String> {
        let mut first_error = None;
        let mut gone: Vec<&FileName> = Vec::new();
        let mut left: Vec<&FileName> = Vec::new();
        for file in &eviction.files {
            if left.iter().any(|name| covers(&file.name, name)) {
                left.push(&file.name);
                continue;
            }
            match self.delete_file(bucket, &file.key).await {
                Ok(()) => {
                    report.deleted += 1;
                    gone.push(&file.name);
                }
                Err(err) => {
                    left.push(&file.name);
                    first_error.get_or_insert(err);
                }
            }
        }
        let folder = eviction.files.first().map(|file| folder_of(&file.key));
        if let (Limit::Size, Some(folder), false) = (eviction.limit, folder, gone.is_empty()) {
            match list_files(bucket, folder).await {
                Ok(listed) => {
                    let restored = listed.iter().filter(|(_, name)| {
                        gone.iter().any(|file| covers(name, file))
                            && !left.iter().any(|file| covers(name, file))
                            && !left.contains(&name)
                    });
                    for (key, _) in restored {
                        match self.delete_file(bucket, key).await {
                            Ok(()) => report.deleted += 1,
                            Err(err) => {
                                first_error.get_or_insert(err);
                            }
                        }
                    }
                }
                Err(err) => {
                    first_error.get_or_insert(err);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Runs one merge: reads its files, rolls metrics up when it writes an
    /// hourly file, and writes the covering file. The files it read stay
    /// until a later pass deletes them. Returns whether it wrote the file
    /// (not when the rows fall outside the merge's hour, or decode to more
    /// than [`MAX_MERGE_DECODED_BYTES`]: those files stay as they are; nor
    /// when another store deleted an input meanwhile, as retention or the
    /// size cap do, since the merged file would bring its rows back).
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
        let mut budget = MAX_MERGE_DECODED_BYTES;
        for key in &merge.keys {
            match self.read_rows(bucket, table, key, &mut budget, None).await {
                Ok(read) => batches.extend(read),
                Err(ReadError::File(err)) if err.is_too_large() => return Ok(false),
                Err(err) => return Err(err.to_string()),
            }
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
        let bytes = write_parquet(&rows.batch).map_err(|err| err.to_string())?;
        let key = file_key(
            table,
            &rows,
            merge.writer,
            merge.seq,
            merge.level,
            random_id(),
            length(&bytes),
        );
        // The listing the merge was planned from may have missed a file of
        // the hour (one landing while it was paged through), which the
        // merge would cover without holding its rows, or show one another
        // store has since evicted. So it is first written under its
        // pending key, which covers nothing for any store, the hour is
        // listed again with it in place, and only when no file it would
        // cover is missing from its inputs, and no input from the hour, is
        // it written under its final key. Any failure in between leaves
        // just the pending file, which maintenance deletes like a short
        // one.
        let Some(pending) = pending_key(&key) else {
            return Ok(false);
        };
        let Some(merged) = parse_key(&key) else {
            return Ok(false);
        };
        self.put_file(bucket, &pending, bytes.clone()).await?;
        let folder = folder_of(&key);
        let listed = list_files(bucket, folder).await?;
        let names: Vec<FileName> = listed.iter().map(|(_, name)| name.clone()).collect();
        let missed = live_files(&names).live.into_iter().any(|index| {
            let (other, name) = &listed[index];
            covers(&merged, name) && !merge.keys.contains(other)
        });
        let whole = !missed && holds_all(&listed, &merge.keys);
        // Wall time, which keeps counting while the machine sleeps.
        let publishing = std::time::SystemTime::now();
        let written = if whole {
            self.put_file(bucket, &key, bytes).await
        } else {
            Ok(())
        };
        // Best effort: a pending file left behind is deleted by a later
        // pass.
        let _ = self.delete_file(bucket, &pending).await;
        written?;
        if !whole {
            return Ok(false);
        }
        // An eviction that began before the file above was written may not
        // have seen it ([`Self::evict`] looks again after its deletes, and
        // this after its write, so one of the two always does).
        // A file that could not be checked goes too: its inputs, if they
        // are still there, answer for it until a later pass merges them.
        let checked = list_files(bucket, folder).await;
        if checked
            .as_ref()
            .is_ok_and(|listed| holds_all(listed, &merge.keys))
        {
            return Ok(true);
        }
        // Once the grace has passed, another store may have deleted the
        // inputs because this file covers them, so it may hold the only
        // copy of their rows and stays.
        if !inputs_outlive_cover(publishing, std::time::SystemTime::now()) {
            return checked.map(|_| true);
        }
        let deleted = self.delete_file(bucket, &key).await;
        checked?;
        deleted?;
        Ok(false)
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
        let paged_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS).unwrap_or(0);
        if request.paged_out_keys.len() > paged_cap {
            return Err(PluginError::invalid_params(format!(
                "a query carries at most {paged_cap} pagedOutKeys"
            )));
        }
        let answer = self.load_and_run(request, start, end, now).await;
        // The rows and the plan are freed by now, whether the query answered
        // or was refused part way: hand the memory back rather than keep its
        // peak for the life of the guest.
        crate::memory::release_freed();
        answer
    }

    /// Loads the rows a validated query reads, from memory, files and the
    /// other replicas, and runs it over them.
    ///
    /// # Errors
    ///
    /// As [`Self::query`], past validation.
    async fn load_and_run(
        &self,
        request: &ObservabilityQuery,
        start: i64,
        end: i64,
        now: u64,
    ) -> Result<ObservabilityRows, PluginError> {
        let skip: BTreeSet<&str> = request.skip_keys.iter().map(String::as_str).collect();
        let mut tables = BTreeMap::new();
        let settings = self.settings.get();
        let mut budget = ReadBudget::new(settings.query_decoded_bytes());
        let referenced = query::referenced_tables(&request.sql)?;
        let mut handoff = Handoff::new(&request.paged_out_keys);
        // This store's own rows and the files every query reads first, so
        // only the other replicas' rows can be what passes the budget (and
        // the host can ask without them, or this store leaves them out).
        for &table in &referenced {
            let rows = self
                .table_rows(table, start, end, now, &skip, &mut handoff, &mut budget)
                .await?;
            tables.insert(table, rows);
        }
        // The other replicas' rows go through this store's window too, so a
        // row past retention here is left out whether it came inline or in
        // a file.
        for table in referenced {
            let (keep_start, keep_end) = self.window(table, start, end, now);
            let extra = extra_rows(
                table,
                &request.extra_rows,
                keep_start,
                keep_end,
                &mut budget,
            )?;
            tables.entry(table).or_default().extend(extra);
        }
        let omitted_keys = self
            .replica_rows(handoff, (start, end, now), &mut budget, &mut tables)
            .await?;
        let max_rows = usize::try_from(request.max_rows).unwrap_or(usize::MAX);
        let rows = tokio::time::timeout(
            QUERY_DEADLINE,
            query::run_within(
                &request.sql,
                tables,
                max_rows,
                settings.query_operator_bytes(),
            ),
        )
        .await
        .unwrap_or_else(|_| Err(past_deadline()))?;
        Ok(ObservabilityRows {
            omitted_keys,
            ..rows
        })
    }

    /// Reads the files the other replicas wrote their rows to for this
    /// query into `tables`, one `pagedOutKeys` entry after the other. An
    /// entry whose files do not fit what `budget` has left is left out
    /// whole, in every table, so its replica is either read or reported.
    ///
    /// # Arguments
    ///
    /// - `handoff`: the files, as [`Self::table_rows`] set them aside.
    /// - `range`: the query's start and end in nanoseconds, and now in
    ///   milliseconds.
    ///
    /// # Returns
    ///
    /// The entries left out.
    ///
    /// # Errors
    ///
    /// `unavailable` when the bucket cannot be read; `internal` when a file
    /// is not a table's.
    async fn replica_rows(
        &self,
        handoff: Handoff<'_>,
        (start, end, now): (i64, i64, u64),
        budget: &mut ReadBudget,
        tables: &mut BTreeMap<Table, Vec<RecordBatch>>,
    ) -> Result<Vec<String>, PluginError> {
        let mut omitted = Vec::new();
        for (entry, files) in handoff.files {
            if files.is_empty() {
                continue;
            }
            let bucket = self.bucket().map_err(PluginError::unavailable)?;
            let size = files
                .iter()
                .fold(0u64, |sum, file| sum.saturating_add(file.size));
            let file_bytes = budget.file_bytes.saturating_add(size);
            if file_bytes > MAX_QUERY_FILE_BYTES {
                omitted.push(entry.to_string());
                continue;
            }
            let mut left = budget.decoded_left;
            let mut read = Vec::new();
            for file in &files {
                let keep = self.window(file.table, start, end, now);
                match self
                    .read_rows(
                        bucket.as_ref(),
                        file.table,
                        &file.key,
                        &mut left,
                        Some(keep),
                    )
                    .await
                {
                    Ok(batches) => read.push((file.table, batches)),
                    Err(ReadError::File(err)) if err.is_too_large() => {
                        read.clear();
                        omitted.push(entry.to_string());
                        break;
                    }
                    Err(ReadError::Bucket(err)) => return Err(PluginError::unavailable(err)),
                    Err(ReadError::File(err)) => {
                        return Err(PluginError::internal(err.to_string()))
                    }
                }
            }
            if read.is_empty() {
                continue;
            }
            *budget = ReadBudget {
                file_bytes,
                decoded_left: left,
            };
            for (table, batches) in read {
                tables.entry(table).or_default().extend(batches);
            }
        }
        Ok(omitted)
    }

    /// The answer to a query whose rows pass the `query_memory_mib`
    /// setting.
    fn past_query_memory(&self) -> PluginError {
        PluginError::invalid_params(format!(
            "the range's rows decode to more than {} MiB; narrow it",
            self.settings.get().query_memory_mib
        ))
    }

    /// The rows of `table` in `[start, end)`, from memory and files. The
    /// files another replica wrote for this query are not read but set
    /// aside in `handoff`.
    #[allow(clippy::too_many_arguments)]
    async fn table_rows(
        &self,
        table: Table,
        start: i64,
        end: i64,
        now: u64,
        skip: &BTreeSet<&str>,
        handoff: &mut Handoff<'_>,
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
        // Memory, files and what other replicas hand over are all cut to
        // this one window ([`Self::window`]), so a row is either seen
        // wherever it sits or nowhere.
        let (list_start, list_end) = self.window(table, start, end, now);
        let mut rows = Vec::new();
        for batch in &snapshot.batches {
            // Rows from memory are copied for the query, so they count
            // against its budget as decoded file rows do.
            let kept = filter(table, batch, list_start, list_end)?;
            budget.decoded_left = budget
                .decoded_left
                .checked_sub(kept.get_array_memory_size())
                .ok_or_else(|| self.past_query_memory())?;
            rows.push(kept);
        }
        let Ok(bucket) = self.bucket() else {
            return Ok(rows);
        };
        let mut wanted = Vec::new();
        for prefix in day_prefixes(table, list_start, list_end) {
            // An object shorter or longer than its key says is a write that
            // stopped short: it holds fewer rows than it claims, and a
            // merged one would hide the files it was to replace.
            let listed: Vec<(String, u64, FileName)> = list_keys(bucket.as_ref(), &prefix)
                .await
                .map_err(PluginError::unavailable)?
                .into_iter()
                .filter_map(|(key, size)| parse_key(&key).map(|name| (key, size, name)))
                .filter(|(_, size, name)| name.is_complete(*size))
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
                let wanted_file = name.table == table && name.overlaps(list_start, list_end);
                if !wanted_file {
                    continue;
                }
                if !handoff.set_aside(table, key, *size, name) {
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
            // Rows outside the range are dropped as each batch decodes, so
            // only the rows the query keeps count against its budget.
            let read = self
                .read_rows(
                    bucket.as_ref(),
                    table,
                    &key,
                    &mut budget.decoded_left,
                    Some((list_start, list_end)),
                )
                .await;
            match read {
                Ok(batches) => rows.extend(batches),
                Err(ReadError::Bucket(err)) => return Err(PluginError::unavailable(err)),
                Err(ReadError::File(err)) if err.is_too_large() => {
                    return Err(self.past_query_memory())
                }
                Err(ReadError::File(err)) => return Err(PluginError::internal(err.to_string())),
            }
        }
        Ok(rows)
    }

    /// The part of `start..end` a query reads of `table` at `now` (in
    /// milliseconds): no older than the table's retention, and no later
    /// than a day ahead of now. A row outside it is not read from memory,
    /// from files or from another replica. Only the store that answers the
    /// query applies it: a replica that hands rows over keeps to the
    /// request's range, since its clock or settings may differ and the
    /// query skips the files that hold what it handed over.
    fn window(&self, table: Table, start: i64, end: i64, now: u64) -> (i64, i64) {
        let days = i64::try_from(self.settings.get().retention_days(table)).unwrap_or(i64::MAX);
        let now_ns = ms_to_ns(now);
        (
            start.max(now_ns.saturating_sub(days.saturating_mul(DAY_NS))),
            end.min(now_ns.saturating_add(DAY_NS)),
        )
    }

    /// Hands over the rows held in memory for `request` at `now`, as one
    /// Parquet file per table, with the keys of files being written whose
    /// rows they hold. When they do not fit `max_bytes` (or too many files
    /// are in flight) the store pages the tables out instead and answers
    /// [`ObservabilityHotReply::PagedOutFiles`], naming the files.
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
        let next_seq = self.seq.get();
        let mut skip_keys = vec![self.after_mark(next_seq)];
        // The first file that holds rows in memory now, should they be
        // paged out instead: one being written already, or the next.
        let first_seq = {
            let hot = self.hot.borrow();
            wanted
                .iter()
                .filter_map(|table| hot.get(table))
                .flat_map(|hot| hot.snapshot().paging_keys)
                .filter_map(|key| parse_key(&key))
                .map(|name| name.seq)
                .fold(next_seq, u64::min)
        };
        let mut tables = Vec::new();
        // The keys travel in the same message, so they count too.
        let mut total = skip_keys.iter().map(String::len).sum::<usize>();
        let mut fits = total <= cap;
        for &table in &wanted {
            let snapshot = self
                .hot
                .borrow()
                .get(&table)
                .map(HotTable::snapshot)
                .unwrap_or_default();
            // Cut to the request's range alone, not this store's own
            // window: the asker skips the files named here, so every row of
            // theirs it may want has to be in the answer.
            let mut kept = snapshot
                .batches
                .iter()
                .filter_map(|batch| match filter_range(table, batch, start, end) {
                    Ok(rows) if rows.num_rows() == 0 => None,
                    rows => Some(rows),
                })
                .peekable();
            total = snapshot
                .paging_keys
                .iter()
                .fold(total, |sum, key| sum.saturating_add(key.len()));
            skip_keys.extend(snapshot.paging_keys);
            if skip_keys.len() > key_cap || total > cap {
                fits = false;
                break;
            }
            if kept.peek().is_none() {
                continue;
            }
            // Encoding stops once the rows pass what the answer has left.
            let Some(parquet) = write_parquet_within(table, kept, cap - total)
                .map_err(|err| PluginError::internal(err.to_string()))?
            else {
                fits = false;
                break;
            };
            total = total.saturating_add(parquet.len());
            tables.push(ObservabilityHotTable {
                table: table.name().into(),
                parquet,
            });
        }
        if fits {
            return Ok(ObservabilityHotReply::Rows(ObservabilityHotRows {
                tables,
                skip_keys,
            }));
        }
        let shed = |store: &Self| -> u64 {
            let hot = store.hot.borrow();
            wanted
                .iter()
                .filter_map(|table| hot.get(table))
                .map(HotTable::shed_batches)
                .sum()
        };
        // A memory-only store writes no files, so rows that do not fit the
        // answer cannot be paged out for the asker to read instead.
        if self.settings.get().memory_only {
            return Err(PluginError::unavailable(
                "its rows do not fit the answer, and a memory-only store cannot page them out",
            ));
        }
        let shed_before = shed(self);
        for table in &wanted {
            self.flush_table(*table, now)
                .await
                .map_err(PluginError::unavailable)?;
        }
        // Rows dropped while the write ran are in neither memory nor a file,
        // so the answer must not claim they were paged out.
        if shed(self) != shed_before {
            return Err(PluginError::unavailable(
                "memory filled while the rows were written, and some were dropped",
            ));
        }
        let mark = self.after_mark(first_seq);
        // Asked with no room even for the mark, the answer names no file.
        if mark.len() > cap {
            return Ok(ObservabilityHotReply::PagedOut);
        }
        Ok(ObservabilityHotReply::PagedOutFiles(
            ObservabilityPagedOutFiles { keys: vec![mark] },
        ))
    }

    /// The mark that names every file this store wrote from `seq`
    /// on.
    fn after_mark(&self, seq: u64) -> String {
        format!("{HOT_ROWS_AFTER_PREFIX}{:016x}-{seq}", self.writer)
    }

    /// Pages out every table, as the guest stops: waits for a page-out
    /// already in flight, then writes what is still pending, until nothing
    /// is left or a write fails. The caller bounds how long this may take.
    pub async fn flush(&self, now: u64) {
        if self.settings.get().memory_only {
            return;
        }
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
        let memory_only = self.settings.get().memory_only;
        let mut detail = format!("{} KiB in memory", bytes / 1024);
        if memory_only {
            detail = format!("memory only; {detail}");
            if dropped > 0 {
                detail.push_str(&format!("; {dropped} oldest records dropped"));
            }
            drop(hot);
            return HealthOk {
                ok: true,
                detail: message(&detail),
            };
        }
        if dropped > 0 {
            detail.push_str(&format!(
                "; {dropped} records dropped while files could not be written"
            ));
        }
        let error = self
            .page_out_error
            .borrow()
            .iter()
            .chain(self.maintenance_error.borrow().iter())
            .cloned()
            .collect::<Vec<_>>();
        let error = (!error.is_empty()).then(|| error.join("; "));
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

/// A page-out in flight: the rows of the files not written yet. When the
/// page-out ends early (its call was cancelled while a file was being
/// written), dropping it hands those rows back to memory and ends the
/// page-out, so the table never stays marked as paging. The file being
/// written then may also be in the bucket, so its rows can appear twice
/// rather than not at all.
struct Paging<'a> {
    /// The store.
    store: &'a Store,
    /// The table paged out.
    table: Table,
    /// When the page-out started, in milliseconds since the epoch.
    now: u64,
    /// The rows not written yet; `None` once ended.
    unwritten: Option<Vec<RecordBatch>>,
}

impl Paging<'_> {
    /// Ends the page-out, handing what was not written back to memory.
    fn end(&mut self) {
        let Some(unwritten) = self.unwritten.take() else {
            return;
        };
        if let Some(entry) = self.store.hot.borrow_mut().get_mut(&self.table) {
            entry.end_paging(unwritten, self.now);
        }
    }
}

impl Drop for Paging<'_> {
    fn drop(&mut self) {
        self.end();
    }
}

/// What one maintenance pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceReport {
    /// Files deleted.
    pub deleted: usize,
    /// Merged files written.
    pub merged: usize,
    /// Merges left undone because their rows decode to more than
    /// [`MAX_MERGE_DECODED_BYTES`] (or fall outside their hour).
    pub skipped: usize,
}

/// The rows of `table` other stores handed over (`extraRows`), kept to
/// `[start, end)` and counted against `budget`.
///
/// # Errors
///
/// `invalid_params`, starting with [`EXTRA_ROWS_REFUSED`], when an entry
/// names an unknown table, is not a Parquet file in the table's columns,
/// or its rows pass the decoded cap.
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
        // Past the budget or unreadable, the rows are refused with the
        // marker, so the host asks again without them. Only the rows in
        // range count against it.
        let batches = read_parquet_in(
            table,
            "extraRows",
            Bytes::from(entry.parquet.clone()),
            &mut budget.decoded_left,
            Some((start, end)),
        )
        .map_err(|err| PluginError::invalid_params(format!("{EXTRA_ROWS_REFUSED}: {err}")))?;
        rows.extend(batches);
    }
    Ok(rows)
}

/// The `after:<writer>-<seq>` marks among a query's skip keys: from which
/// sequence on each writer's files hold rows another replica
/// already handed over. Keys that are not marks are ignored here.
fn after_marks(skip: &BTreeSet<&str>) -> BTreeMap<u64, u64> {
    let mut marks = BTreeMap::new();
    for key in skip {
        let Some((writer, seq)) = parse_mark(key) else {
            continue;
        };
        let from = marks.entry(writer).or_insert(seq);
        *from = (*from).min(seq);
    }
    marks
}

/// The writer and the first sequence an `after:<writer>-<seq>` mark names;
/// `None` for any other key.
fn parse_mark(key: &str) -> Option<(u64, u64)> {
    let (writer, seq) = key.strip_prefix(HOT_ROWS_AFTER_PREFIX)?.split_once('-')?;
    Some((u64::from_str_radix(writer, 16).ok()?, seq.parse().ok()?))
}

/// One file another replica wrote its rows to for a query.
struct ReplicaFile {
    /// Its table.
    table: Table,
    /// Its key.
    key: String,
    /// Its size in bytes, as listed.
    size: u64,
}

/// The files the other replicas wrote their rows to for one query, by the
/// `pagedOutKeys` entry that names them, in the query's order.
struct Handoff<'a> {
    /// Each entry with its files found so far.
    files: Vec<(&'a str, Vec<ReplicaFile>)>,
}

impl<'a> Handoff<'a> {
    /// The entries of `keys`, each once, with no file found yet.
    fn new(keys: &'a [String]) -> Self {
        let mut seen = BTreeSet::new();
        Self {
            files: keys
                .iter()
                .map(String::as_str)
                .filter(|key| seen.insert(*key))
                .map(|key| (key, Vec::new()))
                .collect(),
        }
    }

    /// Sets the file `key` of `table` aside under the first entry that
    /// names it: the key itself, a mark of its writer, or either of them
    /// for a file this merged one covers (a late record's hour may be
    /// closed already, and so merged before the query lists it).
    ///
    /// # Returns
    ///
    /// Whether an entry names it.
    fn set_aside(&mut self, table: Table, key: &str, size: u64, name: &FileName) -> bool {
        let named = |entry: &str| {
            entry == key
                || parse_mark(entry)
                    .is_some_and(|(writer, from)| name.writer == writer && name.seq >= from)
                || parse_key(entry).is_some_and(|named| covers(name, &named))
        };
        let Some((_, files)) = self.files.iter_mut().find(|(entry, _)| named(entry)) else {
            return false;
        };
        files.push(ReplicaFile {
            table,
            key: key.to_string(),
            size,
        });
        true
    }
}

/// Whether the inputs of a merged file whose write began at `publishing`
/// cannot have been deleted for being covered by it at `now`: no store does
/// so sooner than [`maintenance::COVERED_GRACE_NS`] after it first lists
/// the file. A clock set back answers `false`, which keeps the file.
pub(crate) fn inputs_outlive_cover(
    publishing: std::time::SystemTime,
    now: std::time::SystemTime,
) -> bool {
    now.duration_since(publishing).is_ok_and(|elapsed| {
        i64::try_from(elapsed.as_nanos()).is_ok_and(|ns| ns < maintenance::COVERED_GRACE_NS)
    })
}

/// One hour's `batch` with its row range, `None` when it holds no rows.
fn hour_rows(table: Table, hour_ns: i64, batch: RecordBatch) -> Option<HourRows> {
    let mut hours = split_by_hour(table, &[batch]).ok()?.into_iter();
    let rows = hours.next()?;
    // A merge reads one hour's files, so every row falls in that hour.
    (rows.hour_ns == hour_ns && hours.next().is_none()).then_some(rows)
}

/// What one query has read so far, against its caps.
struct ReadBudget {
    /// Compressed bytes of the files it will read.
    file_bytes: u64,
    /// Decoded bytes it may still hold, of the store's `query_memory_mib`.
    decoded_left: usize,
}

impl ReadBudget {
    /// A budget of `decoded` bytes of rows and no files read yet.
    fn new(decoded: usize) -> Self {
        Self {
            file_bytes: 0,
            decoded_left: decoded,
        }
    }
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

/// Why [`Store::read_rows`] could not read a file.
#[derive(Debug)]
enum ReadError {
    /// The bucket could not be read.
    Bucket(String),
    /// The bytes did not decode, or decode past the budget.
    File(FileError),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bucket(err) => f.write_str(err),
            Self::File(err) => write!(f, "{err}"),
        }
    }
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

/// The folder of `key`: everything up to and with its last slash.
fn folder_of(key: &str) -> &str {
    key.rsplit_once('/')
        .map_or("", |(folder, _)| &key[..=folder.len()])
}

/// The whole files the store wrote under `prefix` (no short object and no
/// pending merge), with what their keys say.
///
/// # Errors
///
/// Why the bucket could not be listed.
async fn list_files(
    bucket: &dyn Destination,
    prefix: &str,
) -> Result<Vec<(String, FileName)>, String> {
    Ok(list_keys(bucket, prefix)
        .await?
        .into_iter()
        .filter_map(|(key, size)| {
            let name = parse_key(&key).filter(|name| name.is_complete(size))?;
            Some((key, name))
        })
        .collect())
}

/// Whether every one of `keys` is among the `listed` files.
fn holds_all(listed: &[(String, FileName)], keys: &[String]) -> bool {
    keys.iter()
        .all(|key| listed.iter().any(|(other, _)| other == key))
}

/// Reads all of `key`, refusing a body longer or shorter than the length
/// its name records, so a read never buffers more than the store admitted
/// from the listing.
///
/// # Errors
///
/// Why the bucket could not be read, a key the store never writes, or a
/// body of another length.
async fn read_object(bucket: &dyn Destination, key: &str) -> Result<Bytes, String> {
    let expected = parse_key(key)
        .ok_or_else(|| format!("could not read {key}: not a file the store writes"))?
        .bytes;
    let read = bucket
        .get(key, None)
        .await
        .map_err(|err| format!("could not read {key}: {err}"))?;
    let mut bytes = Vec::new();
    read.body
        .take(expected.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(|err| format!("could not read {key}: {err}"))?;
    if u64::try_from(bytes.len()).ok() != Some(expected) {
        return Err(format!(
            "could not read {key}: its body is not the {expected} bytes its name records"
        ));
    }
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

    async fn data_points(
        &self,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        Ok(self.0.receive(Table::DataPoints, &batch, now_ms()).await)
    }

    async fn query(&self, request: ObservabilityQuery) -> Result<ObservabilityRows, PluginError> {
        self.0.query(&request, now_ms()).await
    }

    async fn hot_rows(
        &self,
        request: ObservabilityHotRequest,
    ) -> Result<ObservabilityHotReply, PluginError> {
        // In a task of its own: the asking node stops waiting after some
        // seconds, and a page-out dropped there could leave a file whose
        // rows are still in memory, to be written and counted twice. This
        // way the write finishes and the next query reads the file.
        let store = Rc::clone(&self.0);
        tokio::task::spawn_local(async move { store.hot_rows(&request, now_ms()).await })
            .await
            .unwrap_or_else(|err| Err(PluginError::internal(err.to_string())))
    }
}
