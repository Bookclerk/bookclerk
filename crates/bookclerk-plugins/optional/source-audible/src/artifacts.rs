//! Companion artifacts: PDF, cover art, chapter metadata, catalog JSON, clips.

use std::path::{Path, PathBuf};
use std::time::Duration;

use audible_rs::api::client::Client;
use audible_rs::downloader::{self, Quality};
use audible_rs::library_sync::DEFAULT_RESPONSE_GROUPS;
use bookclerk_plugin_sdk::http::header::RETRY_AFTER;
use bookclerk_plugin_sdk::http::{Method, StatusCode};
use bookclerk_plugin_sdk::{FetchBody, FetchReader, FetchedFileRole, FetchedStream, PluginError};
use bookclerk_storefront::abi::COMPANION_PDF_KEY;
use futures::StreamExt as _;
use tokio_util::io::StreamReader;

use crate::error::{AudibleError, Result};
use crate::options::Bitrate;

/// Fetch curated chapter metadata (`chapter_info` object).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn fetch_chapter_info(
    client: &Client,
    marketplace: &str,
    asin: &str,
    quality: Bitrate,
    chapter_layout: &str,
) -> Result<serde_json::Value> {
    let q = Quality::from(quality);
    let layout = match chapter_layout.to_ascii_lowercase().as_str() {
        "flat" => "Flat",
        _ => "Tree",
    };
    downloader::request_chapters(client, marketplace, asin, q.api_value(), layout)
        .await
        .map_err(AudibleError::from)
}

/// Download a JPEG cover at `size` (e.g. `500`, `1215`, or `native`).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn download_cover_jpeg(
    client: &Client,
    marketplace: &str,
    asin: &str,
    size: &str,
    dest: &Path,
) -> Result<Option<PathBuf>> {
    let images = downloader::request_cover_images(client, marketplace, asin, "500,1215")
        .await
        .map_err(AudibleError::from)?;
    let Some(images) = images else {
        return Ok(None);
    };
    let Some(url) = pick_cover_url(&images, size) else {
        return Ok(None);
    };
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let (_outcome, path) = downloader::download_to_file(
        client,
        &url,
        dest,
        None,
        true,
        None,
        &["image/jpeg"],
        &[],
        None,
    )
    .await
    .map_err(|err| AudibleError::Download(err.to_string()))?;
    Ok(Some(path))
}

/// Most bytes of a companion PDF the guest hands over. The host holds the
/// file to its own scratch budget as well.
const MAX_PDF_BYTES: u64 = 1024 * 1024 * 1024;

/// The title's companion PDF, streamed straight from its signed `url`.
///
/// Nothing is requested until the host opens the body, which it does after
/// it has the audio, and nothing is written to the guest's scratch folder.
/// So a PDF that is slow or too large for the host's scratch budget costs
/// only itself, never the finished audio.
///
/// The address carries its own signature, so the request goes out without
/// the account's credentials. It is reached under this plugin's own network
/// grant, wherever it points or redirects.
///
/// # Arguments
///
/// * `url` - The license reply's PDF address; kept out of every message.
///
/// # Returns
///
/// The `companionPdf` file. Its body fails with `rate_limited` when the
/// store asks to slow down, and with `unavailable` for any other refusal.
pub fn companion_pdf(url: String) -> FetchedStream {
    FetchedStream {
        key: COMPANION_PDF_KEY.into(),
        role: FetchedFileRole::CompanionPdf,
        content_type: Some("application/pdf".into()),
        body: FetchBody::lazy(move || async move { open_pdf(&url, MAX_PDF_BYTES).await }),
        ..FetchedStream::default()
    }
}

