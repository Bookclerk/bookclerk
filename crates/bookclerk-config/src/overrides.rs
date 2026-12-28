//! Runtime setting overrides (classic `acquire -o Key=value`).
//!
//! # Audience
//!
//! Host CLI / daemon operators applying dotted or classic PascalCase keys onto
//! a loaded [`crate::Config`] without hand-editing TOML.

use std::path::{Path, PathBuf};

use crate::extras::{classic_key_aliases, FileTimestampMode, PathSanitizationMode};
use crate::pipeline_opts::{ChapterJsonMode, OutputFormat};
use crate::{BadBookAction, Config, Result};

/// Apply classic-style `-o Setting=value` overrides onto `config`.
///
/// Keys may be classic PascalCase (`UseWidevine`) or dotted TOML paths
/// (`output.widevine`). Plugin settings are not `config.toml` keys; they are
/// written on the plugin instance (`bookclerk plugins config set`).
pub fn apply_setting_overrides(config: &mut Config, pairs: &[(&str, &str)]) {
    for (key, value) in pairs {
        let dotted = classic_key_aliases().get(*key).copied().unwrap_or(key);
        apply_dotted_override(config, dotted, value);
    }
}

/// Load config, apply `pairs`, and write the result back to the resolved config path.
///
/// # Arguments
///
/// * `files_dir` - Optional `BOOKCLERK_FILES_DIR` override.
/// * `config_path` - Optional explicit `config.toml` path.
/// * `pairs` - `(key, value)` overrides (classic or dotted).
///
/// # Returns
///
/// The updated [`Config`] after a successful write.
///
/// # Errors
///
/// Propagates load, validation, and write failures as [`crate::ConfigError`].
pub fn apply_config_updates(
    files_dir: Option<PathBuf>,
    config_path: Option<PathBuf>,
    pairs: &[(&str, &str)],
) -> Result<Config> {
    let mut cfg = Config::load(files_dir, config_path.clone())?;
    apply_setting_overrides(&mut cfg, pairs);
    let path = cfg.paths().config_file.clone();
    cfg.write_toml_file(&path)?;
    Ok(cfg)
}

/// Load `path`, apply `pairs`, and write the updated TOML back to the same path.
///
/// # Arguments
///
/// * `path` - Existing `config.toml` to mutate in place.
/// * `pairs` - `(key, value)` overrides (classic or dotted).
///
/// # Errors
///
/// Propagates read, parse, and write failures as [`crate::ConfigError`].
pub fn apply_config_updates_from_path(path: &Path, pairs: &[(&str, &str)]) -> Result<Config> {
    let mut cfg = Config::from_toml_file(path)?;
    apply_setting_overrides(&mut cfg, pairs);
    cfg.write_toml_file(path)?;
    Ok(cfg)
}

