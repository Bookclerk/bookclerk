//! Shared download / acquire options (source-agnostic packaging + naming).

use std::path::PathBuf;

use bookclerk_config::{
    resolve_replacement_characters, AudioQuality, ChapterJsonMode, Config, DestinationNaming,
    FileTimestampMode, LameConfig, NamingProfile, OpusSettings, OutputConfig, OutputCopy,
    OutputFormat, PathLimits, ReplacementRule, ResolvedNamingTemplates,
};
use serde::{Deserialize, Serialize};

/// The naming-template token that renders a copy's stream language.
const LANGUAGE_TOKEN: &str = "<language>";

/// Options for acquire / fetch packaging and naming.
///
/// Store-specific ingest knobs live on each [`crate::ContentSource`] instance
/// (parsed from `[sources.<id>]` at registration). `quality` remains here so
/// Audible’s download helpers can overlay the plugin bitrate for a single fetch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DownloadOptions {
    /// Optional per-fetch audio quality overlay (set by plugins that need it).
    pub quality: AudioQuality,
    /// Post-download packaging format (M4B / MP3 / passthrough).
    pub format: OutputFormat,
    /// Prefer Widevine/CENC download when the store offers it.
    pub widevine: bool,
    /// Prefer xHE-AAC on the Widevine path when offered.
    pub xhe_aac: bool,
    /// Optional local Widevine `.wvd` path (absolute or under files dir).
    pub widevine_cdm: Option<PathBuf>,
    /// Remote L3 CDM provider URL (`None` = classic Libation AudibleCdm; empty/`off` = disable).
    pub widevine_cdm_provider: Option<String>,
    /// Path-template profile; per-field template overrides win when set.
    pub naming_profile: NamingProfile,
    /// Optional folder-path template override; `None` uses the naming profile.
    pub folder_template: Option<String>,
    /// Optional file-stem template override; `None` uses the naming profile.
    pub file_template: Option<String>,
    /// When true, download a cover JPEG alongside audio.
    pub download_cover: bool,
    /// When true, download a companion PDF when the store exposes one.
    pub download_pdf: bool,
    /// When true, write a `.cue` sidecar from API chapters.
    pub create_cue: bool,
    /// When true, embed tags, cover, and chapters after packaging.
    pub fixup_metadata: bool,
    /// When true with [`Self::fixup_metadata`], a passthrough (`none`)
    /// output of one store file embeds the title's tags, cover and the
    /// store's chapters in that file, in its own container and without
    /// encoding it: the store's audio a branch offers its library, which
    /// reads chapters only from the audio. A user's `original` copy keeps
    /// the store's bytes, so no setting turns this on.
    #[serde(default)]
    pub fixup_passthrough: bool,
    /// The languages kept from a delivery with an audio stream per
    /// language (`output.languages`); empty keeps every language.
    #[serde(default)]
    pub languages: Vec<bookclerk_config::OutputLanguage>,
    /// The language of the one audio stream this copy holds, when the
    /// delivery had a stream per language and the copy keeps one
    /// (normalized, `en`): set by the acquire for each language it writes
    /// such a copy in, never by configuration. Naming templates render it
    /// as `<language>`.
    #[serde(default)]
    pub stream_language: Option<String>,
    /// The language of the one audio stream this copy holds, written to
    /// the copy's tags (normalized, `en`): set by the acquire for each
    /// copy made from one stream of a delivery with several, even when
    /// only one language is kept and [`Self::stream_language`] leaves
    /// names as they were; `None` when the stream names no language or
    /// the copy mixes languages. Never set by configuration.
    #[serde(default)]
    pub audio_language: Option<String>,
    /// True for a copy written in a language after the delivery's first
    /// (the reference recording): its own files carry its chapters, but
    /// the edition-wide chapter claims (layout and running time) stay the
    /// first language's, which playback uses. Set by the acquire, never
    /// by configuration.
    #[serde(default)]
    pub alternate_language: bool,
    /// When true, an M4B keeps Opus, FLAC, ALAC, E-AC-3 or AC-4 audio as it
    /// is instead of encoding it to AAC (`output.keep_codec_in_m4b`).
    pub keep_codec_in_m4b: bool,
    /// Which chapter JSON sidecars to write (`off` / `flat` / `tree` / `both`).
    pub chapter_json: ChapterJsonMode,
    /// When true, persist raw catalog API JSON as `metadata.json`.
    pub save_metadata_json: bool,
    /// Cover image size request (`500`, `1215`, or `native`).
    pub cover_size: String,
    /// Preferred Audible chapter API layout when fetching (`tree` or `flat`).
    pub chapter_layout: String,
    /// When true, re-acquire even if media already exists at the destination.
    pub overwrite_existing: bool,
    /// When true, also split packaged output into per-chapter files.
    pub split_files_by_chapter: bool,
    /// Max MP3 part size in MiB when format is `split_mp3_by_size`.
    pub split_mp3_max_mb: u32,
    /// Optional per-chapter file-stem template.
    pub chapter_file_template: Option<String>,
    /// Optional embedded chapter-title template.
    pub chapter_title_template: Option<String>,
    /// Drop chapter splits shorter than this many minutes (`0` = keep all).
    pub minimum_file_duration_minutes: u32,
    /// When true, flatten nested chapter titles into a single path segment.
    pub combine_nested_chapter_titles: bool,
    /// When true, merge opening/end credit chapters into adjacent chapters.
    pub merge_opening_and_end_credits: bool,
    /// When true, strip an "Unabridged" suffix from titles used in naming.
    pub strip_unabridged: bool,
    /// When true, trim Audible brand intro/outro from the remux window.
    pub strip_audible_brand_audio: bool,
    /// When true, download Audible clips/bookmarks sidecars when offered.
    pub download_clips_bookmarks: bool,
    /// Fetch speed cap in KB/s (`0` = unlimited).
    pub download_speed_limit_kbps: u32,
    /// LAME encoder knobs used when packaging to MP3.
    pub lame: LameConfig,
    /// Further copies of each book beside the one [`Self::format`] and
    /// [`Self::lame`] make (`output.copies`).
    #[serde(default)]
    pub copies: Vec<OutputCopy>,
    /// Opus encoder settings used when [`Self::format`] is `opus`: the main
    /// output's defaults, or an Opus copy's quality after [`Self::for_copy`].
    #[serde(default)]
    pub opus: OpusSettings,
    /// Optional ceiling for output sample rate in Hz (`None` = leave source rate).
    pub max_sample_rate: Option<u32>,
    /// How to set the file creation / birth timestamp after acquire.
    pub creation_time: FileTimestampMode,
    /// How to set the file last-write / mtime after acquire.
    pub last_write_time: FileTimestampMode,
    /// Resolved find/replace rules the host applies to tag values when it
    /// fills a naming template.
    pub replacement_characters: Vec<ReplacementRule>,
    /// Length limits for the host keys naming templates build.
    pub path_limits: PathLimits,
    /// Save podcast episodes under the parent show folder.
    pub save_podcasts_to_parent_folder: bool,
}

