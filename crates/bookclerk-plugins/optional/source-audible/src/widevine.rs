//! Widevine download path via audible-rs — matches Audible’s Android L3 stack.
//!
//! Audible Widevine acquire flow:
//! 1. `licenserequest` with `drm_types: ["Widevine","Mpeg"]` (Android account)
//! 2. DASH MPD → one CENC fragmented MP4 (`BaseURL`) + PSSH
//! 3. CDM challenge → `drmlicense` → content key (KID/key)
//! 4. Ranged download of the fMP4, then native DASH/CENC decrypt
//!
//! Codecs: AAC-LC always; optional xHE-AAC. Spatial audio (Dolby Atmos,
//! E-AC-3, AC-4) is never requested: it needs Widevine L1, and the license
//! request always asks for stereo ([`STEREO_ONLY`]).

use std::path::{Path, PathBuf};

use crate::cdm::WidevineCdm;
use crate::error::{AudibleError, Result};
use crate::options::Bitrate;
use audible_rs::api::client::Client;
use audible_rs::downloader::{
    self, download_cenc_to_file, request_drmlicense, request_widevine_license, Quality,
    WidevineGrant,
};
use audible_rs::widevine::{mpd, Cdm};

/// The spatial flag of every license request: Bookclerk never asks Audible
/// for spatial audio.
const STEREO_ONLY: bool = false;

/// Lowercase hex encoding of a KID or content key.
fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Result of a Widevine (or Mpeg-fallback) download into `work_dir`.
#[derive(Debug, Clone)]
pub struct WidevineDownload {
    /// Filesystem path for this value.
    pub path: PathBuf,
    /// DRM type.
    pub drm_type: String,
    /// Content format.
    pub content_format: Option<String>,
    /// Content size.
    pub content_size: Option<u64>,
    /// CENC key id (hex); absent for plain Mpeg.
    pub kid: Option<String>,
    /// CENC content key (hex).
    pub key: Option<String>,
    /// Needs decrypt.
    pub needs_decrypt: bool,
    /// Pdf URL.
    pub pdf_url: Option<String>,
}

#[derive(Debug, Clone)]
/// Hex-encoded CENC KID/key pair cached beside a download (mode `0o600` on Unix).
struct CachedKey {
    /// 16-byte content key id as lowercase hex.
    kid: String,
    /// 16-byte CENC content key as lowercase hex; never logged.
    key: String,
}

/// Request Widevine license, fetch MPD, obtain content key, download CENC (or plain MP3).
///
/// The request always asks for stereo audio ([`STEREO_ONLY`]).
pub async fn fetch_widevine_download(
    client: &Client,
    marketplace: &str,
    asin: &str,
    quality: Bitrate,
    xhe: bool,
    cdm: &WidevineCdm,
    work_dir: &Path,
) -> Result<WidevineDownload> {
    let grant = request_widevine_license(
        client,
        marketplace,
        asin,
        Quality::from(quality),
        STEREO_ONLY,
        xhe,
    )
    .await
    .map_err(AudibleError::from)?;

    match grant {
        WidevineGrant::Mpeg(mpeg) => {
            tracing::info!(asin, "Widevine request fell back to plain Mpeg download");
            let dest = work_dir.join(format!("{asin}.mp3"));
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let (_outcome, path) = crate::retry::resume_transfer(|first| {
                download_cenc_to_file(
                    &mpeg.offline_url,
                    &dest,
                    mpeg.content_size,
                    first,
                    None,
                    &["audio/mpeg", "audio/mp3"],
                    None,
                )
            })
            .await
            .map_err(|err| AudibleError::Download(err.to_string()))?;
            Ok(WidevineDownload {
                path,
                drm_type: "Mpeg".into(),
                content_format: Some(mpeg.content_format),
                content_size: mpeg.content_size,
                kid: None,
                key: None,
                needs_decrypt: false,
                pdf_url: None,
            })
        }
        WidevineGrant::Widevine(license) => {
            let pdf_url = license.pdf_url.clone();
            let mpd_xml = fetch_text(&license.mpd_url).await?;
            let stream = mpd::parse(&mpd_xml, &license.mpd_url).map_err(|err| {
                AudibleError::Widevine(format!("MPD parse failed for {asin}: {err}"))
            })?;

            let enc_path = work_dir.join(format!(
                "{asin}.{}.cenc",
                stream.content_format.replace('/', "_")
            ));
            if let Some(parent) = enc_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }

            let cached = obtain_content_key(
                client,
                marketplace,
                asin,
                &cdm.cdm,
                &stream.pssh_init_data,
                &enc_path,
            )
            .await?;

            let version = license.version_tag();
            let (_outcome, path) = crate::retry::resume_transfer(|first| {
                download_cenc_to_file(
                    &stream.content_url,
                    &enc_path,
                    license.content_size,
                    first,
                    None,
                    &["audio/mp4", "video/mp4"],
                    version.as_deref(),
                )
            })
            .await
            .map_err(|err| AudibleError::Download(err.to_string()))?;

            Ok(WidevineDownload {
                path,
                drm_type: "Widevine".into(),
                content_format: Some(stream.content_format),
                content_size: license.content_size,
                kid: Some(cached.kid),
                key: Some(cached.key),
                needs_decrypt: true,
                pdf_url,
            })
        }
    }
}