/// Applies one dotted `key=value` override onto [`Config`]; unknown keys are logged and ignored.
fn apply_dotted_override(config: &mut Config, key: &str, value: &str) {
    let v = value.trim();
    match key {
        "output.format" => {
            if let Some(format) = OutputFormat::parse(v) {
                config.output.format = format;
            } else {
                config.output.format = if parse_bool(v).unwrap_or(false)
                    || v.eq_ignore_ascii_case("mp3")
                    || v.eq_ignore_ascii_case("lossy")
                {
                    OutputFormat::SingleMp3
                } else {
                    OutputFormat::EnrichedM4b
                };
            }
        }
        "output.copies" => {
            // Every copy must read, or the list is left as it was.
            match v
                .split(',')
                .map(str::trim)
                .filter(|copy| !copy.is_empty())
                .map(crate::OutputCopy::parse)
                .collect::<std::result::Result<Vec<_>, _>>()
            {
                Ok(copies) if copies.len() <= crate::MAX_EXTRA_COPIES => {
                    config.output.copies = copies;
                }
                Ok(copies) => tracing::warn!(
                    key,
                    count = copies.len(),
                    max = crate::MAX_EXTRA_COPIES,
                    "ignoring output.copies: too many copies"
                ),
                Err(err) => tracing::warn!(key, error = %err, "ignoring output.copies"),
            }
        }
        "output.languages" => match crate::parse_output_languages(v) {
            Ok(languages) => config.output.languages = languages,
            Err(err) => tracing::warn!(key, error = %err, "ignoring output.languages"),
        },
        "output.widevine" => config.output.widevine = parse_bool(v).unwrap_or(false),
        "output.xhe_aac" => config.output.xhe_aac = parse_bool(v).unwrap_or(false),
        "output.widevine_cdm_provider" => {
            config.output.widevine_cdm_provider = Some(v.to_string());
        }
        "auth.allow_plaintext" => {
            tracing::warn!(key, "auth.allow_plaintext is no longer supported; Bookclerk always encrypts credentials via the master key (master.key)");
        }
        "auth.password" => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                config.auth.password = None;
            } else {
                crate::redact::register_secret(trimmed);
                config.auth.password = Some(trimmed.to_string());
            }
        }
        "auth.password_file" => {
            tracing::warn!(
                key,
                "auth.password_file is no longer supported; use one of BOOKCLERK_AUTH_PASSWORD_FILE \
                 or BOOKCLERK_AUTH_PASSWORD (not both), or [auth].password (then `bookclerk config master-key wrap` / daemon reload)"
            );
        }
        "output.naming_profile" => {
            if let Some(profile) = crate::NamingProfile::parse(v) {
                config.output.naming_profile = profile;
            }
        }
        "output.folder_template" => config.output.folder_template = Some(v.to_string()),
        "output.file_template" => config.output.file_template = Some(v.to_string()),
        "output.path_sanitization" => {
            config.output.path_sanitization = match v.to_ascii_lowercase().as_str() {
                "windows" | "win" | "ntfs" => PathSanitizationMode::Windows,
                "posix" | "unix" | "linux" | "macos" | "mac" => PathSanitizationMode::Posix,
                "s3" | "object" | "object_storage" => PathSanitizationMode::S3,
                "none" | "off" | "disabled" => PathSanitizationMode::None,
                _ => PathSanitizationMode::Auto,
            };
        }
        "output.max_filename_length" => {
            if let Ok(n) = v.parse() {
                config.output.max_filename_length = n;
            }
        }
        "output.download_cover" => {
            config.output.download_cover = parse_bool(v).unwrap_or(false);
        }
        "output.download_pdf" => config.output.download_pdf = parse_bool(v).unwrap_or(false),
        "output.create_cue" => config.output.create_cue = parse_bool(v).unwrap_or(false),
        "output.keep_codec_in_m4b" => {
            config.output.keep_codec_in_m4b = parse_bool(v).unwrap_or(false);
        }
        "output.fixup_metadata" => {
            config.output.fixup_metadata = parse_bool(v).unwrap_or(false);
        }
        "output.save_chapter_json" | "output.chapter_json" => {
            if let Some(mode) = ChapterJsonMode::parse(v) {
                config.output.chapter_json = mode;
            } else if let Some(b) = parse_bool(v) {
                config.output.save_chapter_json = Some(b);
                config.output.chapter_json = if b {
                    ChapterJsonMode::Tree
                } else {
                    ChapterJsonMode::Off
                };
            }
        }
        "output.save_metadata_json" => {
            config.output.save_metadata_json = parse_bool(v).unwrap_or(false);
        }
        "output.overwrite_existing" => {
            config.output.overwrite_existing = parse_bool(v).unwrap_or(false);
        }
        "output.multi_destination" => {
            config.output.multi_destination = match v.trim().to_ascii_lowercase().as_str() {
                "refetch_missing" | "refetch-missing" => {
                    crate::MultiDestinationMode::RefetchMissing
                }
                "refetch_all" | "refetch-all" => crate::MultiDestinationMode::RefetchAll,
                _ => crate::MultiDestinationMode::SyncMissing,
            };
        }
        "output.missing_files" => {
            if let Some(action) = crate::MissingFileAction::parse(v) {
                config.output.missing_files = action;
            }
        }
        "output.in_progress" => config.output.in_progress = Some(PathBuf::from(v)),
        "diagnostics.share_reports" => {
            config.diagnostics.share_reports = parse_bool(v).unwrap_or(false);
        }
        "diagnostics.share_usage" => {
            config.diagnostics.share_usage = parse_bool(v).unwrap_or(false);
        }
        "output.bad_book_action" => {
            // The serde form is lowercase (`abort`); older docs wrote
            // `Abort`, so case is ignored.
            config.output.bad_book_action = match v.to_ascii_lowercase().as_str() {
                "abort" => BadBookAction::Abort,
                "retry" => BadBookAction::Retry,
                "ignore" => BadBookAction::Ignore,
                _ => BadBookAction::Ask,
            };
        }
        "output.split_files_by_chapter" => {
            if parse_bool(v).unwrap_or(false) {
                config.output.format = OutputFormat::SplitMp3ByChapter;
            }
        }
        "output.split_mp3_max_mb" => {
            if let Ok(n) = v.parse() {
                config.output.split_mp3_max_mb = n;
            }
        }
        "output.chapter_file_template" => {
            config.output.chapter_file_template = Some(v.to_string());
        }
        "output.chapter_title_template" => {
            config.output.chapter_title_template = Some(v.to_string());
        }
        "output.minimum_file_duration_minutes" => {
            if let Ok(n) = v.parse() {
                config.output.minimum_file_duration_minutes = n;
            }
        }
        "output.combine_nested_chapter_titles" => {
            config.output.combine_nested_chapter_titles = parse_bool(v).unwrap_or(false);
        }
        "output.merge_opening_and_end_credits" => {
            config.output.merge_opening_and_end_credits = parse_bool(v).unwrap_or(false);
        }
        "output.strip_unabridged" => {
            config.output.strip_unabridged = parse_bool(v).unwrap_or(false);
        }
        "output.strip_audible_brand_audio" => {
            config.output.strip_audible_brand_audio = parse_bool(v).unwrap_or(false);
        }
        "output.download_clips_bookmarks" => {
            config.output.download_clips_bookmarks = parse_bool(v).unwrap_or(false);
        }
        "output.download_speed_limit_kbps" => {
            if let Ok(n) = v.parse() {
                config.output.download_speed_limit_kbps = n;
            }
        }
        "output.lame.target" => config.output.lame.target = v.to_string(),
        "output.lame.vbr_quality" => {
            if let Ok(n) = v.parse() {
                config.output.lame.vbr_quality = n;
            }
        }
        "output.lame.bitrate_kbps" => {
            if let Ok(n) = v.parse() {
                config.output.lame.bitrate_kbps = n;
            }
        }
        "output.lame.mode" => config.output.lame.mode = v.to_string(),
        "output.lame.downsample_mono" => {
            config.output.lame.downsample_mono = parse_bool(v).unwrap_or(false);
        }
        "output.lame.constant_bitrate" => {
            config.output.lame.constant_bitrate = parse_bool(v).unwrap_or(false);
        }
        "output.max_sample_rate" => {
            config.output.max_sample_rate = v.parse().ok();
        }
        "output.creation_time" => {
            config.output.creation_time = parse_timestamp_mode(v);
        }
        "output.last_write_time" => {
            config.output.last_write_time = parse_timestamp_mode(v);
        }
        "output.cover_size" => config.output.cover_size = v.to_string(),
        "output.chapter_layout" => config.output.chapter_layout = v.to_string(),
        "database.plugin" => {
            config.database.plugin = v.trim().to_string();
        }
        "database.sqlite.path" => {
            let trimmed = v.trim();
            config.database.sqlite.path = if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            };
        }
        "database.postgres.url" => {
            let trimmed = v.trim();
            config.database.postgres.url = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }
        "database.postgres.url_file" => {
            let trimmed = v.trim();
            config.database.postgres.url_file = if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            };
        }
        "database.postgres.connections.max" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.database.postgres.connections.max = n;
            }
        }
        "database.postgres.connections.library" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.database.postgres.connections.library = n;
            }
        }
        "database.postgres.connections.per_binding" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.database.postgres.connections.per_binding = n;
            }
        }
        "database.postgres.connections.maintenance" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.database.postgres.connections.maintenance = n;
            }
        }
        "database.postgres.connections.listener" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.database.postgres.connections.listener = Some(n);
            }
        }
        "database.postgres.connections.idle_timeout_secs" => {
            if let Ok(n) = v.trim().parse::<u64>() {
                config.database.postgres.connections.idle_timeout_secs = n;
            }
        }
        "database.postgres.connections.acquire_timeout_secs" => {
            if let Ok(n) = v.trim().parse::<u64>() {
                config.database.postgres.connections.acquire_timeout_secs = n;
            }
        }
        "daemon.listen" => match crate::ListenAddrs::parse_list(v) {
            Ok(addrs) => config.daemon.listen = addrs,
            Err(err) => {
                tracing::warn!(key, value = v, error = %err, "invalid daemon.listen; ignoring")
            }
        },
        "daemon.auth.enabled" => {
            if let Some(b) = parse_bool(v) {
                config.daemon.auth.enabled = b;
            }
        }
        "daemon.auth.require_second_factor" => {
            if let Some(b) = parse_bool(v) {
                config.daemon.auth.require_second_factor = b;
            }
        }
        "daemon.auth.tray_handoff_ttl_secs" => {
            if let Ok(secs) = v.trim().parse::<u64>() {
                config.daemon.auth.tray_handoff_ttl_secs = secs.clamp(
                    crate::TRAY_HANDOFF_TTL_SECS_MIN,
                    crate::TRAY_HANDOFF_TTL_SECS_MAX,
                );
            }
        }
        "library.auto_acquire" => config.library.auto_acquire = parse_bool(v).unwrap_or(false),
        "library.import_episodes" => {
            config.library.import_episodes = parse_bool(v).unwrap_or(true);
        }
        "library.import_plus_titles" => {
            config.library.import_plus_titles = parse_bool(v).unwrap_or(true);
        }
        "library.download_episodes" => {
            config.library.download_episodes = parse_bool(v).unwrap_or(true);
        }
        "library.save_podcasts_to_parent_folder" => {
            config.library.save_podcasts_to_parent_folder = parse_bool(v).unwrap_or(false);
        }
        "library.enrich_from_audible" => {
            config.library.enrich_from_audible = parse_bool(v).unwrap_or(true);
        }
        "library.enrich_min_confidence" => {
            if let Ok(n) = v.parse::<u8>() {
                config.library.enrich_min_confidence = n.min(100);
            }
        }
        "library.fix_storage_layout" => {
            config.library.fix_storage_layout = parse_bool(v).unwrap_or(false);
        }
        "library.upgrade_quality" => {
            config.library.upgrade_quality = parse_bool(v).unwrap_or(false);
        }
        "library.upgrade_daily_limit" => {
            if let Ok(n) = v.trim().parse::<u32>() {
                config.library.upgrade_daily_limit = n.clamp(1, crate::MAX_UPGRADE_DAILY_LIMIT);
            }
        }
        "library.scan_interval_minutes" => {
            if v.eq_ignore_ascii_case("true") {
                config.library.scan_interval_minutes = 5;
            } else if v.eq_ignore_ascii_case("false") {
                config.library.scan_interval_minutes = 0;
            } else if let Ok(n) = v.parse() {
                config.library.scan_interval_minutes = n;
            }
        }
        "jobs.max_pending" => {
            if let Ok(n) = v.parse::<u32>() {
                config.jobs.max_pending = n.max(1);
            }
        }
        "jobs.lease_seconds" => {
            if let Ok(n) = v.parse::<u64>() {
                config.jobs.lease_seconds = n.max(5);
            }
        }
        "jobs.max_attempts" => {
            if let Ok(n) = v.parse::<u32>() {
                config.jobs.max_attempts = n.max(1);
            }
        }
        "jobs.retention_days" => {
            if let Ok(n) = v.parse::<u64>() {
                config.jobs.retention_days = n.max(1);
            }
        }
        "jobs.temp_quota_bytes" => {
            if let Ok(n) = v.parse::<u64>() {
                config.jobs.temp_quota_bytes = n;
            }
        }
        "jobs.concurrency.network" => {
            if let Ok(n) = v.parse::<u32>() {
                config.jobs.concurrency.network = n.max(1);
            }
        }
        "events.retention_days" => {
            if let Ok(n) = v.parse::<u64>() {
                config.events.retention_days = n.max(1);
            }
        }
        "events.dead_letter_retention_days" => {
            if let Ok(n) = v.parse::<u64>() {
                config.events.dead_letter_retention_days = n.max(1);
            }
        }
        "events.concurrency" => {
            if let Ok(n) = v.parse::<u32>() {
                config.events.concurrency = n.max(1);
            }
        }
        "discovery.listen_sync_interval_minutes" => {
            if let Ok(n) = v.parse() {
                config.discovery.listen_sync_interval_minutes = n;
            }
        }
        "discovery.recommend_limit" => {
            if let Ok(n) = v.parse::<usize>() {
                config.discovery.recommend_limit = n.max(1);
            }
        }
        "discovery.pool_max_listings" => {
            if let Ok(n) = v.parse::<u64>() {
                config.discovery.pool_max_listings = n.max(crate::settings::MIN_POOL_MAX_LISTINGS);
            }
        }
        "discovery.catalog_fill_daily_calls" => {
            if let Ok(n) = v.parse::<u32>() {
                config.discovery.catalog_fill_daily_calls = n;
            }
        }
        "integrations.public_origin" => {
            config.integrations.public_origin = (!v.is_empty()).then(|| v.to_string());
        }
        "integrations.claim_ticket_ttl_hours" => {
            if let Ok(n) = v.parse::<u64>() {
                config.integrations.claim_ticket_ttl_hours = n.max(1);
            }
        }
        "integrations.portal_session_ttl_hours" => {
            if let Ok(n) = v.parse::<u64>() {
                config.integrations.portal_session_ttl_hours = n.max(1);
            }
        }
        "plugins.webhooks" => {
            if let Some(exposure) = crate::WebhooksExposure::parse(v) {
                config.plugins.webhooks = exposure;
            }
        }
        "plugins.isolation" => {
            if let Some(isolation) = crate::Isolation::parse(v) {
                config.plugins.isolation = isolation;
            }
        }
        "media.isolation" => {
            if let Some(isolation) = crate::Isolation::parse(v) {
                config.media.isolation = isolation;
            }
        }
        "media.fingerprints" => {
            if let Some(on) = parse_bool(v) {
                config.media.fingerprints = on;
            }
        }
        "media.transcripts" => {
            if let Some(when) = crate::Transcripts::parse(v) {
                config.media.transcripts = when;
            }
        }
        "plugins.jail.memory_mib" => {
            if v.is_empty() {
                config.plugins.jail.memory_mib = None;
            } else if let Ok(n) = v.parse::<u64>() {
                config.plugins.jail.memory_mib = Some(n);
            }
        }
        "plugins.jail.cpu_rate_percent" | "plugins.jail.cpu_cores" => {
            if v.is_empty() {
                // Empty resets to the platform default (80% of one core).
                config.plugins.jail.cpu_rate_percent = Some(80);
            } else if v.contains('.') {
                if let Ok(cores) = v.parse::<f64>() {
                    let pct = ((cores * 100.0).round() as u32)
                        .clamp(1, crate::plugins::host_cpu_rate_max());
                    config.plugins.jail.cpu_rate_percent = Some(pct);
                }
            } else if let Ok(n) = v.parse::<u32>() {
                config.plugins.jail.cpu_rate_percent =
                    Some(n.clamp(1, crate::plugins::host_cpu_rate_max()));
            }
        }
        "plugins.jail.extra_processes" => {
            if v.is_empty() {
                config.plugins.jail.extra_processes = Some(2);
            } else if let Ok(n) = v.parse::<u32>() {
                config.plugins.jail.extra_processes = Some(n.min(62));
            }
        }
        _ => tracing::warn!(key, value = v, "unknown setting override; ignoring"),
    }
}

