//! Media worker pool settings (`[media]` section).

use serde::{Deserialize, Serialize};

use crate::isolation::Isolation;

/// When this node transcribes stored audio in the background
/// (`media.transcripts`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Transcripts {
    /// Never on its own; a transcript an operator asks for is still made.
    Off,
    /// While the node has little else to do. The default.
    #[default]
    Idle,
    /// Whenever a book has no transcript, whatever else the node is doing.
    Always,
}

impl Transcripts {
    /// Canonical spelling, as written in `config.toml`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Idle => "idle",
            Self::Always => "always",
        }
    }

    /// Reads a spelling of [`Self::as_str`], ignoring case and outer
    /// white space; `None` for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "idle" => Some(Self::Idle),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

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
    /// When this node transcribes stored audio in the background (the
    /// `transcribe` job), once a plugin deployed here serves a
    /// speech-to-text model. `idle` by default; `off` stops new walks
    /// and keeps the transcripts already stored.
    pub transcripts: Transcripts,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            workers: 0,
            isolation: Isolation::default(),
            worker_bin: None,
            fingerprints: true,
            transcripts: Transcripts::default(),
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
        if let Some(transcripts) = std::env::var("BOOKCLERK_MEDIA_TRANSCRIPTS")
            .ok()
            .as_deref()
            .and_then(Transcripts::parse)
        {
            self.transcripts = transcripts;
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
    fn transcripts_default_to_idle_time_and_read_every_spelling() {
        assert_eq!(MediaConfig::default().transcripts, Transcripts::Idle);
        let parsed: MediaConfig = toml::from_str("workers = 2").expect("deserialize");
        assert_eq!(parsed.transcripts, Transcripts::Idle);
        for when in [Transcripts::Off, Transcripts::Idle, Transcripts::Always] {
            let written = format!("transcripts = \"{}\"", when.as_str());
            let read: MediaConfig = toml::from_str(&written).expect("deserialize");
            assert_eq!(read.transcripts, when);
            assert_eq!(
                Transcripts::parse(&format!(" {} ", when.as_str().to_uppercase())),
                Some(when)
            );
        }
        assert_eq!(Transcripts::parse("sometimes"), None);
    }

    #[test]
    fn section_round_trips_through_toml() {
        let config = MediaConfig {
            workers: 4,
            isolation: Isolation::BestEffort,
            worker_bin: None,
            fingerprints: false,
            transcripts: Transcripts::Always,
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