/// Returns a cached `.wvkey` or runs a CDM challenge/`drmlicense` exchange and writes the pair.
async fn obtain_content_key(
    client: &Client,
    marketplace: &str,
    asin: &str,
    cdm: &Cdm,
    pssh_init_data: &[u8],
    enc_path: &Path,
) -> Result<CachedKey> {
    let wvkey_path = enc_path.with_extension("wvkey");
    if let Some(cached) = read_wvkey(&wvkey_path) {
        return Ok(cached);
    }

    let challenge = cdm
        .challenge(pssh_init_data, true)
        .map_err(|err| AudibleError::Widevine(format!("CDM challenge failed: {err}")))?;
    let license = request_drmlicense(client, marketplace, asin, &challenge.message)
        .await
        .map_err(AudibleError::from)?;
    let key = cdm
        .parse_license(&challenge, &license)
        .map_err(|err| AudibleError::Widevine(format!("CDM license parse failed: {err}")))?
        .into_iter()
        .next()
        .ok_or_else(|| AudibleError::Widevine("license returned no content key".into()))?;
    let cached = CachedKey {
        kid: hex_encode(&key.kid),
        key: hex_encode(&key.key),
    };
    let _ = write_wvkey(&wvkey_path, &cached);
    Ok(cached)
}

/// Loads a `.wvkey` JSON pair when both hex fields decode to 16 bytes; otherwise `None`.
fn read_wvkey(path: &Path) -> Option<CachedKey> {
    #[derive(serde::Deserialize)]
    struct KidKey {
        kid: String,
        key: String,
    }
    let parsed: KidKey = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    if hex_decode(&parsed.kid)?.len() != 16 || hex_decode(&parsed.key)?.len() != 16 {
        return None;
    }
    Some(CachedKey {
        kid: parsed.kid,
        key: parsed.key,
    })
}

/// Writes the KID/key JSON with Unix mode `0o600` so the content key is not world-readable.
fn write_wvkey(path: &Path, key: &CachedKey) -> Result<()> {
    let json = serde_json::json!({
        "kid": key.kid,
        "key": key.key,
    })
    .to_string();
    std::fs::write(path, json).map_err(AudibleError::from)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Decodes even-length hex; odd length or non-hex digits yield `None`.
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// GETs an MPD or license URL as text using the CENC user-agent; HTTP errors fail closed.
async fn fetch_text(url: &str) -> Result<String> {
    let text = downloader::plain_http_client()
        .map_err(|err| AudibleError::Download(err.to_string()))?
        .get(url)
        .header(
            bookclerk_plugin_sdk::http::header::USER_AGENT,
            downloader::CENC_USER_AGENT,
        )
        .send()
        .await
        .map_err(|err| AudibleError::Download(err.to_string()))?
        .error_for_status()
        .map_err(|err| AudibleError::Download(err.to_string()))?
        .text()
        .await
        .map_err(|err| AudibleError::Download(err.to_string()))?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let bytes = [0xabu8, 0xcd, 0x11];
        assert_eq!(hex_decode(&hex_encode(&bytes)).as_deref(), Some(&bytes[..]));
    }
}
