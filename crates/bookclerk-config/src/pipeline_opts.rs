//! Acquire ingest quality and output formatting knobs.

use serde::{Deserialize, Serialize};

/// Whether / which chapter JSON sidecars to write beside acquired audio.
///
/// Default is [`Self::Off`]. Replaces the old `save_chapter_json` bool +
/// `chapter_layout` pair for *sidecar output* (Audible API fetch layout is
/// chosen separately when chapters are needed for embedding).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(example = "off")]
pub enum ChapterJsonMode {
    /// Do not write chapter JSON sidecars.
    #[default]
    Off,
    /// Write `chapters.flat.json` only.
    Flat,
    /// Write `chapters.tree.json` (nested) only.
    Tree,
    /// Write both flat and tree sidecars.
    Both,
}

impl ChapterJsonMode {
    /// True when a flat `chapters.flat.json` sidecar should be written.
    #[must_use]
    pub fn wants_flat(self) -> bool {
        matches!(self, Self::Flat | Self::Both)
    }

    /// True when a nested `chapters.tree.json` sidecar should be written.
    #[must_use]
    pub fn wants_tree(self) -> bool {
        matches!(self, Self::Tree | Self::Both)
    }

    /// True when any chapter JSON sidecar mode other than [`Self::Off`] is set.
    #[must_use]
    pub fn wants_any(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Parse `off|flat|tree|both`, or legacy bool-ish values (`true`→tree, `false`→off).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "false" | "0" | "no" => Some(Self::Off),
            "flat" => Some(Self::Flat),
            "tree" | "true" | "1" | "yes" => Some(Self::Tree),
            "both" | "all" => Some(Self::Both),
            _ => None,
        }
    }
}

/// Post-download output formatting. Default is enriched M4B (tags + chapters).
/// `split_mp3_by_size` parses but is not implemented yet: the acquire
/// pipeline rejects a job that selects it before downloading.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(example = "enriched_m4b")]
pub enum OutputFormat {
    /// Remux/transcode to M4B and embed metadata/chapters (default).
    #[default]
    EnrichedM4b,
    /// Single MP3 file (LAME re-encode).
    SingleMp3,
    /// One MP3 per chapter (after M4B chapter split).
    SplitMp3ByChapter,
    /// Split MP3 by target file size (see `split_mp3_max_mb`). Not yet
    /// implemented: the acquire pipeline rejects it before downloading.
    SplitMp3BySize,
    /// One Ogg Opus file (kodecs-opus, 64 kbit/s, the source's channels up to
    /// stereo) with Vorbis comment tags, chapters and cover.
    Opus,
    /// Leave store-delivered media as-is (no remux/transcode/re-encode).
    None,
}

impl OutputFormat {
    /// Parse a TOML / CLI format id (`enriched_m4b`, `mp3`, `none`, …).
    ///
    /// # Returns
    ///
    /// `Some` when `raw` matches a known alias; `None` for unknown values.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "enriched_m4b" | "m4b" | "audiobook" => Some(Self::EnrichedM4b),
            "single_mp3" | "mp3" => Some(Self::SingleMp3),
            "split_mp3_by_chapter" | "split_by_chapter" | "chapter_mp3" => {
                Some(Self::SplitMp3ByChapter)
            }
            "split_mp3_by_size" | "split_by_size" => Some(Self::SplitMp3BySize),
            "opus" => Some(Self::Opus),
            "none" | "noop" | "as_is" | "passthrough" => Some(Self::None),
            _ => None,
        }
    }

    /// True when the format re-encodes to MP3 (single or split).
    #[must_use]
    pub fn wants_mp3(self) -> bool {
        matches!(
            self,
            Self::SingleMp3 | Self::SplitMp3ByChapter | Self::SplitMp3BySize
        )
    }

    /// True when output is one MP3 file per chapter.
    #[must_use]
    pub fn wants_split_by_chapter(self) -> bool {
        matches!(self, Self::SplitMp3ByChapter)
    }

    /// True when output is split into MP3 parts by target size.
    #[must_use]
    pub fn wants_split_by_size(self) -> bool {
        matches!(self, Self::SplitMp3BySize)
    }

    /// True when store-delivered media is left as-is (no remux/transcode).
    #[must_use]
    pub fn is_noop(self) -> bool {
        matches!(self, Self::None)
    }

    /// True when the format encodes to Ogg Opus.
    #[must_use]
    pub fn wants_opus(self) -> bool {
        matches!(self, Self::Opus)
    }

    /// True when the pipeline prefers an M4B intermediate (enriched or chapter-split).
    #[must_use]
    pub fn prefers_m4b_container(self) -> bool {
        matches!(self, Self::EnrichedM4b | Self::SplitMp3ByChapter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_json_parse() {
        assert_eq!(ChapterJsonMode::parse("off"), Some(ChapterJsonMode::Off));
        assert_eq!(ChapterJsonMode::parse("BOTH"), Some(ChapterJsonMode::Both));
        assert_eq!(ChapterJsonMode::parse("true"), Some(ChapterJsonMode::Tree));
    }

    #[test]
    fn output_parse() {
        assert_eq!(
            OutputFormat::parse("enriched_m4b"),
            Some(OutputFormat::EnrichedM4b)
        );
        assert_eq!(OutputFormat::parse("none"), Some(OutputFormat::None));
        assert_eq!(
            OutputFormat::parse("split_mp3_by_chapter"),
            Some(OutputFormat::SplitMp3ByChapter)
        );
    }
}
