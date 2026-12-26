//! Read-only host values a guest sees at `open`: `HOST_ENV`
//! (`Bindings.hostEnv`) and `HOST_FILES` (`Bindings.hostFiles`).
//!
//! The host fills both from what the operator approved on the consent form:
//! variables it reads from its own `BOOKCLERK_PLUGIN_<ID>__<NAME>` prefix and
//! files it reads (never inside a protected folder). The guest never touches the host's
//! environment or file system; these maps are all it gets. [`bound_host_env`]
//! and [`bound_host_files`] apply the schema limits, so both ends drop the
//! same entries.

use std::collections::BTreeMap;

/// Longest `HOST_ENV` value in bytes (schema `maxHostEnvValueBytes`).
pub const MAX_HOST_ENV_VALUE_BYTES: usize = 8192;

/// Longest `HOST_FILES` file in bytes (schema `maxHostFileBytes`).
pub const MAX_HOST_FILE_BYTES: usize = 16_384;

/// Most bytes of all `HOST_FILES` contents together (schema
/// `maxHostFilesTotalBytes`).
pub const MAX_HOST_FILES_TOTAL_BYTES: usize = 32_768;

/// Most `HOST_FILES` entries (schema `maxHostFileEntries`).
pub const MAX_HOST_FILE_ENTRIES: usize = 64;

/// Most `HOST_ENV` entries, the manifest's own cap on
/// `[capabilities.host_env].names`.
pub const MAX_HOST_ENV_ENTRIES: usize = 32;

/// Read-only host values keyed by variable name or manifest path, in key order.
pub type HostValues = BTreeMap<String, String>;

/// `values` with every entry past the `HOST_ENV` limits left out: values
/// over [`MAX_HOST_ENV_VALUE_BYTES`] and entries past
/// [`MAX_HOST_ENV_ENTRIES`] (in key order).
///
/// # Arguments
///
/// * `values` - Variables keyed by short name.
///
/// # Returns
///
/// The bounded map.
#[must_use]
pub fn bound_host_env(values: HostValues) -> HostValues {
    values
        .into_iter()
        .filter(|(_, value)| value.len() <= MAX_HOST_ENV_VALUE_BYTES)
        .take(MAX_HOST_ENV_ENTRIES)
        .collect()
}

/// `files` with every entry past the `HOST_FILES` limits left out: files
/// over [`MAX_HOST_FILE_BYTES`], then, in key order, files that would take
/// the total past [`MAX_HOST_FILES_TOTAL_BYTES`] or the count past
/// [`MAX_HOST_FILE_ENTRIES`].
///
/// # Arguments
///
/// * `files` - File contents keyed by manifest path.
///
/// # Returns
///
/// The bounded map.
#[must_use]
pub fn bound_host_files(files: HostValues) -> HostValues {
    let mut total = 0usize;
    let mut out = HostValues::new();
    for (key, value) in files {
        if value.len() > MAX_HOST_FILE_BYTES
            || total + value.len() > MAX_HOST_FILES_TOTAL_BYTES
            || out.len() == MAX_HOST_FILE_ENTRIES
        {
            continue;
        }
        total += value.len();
        out.insert(key, value);
    }
    out
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn env_drops_long_values_and_extra_entries() {
        let mut values = HostValues::new();
        values.insert("A".into(), "x".repeat(MAX_HOST_ENV_VALUE_BYTES));
        values.insert("B".into(), "x".repeat(MAX_HOST_ENV_VALUE_BYTES + 1));
        for i in 0..40 {
            values.insert(format!("C{i:02}"), "v".into());
        }
        let bounded = bound_host_env(values);
        assert!(bounded.contains_key("A"));
        assert!(!bounded.contains_key("B"));
        assert_eq!(bounded.len(), MAX_HOST_ENV_ENTRIES);
    }

    #[test]
    fn files_drop_large_files_and_stop_at_the_total() {
        let mut files = HostValues::new();
        files.insert("~/a".into(), "x".repeat(MAX_HOST_FILE_BYTES + 1));
        files.insert("~/b".into(), "x".repeat(MAX_HOST_FILE_BYTES));
        files.insert("~/c".into(), "x".repeat(MAX_HOST_FILE_BYTES));
        files.insert("~/d".into(), "x".into());
        let bounded = bound_host_files(files);
        assert_eq!(
            bounded.keys().map(String::as_str).collect::<Vec<_>>(),
            ["~/b", "~/c"]
        );
        let mut many = HostValues::new();
        for i in 0..100 {
            many.insert(format!("~/f{i:03}"), String::new());
        }
        assert_eq!(bound_host_files(many).len(), MAX_HOST_FILE_ENTRIES);
    }
}
