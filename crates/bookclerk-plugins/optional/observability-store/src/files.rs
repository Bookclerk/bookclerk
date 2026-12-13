//! Parquet files in the store's bucket: their keys, contents and ranges.
//!
//! A file holds the rows of one table from one hour, written zstd
//! compressed, under
//! `<table>/<yyyy>/<mm>/<dd>/<hh>/<first>-<last>-<writer>-<seq>.parquet`,
//! where `first` and `last` are the oldest and newest row times in
//! nanoseconds (20 digits, so keys sort by time) and `writer` and `seq`
//! keep two processes' files apart. A query lists only the days it reads
//! and skips files whose range misses it, so the store needs no index.
//! Everything here is sans-IO.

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
use parquet::file::properties::WriterProperties;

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
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Arrow(err) => write!(f, "{err}"),
            Self::Parquet(err) => write!(f, "{err}"),
            Self::Schema(key) => write!(f, "{key} does not hold the table's columns"),
        }
    }
}

impl std::error::Error for FileError {}

impl From<ArrowError> for FileError {
    fn from(err: ArrowError) -> Self {
        Self::Arrow(err)
    }
}

impl From<ParquetError> for FileError {
    fn from(err: ParquetError) -> Self {
        Self::Parquet(err)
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
    /// The file's sequence number within its writer.
    pub seq: u64,
}

impl FileName {
    /// Whether any row may fall in `[start_ns, end_ns)`.
    #[must_use]
    pub fn overlaps(&self, start_ns: i64, end_ns: i64) -> bool {
        self.last_ns >= start_ns && self.first_ns < end_ns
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

/// The key of a file of `rows` written by `writer` as its `seq`th.
#[must_use]
pub fn file_key(table: Table, rows: &HourRows, writer: u64, seq: u64) -> String {
    format!(
        "{}{:020}-{:020}-{writer:016x}-{seq:08}{SUFFIX}",
        hour_folder(table, rows.hour_ns),
        rows.first_ns.max(0),
        rows.last_ns.max(0),
    )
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
    if parts.next().is_some() {
        return None;
    }
    (first_ns <= last_ns).then_some(FileName {
        table,
        first_ns,
        last_ns,
        writer,
        seq,
    })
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

/// Encodes one batch as a zstd-compressed Parquet file.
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
    writer.write(batch)?;
    writer.close()?;
    Ok(out)
}

/// Decodes a Parquet file of `table`.
///
/// The footer's column chunk ranges are checked against the file before
/// any page is read: the `parquet` reader panics on a negative offset or
/// size, and a file in the bucket is not trusted.
///
/// # Errors
///
/// [`FileError::Parquet`] when the bytes are not Parquet or a column
/// chunk lies outside the file, and [`FileError::Schema`] when its columns
/// are not the table's.
pub fn read_parquet(table: Table, key: &str, bytes: Bytes) -> Result<Vec<RecordBatch>, FileError> {
    let file_len = bytes.len();
    let builder = ParquetRecordBatchReaderBuilder::try_new(bytes)?;
    if builder.schema().fields() != table.schema().fields() {
        return Err(FileError::Schema(key.into()));
    }
    for row_group in builder.metadata().row_groups() {
        for column in row_group.columns() {
            if !chunk_in_file(
                column.dictionary_page_offset(),
                column.data_page_offset(),
                column.compressed_size(),
                file_len,
            ) {
                return Err(FileError::Parquet(ParquetError::General(format!(
                    "{key} has a column chunk outside the file"
                ))));
            }
        }
    }
    let reader = builder.build()?;
    let mut batches = Vec::new();
    for batch in reader {
        let batch = batch?;
        // Rebuild on the table's schema so every batch shares one `SchemaRef`.
        batches.push(RecordBatch::try_new(
            table.schema(),
            batch.columns().to_vec(),
        )?);
    }
    Ok(batches)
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
    let Ok(file_len) = u64::try_from(file_len) else {
        return false;
    };
    start.checked_add(size).is_some_and(|end| end <= file_len)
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
        let parts = split_by_hour(Table::Logs, &[logs(&[TEN + hour + 5, TEN + 7, TEN + 3])])
            .expect("split");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].batch.num_rows(), 2);
        assert_eq!(parts[0].first_ns, 1_796_810_400_000_000_003);
        assert_eq!(parts[0].last_ns, 1_796_810_400_000_000_007);
        let key = file_key(Table::Logs, &parts[0], 0xbeef, 3);
        assert_eq!(
            key,
            "logs/2026/12/09/10/01796810400000000003-01796810400000000007-000000000000beef-00000003.parquet"
        );
        let later = file_key(Table::Logs, &parts[1], 0xbeef, 4);
        assert!(later > key);
        assert!(later.starts_with("logs/2026/12/09/11/"));
        let name = parse_key(&key).expect("parse");
        assert_eq!(name.table, Table::Logs);
        assert_eq!((name.writer, name.seq), (0xbeef, 3));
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
            "logs/2026/12/09/10/1-2-a-1-9.parquet",
        ] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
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
        let back = read_parquet(Table::Logs, "k", Bytes::from(bytes.clone())).expect("read");
        assert_eq!(row_count(&back), 3);
        assert_eq!(back[0], batch);
        let middle = filter_range(Table::Logs, &back[0], 2, 3).expect("filter");
        assert_eq!(middle.num_rows(), 1);
        let all = filter_range(Table::Logs, &back[0], 0, 10).expect("filter");
        assert_eq!(all.num_rows(), 3);
        let err = read_parquet(Table::Spans, "spans/k", Bytes::from(bytes)).expect_err("schema");
        assert!(err.to_string().contains("spans/k"));
        assert!(read_parquet(Table::Logs, "k", Bytes::from_static(b"nope")).is_err());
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
