//! Parquet files in the store's bucket: their keys, contents and ranges.
//!
//! A file holds the rows of one table from one hour, written zstd
//! compressed, under
//! `<table>/<yyyy>/<mm>/<dd>/<hh>/<first>-<last>-<writer>-<seq>-<bytes>[-<level>[p]].parquet`,
//! where `first` and `last` are the oldest and newest row times in
//! nanoseconds (20 digits, so keys sort by time), `writer` and `seq`
//! keep two processes' files apart and `bytes` is the file's length. A
//! query lists only the days it reads and skips files whose range misses
//! it, so the store needs no index.
//!
//! Buckets have no rename, so a write that stops short can leave an object
//! under its final key. Its listed size then differs from the length its
//! key names, and every store, this one after a restart included, treats
//! it as incomplete ([`FileName::is_complete`]): nothing reads it, and a
//! merged one covers nothing.
//!
//! A page-out writes raw files (no level). The hourly maintenance pass
//! merges one writer's files of a closed hour into one file: `c`
//! (compacted) keeps every row, `h` (hourly) holds metrics rolled up to one
//! point per series and hour. A merged file with sequence number `S`
//! covers every file of its writer and hour numbered `S` or lower, so a
//! query reads it instead of them ([`live_files`]). A merge is first
//! written under its pending key (the level followed by `p`, see
//! [`pending_key`]), which is never complete, so it is read by nothing
//! and covers nothing; only once a fresh listing of the hour shows that it
//! missed no file does the store write it again under its final key. A
//! store that fails or stops in between leaves only a pending file, which
//! maintenance deletes like a short one. A later pass deletes
//! what it covers once a pass's listing has shown it covered for at least
//! [`crate::maintenance::COVERED_GRACE_NS`], after any query that listed
//! the old files has finished. Everything here is sans-IO.

use bytes::Bytes;
use chrono::{DateTime, Datelike, Timelike, Utc};
use datafusion::arrow::array::{AsArray, BooleanArray, UInt32Array};
use datafusion::arrow::compute::{concat_batches, filter_record_batch, take_record_batch};
use datafusion::arrow::datatypes::TimestampNanosecondType;
use datafusion::arrow::error::ArrowError;
use datafusion::arrow::record_batch::RecordBatch;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::errors::ParquetError;
use parquet::file::metadata::RowGroupMetaData;
use parquet::file::properties::WriterProperties;
use parquet::file::statistics::Statistics;

use crate::schema::Table;

/// Nanoseconds in one hour.
pub const HOUR_NS: i64 = 3_600_000_000_000;
/// Nanoseconds in one day.
pub const DAY_NS: i64 = 24 * HOUR_NS;
/// The file name suffix.
const SUFFIX: &str = ".parquet";

/// Why a file could not be written or read.
#[derive(Debug)]
pub enum FileError {
    /// Arrow refused the rows.
    Arrow(ArrowError),
    /// Parquet could not encode or decode the file.
    Parquet(ParquetError),
    /// The file's columns are not the table's.
    Schema(String),
    /// The file's page headers are malformed or declare more than the read
    /// may hold.
    Pages(crate::pages::PageError),
    /// The rows decode to more bytes than the read may hold.
    TooLarge,
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Arrow(err) => write!(f, "{err}"),
            Self::Parquet(err) => write!(f, "{err}"),
            Self::Schema(key) => write!(f, "{key} does not hold the table's columns"),
            Self::Pages(err) => write!(f, "{err}"),
            Self::TooLarge => write!(f, "the rows decode to more than this read may hold"),
        }
    }
}

impl std::error::Error for FileError {}

impl From<ArrowError> for FileError {
    fn from(err: ArrowError) -> Self {
        Self::Arrow(err)
    }
}

impl FileError {
    /// Whether the read was refused for its size rather than its bytes:
    /// the file may be fine, only too large for what the caller may hold.
    #[must_use]
    pub fn is_too_large(&self) -> bool {
        matches!(
            self,
            Self::TooLarge | Self::Pages(crate::pages::PageError::TooLarge(_))
        )
    }
}

impl From<ParquetError> for FileError {
    fn from(err: ParquetError) -> Self {
        Self::Parquet(err)
    }
}

/// How far a file's rows were merged; later levels win a tie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Written by a page-out, as the rows arrived.
    Raw,
    /// One writer's files of one hour merged, every row kept: `c`.
    Compacted,
    /// One writer's metric points of one hour rolled up to one point per
    /// series: `h`.
    Hourly,
}

impl Level {
    /// The key's level suffix, `None` for a raw file.
    #[must_use]
    pub fn suffix(self) -> Option<&'static str> {
        match self {
            Self::Raw => None,
            Self::Compacted => Some("c"),
            Self::Hourly => Some("h"),
        }
    }

    /// Reads a level suffix; `None` for any other text.
    #[must_use]
    pub fn from_suffix(text: &str) -> Option<Self> {
        match text {
            "c" => Some(Self::Compacted),
            "h" => Some(Self::Hourly),
            _ => None,
        }
    }
}