impl From<&OutputConfig> for DownloadOptions {
    fn from(cfg: &OutputConfig) -> Self {
        Self {
            quality: AudioQuality::High,
            format: cfg.effective_format(),
            widevine: cfg.widevine,
            xhe_aac: cfg.xhe_aac,
            widevine_cdm: cfg.widevine_cdm.clone(),
            widevine_cdm_provider: cfg.widevine_cdm_provider.clone(),
            naming_profile: cfg.naming_profile,
            folder_template: cfg.folder_template.clone(),
            file_template: cfg.file_template.clone(),
            download_cover: cfg.download_cover,
            download_pdf: cfg.download_pdf,
            create_cue: cfg.create_cue,
            fixup_metadata: cfg.fixup_metadata,
            fixup_passthrough: false,
            keep_codec_in_m4b: cfg.keep_codec_in_m4b,
            languages: cfg.languages.clone(),
            stream_language: None,
            audio_language: None,
            alternate_language: false,
            chapter_json: cfg.effective_chapter_json(),
            save_metadata_json: cfg.save_metadata_json,
            cover_size: cfg.cover_size.clone(),
            chapter_layout: cfg.chapter_layout.clone(),
            overwrite_existing: cfg.overwrite_existing,
            split_files_by_chapter: cfg.effective_format().wants_split_by_chapter(),
            split_mp3_max_mb: cfg.split_mp3_max_mb,
            chapter_file_template: cfg.chapter_file_template.clone(),
            chapter_title_template: cfg.chapter_title_template.clone(),
            minimum_file_duration_minutes: cfg.minimum_file_duration_minutes,
            combine_nested_chapter_titles: cfg.combine_nested_chapter_titles,
            merge_opening_and_end_credits: cfg.merge_opening_and_end_credits,
            strip_unabridged: cfg.strip_unabridged,
            strip_audible_brand_audio: cfg.strip_audible_brand_audio,
            download_clips_bookmarks: cfg.download_clips_bookmarks,
            download_speed_limit_kbps: cfg.download_speed_limit_kbps,
            lame: cfg.lame.clone(),
            copies: cfg.copies.clone(),
            opus: OpusSettings::default(),
            max_sample_rate: cfg.max_sample_rate,
            creation_time: cfg.creation_time,
            last_write_time: cfg.last_write_time,
            replacement_characters: resolve_replacement_characters(
                &cfg.replacement_characters,
                cfg.path_sanitization,
            ),
            path_limits: PathLimits::for_host_keys(cfg.max_filename_length, ""),
            save_podcasts_to_parent_folder: false,
        }
    }
}

