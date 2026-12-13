//! The rows a store holds in memory before it pages them out to Parquet.
//!
//! Each table has one [`HotTable`]. New batches join `pending`; a page-out
//! moves them to `paging` while their file is written, so queries keep
//! seeing them, and drops them once the file exists. A failed write puts
//! them back. Rows live either here or in a file, never both, except for
//! the in-flight files that [`HotSnapshot::paging_keys`] names so a query
//! can skip them.

use datafusion::arrow::record_batch::RecordBatch;

/// The rows of one table not yet in a file.
#[derive(Debug, Default)]
pub struct HotTable {
    /// Batches waiting for the next page-out, oldest first.
    pending: Vec<RecordBatch>,
    /// Bytes `pending` holds in memory.
    pending_bytes: usize,
    /// Wall-clock time the oldest pending batch arrived, in milliseconds
    /// since the Unix epoch; `None` when nothing is pending.
    oldest_ms: Option<u64>,
    /// The batches being written now, their bytes and the keys of their
    /// files.
    paging: Option<Paging>,
    /// Records dropped because memory was full and a page-out failed, since
    /// the last health report.
    dropped_records: u64,
    /// Every pending batch ever dropped, never reset, so a handoff can tell
    /// whether rows it meant to write were dropped meanwhile.
    shed_batches: u64,
}

/// One page-out in flight.
#[derive(Debug)]
struct Paging {
    /// The keys of the files being written.
    keys: Vec<String>,
    /// The rows being written.
    batches: Vec<RecordBatch>,
    /// Bytes `batches` holds in memory.
    bytes: usize,
}

/// What a query sees of one table's memory: every batch not yet in a file.
#[derive(Debug, Clone, Default)]
pub struct HotSnapshot {
    /// The batches, pending and in flight.
    pub batches: Vec<RecordBatch>,
    /// The files being written now; a query reads their rows from
    /// `batches` and skips the files if it already lists them.
    pub paging_keys: Vec<String>,
}

impl HotTable {
    /// Adds a batch that arrived at `now_ms`.
    pub fn push(&mut self, batch: RecordBatch, now_ms: u64) {
        if batch.num_rows() == 0 {
            return;
        }
        self.pending_bytes = self
            .pending_bytes
            .saturating_add(batch.get_array_memory_size());
        self.pending.push(batch);
        self.oldest_ms.get_or_insert(now_ms);
    }

    /// Whether a page-out of this table is in flight.
    #[must_use]
    pub fn is_paging(&self) -> bool {
        self.paging.is_some()
    }