/// What a file's key says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileName {
    /// The table the file holds.
    pub table: Table,
    /// The oldest row time, in nanoseconds since the Unix epoch.
    pub first_ns: i64,
    /// The newest row time, in nanoseconds since the Unix epoch.
    pub last_ns: i64,
    /// The id of the store process that wrote the file.
    pub writer: u64,
    /// The file's sequence number within its writer; a merged file takes
    /// the highest number it covers.
    pub seq: u64,
    /// How far its rows were merged.
    pub level: Level,
    /// The file's length in bytes, as written.
    pub bytes: u64,
    /// Whether this is a merge written under its pending key, before the
    /// store checked that it missed no file: never complete.
    pub pending: bool,
}

impl FileName {
    /// Whether any row may fall in `[start_ns, end_ns)`.
    #[must_use]
    pub fn overlaps(&self, start_ns: i64, end_ns: i64) -> bool {
        self.last_ns >= start_ns && self.first_ns < end_ns
    }

    /// The start of the hour the file's rows fall in, in nanoseconds.
    #[must_use]
    pub fn hour_ns(&self) -> i64 {
        self.first_ns.div_euclid(HOUR_NS) * HOUR_NS
    }

    /// Whether an object the bucket lists at `size` bytes holds the whole
    /// file; a short write leaves one that does not, which is read by
    /// nothing and covers nothing. A pending merge is never complete.
    #[must_use]
    pub fn is_complete(&self, size: u64) -> bool {
        !self.pending && size == self.bytes
    }
}

/// One hour's rows, ready to write.
#[derive(Debug)]
pub struct HourRows {
    /// The start of the hour, in nanoseconds since the Unix epoch.
    pub hour_ns: i64,
    /// The oldest row time.
    pub first_ns: i64,
    /// The newest row time.
    pub last_ns: i64,
    /// The rows.
    pub batch: RecordBatch,
}

/// The UTC date and hour of `ns`, as a key's folders spell them.
fn hour_folder(table: Table, ns: i64) -> String {
    let at = DateTime::<Utc>::from_timestamp_nanos(ns);
    format!(
        "{}/{:04}/{:02}/{:02}/{:02}/",
        table.name(),
        at.year(),
        at.month(),
        at.day(),
        at.hour()
    )
}

/// The key of a file of `rows` written by `writer` as its `seq`th, at
/// `level`, `bytes` long.
#[must_use]
pub fn file_key(
    table: Table,
    rows: &HourRows,
    writer: u64,
    seq: u64,
    level: Level,
    bytes: u64,
) -> String {
    let level = level
        .suffix()
        .map_or_else(String::new, |suffix| format!("-{suffix}"));
    format!(
        "{}{:020}-{:020}-{writer:016x}-{seq:08}-{bytes}{level}{SUFFIX}",
        hour_folder(table, rows.hour_ns),
        rows.first_ns.max(0),
        rows.last_ns.max(0),
    )
}

/// The pending key of the merged file whose final key is `key`: its level
/// followed by `p` ([`FileName::pending`]).
///
/// # Returns
///
/// `None` unless `key` is the final key of a merged file.
#[must_use]
pub fn pending_key(key: &str) -> Option<String> {
    let name = parse_key(key)?;
    if name.pending || name.level == Level::Raw {
        return None;
    }
    let stem = key.strip_suffix(SUFFIX)?;
    Some(format!("{stem}p{SUFFIX}"))
}

/// Reads a file's key; `None` for a key the store did not write.
#[must_use]
pub fn parse_key(key: &str) -> Option<FileName> {
    let (table, rest) = key.split_once('/')?;
    let table = Table::from_name(table)?;
    let name = rest.rsplit('/').next()?.strip_suffix(SUFFIX)?;
    let mut parts = name.split('-');
    let first_ns = parts.next()?.parse().ok()?;
    let last_ns = parts.next()?.parse().ok()?;
    let writer = u64::from_str_radix(parts.next()?, 16).ok()?;
    let seq = parts.next()?.parse().ok()?;
    let bytes = parts.next()?.parse().ok()?;
    let (level, pending) = match parts.next() {
        None => (Level::Raw, false),
        Some(suffix) => match suffix.strip_suffix('p') {
            Some(level) => (Level::from_suffix(level)?, true),
            None => (Level::from_suffix(suffix)?, false),
        },
    };
    if parts.next().is_some() {
        return None;
    }
    (first_ns <= last_ns).then_some(FileName {
        table,
        first_ns,
        last_ns,
        writer,
        seq,
        level,
        bytes,
        pending,
    })
}

/// Which listed files a query reads and which a merged file covers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Indexes of the files to read, in listing order.
    pub live: Vec<usize>,
    /// Indexes of the files a merged file covers, in listing order.
    pub covered: Vec<usize>,
}