impl From<&Config> for DownloadOptions {
    /// Global `[output]` naming with no destination prefix: what a listing,
    /// match, or convert pass uses when no destination document applies.
    fn from(cfg: &Config) -> Self {
        Self::for_destination(cfg, &DestinationNaming::default(), "")
    }
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self::from(&OutputConfig::default())
    }
}

impl DownloadOptions {
    /// Build acquire options stamped for one output destination.
    ///
    /// Packaging knobs come from global `[output]`; naming templates prefer
    /// the destination's own overrides, which a storage plugin may
    /// declare as `[[settings]]` and the host reads from the deployed
    /// instance document. `prefix` is that document's key prefix, which
    /// the host-key length budget leaves room for. The storage plugin
    /// translates each host key into the key it stores.
    #[must_use]
    pub fn for_destination(cfg: &Config, naming: &DestinationNaming, prefix: &str) -> Self {
        let mut opts = Self::from(&cfg.output);
        opts.save_podcasts_to_parent_folder = cfg.library.save_podcasts_to_parent_folder;
        opts.naming_profile = naming.effective_profile(&cfg.output);
        opts.folder_template = naming.effective_folder_template(&cfg.output);
        opts.file_template = naming.effective_file_template(&cfg.output);
        opts.chapter_file_template = naming.effective_chapter_file_template(&cfg.output);
        let prefix = bookclerk_config::normalize_storage_prefix(prefix.trim());
        opts.replacement_characters = resolve_replacement_characters(
            &cfg.output.replacement_characters,
            cfg.output.path_sanitization,
        );
        opts.path_limits = PathLimits::for_host_keys(cfg.output.max_filename_length, &prefix);
        opts
    }

    /// Resolved post-processing format.
    #[must_use]
    pub fn effective_output(&self) -> OutputFormat {
        self.format
    }

    /// Every copy an acquire makes, the one [`Self::format`] and
    /// [`Self::lame`] make first ([`bookclerk_config::copies_to_make`]).
    #[must_use]
    pub fn copies_to_make(&self) -> Vec<OutputCopy> {
        bookclerk_config::copies_to_make(OutputCopy::main(self.format, &self.lame), &self.copies)
    }

    /// The options packaging `copy`: its format and the encoder settings
    /// its quality gives, with chapter splitting on exactly for
    /// `mp3_chapters`.
    #[must_use]
    pub fn for_copy(&self, copy: &OutputCopy) -> Self {
        let mut options = self.clone();
        options.format = copy.format.output();
        options.lame = copy.quality.lame(&self.lame);
        options.opus = copy
            .opus_kbps()
            .map_or_else(OpusSettings::default, |(kbps, mono)| OpusSettings {
                kbps,
                mono,
            });
        options.split_files_by_chapter = options.format.wants_split_by_chapter();
        options
    }

    /// True when the effective format re-encodes to MP3.
    #[must_use]
    pub fn wants_mp3(&self) -> bool {
        self.effective_output().wants_mp3()
    }

    /// True when output should be split into per-chapter files.
    #[must_use]
    pub fn wants_split_by_chapter(&self) -> bool {
        self.effective_output().wants_split_by_chapter() || self.split_files_by_chapter
    }

    /// True when store-delivered media is left as-is (no remux/transcode).
    #[must_use]
    pub fn is_noop_output(&self) -> bool {
        self.effective_output().is_noop()
    }

