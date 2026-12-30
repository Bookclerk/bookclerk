//! Per-fetch download options: the host's wire fetch knobs plus the
//! instance's own settings.

use audible_rs::downloader::Quality;
use bookclerk_plugin_sdk::FetchOptions;
use serde_json::Value;

use crate::cdm::{DeviceService, OwnDevice};

/// Audible license bitrate tier, the instance's `bitrate` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bitrate {
    /// Highest bitrate Audible offers for the title (the default).
    #[default]
    High,
    /// Audible's standard, lower bitrate.
    Normal,
}

impl Bitrate {
    /// Reads the instance's `bitrate` setting (`high` / `normal`, any case).
    ///
    /// # Arguments
    ///
    /// * `source_config` - The instance's settings document; may be `null`.
    ///
    /// # Returns
    ///
    /// The configured tier, or [`Bitrate::High`] when the setting is missing
    /// or holds an unknown value.
    #[must_use]
    pub fn from_source_config(source_config: &Value) -> Self {
        source_config
            .get("bitrate")
            .and_then(Value::as_str)
            .and_then(|raw| match raw.trim().to_ascii_lowercase().as_str() {
                "high" => Some(Self::High),
                "normal" => Some(Self::Normal),
                _ => None,
            })
            .unwrap_or_default()
    }
}

impl From<Bitrate> for Quality {
    fn from(bitrate: Bitrate) -> Self {
        match bitrate {
            Bitrate::High => Self::High,
            Bitrate::Normal => Self::Normal,
        }
    }
}

/// What one `fetchTitle` call asks of the download path.
///
/// Packaging (format, naming, tagging) is the host's job after the guest
/// returns plain audio, so only the knobs that change what is downloaded
/// live here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOptions {
    /// License bitrate tier.
    pub quality: Bitrate,
    /// Prefer the Widevine/CENC download when Audible offers it.
    pub widevine: bool,
    /// Prefer xHE-AAC on the Widevine path when offered.
    pub xhe_aac: bool,
    /// The operator's own Widevine device file, from the plugin's settings.
    pub own_device: Option<OwnDevice>,
    /// The service that hands out Widevine device files, and whether the
    /// account's owner allows it.
    pub device_service: DeviceService,
    /// Cover image size to request (`500`, `1215` or `native`).
    pub cover_size: String,
    /// Chapter API layout to request (`tree` or `flat`).
    pub chapter_layout: String,
    /// Trim Audible's brand intro and outro from the remux window.
    pub strip_brand_audio: bool,
    /// Download speed cap in KB/s (`0` = unlimited).
    pub download_speed_limit_kbps: u32,
    /// Hand back the account's library record of the title as a
    /// `catalogRecord` file.
    pub save_metadata_json: bool,
    /// Hand back the account's clips and bookmarks as an `annotations` file.
    pub download_clips_bookmarks: bool,
    /// Hand back the title's PDF as a `companionPdf` file when it has one.
    pub download_pdf: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            quality: Bitrate::default(),
            widevine: false,
            xhe_aac: false,
            own_device: None,
            device_service: DeviceService::Off,
            cover_size: String::from("500"),
            chapter_layout: String::from("tree"),
            strip_brand_audio: false,
            download_speed_limit_kbps: 0,
            save_metadata_json: false,
            download_clips_bookmarks: false,
            download_pdf: false,
        }
    }
}

impl DownloadOptions {
    /// Builds the options for one fetch from the host's wire knobs and the
    /// instance's settings.
    ///
    /// Empty `cover_size` and `chapter_layout` keep the defaults (`500` and
    /// `tree`). `own_device` stays unset and `device_service` off: both need
    /// the plugin's sealed settings, which do not come with the call.
    ///
    /// # Arguments
    ///
    /// * `fetch` - `FetchTitleParams.fetch` as the host sent it.
    /// * `source_config` - The instance's settings document.
    #[must_use]
    pub fn from_host(fetch: &FetchOptions, source_config: &Value) -> Self {
        let defaults = Self::default();
        Self {
            quality: Bitrate::from_source_config(source_config),
            widevine: switch(source_config, "widevine", false),
            xhe_aac: switch(source_config, "xhe_aac", false),
            own_device: None,
            device_service: DeviceService::Off,
            cover_size: non_empty_or(&fetch.cover_size, defaults.cover_size),
            chapter_layout: non_empty_or(&fetch.chapter_layout, defaults.chapter_layout),
            strip_brand_audio: switch(source_config, "strip_brand_audio", false),
            download_speed_limit_kbps: fetch.download_speed_limit_kbps,
            save_metadata_json: fetch.save_metadata_json,
            download_clips_bookmarks: fetch.download_clips_bookmarks,
            download_pdf: fetch.download_pdf,
        }
    }
}

/// The on/off setting `key` of the instance's settings document, or
/// `default` when the document holds no boolean there.
pub(crate) fn switch(source_config: &Value, key: &str, default: bool) -> bool {
    source_config
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// Returns `value` unless it is empty, in which case `fallback`.
fn non_empty_or(value: &str, fallback: String) -> String {
    if value.is_empty() {
        fallback
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bitrate_reads_the_setting_and_defaults_to_high() {
        assert_eq!(
            Bitrate::from_source_config(&json!({"bitrate": " Normal "})),
            Bitrate::Normal
        );
        assert_eq!(
            Bitrate::from_source_config(&json!({"bitrate": "high"})),
            Bitrate::High
        );
        assert_eq!(
            Bitrate::from_source_config(&json!({"bitrate": "lossless"})),
            Bitrate::High
        );
        assert_eq!(Bitrate::from_source_config(&Value::Null), Bitrate::High);
    }

    #[test]
    fn host_knobs_and_settings_overlay_the_defaults() {
        let fetch = FetchOptions {
            cover_size: "1215".into(),
            chapter_layout: String::new(),
            download_speed_limit_kbps: 512,
            save_metadata_json: true,
            download_clips_bookmarks: true,
            download_pdf: true,
            ..FetchOptions::default()
        };
        let settings = json!({
            "bitrate": "normal", "widevine": true, "xhe_aac": true, "strip_brand_audio": true
        });
        let options = DownloadOptions::from_host(&fetch, &settings);
        assert_eq!(
            options,
            DownloadOptions {
                quality: Bitrate::Normal,
                widevine: true,
                xhe_aac: true,
                own_device: None,
                device_service: DeviceService::Off,
                cover_size: "1215".into(),
                chapter_layout: "tree".into(),
                strip_brand_audio: true,
                download_speed_limit_kbps: 512,
                save_metadata_json: true,
                download_clips_bookmarks: true,
                download_pdf: true,
            }
        );
        // An instance with no settings yet downloads the plain way.
        for unset in [Value::Null, json!({"widevine": "true"})] {
            let options = DownloadOptions::from_host(&fetch, &unset);
            assert!(!options.widevine && !options.xhe_aac && !options.strip_brand_audio);
        }
    }
}