/// How a file ranks among its writer's files of the hour: by sequence
/// number, then level, then (between two merged files of the same number
/// and level, which two stores merging at once can write) the one reaching
/// back furthest, then its last row and length, so exactly one wins.
type Rank = (u64, Level, std::cmp::Reverse<i64>, i64, u64);

/// The rank of `name`.
fn rank(name: &FileName) -> Rank {
    (
        name.seq,
        name.level,
        std::cmp::Reverse(name.first_ns),
        name.last_ns,
        name.bytes,
    )
}

/// Splits `names` into the files to read and the files merged files
/// cover: within one writer and hour, the merged file with the highest
/// rank (sequence number, then level, then the earliest first time, the
/// latest last time and the length) covers every other file ranked lower,
/// so of two merged files with the same sequence number and level only one
/// is read. A pending merge covers nothing (callers leave it out anyway,
/// as incomplete).
#[must_use]
pub fn live_files(names: &[FileName]) -> Coverage {
    let mut cover: std::collections::HashMap<(Table, i64, u64), Rank> =
        std::collections::HashMap::new();
    for name in names {
        if name.level == Level::Raw || name.pending {
            continue;
        }
        let entry = cover
            .entry((name.table, name.hour_ns(), name.writer))
            .or_insert_with(|| rank(name));
        *entry = (*entry).max(rank(name));
    }
    let mut coverage = Coverage::default();
    for (index, name) in names.iter().enumerate() {
        let covered = cover
            .get(&(name.table, name.hour_ns(), name.writer))
            .is_some_and(|best| rank(name) < *best);
        if covered {
            coverage.covered.push(index);
        } else {
            coverage.live.push(index);
        }
    }
    coverage
}

/// Whether `merged` covers `other`: both are of one writer, table and hour,
/// and `merged` is a merged file that ranks higher ([`live_files`]).
#[must_use]
pub fn covers(merged: &FileName, other: &FileName) -> bool {
    merged.level != Level::Raw
        && !merged.pending
        && merged.table == other.table
        && merged.writer == other.writer
        && merged.hour_ns() == other.hour_ns()
        && rank(other) < rank(merged)
}

/// The day folders a query of `[start_ns, end_ns)` lists, oldest first.
#[must_use]
pub fn day_prefixes(table: Table, start_ns: i64, end_ns: i64) -> Vec<String> {
    let mut prefixes = Vec::new();
    if end_ns <= start_ns {
        return prefixes;
    }
    let mut day = start_ns.div_euclid(DAY_NS) * DAY_NS;
    while day < end_ns {
        let at = DateTime::<Utc>::from_timestamp_nanos(day);
        prefixes.push(format!(
            "{}/{:04}/{:02}/{:02}/",
            table.name(),
            at.year(),
            at.month(),
            at.day()
        ));
        day = day.saturating_add(DAY_NS);
    }
    prefixes
}

/// The table's time column of `batch`, in nanoseconds.
fn times(table: Table, batch: &RecordBatch) -> Result<Vec<i64>, FileError> {
    let column = batch
        .column_by_name(table.time_column())
        .ok_or_else(|| FileError::Schema(table.name().into()))?;
    let column = column
        .as_primitive_opt::<TimestampNanosecondType>()
        .ok_or_else(|| FileError::Schema(table.name().into()))?;
    Ok(column.values().to_vec())
}

/// Splits batches of one table into one batch per hour, oldest first.
///
/// # Errors
///
/// [`FileError::Arrow`] when the batches do not share the table's schema.
pub fn split_by_hour(table: Table, batches: &[RecordBatch]) -> Result<Vec<HourRows>, FileError> {
    let all = concat_batches(&table.schema(), batches)?;
    let times = times(table, &all)?;
    let mut hours: std::collections::BTreeMap<i64, Vec<u32>> = std::collections::BTreeMap::new();
    for (row, time) in times.iter().enumerate() {
        let row = u32::try_from(row).map_err(|_| FileError::Schema(table.name().into()))?;
        hours
            .entry(time.div_euclid(HOUR_NS) * HOUR_NS)
            .or_default()
            .push(row);
    }
    let mut out = Vec::with_capacity(hours.len());
    for (hour_ns, rows) in hours {
        let (mut first_ns, mut last_ns) = (i64::MAX, i64::MIN);
        for row in &rows {
            let time = times[usize::try_from(*row).unwrap_or(usize::MAX)];
            first_ns = first_ns.min(time);
            last_ns = last_ns.max(time);
        }
        let batch = take_record_batch(&all, &UInt32Array::from(rows))?;
        out.push(HourRows {
            hour_ns,
            first_ns,
            last_ns,
            batch,
        });
    }
    Ok(out)
}