    /// True when the effective format encodes to Ogg Opus.
    #[must_use]
    pub fn wants_opus(&self) -> bool {
        self.effective_output().wants_opus()
    }

    /// True when output is split into MP3 parts by target size.
    #[must_use]
    pub fn wants_split_by_size(&self) -> bool {
        self.effective_output().wants_split_by_size()
    }

    /// True when a flat `chapters.flat.json` sidecar should be written.
    #[must_use]
    pub fn chapter_json_flat(&self) -> bool {
        self.chapter_json.wants_flat()
    }

    /// True when a nested `chapters.tree.json` sidecar should be written.
    #[must_use]
    pub fn chapter_json_tree(&self) -> bool {
        self.chapter_json.wants_tree()
    }

    /// True when any chapter JSON sidecar should be written.
    #[must_use]
    pub fn wants_chapter_json(&self) -> bool {
        self.chapter_json.wants_any()
    }

    /// Resolve folder / file / chapter-file templates from the naming profile
    /// with per-field overrides.
    #[must_use]
    pub fn naming_templates(&self) -> ResolvedNamingTemplates {
        let mut templates = ResolvedNamingTemplates::resolve(
            self.naming_profile,
            self.folder_template.as_deref(),
            self.file_template.as_deref(),
            self.chapter_file_template.as_deref(),
        );
        // A copy written once per language must name each file apart: when
        // neither the folder nor the file name says the language, the file
        // name gains it.
        if self.stream_language.is_some() && !templates.folder.contains(LANGUAGE_TOKEN) {
            for template in [&mut templates.file, &mut templates.chapter_file] {
                if !template.contains(LANGUAGE_TOKEN) {
                    template.push_str(" (");
                    template.push_str(LANGUAGE_TOKEN);
                    template.push(')');
                }
            }
        }
        templates
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_config::Config;

    #[test]
    fn a_copy_in_one_language_names_its_files_apart() {
        let mut options = DownloadOptions {
            file_template: Some("<title>".into()),
            chapter_file_template: Some("<title> <language> - <ch#>".into()),
            ..DownloadOptions::default()
        };
        let plain = options.naming_templates();
        assert_eq!(plain.file, "<title>");

        options.stream_language = Some("es".into());
        let named = options.naming_templates();
        assert_eq!(named.file, "<title> (<language>)");
        assert_eq!(named.chapter_file, "<title> <language> - <ch#>");
        assert_eq!(named.folder, plain.folder);

        options.folder_template = Some("<author>/<title> [<language>]".into());
        assert_eq!(options.naming_templates().file, "<title>");
    }

    #[test]
    fn for_destination_applies_destination_naming_overrides() {
        let mut cfg = Config::default();
        cfg.output.naming_profile = NamingProfile::Classic;
        cfg.output.folder_template = Some("<global folder>".into());
        cfg.output.file_template = Some("<global file>".into());
        cfg.output.chapter_file_template = Some("<global chapter>".into());
        let local_naming = DestinationNaming {
            file_template: Some("<local file>".into()),
            ..Default::default()
        };
        let s3_naming = DestinationNaming {
            naming_profile: Some(NamingProfile::Audiobookshelf),
            folder_template: Some("<s3 folder>".into()),
            chapter_file_template: Some("<s3 chapter>".into()),
            ..Default::default()
        };

        let local = DownloadOptions::for_destination(&cfg, &local_naming, "");
        let s3 = DownloadOptions::for_destination(&cfg, &s3_naming, "library");

        assert_eq!(local.naming_profile, NamingProfile::Classic);
        assert_eq!(local.folder_template.as_deref(), Some("<global folder>"));
        assert_eq!(local.file_template.as_deref(), Some("<local file>"));
        assert_eq!(
            local.chapter_file_template.as_deref(),
            Some("<global chapter>")
        );

        assert_eq!(s3.naming_profile, NamingProfile::Audiobookshelf);
        assert_eq!(s3.folder_template.as_deref(), Some("<s3 folder>"));
        assert_eq!(s3.file_template.as_deref(), Some("<global file>"));
        assert_eq!(s3.chapter_file_template.as_deref(), Some("<s3 chapter>"));
        assert_eq!(
            s3.path_limits.max_storage_key_bytes,
            bookclerk_config::MAX_HOST_KEY_BYTES - "library/".len()
        );
    }
}
