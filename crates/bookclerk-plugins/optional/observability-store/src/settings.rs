//! The store's settings, read from `CONFIG` and clamped to safe ranges.

use serde_json::Value;

use crate::schema::Table;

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
}

impl Default for StoreSettings {
    fn default() -> Self {
        Self {
            page_out_seconds: 300,
            memory_mib: 32,
            logs_days: 7,
            spans_days: 7,
            metrics_days: 90,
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
        }
    }

    /// Days `table` is kept.
    #[must_use]
    pub fn retention_days(&self, table: Table) -> u64 {
        match table {
            Table::Logs => self.logs_days,
            Table::Spans => self.spans_days,
            Table::Metrics => self.metrics_days,
        }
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
    }
}