/// Splits `batches` into the files a page-out writes: one per hour, and
/// an hour holding more than half of `max_bytes` in memory halved by rows,
/// again and again, until each run of rows holds at most half of it (or is
/// a single row), so every file decodes back to well under `max_bytes`
/// even when a few large rows sit among many small ones.
///
/// # Errors
///
/// As [`split_by_hour`].
pub fn split_for_files(
    table: Table,
    batches: &[RecordBatch],
    max_bytes: usize,
) -> Result<Vec<HourRows>, FileError> {
    let target = (max_bytes / 2).max(1);
    let mut out = Vec::new();
    for hour in split_by_hour(table, batches)? {
        let rows = hour.batch.num_rows();
        // Halves a piece by rows until each one's own bytes fit, so rows
        // much larger than their neighbours end up split apart too.
        let mut pending = vec![(0usize, rows, hour.batch.get_array_memory_size())];
        let mut pieces = Vec::new();
        while let Some((start, len, size)) = pending.pop() {
            if size <= target || len <= 1 {
                pieces.push((start, len));
                continue;
            }
            let half = len / 2;
            for (from, count) in [(start, half), (start + half, len - half)] {
                let piece = compact(table, &hour.batch, from, count)?;
                pending.push((from, count, piece.get_array_memory_size()));
            }
        }
        if pieces.len() == 1 {
            out.push(hour);
            continue;
        }
        pieces.sort_unstable();
        for (start, len) in pieces {
            let batch = compact(table, &hour.batch, start, len)?;
            let times = times(table, &batch)?;
            out.push(HourRows {
                hour_ns: hour.hour_ns,
                first_ns: times.iter().copied().min().unwrap_or(hour.first_ns),
                last_ns: times.iter().copied().max().unwrap_or(hour.last_ns),
                batch,
            });
        }
    }
    Ok(out)
}

/// A compact copy of `len` rows of `batch` from `start`, so its size is
/// its own rows' (a slice would report the whole batch's buffers).
fn compact(
    table: Table,
    batch: &RecordBatch,
    start: usize,
    len: usize,
) -> Result<RecordBatch, FileError> {
    let indexes = (start..start + len)
        .map(|row| u32::try_from(row).map_err(|_| FileError::Schema(table.name().into())))
        .collect::<Result<Vec<u32>, FileError>>()?;
    Ok(take_record_batch(batch, &UInt32Array::from(indexes))?)
}

/// The bytes every page of `file` decompresses to, read with the Parquet
/// crate's own page reader rather than [`crate::pages`]: an independent
/// count the fuzz oracle holds the page check to. `None` when the reader
/// cannot walk the file.
///
/// Only call it on a file [`read_parquet`] accepted: the reader allocates
/// what the headers declare, which that check has already bounded.
#[must_use]
pub fn reader_page_bytes(file: &Bytes) -> Option<usize> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    let reader = SerializedFileReader::new(file.clone()).ok()?;
    let mut total = 0usize;
    for index in 0..reader.num_row_groups() {
        let row_group = reader.get_row_group(index).ok()?;
        for column in 0..row_group.num_columns() {
            let mut pages = row_group.get_column_page_reader(column).ok()?;
            while let Some(page) = pages.get_next_page().ok()? {
                total = total.checked_add(page.buffer().len())?;
            }
        }
    }
    Some(total)
}

/// What the page headers of `file` declare, as [`read_parquet`] checks it
/// against `budget` before decoding.
///
/// # Errors
///
/// [`FileError::Parquet`] when the footer does not parse,
/// [`FileError::Pages`] as [`crate::pages::check_pages`].
pub fn declared_pages(
    file: &Bytes,
    budget: usize,
) -> Result<crate::pages::DeclaredPages, FileError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(file.clone())?;
    let every: Vec<usize> = (0..builder.metadata().num_row_groups()).collect();
    crate::pages::check_pages(file, builder.metadata(), &every, budget).map_err(FileError::Pages)
}

/// Decoded bytes the store aims to keep one row group of a file under, so
/// a query that reads a few rows of a large hour decodes only the row
/// groups that hold them, within the smallest `query_memory_mib`.
pub const ROW_GROUP_BYTES: usize = 2 * 1024 * 1024;

/// Encodes one batch as a zstd-compressed Parquet file, in row groups of
/// at most [`ROW_GROUP_BYTES`] of values each, measured row by row (text
/// lengths plus fixed widths; a row larger than that gets a group of its
/// own).
///
/// # Errors
///
/// [`FileError::Parquet`] when the writer fails.
pub fn write_parquet(batch: &RecordBatch) -> Result<Vec<u8>, FileError> {
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::try_new(3)?))
        .build();
    let mut out = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut out, batch.schema(), Some(properties))?;
    let mut start = 0;
    let mut group_bytes = 0usize;
    for (row, size) in row_sizes(batch).into_iter().enumerate() {
        if row > start && group_bytes.saturating_add(size) > ROW_GROUP_BYTES {
            writer.write(&batch.slice(start, row - start))?;
            writer.flush()?;
            start = row;
            group_bytes = 0;
        }
        group_bytes = group_bytes.saturating_add(size);
    }
    if batch.num_rows() > start {
        writer.write(&batch.slice(start, batch.num_rows() - start))?;
    }
    writer.close()?;
    Ok(out)
}

/// Most rows in one decoded batch.
const BATCH_ROWS: usize = 1024;