/// Maps `purchased` / `published` (and aliases) onto [`FileTimestampMode`]; anything else is `Now`.
fn parse_timestamp_mode(v: &str) -> FileTimestampMode {
    match v.to_ascii_lowercase().as_str() {
        "purchased" | "dateadded" => FileTimestampMode::Purchased,
        "published" | "releasedate" => FileTimestampMode::Published,
        _ => FileTimestampMode::Now,
    }
}

/// Parses `1`/`true`/`yes`/`on` or `0`/`false`/`no`/`off`; other strings are `None`.
fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One value per dotted key that differs from the default configuration.
    const NON_DEFAULT_OVERRIDES: &[(&str, &str)] = &[
        ("output.format", "mp3"),
        ("output.copies", "mp3:64k-mono"),
        ("output.languages", "en,es"),
        ("output.widevine", "true"),
        ("output.xhe_aac", "true"),
        ("output.widevine_cdm_provider", "libation"),
        ("output.naming_profile", "classic"),
        ("output.folder_template", "<author>"),
        ("output.file_template", "<title>"),
        ("output.path_sanitization", "windows"),
        ("output.max_filename_length", "77"),
        ("output.download_cover", "false"),
        ("output.download_pdf", "false"),
        ("output.create_cue", "true"),
        ("output.fixup_metadata", "false"),
        ("output.chapter_json", "true"),
        ("output.save_metadata_json", "true"),
        ("output.overwrite_existing", "true"),
        ("output.multi_destination", "refetch_all"),
        ("output.in_progress", "/in-progress"),
        ("output.bad_book_action", "Abort"),
        ("output.split_files_by_chapter", "true"),
        ("output.split_mp3_max_mb", "77"),
        ("output.chapter_file_template", "<ch#>"),
        ("output.chapter_title_template", "<ch title>"),
        ("output.minimum_file_duration_minutes", "77"),
        ("output.combine_nested_chapter_titles", "true"),
        ("output.merge_opening_and_end_credits", "true"),
        ("output.strip_unabridged", "true"),
        ("output.strip_audible_brand_audio", "true"),
        ("output.download_clips_bookmarks", "true"),
        ("output.download_speed_limit_kbps", "77"),
        ("output.lame.target", "bitrate-77"),
        ("output.lame.vbr_quality", "7"),
        ("output.lame.bitrate_kbps", "77"),
        ("output.lame.mode", "mode-77"),
        ("output.lame.downsample_mono", "true"),
        ("output.lame.constant_bitrate", "true"),
        ("output.max_sample_rate", "22050"),
        ("output.creation_time", "published"),
        ("output.last_write_time", "published"),
        ("output.cover_size", "size-77"),
        ("output.chapter_layout", "layout-77"),
        ("database.plugin", "postgres"),
        ("database.sqlite.path", "/db/library.db"),
        ("database.postgres.url", "postgres://db.example/library"),
        ("database.postgres.url_file", "/run/postgres-url"),
        ("database.postgres.connections.max", "9"),
        ("database.postgres.connections.library", "7"),
        ("database.postgres.connections.per_binding", "3"),
        ("database.postgres.connections.maintenance", "1"),
        ("database.postgres.connections.listener", "2"),
        ("database.postgres.connections.idle_timeout_secs", "60"),
        ("database.postgres.connections.acquire_timeout_secs", "7"),
        ("daemon.listen", "127.0.0.1:7777"),
        ("daemon.auth.enabled", "false"),
        ("daemon.auth.require_second_factor", "true"),
        ("daemon.auth.tray_handoff_ttl_secs", "77"),
        ("library.auto_acquire", "true"),
        ("library.import_episodes", "false"),
        ("library.import_plus_titles", "false"),
        ("library.download_episodes", "false"),
        ("library.save_podcasts_to_parent_folder", "true"),
        ("library.enrich_from_audible", "false"),
        ("library.enrich_min_confidence", "77"),
        ("library.fix_storage_layout", "true"),
        ("library.scan_interval_minutes", "77"),
        ("library.upgrade_quality", "true"),
        ("library.upgrade_daily_limit", "7"),
        ("jobs.max_pending", "77"),
        ("jobs.lease_seconds", "77"),
        ("jobs.max_attempts", "7"),
        ("jobs.retention_days", "77"),
        ("jobs.temp_quota_bytes", "7777777"),
        ("jobs.concurrency.network", "7"),
        ("events.retention_days", "77"),
        ("events.dead_letter_retention_days", "77"),
        ("events.concurrency", "7"),
        ("discovery.listen_sync_interval_minutes", "77"),
        ("discovery.recommend_limit", "77"),
        ("discovery.pool_max_listings", "7777"),
        ("discovery.catalog_fill_daily_calls", "77"),
        ("integrations.public_origin", "https://library.example"),
        ("integrations.claim_ticket_ttl_hours", "77"),
        ("integrations.portal_session_ttl_hours", "77"),
        ("plugins.isolation", "off"),
        ("plugins.webhooks", "off"),
        ("media.isolation", "off"),
        ("media.fingerprints", "false"),
        ("media.transcripts", "always"),
        ("plugins.jail.memory_mib", "777"),
        ("plugins.jail.cpu_rate_percent", "7"),
        ("plugins.jail.extra_processes", "7"),
    ];

    /// A value that names no transcript mode leaves the setting alone.
    #[test]
    fn an_unknown_transcript_mode_changes_nothing() {
        let mut config = Config::default();
        apply_setting_overrides(&mut config, &[("media.transcripts", "sometimes")]);
        assert_eq!(config.media.transcripts, crate::Transcripts::Idle);
    }

    #[test]
    fn every_dotted_override_changes_the_written_config() {
        let default = Config::default().to_toml_string().expect("default");
        let mut unchanged = Vec::new();
        for (key, value) in NON_DEFAULT_OVERRIDES {
            let mut cfg = Config::default();
            apply_setting_overrides(&mut cfg, &[(key, value)]);
            if cfg.to_toml_string().expect("serialize") == default {
                unchanged.push(*key);
            }
        }
        assert!(unchanged.is_empty(), "no effect: {unchanged:?}");
    }

    #[test]
    fn connection_budget_overrides_set_numbers_and_ignore_the_rest() {
        let keys = [
            "max",
            "library",
            "per_binding",
            "maintenance",
            "listener",
            "idle_timeout_secs",
            "acquire_timeout_secs",
        ];
        for key in keys {
            let key = format!("database.postgres.connections.{key}");
            let set = with(&key, " 42 ").database.postgres.connections;
            assert_ne!(set, crate::PostgresConnectionsConfig::default(), "{key}");
            let ignored = with(&key, "many").database.postgres.connections;
            assert_eq!(
                ignored,
                crate::PostgresConnectionsConfig::default(),
                "{key}"
            );
        }
    }

    /// Applies one override to a default configuration.
    fn with(key: &str, value: &str) -> Config {
        let mut cfg = Config::default();
        apply_setting_overrides(&mut cfg, &[(key, value)]);
        cfg
    }

    #[test]
    fn auth_password_override_sets_and_clears_the_password() {
        let mut cfg = with("auth.password", "  test-only-wrap-value  ");
        assert_eq!(cfg.auth.password.as_deref(), Some("test-only-wrap-value"));
        apply_setting_overrides(&mut cfg, &[("auth.password", " ")]);
        assert_eq!(cfg.auth.password, None);
    }

    #[test]
    fn enum_overrides_map_each_spelling() {
        let sanitize = |v: &str| with("output.path_sanitization", v).output.path_sanitization;
        for v in ["windows", "win", "ntfs"] {
            assert_eq!(sanitize(v), PathSanitizationMode::Windows, "{v}");
        }
        for v in ["posix", "unix", "linux", "macos", "MAC"] {
            assert_eq!(sanitize(v), PathSanitizationMode::Posix, "{v}");
        }
        for v in ["s3", "object", "object_storage"] {
            assert_eq!(sanitize(v), PathSanitizationMode::S3, "{v}");
        }
        for v in ["none", "off", "disabled"] {
            assert_eq!(sanitize(v), PathSanitizationMode::None, "{v}");
        }
        assert_eq!(sanitize("other"), PathSanitizationMode::Auto);

        let missing = |v: &str| with("output.missing_files", v).output.missing_files;
        assert_eq!(missing("Restore"), crate::MissingFileAction::Restore);
        assert_eq!(
            missing("mark-missing"),
            crate::MissingFileAction::MarkMissing
        );
        assert_eq!(missing("other"), crate::MissingFileAction::MarkMissing);

        let multi = |v: &str| with("output.multi_destination", v).output.multi_destination;
        for v in ["refetch_missing", "refetch-missing"] {
            assert_eq!(multi(v), crate::MultiDestinationMode::RefetchMissing, "{v}");
        }
        for v in ["refetch_all", "Refetch-All"] {
            assert_eq!(multi(v), crate::MultiDestinationMode::RefetchAll, "{v}");
        }
        assert_eq!(multi("other"), crate::MultiDestinationMode::SyncMissing);

        let bad = |v: &str| with("output.bad_book_action", v).output.bad_book_action;
        assert_eq!(bad("Abort"), BadBookAction::Abort);
        assert_eq!(bad("Retry"), BadBookAction::Retry);
        assert_eq!(bad("Ignore"), BadBookAction::Ignore);
        assert_eq!(bad("abort"), BadBookAction::Abort);
        assert_eq!(bad(" RETRY "), BadBookAction::Retry);
        assert_eq!(bad("ignore"), BadBookAction::Ignore);
        assert_eq!(bad("ask"), BadBookAction::Ask);
        assert_eq!(bad("Bogus"), BadBookAction::Ask);
    }

    /// The spelling the config file and the API write for an enum value
    /// (its serde form).
    fn serde_spelling<T: serde::Serialize>(value: T) -> String {
        match serde_json::to_value(value).unwrap() {
            serde_json::Value::String(s) => s,
            other => panic!("not a string enum: {other}"),
        }
    }

    /// Every enum override accepts the spelling `config.toml` and the API
    /// use for each value, so an override never silently falls back to the
    /// default.
    #[test]
    fn enum_overrides_accept_their_serde_spelling() {
        use crate::{MultiDestinationMode, NamingProfile};
        let with = |k: &str, v: &str| {
            let mut config = Config::default();
            apply_setting_overrides(&mut config, &[(k, v)]);
            config
        };
        for value in [
            BadBookAction::Ask,
            BadBookAction::Abort,
            BadBookAction::Retry,
            BadBookAction::Ignore,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.bad_book_action", &spelled)
                    .output
                    .bad_book_action,
                value,
                "{spelled}"
            );
        }
        for value in [
            FileTimestampMode::Now,
            FileTimestampMode::Purchased,
            FileTimestampMode::Published,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.creation_time", &spelled).output.creation_time,
                value,
                "{spelled}"
            );
            assert_eq!(
                with("output.last_write_time", &spelled)
                    .output
                    .last_write_time,
                value,
                "{spelled}"
            );
        }
        for value in [
            PathSanitizationMode::Auto,
            PathSanitizationMode::Windows,
            PathSanitizationMode::Posix,
            PathSanitizationMode::S3,
            PathSanitizationMode::None,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.path_sanitization", &spelled)
                    .output
                    .path_sanitization,
                value,
                "{spelled}"
            );
        }
        for value in [
            MultiDestinationMode::SyncMissing,
            MultiDestinationMode::RefetchMissing,
            MultiDestinationMode::RefetchAll,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.multi_destination", &spelled)
                    .output
                    .multi_destination,
                value,
                "{spelled}"
            );
        }
        for value in [NamingProfile::Classic, NamingProfile::Audiobookshelf] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.naming_profile", &spelled)
                    .output
                    .naming_profile,
                value,
                "{spelled}"
            );
        }
        for value in [
            ChapterJsonMode::Off,
            ChapterJsonMode::Flat,
            ChapterJsonMode::Tree,
            ChapterJsonMode::Both,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.chapter_json", &spelled).output.chapter_json,
                value,
                "{spelled}"
            );
        }
        for value in [
            OutputFormat::EnrichedM4b,
            OutputFormat::SingleMp3,
            OutputFormat::SplitMp3ByChapter,
            OutputFormat::SplitMp3BySize,
            OutputFormat::Opus,
            OutputFormat::None,
        ] {
            let spelled = serde_spelling(value);
            assert_eq!(
                with("output.format", &spelled).output.format,
                value,
                "{spelled}"
            );
        }
    }

    #[test]
    fn output_format_falls_back_on_lossy_words() {
        let format = |v: &str| with("output.format", v).output.format;
        assert_eq!(format("yes"), OutputFormat::SingleMp3);
        assert_eq!(format("lossy"), OutputFormat::SingleMp3);
        assert_eq!(format("no"), OutputFormat::EnrichedM4b);
        assert_eq!(format("anything"), OutputFormat::EnrichedM4b);
    }

    #[test]
    fn public_origin_and_cpu_cores_overrides() {
        assert_eq!(
            with("integrations.public_origin", "https://library.example")
                .integrations
                .public_origin
                .as_deref(),
            Some("https://library.example")
        );
        let mut cfg = with("integrations.public_origin", "https://library.example");
        apply_setting_overrides(&mut cfg, &[("integrations.public_origin", "")]);
        assert_eq!(cfg.integrations.public_origin, None);

        let cpu = |v: &str| {
            with("plugins.jail.cpu_cores", v)
                .plugins
                .jail
                .cpu_rate_percent
        };
        assert_eq!(cpu("0.5"), Some(50), "half a core is 50%");
        assert_eq!(cpu("0.25"), Some(25));
        assert_eq!(cpu(""), Some(80));
    }

    #[test]
    fn discovery_overrides_set_the_sync_interval() {
        let mut cfg = Config::default();
        apply_setting_overrides(
            &mut cfg,
            &[("discovery.listen_sync_interval_minutes", "17")],
        );
        assert_eq!(cfg.discovery.listen_sync_interval_minutes, 17);
        apply_setting_overrides(
            &mut cfg,
            &[("discovery.listen_sync_interval_minutes", "soon")],
        );
        assert_eq!(
            cfg.discovery.listen_sync_interval_minutes, 17,
            "unparsable keeps the value"
        );
    }

    #[test]
    fn dotted_override_sets_widevine() {
        let mut cfg = Config::default();
        apply_setting_overrides(&mut cfg, &[("output.widevine", "true")]);
        assert!(cfg.output.widevine);
    }

    #[test]
    fn dotted_override_sets_daemon_listen_and_auth() {
        let mut cfg = Config::default();
        apply_setting_overrides(
            &mut cfg,
            &[
                ("daemon.listen", "[::1]:8787"),
                ("daemon.auth.enabled", "false"),
                ("daemon.auth.tray_handoff_ttl_secs", "45"),
            ],
        );
        assert_eq!(cfg.daemon.listen.as_slice(), ["[::1]:8787"]);
        assert!(!cfg.daemon.auth.enabled);
        assert_eq!(cfg.daemon.auth.tray_handoff_ttl_secs, 45);
        apply_setting_overrides(&mut cfg, &[("daemon.auth.tray_handoff_ttl_secs", "10")]);
        assert_eq!(cfg.daemon.auth.tray_handoff_ttl_secs, 30);
        apply_setting_overrides(&mut cfg, &[("daemon.auth.tray_handoff_ttl_secs", "9999")]);
        assert_eq!(cfg.daemon.auth.tray_handoff_ttl_secs, 900);
    }

    #[test]
    fn enrich_from_audible_defaults_true_and_override() {
        let cfg = Config::default();
        assert!(cfg.library.enrich_from_audible);
        assert_eq!(cfg.library.enrich_min_confidence, 90);
        let mut cfg = Config::default();
        apply_setting_overrides(&mut cfg, &[("library.enrich_from_audible", "false")]);
        assert!(!cfg.library.enrich_from_audible);
        apply_setting_overrides(&mut cfg, &[("library.enrich_min_confidence", "85")]);
        assert_eq!(cfg.library.enrich_min_confidence, 85);
    }

    #[test]
    fn database_connection_overrides_persist() {
        let mut cfg = Config::default();
        apply_setting_overrides(
            &mut cfg,
            &[
                ("database.sqlite.path", "custom.db"),
                ("database.postgres.url", "postgres://localhost/bookclerk"),
                ("database.plugin", ""),
            ],
        );
        assert_eq!(
            cfg.database.sqlite.path.as_deref(),
            Some(std::path::Path::new("custom.db"))
        );
        assert_eq!(
            cfg.database.postgres.url.as_deref(),
            Some("postgres://localhost/bookclerk")
        );
        assert_eq!(cfg.database.plugin, "");
    }
}