/// Requests the PDF at `url` and returns its bytes as they arrive.
///
/// The reader fails when the transfer does, or past `most` bytes.
///
/// # Errors
///
/// Returns `rate_limited` for an HTTP 429, and `unavailable` when the
/// request fails or is refused. No message names the address.
async fn open_pdf(url: &str, most: u64) -> std::result::Result<FetchReader, PluginError> {
    let failed = |err: &bookclerk_plugin_sdk::http::Error| {
        PluginError::unavailable(pdf_failure("request", err))
    };
    let response = downloader::plain_http_client()
        .map_err(|err| failed(&err))?
        .get(url)
        .send()
        .await
        .map_err(|err| failed(&err))?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let wait = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse().ok())
            .map(Duration::from_secs);
        return Err(PluginError::rate_limited(
            "the store asked to slow down",
            wait,
        ));
    }
    if !status.is_success() {
        return Err(PluginError::unavailable(format!(
            "the PDF request answered HTTP {status}"
        )));
    }
    let mut read = 0u64;
    let chunks = response.bytes_stream().map(move |chunk| {
        let chunk = chunk.map_err(|err| std::io::Error::other(pdf_failure("transfer", &err)))?;
        read = read.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if read > most {
            return Err(std::io::Error::other(format!(
                "the PDF is larger than {most} bytes"
            )));
        }
        Ok(chunk)
    });
    Ok(Box::pin(StreamReader::new(chunks)))
}

/// Says how a PDF's `what` (its request or transfer) failed, without the
/// error's own text: that names the address, which is signed.
fn pdf_failure(what: &str, err: &bookclerk_plugin_sdk::http::Error) -> String {
    let why = if err.is_timeout() {
        "timed out"
    } else if err.is_connect() {
        "could not connect"
    } else {
        "failed"
    };
    format!("the PDF {what} {why}")
}

/// Writes the account's library record of `asin` (the item Libation saves as
/// `<book>.metadata.json`) to `dest` as JSON.
///
/// # Arguments
///
/// * `client` - The account's client.
/// * `marketplace` - The account's country code.
/// * `asin` - The title.
/// * `dest` - Where to write the record.
///
/// # Returns
///
/// `dest` once written; `None` when the library answers without an item.
///
/// # Errors
///
/// Returns an error when the request or the write fails.
pub async fn save_catalog_record(
    client: &Client,
    marketplace: &str,
    asin: &str,
    dest: &Path,
) -> Result<Option<PathBuf>> {
    let response = client
        .request(Method::GET, format!("/1.0/library/{asin}"))
        .country_code(marketplace)
        .query("response_groups", DEFAULT_RESPONSE_GROUPS)
        .query("image_sizes", "500,1215")
        .send()
        .await
        .and_then(|response| Ok(response.error_for_status()?))
        .map_err(AudibleError::from)?;
    let payload: serde_json::Value = response
        .json()
        .await
        .map_err(|err| AudibleError::Other(anyhow::anyhow!("library record: {err}")))?;
    let Some(item) = payload.get("item").filter(|item| item.is_object()) else {
        return Ok(None);
    };
    write_json(item, dest).await.map(Some)
}

/// Writes the account's clips, notes and bookmarks for `asin` to `dest` as
/// JSON.
///
/// # Arguments
///
/// * `client` - The account's client.
/// * `asin` - The title.
/// * `dest` - Where to write them.
///
/// # Returns
///
/// `dest` once written; `None` when the title has no annotations.
///
/// # Errors
///
/// Returns an error when the request or the write fails.
pub async fn save_annotations(client: &Client, asin: &str, dest: &Path) -> Result<Option<PathBuf>> {
    let Some(doc) = downloader::request_annotations(client, asin, None, None, None)
        .await
        .map_err(AudibleError::from)?
    else {
        return Ok(None);
    };
    write_json(&doc, dest).await.map(Some)
}

/// Writes `value` to `dest` as pretty JSON, creating its directory.
///
/// # Errors
///
/// Returns an error when the directory or the file cannot be written.
async fn write_json(value: &serde_json::Value, dest: &Path) -> Result<PathBuf> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| AudibleError::Other(anyhow::anyhow!("encode JSON: {err}")))?;
    tokio::fs::write(dest, bytes).await?;
    Ok(dest.to_path_buf())
}

/// Picks a cover URL for `size` (`500`, `native`, …), rewriting an anchor size when needed.
fn pick_cover_url(
    images: &serde_json::Map<String, serde_json::Value>,
    size: &str,
) -> Option<String> {
    if let Some(url) = images.get(size).and_then(|v| v.as_str()) {
        return Some(url.to_string());
    }
    if size.eq_ignore_ascii_case("native") {
        return images
            .iter()
            .filter_map(|(k, v)| {
                let px = k.parse::<u32>().ok()?;
                Some((px, v.as_str()?))
            })
            .max_by_key(|(px, _)| *px)
            .map(|(_, url)| url.to_string());
    }
    // Derive from anchor sizes (simplified audible-rs logic).
    if let Some(url) = images
        .get("500")
        .or_else(|| images.get("1215"))
        .and_then(|v| v.as_str())
    {
        return rewrite_cover_size(url, size);
    }
    images
        .values()
        .filter_map(|v| v.as_str())
        .next()
        .map(str::to_string)
}