/// Decodes a Parquet file of `table`, holding at most `budget` bytes of
/// decoded rows: the page headers are checked against it before anything
/// is decoded ([`crate::pages`]), batches are kept small enough that one
/// cannot pass it by much (a row of a dictionary page may repeat its
/// largest value), and decoding stops at the first batch that passes it.
/// `budget` is left with what remains.
///
/// The footer's column chunk ranges are checked against the file before
/// any page is read: the `parquet` reader panics on a negative offset or
/// size, and a file in the bucket is not trusted.
///
/// # Errors
///
/// [`FileError::Parquet`] when the bytes are not Parquet or a column
/// chunk lies outside the file,
/// [`FileError::Schema`] when its columns are not the table's,
/// [`FileError::Pages`] when its page headers are malformed or declare too
/// much, and [`FileError::TooLarge`] when its rows pass `budget`.
pub fn read_parquet(
    table: Table,
    key: &str,
    bytes: Bytes,
    budget: &mut usize,
) -> Result<Vec<RecordBatch>, FileError> {
    read_parquet_in(table, key, bytes, budget, None)
}

/// [`read_parquet`], keeping only the rows whose time is in `keep`
/// (`[start, end)` in nanoseconds; `None` keeps every row). Row groups
/// whose time statistics lie outside `keep` are not read at all, and the
/// page check covers only the row groups read, so a narrow query over a
/// large file decodes only the row groups that may hold its rows. Each
/// batch is cut to its kept rows before it counts against `budget`, so
/// the query holds only what it keeps (one batch at a time is decoded
/// whole).
///
/// # Errors
///
/// As [`read_parquet`], and [`FileError::Arrow`] when filtering fails.
pub fn read_parquet_in(
    table: Table,
    key: &str,
    bytes: Bytes,
    budget: &mut usize,
    keep: Option<(i64, i64)>,
) -> Result<Vec<RecordBatch>, FileError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(bytes.clone())?;
    if builder.schema().fields() != table.schema().fields() {
        return Err(FileError::Schema(key.into()));
    }
    for row_group in builder.metadata().row_groups() {
        for column in row_group.columns() {
            if !chunk_in_file(
                column.dictionary_page_offset(),
                column.data_page_offset(),
                column.compressed_size(),
                bytes.len(),
            ) {
                return Err(FileError::Parquet(ParquetError::General(format!(
                    "{key} has a column chunk outside the file"
                ))));
            }
        }
    }
    let row_groups: Vec<usize> = builder
        .metadata()
        .row_groups()
        .iter()
        .enumerate()
        .filter(|(_, group)| keep.is_none_or(|range| may_hold(table, group, range)))
        .map(|(index, _)| index)
        .collect();
    let declared = crate::pages::check_pages(&bytes, builder.metadata(), &row_groups, *budget)
        .map_err(FileError::Pages)?;
    // Each column may repeat its whole dictionary in every row, so the
    // rows of one batch, times every dictionary together, fit the budget.
    let batch_rows = match declared.dictionary_bytes {
        0 => BATCH_ROWS,
        dictionaries => (*budget / dictionaries).clamp(1, BATCH_ROWS),
    };
    let reader = builder
        .with_row_groups(row_groups)
        .with_batch_size(batch_rows)
        .build()?;
    let mut batches = Vec::new();
    for batch in reader {
        let mut batch = batch?;
        if let Some((start, end)) = keep {
            batch = filter_range(table, &batch, start, end)?;
            if batch.num_rows() == 0 {
                continue;
            }
        }
        *budget = budget
            .checked_sub(batch.get_array_memory_size())
            .ok_or(FileError::TooLarge)?;
        // Rebuild on the table's schema so every batch shares one `SchemaRef`.
        batches.push(RecordBatch::try_new(
            table.schema(),
            batch.columns().to_vec(),
        )?);
    }
    Ok(batches)
}

/// Bytes of values each row of `batch` holds: a text or binary value's
/// length, and a fixed-width value's width (8 bytes for any other type,
/// which the store's tables do not have).
fn row_sizes(batch: &RecordBatch) -> Vec<usize> {
    let mut sizes = vec![0usize; batch.num_rows()];
    for column in batch.columns() {
        let width = column.data_type().primitive_width().unwrap_or(8);
        if let Some(text) = column.as_string_opt::<i32>() {
            for (size, value) in sizes.iter_mut().zip(text.offsets().windows(2)) {
                let len = usize::try_from(value[1] - value[0]).unwrap_or(0);
                *size = size.saturating_add(len);
            }
        } else if let Some(bytes) = column.as_binary_opt::<i32>() {
            for (size, value) in sizes.iter_mut().zip(bytes.offsets().windows(2)) {
                let len = usize::try_from(value[1] - value[0]).unwrap_or(0);
                *size = size.saturating_add(len);
            }
        } else {
            for size in &mut sizes {
                *size = size.saturating_add(width);
            }
        }
    }
    sizes
}

