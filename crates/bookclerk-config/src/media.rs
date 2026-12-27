//! Media worker pool settings (`[media]` section).

use serde::{Deserialize, Serialize};

use crate::isolation::Isolation;

/// `[media]` — decode, encode, and packaging worker pool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MediaConfig {
    /// Maximum codec jobs running at once. `0` derives one worker per core,
    /// capped at 8, unless this process's cgroup reports `memory.max` at or
    /// below 1 GiB or a `cpu.max` quota of at most one core — then the
    /// automatic choice is 1. A value above 0 is an explicit operator cap.
    pub workers: usize,
    /// How strictly workers must be confined.
    pub isolation: Isolation,
    /// Explicit path to `bookclerk-media-worker`. Normally left unset, in which
    /// case the worker is found beside the running executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_bin: Option<std::path::PathBuf>,
    /// Whether this node computes an acoustic fingerprint of each stored
    /// audio file in the background (the `file_fingerprint` job). On by
    /// default; `false` stops new walks and keeps the prints already
    /// stored.
    pub fingerprints: bool,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            workers: 0,
            isolation: Isolation::default(),
            worker_bin: None,
            fingerprints: true,
        }
    }
}

impl MediaConfig {
    /// Apply `BOOKCLERK_MEDIA_*` environment overrides.
    ///
    /// Environment wins over TOML, matching every other section.
    pub fn apply_env_overrides(&mut self) {
        if let Ok(value) = std::env::var("BOOKCLERK_MEDIA_WORKERS") {
            if let Ok(workers) = value.trim().parse::<usize>() {
                self.workers = workers;
            }
        }
        if let Ok(value) = std::env::var("BOOKCLERK_MEDIA_ISOLATION") {
            if let Some(isolation) = Isolation::parse(&value) {
                self.isolation = isolation;
            }
        }
        if let Ok(value) = std::env::var("BOOKCLERK_MEDIA_WORKER") {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                self.worker_bin = Some(std::path::PathBuf::from(trimmed));
            }
        }
        if let Ok(value) = std::env::var("BOOKCLERK_MEDIA_FINGERPRINTS") {
            match value.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" | "yes" => self.fingerprints = true,
                "0" | "false" | "off" | "no" => self.fingerprints = false,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_defaults_to_required() {
        assert_eq!(MediaConfig::default().isolation, Isolation::Required);
    }

    #[test]
    fn workers_defaults_to_automatic() {
        assert_eq!(MediaConfig::default().workers, 0);
    }

    #[test]
    fn fingerprints_default_to_on_and_can_be_turned_off() {
        assert!(MediaConfig::default().fingerprints);
        let parsed: MediaConfig = toml::from_str("workers = 2").expect("deserialize");
        assert!(parsed.fingerprints);
        let off: MediaConfig = toml::from_str("fingerprints = false").expect("deserialize");
        assert!(!off.fingerprints);
    }

    #[test]
    fn section_round_trips_through_toml() {
        let config = MediaConfig {
            workers: 4,
            isolation: Isolation::BestEffort,
            worker_bin: None,
            fingerprints: false,
        };
        let encoded = toml::to_string(&config).expect("serialize");
        let decoded: MediaConfig = toml::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, config);
        assert!(
            encoded.contains("best-effort"),
            "isolation should serialize kebab-case: {encoded}"
        );
    }
}