/// Rewrites an Audible cover URL stem to `._SL{size}_.{ext}` (audible-rs size convention).
fn rewrite_cover_size(url: &str, size: &str) -> Option<String> {
    let (stem, extension) = url.rsplit_once('.')?;
    let base = match stem.rsplit_once('.') {
        Some((base, block)) if block.starts_with('_') && block.ends_with('_') => base,
        _ => stem,
    };
    Some(format!("{base}._SL{size}_.{extension}"))
}

#[cfg(test)]
mod tests {
    use bookclerk_plugin_sdk::PluginErrorCode;
    use tokio::io::AsyncReadExt as _;

    use super::*;

    #[test]
    fn picks_exact_cover_size() {
        let mut map = serde_json::Map::new();
        map.insert("500".into(), serde_json::json!("https://x/500.jpg"));
        map.insert("1215".into(), serde_json::json!("https://x/1215.jpg"));
        assert_eq!(
            pick_cover_url(&map, "500").as_deref(),
            Some("https://x/500.jpg")
        );
    }

    #[test]
    fn rewrites_cover_size_marker() {
        let url = "https://m.media-amazon.com/images/I/abc._SL500_.jpg";
        assert_eq!(
            rewrite_cover_size(url, "1215").as_deref(),
            Some("https://m.media-amazon.com/images/I/abc._SL1215_.jpg")
        );
    }

    /// Serves one answer at `/map.pdf`, checks that nothing is requested
    /// before the body is opened, and reads it.
    async fn pdf_from(
        answer: wiremock::ResponseTemplate,
    ) -> std::result::Result<Vec<u8>, PluginError> {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/map.pdf"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let file = companion_pdf(format!("{}/map.pdf?Signature=s3cret", server.uri()));
        assert_eq!(file.role, FetchedFileRole::CompanionPdf);
        assert_eq!(server.received_requests().await.expect("requests").len(), 0);
        let opened = file.body.open().await;
        let asked = server.received_requests().await.expect("requests");
        assert_eq!(asked.len(), 1);
        assert!(
            !asked[0].headers.contains_key("authorization"),
            "a signed address gets no account credentials"
        );
        let mut bytes = Vec::new();
        opened?.read_to_end(&mut bytes).await.expect("read");
        Ok(bytes)
    }

    #[tokio::test]
    async fn the_companion_pdf_is_requested_when_the_host_opens_it() {
        let answer = wiremock::ResponseTemplate::new(200).set_body_bytes(b"%PDF-1.7".to_vec());
        assert_eq!(pdf_from(answer).await.expect("opened"), b"%PDF-1.7");
    }

    #[tokio::test]
    async fn a_refused_companion_pdf_says_why_without_its_address() {
        let refused = pdf_from(wiremock::ResponseTemplate::new(403))
            .await
            .expect_err("refused");
        assert_eq!(refused.code, PluginErrorCode::Unavailable);
        assert!(
            refused.message.contains("403") && !refused.message.contains("s3cret"),
            "{refused:?}"
        );

        let slow = wiremock::ResponseTemplate::new(429).insert_header("retry-after", "30");
        let slow = pdf_from(slow).await.expect_err("throttled");
        assert_eq!(
            slow,
            PluginError::rate_limited(
                "the store asked to slow down",
                Some(Duration::from_secs(30))
            )
        );

        let gone = companion_pdf("http://127.0.0.1:1/map.pdf?Signature=s3cret".into());
        let Err(gone) = gone.body.open().await else {
            panic!("nothing listens there");
        };
        assert!(!gone.message.contains("s3cret"), "{gone:?}");
    }

    #[tokio::test]
    async fn an_oversized_companion_pdf_ends_with_an_error() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![0u8; 9]))
            .mount(&server)
            .await;
        let mut body = open_pdf(&server.uri(), 8).await.expect("opened");
        let err = body
            .read_to_end(&mut Vec::new())
            .await
            .expect_err("over the limit");
        assert!(err.to_string().contains("larger than 8 bytes"), "{err}");
    }
}