/// Whether row group `group` of a `table` file may hold rows whose time
/// is in `[start, end)`: `false` only when its time column's statistics
/// say every row lies outside. A file whose statistics are missing (or
/// lie) is read and filtered row by row as before; a lie can only hide
/// that file's own rows from a query.
fn may_hold(table: Table, group: &RowGroupMetaData, (start, end): (i64, i64)) -> bool {
    let Some(column) = group
        .columns()
        .iter()
        .find(|column| column.column_path().string() == table.time_column())
    else {
        return true;
    };
    let Some(Statistics::Int64(stats)) = column.statistics() else {
        return true;
    };
    match (stats.min_opt(), stats.max_opt()) {
        (Some(&min), Some(&max)) => max >= start && min < end,
        _ => true,
    }
}

/// Whether a column chunk lies inside a file of `file_len` bytes.
///
/// The chunk starts at its dictionary page when it has one, else at its
/// first data page (as `ColumnChunkMetaData::byte_range` reads it), and
/// spans `compressed_size` bytes.
///
/// # Arguments
///
/// * `dictionary_page_offset` - The dictionary page's offset, if any.
/// * `data_page_offset` - The first data page's offset.
/// * `compressed_size` - The chunk's size in bytes.
/// * `file_len` - The file's size in bytes.
///
/// # Returns
///
/// `true` when the start and size are not negative and the chunk ends
/// within the file.
fn chunk_in_file(
    dictionary_page_offset: Option<i64>,
    data_page_offset: i64,
    compressed_size: i64,
    file_len: usize,
) -> bool {
    let start = dictionary_page_offset.unwrap_or(data_page_offset);
    let (Ok(start), Ok(size)) = (u64::try_from(start), u64::try_from(compressed_size)) else {
        return false;
    };
    start
        .checked_add(size)
        .and_then(|end| usize::try_from(end).ok())
        .is_some_and(|end| end <= file_len)
}

/// Keeps the rows of `batch` whose time is in `[start_ns, end_ns)`.
///
/// # Errors
///
/// [`FileError::Arrow`] when filtering fails.
pub fn filter_range(
    table: Table,
    batch: &RecordBatch,
    start_ns: i64,
    end_ns: i64,
) -> Result<RecordBatch, FileError> {
    let times = times(table, batch)?;
    if times.iter().all(|t| *t >= start_ns && *t < end_ns) {
        return Ok(batch.clone());
    }
    let mask: BooleanArray = times
        .iter()
        .map(|t| Some(*t >= start_ns && *t < end_ns))
        .collect();
    Ok(filter_record_batch(batch, &mask)?)
}