    /// Whether rows wait to be paged out.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Bytes held in memory, pending and in flight.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let paging = self.paging.as_ref().map_or(0, |paging| paging.bytes);
        self.pending_bytes.saturating_add(paging)
    }

    /// Whether a page-out is due at `now_ms`: rows have waited `max_age_ms`,
    /// or memory passed `soft_cap` bytes.
    #[must_use]
    pub fn due(&self, now_ms: u64, max_age_ms: u64, soft_cap: usize) -> bool {
        if self.pending.is_empty() || self.paging.is_some() {
            return false;
        }
        let aged = self
            .oldest_ms
            .is_some_and(|oldest| now_ms.saturating_sub(oldest) >= max_age_ms);
        aged || self.pending_bytes >= soft_cap
    }

    /// Starts a page-out: the pending batches move in flight and are
    /// returned for writing. `None` when nothing is pending or a page-out is
    /// already running.
    pub fn begin_paging(&mut self) -> Option<Vec<RecordBatch>> {
        if self.pending.is_empty() || self.paging.is_some() {
            return None;
        }
        let batches = std::mem::take(&mut self.pending);
        let bytes = std::mem::take(&mut self.pending_bytes);
        self.oldest_ms = None;
        self.paging = Some(Paging {
            keys: Vec::new(),
            batches: batches.clone(),
            bytes,
        });
        Some(batches)
    }

    /// Names the files the running page-out writes.
    pub fn set_paging_keys(&mut self, keys: Vec<String>) {
        if let Some(paging) = &mut self.paging {
            paging.keys = keys;
        }
    }

    /// Ends the page-out. Rows whose file was written leave memory;
    /// `unwritten` (the rows of the files that were not written, empty when
    /// every file was) go back in front of anything newer, keeping the time
    /// they first waited from `first_ms`.
    pub fn end_paging(&mut self, mut unwritten: Vec<RecordBatch>, first_ms: u64) {
        if self.paging.take().is_none() || unwritten.is_empty() {
            return;
        }
        let bytes = unwritten
            .iter()
            .map(RecordBatch::get_array_memory_size)
            .fold(0usize, usize::saturating_add);
        unwritten.append(&mut self.pending);
        self.pending = unwritten;
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        self.oldest_ms = Some(self.oldest_ms.map_or(first_ms, |ms| ms.min(first_ms)));
    }

    /// Drops the oldest pending batches until memory is at most `cap`
    /// bytes, counting the records dropped. In-flight batches stay.
    pub fn shed_to(&mut self, cap: usize) {
        while self.bytes() > cap && !self.pending.is_empty() {
            let batch = self.pending.remove(0);
            self.pending_bytes = self
                .pending_bytes
                .saturating_sub(batch.get_array_memory_size());
            self.dropped_records = self
                .dropped_records
                .saturating_add(u64::try_from(batch.num_rows()).unwrap_or(u64::MAX));
            self.shed_batches = self.shed_batches.saturating_add(1);
        }
        if self.pending.is_empty() {
            self.oldest_ms = None;
        }
    }

    /// How many pending batches were ever dropped; it only grows.
    #[must_use]
    pub fn shed_batches(&self) -> u64 {
        self.shed_batches
    }

    /// Records dropped so far; the count starts again from zero.
    pub fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped_records)
    }

    /// The batches a query reads, with the in-flight file's key.
    #[must_use]
    pub fn snapshot(&self) -> HotSnapshot {
        let mut batches = Vec::new();
        let mut paging_keys = Vec::new();
        if let Some(paging) = &self.paging {
            batches.extend(paging.batches.iter().cloned());
            paging_keys.clone_from(&paging.keys);
        }
        batches.extend(self.pending.iter().cloned());
        HotSnapshot {
            batches,
            paging_keys,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode, tests::logs_request};
    use crate::schema::Table;

    /// A logs batch of `n` rows.
    fn batch(n: u64) -> RecordBatch {
        let records: Vec<(u64, &str)> = (1..=n).map(|t| (t, "x")).collect();
        decode(Table::Logs, &logs_request(&records)).expect("decode")
    }

    #[test]
    fn page_out_moves_rows_in_flight_and_drops_them_once_written() {
        let mut hot = HotTable::default();
        hot.push(batch(2), 1_000);
        hot.push(batch(0), 1_000);
        assert!(!hot.due(1_500, 1_000, usize::MAX));
        assert!(hot.due(2_000, 1_000, usize::MAX));
        let bytes = hot.bytes();
        let batches = hot.begin_paging().expect("pending");
        hot.set_paging_keys(vec!["logs/a.parquet".into()]);
        assert_eq!(batches.len(), 1);
        assert!(hot.begin_paging().is_none());
        assert!(!hot.due(9_000, 0, 0));
        hot.push(batch(1), 2_500);
        let snapshot = hot.snapshot();
        assert_eq!(snapshot.batches.len(), 2);
        assert_eq!(snapshot.paging_keys, ["logs/a.parquet"]);
        assert!(hot.bytes() > bytes);
        hot.end_paging(Vec::new(), 1_000);
        assert_eq!(hot.snapshot().batches.len(), 1);
        assert!(hot.snapshot().paging_keys.is_empty());
    }

    #[test]
    fn a_failed_page_out_puts_rows_back_in_front() {
        let mut hot = HotTable::default();
        hot.push(batch(3), 1_000);
        let batches = hot.begin_paging().expect("pending");
        hot.push(batch(1), 2_000);
        hot.end_paging(batches, 1_000);
        let rows: Vec<usize> = hot
            .snapshot()
            .batches
            .iter()
            .map(RecordBatch::num_rows)
            .collect();
        assert_eq!(rows, [3, 1]);
        assert!(hot.due(2_000, 1_000, usize::MAX));
        hot.end_paging(Vec::new(), 0);
    }

    #[test]
    fn a_partly_written_page_out_keeps_only_the_unwritten_rows() {
        let mut hot = HotTable::default();
        hot.push(batch(3), 1_000);
        hot.push(batch(2), 1_000);
        let batches = hot.begin_paging().expect("pending");
        hot.end_paging(batches[1..].to_vec(), 1_000);
        let rows: Vec<usize> = hot
            .snapshot()
            .batches
            .iter()
            .map(RecordBatch::num_rows)
            .collect();
        assert_eq!(rows, [2]);
        assert_eq!(hot.bytes(), batches[1].get_array_memory_size());
    }

    #[test]
    fn shedding_drops_the_oldest_rows_and_counts_them() {
        let mut hot = HotTable::default();
        hot.push(batch(3), 1);
        hot.push(batch(1), 2);
        let newest = batch(1).get_array_memory_size();
        hot.shed_to(newest);
        assert_eq!(hot.take_dropped(), 3);
        assert_eq!(hot.take_dropped(), 0);
        hot.shed_to(0);
        assert_eq!(hot.take_dropped(), 1);
        assert_eq!(hot.bytes(), 0);
        assert!(!hot.due(u64::MAX, 0, 0));
    }
}
