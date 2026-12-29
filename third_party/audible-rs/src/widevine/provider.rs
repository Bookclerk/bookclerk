//! Remote CDM provisioning (AUD-56f) — a swappable module.
//!
//! One method today: sign a minimal `GET /1.0/account/information` and POST
//! `{Url, Headers}` to a **user-provided** endpoint (the shape the community
//! `AudibleCdm` lambda expects). Nothing is hardcoded except this protocol
//! shape — the endpoint URL comes from the CLI. To swap in another provider
//! (e.g. a user_id-based one), add a function here; callers only use `fetch_wvd`.

use bookclerk_plugin_sdk::http::StatusCode;

use crate::auth::signing::SignedHeaders;

/// Largest `.wvd` accepted from a provider, in bytes (Bookclerk patch).
/// Real device blobs are a few KiB.
pub const MAX_WVD_BYTES: usize = 32 * 1024;

/// Errors of the remote CDM provisioning call.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// The HTTP call to the provider endpoint failed. The cause is left out:
    /// its text names the endpoint, whose URL may carry a key (Bookclerk
    /// patch).
    #[error("CDM provider could not be reached, or its answer broke off")]
    Http,
    /// The provider answered with an error status. Its body is left out: it
    /// may echo the signed request (Bookclerk patch).
    #[error("CDM provider returned {status}")]
    Status { status: StatusCode },
    /// The provider's answer ran past [`MAX_WVD_BYTES`] (Bookclerk patch).
    #[error("CDM provider answered more than {MAX_WVD_BYTES} bytes")]
    TooLarge,
}

impl From<crate::HttpError> for ProviderError {
    fn from(_: crate::HttpError) -> Self {
        Self::Http
    }
}

/// Fetches a `.wvd` from a remote provider: POSTs the signed account-proof
/// request `{Url, Headers}` to `endpoint` and returns the device blob bytes.
pub async fn fetch_wvd(
    endpoint: &str,
    api_url: &str,
    signed: &SignedHeaders,
) -> Result<Vec<u8>, ProviderError> {
    let body = serde_json::json!({
        "Url": api_url,
        "Headers": {
            "x-adp-token": signed.adp_token,
            "x-adp-alg": signed.alg,
            "x-adp-signature": signed.signature,
        }
    });
    // Timeouts match the API client (AUD-98) so an unreachable provider
    // endpoint fails fast instead of hanging.
    let mut response = crate::HttpClient::builder()
        .connect_timeout(crate::api::client::CONNECT_TIMEOUT)
        .read_timeout(crate::api::client::READ_TIMEOUT)
        // The signed request goes to the endpoint the caller named and to no
        // other server (Bookclerk patch).
        .redirect(bookclerk_plugin_sdk::http::redirect::Policy::none())
        .build()?
        .post(endpoint)
        .json(&body)
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        return Err(ProviderError::Status { status });
    }
    let mut wvd = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if wvd.len() + chunk.len() > MAX_WVD_BYTES {
            return Err(ProviderError::TooLarge);
        }
        wvd.extend_from_slice(&chunk);
    }
    Ok(wvd)
}