/// Rows in `batches`, for reports.
#[must_use]
pub fn row_count(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::num_rows).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode, tests::logs_request};

    /// Rows at `times`.
    fn logs(times: &[u64]) -> RecordBatch {
        let records: Vec<(u64, &str)> = times.iter().map(|t| (*t, "x")).collect();
        decode(Table::Logs, &logs_request(&records)).expect("decode")
    }

    /// 2026-12-09T10:00:00Z in nanoseconds.
    const TEN: u64 = 1_796_810_400_000_000_000;

    #[test]
    fn keys_sort_by_time_and_parse_back() {
        let hour = u64::try_from(HOUR_NS).expect("hour");
        // An hour too big for one file is split into runs of rows, each
        // under the limit and with its own range.
        let many: Vec<u64> = (0..1_000).map(|i| TEN + i).collect();
        let whole = logs(&many);
        let limit = whole.get_array_memory_size() / 2;
        let pieces = split_for_files(Table::Logs, &[whole], limit).expect("split");
        assert!(pieces.len() > 2, "{}", pieces.len());
        assert_eq!(
            pieces.iter().map(|p| p.batch.num_rows()).sum::<usize>(),
            1_000
        );
        for piece in &pieces {
            assert!(piece.batch.get_array_memory_size() < limit);
            assert!(piece.first_ns <= piece.last_ns);
        }
        assert_eq!(pieces[0].first_ns, i64::try_from(TEN).expect("time"));
        // Large rows together at the start are split apart by their bytes,
        // not given an even share of the rows.
        let body = "y".repeat(16 * 1024);
        let mut records: Vec<(u64, &str)> = (0..32).map(|i| (TEN + i, body.as_str())).collect();
        records.extend((32..2_048).map(|i| (TEN + i, "x")));
        let clustered = decode(Table::Logs, &logs_request(&records)).expect("decode");
        let limit = clustered.get_array_memory_size() / 3;
        let pieces = split_for_files(Table::Logs, &[clustered], limit).expect("split");
        assert_eq!(
            pieces.iter().map(|p| p.batch.num_rows()).sum::<usize>(),
            2_048
        );
        for piece in &pieces {
            assert!(piece.batch.get_array_memory_size() <= limit / 2);
        }
        assert!(pieces.windows(2).all(|w| w[0].first_ns <= w[1].first_ns));
        assert_eq!(
            split_for_files(Table::Logs, &[logs(&many)], usize::MAX)
                .expect("split")
                .len(),
            1
        );
        let parts = split_by_hour(Table::Logs, &[logs(&[TEN + hour + 5, TEN + 7, TEN + 3])])
            .expect("split");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].batch.num_rows(), 2);
        assert_eq!(parts[0].first_ns, 1_796_810_400_000_000_003);
        assert_eq!(parts[0].last_ns, 1_796_810_400_000_000_007);
        let key = file_key(Table::Logs, &parts[0], 0xbeef, 3, Level::Raw, 812);
        assert_eq!(
            key,
            "logs/2026/12/09/10/01796810400000000003-01796810400000000007-000000000000beef-00000003-812.parquet"
        );
        let later = file_key(Table::Logs, &parts[1], 0xbeef, 4, Level::Raw, 9);
        assert!(later > key);
        assert!(later.starts_with("logs/2026/12/09/11/"));
        let name = parse_key(&key).expect("parse");
        assert_eq!(name.table, Table::Logs);
        assert_eq!((name.writer, name.seq, name.bytes), (0xbeef, 3, 812));
        assert!(name.is_complete(812));
        assert!(!name.is_complete(811));
        assert!(name.overlaps(1_796_810_400_000_000_007, i64::MAX));
        assert!(!name.overlaps(1_796_810_400_000_000_008, i64::MAX));
        assert!(!name.overlaps(0, 1_796_810_400_000_000_003));
        for bad in [
            "users/2026/x.parquet",
            "logs/2026/12/09/10/notes.txt",
            "logs/2026/12/09/10/9-1-a-1.parquet",
            "logs/a-b.parquet",
            "logs/2026/12/09/10/1-2.parquet",
            "logs/2026/12/09/10/1-2-zz-1.parquet",
            "logs/2026/12/09/10/1-2-a-1.parquet",
            "logs/2026/12/09/10/1-2-a-1-c.parquet",
            "logs/2026/12/09/10/1-2-a-1-9-x.parquet",
            "logs/2026/12/09/10/1-2-a-1-9-c-c.parquet",
        ] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn merged_files_cover_their_writers_older_files_of_the_hour() {
        let hour = |h: i64| 1_796_810_400_000_000_000 + h * HOUR_NS;
        let name = |h: i64, writer: u64, seq: u64, level: Level| {
            let key = file_key(
                Table::Logs,
                &HourRows {
                    hour_ns: hour(h),
                    first_ns: hour(h) + 5,
                    last_ns: hour(h) + 9,
                    batch: RecordBatch::new_empty(Table::Logs.schema()),
                },
                writer,
                seq,
                level,
                100,
            );
            let parsed = parse_key(&key).expect("parse");
            assert_eq!(parsed.level, level, "{key}");
            parsed
        };
        assert!(name(0, 1, 2, Level::Compacted).seq == 2);
        let names = [
            name(0, 1, 1, Level::Raw),       // 0: covered by 3
            name(0, 1, 2, Level::Raw),       // 1: covered by 3
            name(0, 1, 3, Level::Raw),       // 2: covered by 3 (same seq, raw)
            name(0, 1, 3, Level::Compacted), // 3: covered by the hourly 3
            name(0, 1, 3, Level::Hourly),    // 4: live
            name(0, 1, 4, Level::Raw),       // 5: written after the merge
            name(0, 2, 1, Level::Raw),       // 6: another writer
            name(1, 1, 2, Level::Raw),       // 7: another hour
            name(0, 1, 2, Level::Compacted), // 8: an older merge
        ];
        let coverage = live_files(&names);
        assert_eq!(coverage.live, vec![4, 5, 6, 7]);
        assert_eq!(coverage.covered, vec![0, 1, 2, 3, 8]);

        // Two stores merged the same files at once, one after retention
        // took the oldest: one file of the pair is read, the same one
        // whatever the order.
        let tied = |first_ns: i64| FileName {
            first_ns,
            ..names[3].clone()
        };
        let wide = tied(hour(0) + 1);
        let narrow = tied(hour(0) + 5);
        assert_eq!(
            live_files(&[narrow.clone(), wide.clone()]),
            Coverage {
                live: vec![1],
                covered: vec![0]
            }
        );
        assert_eq!(
            live_files(&[wide, narrow]),
            Coverage {
                live: vec![0],
                covered: vec![1]
            }
        );
        assert_eq!(Level::Raw.suffix(), None);
        let merged = "logs/2026/12/09/10/1-2-00000000000000ab-00000001-9-c.parquet";
        let pending = pending_key(merged).expect("a merged key has a pending key");
        assert_eq!(
            pending,
            "logs/2026/12/09/10/1-2-00000000000000ab-00000001-9-cp.parquet"
        );
        let name = parse_key(&pending).expect("parse");
        assert!(name.pending && name.level == Level::Compacted);
        assert!(!name.is_complete(9), "a pending merge is never complete");
        assert_eq!(pending_key(&pending), None);
        assert_eq!(
            pending_key("logs/2026/12/09/10/1-2-00000000000000ab-00000001-9.parquet"),
            None,
            "a raw file has no pending key"
        );
        assert_eq!(parse_key("logs/2026/12/09/10/1-2-ab-1-9-p.parquet"), None);
        assert_eq!(parse_key("logs/2026/12/09/10/1-2-ab-1-9-cpp.parquet"), None);
        // A pending merge covers nothing.
        let mut sibling = name.clone();
        sibling.pending = false;
        sibling.level = Level::Raw;
        assert!(!covers(&name, &sibling));
        assert_eq!(live_files(&[name, sibling]).covered, Vec::<usize>::new());
        assert_eq!(Level::from_suffix("x"), None);
    }

    #[test]
    fn day_prefixes_cover_the_range() {
        let start = i64::try_from(TEN).expect("ten");
        assert_eq!(
            day_prefixes(Table::Spans, start, start + DAY_NS),
            ["spans/2026/12/09/", "spans/2026/12/10/"]
        );
        assert_eq!(
            day_prefixes(Table::Spans, start, start + 1),
            ["spans/2026/12/09/"]
        );
        assert!(day_prefixes(Table::Spans, start, start).is_empty());
    }

    #[test]
    fn parquet_round_trips_and_ranges_filter() {
        let batch = logs(&[1, 2, 3]);
        let bytes = write_parquet(&batch).expect("write");
        let mut budget = usize::MAX;
        let back =
            read_parquet(Table::Logs, "k", Bytes::from(bytes.clone()), &mut budget).expect("read");
        let used = usize::MAX - budget;
        assert!(used > 0);
        assert_eq!(row_count(&back), 3);
        assert_eq!(back[0], batch);
        let middle = filter_range(Table::Logs, &back[0], 2, 3).expect("filter");
        assert_eq!(middle.num_rows(), 1);
        let all = filter_range(Table::Logs, &back[0], 0, 10).expect("filter");
        assert_eq!(all.num_rows(), 3);
        let err = read_parquet(
            Table::Spans,
            "spans/k",
            Bytes::from(bytes.clone()),
            &mut budget,
        )
        .expect_err("schema");
        assert!(err.to_string().contains("spans/k"));
        assert!(read_parquet(Table::Logs, "k", Bytes::from_static(b"nope"), &mut budget).is_err());
        // Past the budget: refused for its size, by the pages or the rows.
        for tight in [1, used - 1] {
            let mut budget = tight;
            let err = read_parquet(Table::Logs, "k", Bytes::from(bytes.clone()), &mut budget)
                .expect_err("too large");
            assert!(err.is_too_large(), "{err}");
        }
    }

    /// A written file whose first page header declares `decoded` bytes
    /// decoded instead of what it holds.
    pub(crate) fn with_huge_page(decoded: i32) -> Vec<u8> {
        let bytes = write_parquet(&logs(&[1, 2, 3])).expect("write");
        let builder =
            ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes.clone())).expect("metadata");
        let column = &builder.metadata().row_groups()[0].columns()[0];
        let start = usize::try_from(
            column
                .dictionary_page_offset()
                .unwrap_or_else(|| column.data_page_offset()),
        )
        .expect("offset");
        // The header starts with field 1 (`type`, one byte of value), then
        // field 2 (`uncompressed_page_size`): swap that field's varint.
        assert_eq!(bytes[start], 0x15);
        let field = start + 2;
        assert_eq!(bytes[field], 0x15);
        let mut end = field + 1;
        while bytes[end] & 0x80 != 0 {
            end += 1;
        }
        let mut zigzag = u64::from(u32::from_ne_bytes(
            ((decoded << 1) ^ (decoded >> 31)).to_ne_bytes(),
        ));
        let mut varint = Vec::new();
        loop {
            let byte = u8::try_from(zigzag & 0x7f).expect("seven bits");
            zigzag >>= 7;
            if zigzag == 0 {
                varint.push(byte);
                break;
            }
            varint.push(byte | 0x80);
        }
        [&bytes[..=field], &varint, &bytes[end + 1..]].concat()
    }

    #[test]
    fn a_page_that_declares_gigabytes_is_refused_before_it_is_read() {
        let file = with_huge_page(i32::MAX);
        let err = read_parquet(Table::Logs, "k", Bytes::from(file), &mut usize::MAX.clone())
            .expect_err("huge page");
        assert!(
            matches!(
                err,
                FileError::Pages(crate::pages::PageError::PageTooLarge(_))
            ),
            "{err}"
        );
    }

    #[test]
    fn column_chunks_must_lie_inside_the_file() {
        assert!(chunk_in_file(None, 4, 10, 14));
        assert!(chunk_in_file(Some(4), 9, 10, 14));
        assert!(!chunk_in_file(None, 4, 11, 14));
        assert!(!chunk_in_file(Some(-1), 4, 1, 14));
        assert!(!chunk_in_file(None, -4, 1, 14));
        assert!(!chunk_in_file(None, 4, -1, 14));
        assert!(!chunk_in_file(None, i64::MAX, 1, 14));
    }
}
