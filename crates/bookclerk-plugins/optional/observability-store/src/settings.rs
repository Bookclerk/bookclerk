//! The store's settings, read from `CONFIG` and clamped to safe ranges.

use serde_json::Value;

use crate::schema::Table;

/// The largest table size cap a setting may ask for: 1 TiB, in MiB
/// (`cache_mib` has its own, [`MAX_CACHE_MIB`]).
const MAX_CAP_MIB: u64 = 1_048_576;
/// Largest `cache_mib`: below the host's largest disk grant (4096 MiB),
/// with room for the rest of the plugin's folder.
pub const MAX_CACHE_MIB: u64 = 3_072;

/// How the store keeps what it receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreSettings {
    /// Longest rows wait in memory before they are written, in seconds.
    pub page_out_seconds: u64,
    /// Memory each table may hold before rows are written early, and the
    /// oldest dropped if writing fails, in MiB.
    pub memory_mib: u64,
    /// Days log records are kept.
    pub logs_days: u64,
    /// Days spans are kept.
    pub spans_days: u64,
    /// Days metric data points are kept.
    pub metrics_days: u64,
    /// Days plugins' custom data points are kept as written.
    pub data_points_days: u64,
    /// Most MiB of log files kept; the oldest hours go first. 0 for no cap.
    pub logs_max_mib: u64,
    /// Most MiB of span files kept; 0 for no cap.
    pub spans_max_mib: u64,
    /// Most MiB of metric files kept; 0 for no cap.
    pub metrics_max_mib: u64,
    /// Most MiB of custom data point files kept; 0 for no cap.
    pub data_points_max_mib: u64,
    /// Local disk the store may fill with copies of files it read or
    /// wrote, in MiB; 0 turns the cache off. It counts toward the plugin's
    /// disk grant, so the default leaves room under the host's default
    /// grant of 512 MiB, and it never passes [`MAX_CACHE_MIB`].
    pub cache_mib: u64,
    /// Most decoded rows one query may hold, in MiB; its operators (sorts,
    /// joins, aggregates) may hold half as much again.
    pub query_memory_mib: u64,
    /// Keep records in memory only: nothing is written to the `FILES`
    /// bucket (none need be granted), and past `memory_mib` per table the
    /// oldest records are dropped.
    pub memory_only: bool,
}

impl Default for StoreSettings {
    fn default() -> Self {
        Self {
            page_out_seconds: 300,
            memory_mib: 32,
            logs_days: 7,
            spans_days: 7,
            metrics_days: 90,
            data_points_days: 90,
            logs_max_mib: 1_024,
            spans_max_mib: 1_024,
            metrics_max_mib: 1_024,
            data_points_max_mib: 1_024,
            cache_mib: 256,
            query_memory_mib: 256,
            memory_only: false,
        }
    }
}

impl StoreSettings {
    /// Reads the settings from the `CONFIG` document, keeping the default
    /// for a key that is missing or not an integer and clamping the rest.
    #[must_use]
    pub fn from_config(config: &[u8]) -> Self {
        let document: Value = serde_json::from_slice(config).unwrap_or(Value::Null);
        let read = |key: &str, default: u64, min: u64, max: u64| {
            document
                .get(key)
                .and_then(Value::as_i64)
                .map_or(default, |value| {
                    u64::try_from(value).unwrap_or(min).clamp(min, max)
                })
        };
        let defaults = Self::default();
        Self {
            page_out_seconds: read("page_out_seconds", defaults.page_out_seconds, 10, 3_600),
            memory_mib: read("memory_mib", defaults.memory_mib, 1, 1_024),
            logs_days: read("logs_retention_days", defaults.logs_days, 1, 3_650),
            spans_days: read("traces_retention_days", defaults.spans_days, 1, 3_650),
            metrics_days: read("metrics_retention_days", defaults.metrics_days, 1, 3_650),
            data_points_days: read(
                "data_points_retention_days",
                defaults.data_points_days,
                1,
                3_650,
            ),
            logs_max_mib: read("logs_max_mib", defaults.logs_max_mib, 0, MAX_CAP_MIB),
            spans_max_mib: read("traces_max_mib", defaults.spans_max_mib, 0, MAX_CAP_MIB),
            metrics_max_mib: read("metrics_max_mib", defaults.metrics_max_mib, 0, MAX_CAP_MIB),
            data_points_max_mib: read(
                "data_points_max_mib",
                defaults.data_points_max_mib,
                0,
                MAX_CAP_MIB,
            ),
            cache_mib: read("cache_mib", defaults.cache_mib, 0, MAX_CACHE_MIB),
            query_memory_mib: read("query_memory_mib", defaults.query_memory_mib, 8, 1_024),
            memory_only: document
                .get("memory_only")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.memory_only),
        }
    }

    /// Days `table` is kept.
    #[must_use]
    pub fn retention_days(&self, table: Table) -> u64 {
        match table {
            Table::Logs => self.logs_days,
            Table::Spans => self.spans_days,
            Table::Metrics => self.metrics_days,
            Table::DataPoints => self.data_points_days,
        }
    }

    /// Most bytes of `table`'s files kept, `None` for no cap.
    #[must_use]
    pub fn max_bytes(&self, table: Table) -> Option<u64> {
        let mib = match table {
            Table::Logs => self.logs_max_mib,
            Table::Spans => self.spans_max_mib,
            Table::Metrics => self.metrics_max_mib,
            Table::DataPoints => self.data_points_max_mib,
        };
        (mib > 0).then(|| mib.saturating_mul(1024 * 1024))
    }

    /// Bytes the local file cache may hold; 0 when it is off.
    #[must_use]
    pub fn cache_bytes(&self) -> u64 {
        self.cache_mib.saturating_mul(1024 * 1024)
    }

    /// Decoded bytes of rows one query may hold.
    #[must_use]
    pub fn query_decoded_bytes(&self) -> usize {
        usize::try_from(self.query_memory_mib.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX)
    }

    /// Memory one query's operators may hold: half its rows' budget.
    #[must_use]
    pub fn query_operator_bytes(&self) -> usize {
        self.query_decoded_bytes() / 2
    }

    /// Memory each table may hold, in bytes.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        usize::try_from(self.memory_mib.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_keep_defaults_and_values_are_clamped() {
        assert_eq!(StoreSettings::from_config(b""), StoreSettings::default());
        let settings = StoreSettings::from_config(
            br#"{"page_out_seconds":1,"memory_mib":4096,"logs_retention_days":-3,
                "traces_retention_days":"x","metrics_retention_days":30}"#,
        );
        assert_eq!(settings.page_out_seconds, 10);
        assert_eq!(settings.memory_mib, 1_024);
        assert_eq!(settings.retention_days(Table::Logs), 1);
        assert_eq!(settings.retention_days(Table::Spans), 7);
        assert_eq!(settings.retention_days(Table::Metrics), 30);
        assert_eq!(settings.memory_bytes(), 1024 * 1024 * 1024);
        assert_eq!(settings.max_bytes(Table::Logs), Some(1 << 30));
        assert_eq!(settings.cache_bytes(), 256 << 20);
        let off = StoreSettings::from_config(
            br#"{"traces_max_mib":0,"metrics_max_mib":2,"cache_mib":0,"logs_max_mib":9999999}"#,
        );
        assert_eq!(off.max_bytes(Table::Spans), None);
        assert_eq!(off.max_bytes(Table::Metrics), Some(2 << 20));
        assert_eq!(off.max_bytes(Table::Logs), Some(MAX_CAP_MIB << 20));
        assert_eq!(off.cache_bytes(), 0);
        assert_eq!(off.query_decoded_bytes(), 256 << 20);
        assert!(!off.memory_only);
        let small = StoreSettings::from_config(br#"{"query_memory_mib":2,"memory_only":true}"#);
        assert_eq!(small.query_memory_mib, 8);
        assert_eq!(small.query_operator_bytes(), 4 << 20);
        assert!(small.memory_only);
        let not_bool = StoreSettings::from_config(br#"{"memory_only":"yes"}"#);
        assert!(!not_bool.memory_only);
    }
}
