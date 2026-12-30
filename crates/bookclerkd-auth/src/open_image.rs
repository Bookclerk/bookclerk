//! The open image: a 1 by 1 pixel picture in a message about books, from
//! which administrators may estimate how many messages are opened
//! (`docs/adr/link-attribution.md`).
//!
//! It is off unless the administrators and the patron both turned it on.
//! Its address ([`bookclerk_library::engagement::OPEN_IMAGE_PATH`]) carries
//! a signed token that names a campaign run and a random number, never a
//! patron, an address or a message, so the request says only that some
//! message of the run was displayed.
//!
//! Every request gets the same picture, whatever its token: an expired,
//! forged or repeated one is only not counted, and the answer does not say
//! so. It sets no cookie, reads none, never redirects, and writes no log
//! line. A token is checked by its signature before anything is read from
//! the library, so guessing costs it nothing, and only two loads are counted at
//! a time: a mail service loads many messages' pictures
//! from one address, so nothing is limited by client.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{header, HeaderName, HeaderValue};
use axum::response::{IntoResponse, Response};
use bookclerk_library::engagement::{open_message_token, OpenImageKey, OPEN_IMAGE_SUFFIX};
use tokio::sync::Semaphore;
use tracing::warn;

use crate::api::AppState;

/// The picture: one transparent pixel, as a GIF.
#[doc(hidden)]
pub const PIXEL: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\
!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x01D\x00;";

/// Longest the picture waits to be counted. A busy library loses the count
/// rather than holding up a mail app.
const COUNT_WITHIN: Duration = Duration::from_secs(2);

/// Most loads counted at the same time; others wait within
/// [`COUNT_WITHIN`], so a burst cannot take the library's connections.
const COUNTING_AT_ONCE: usize = 2;

/// The permits of [`COUNTING_AT_ONCE`].
static COUNTING: Semaphore = Semaphore::const_new(COUNTING_AT_ONCE);

/// Answers the picture in a message about books, and counts the first time
/// it is loaded.
///
/// Every token gets the same picture, so the answer never says whether it
/// was counted. Loads are an estimate: mail apps block pictures or load
/// them before anyone reads the message.
///
/// Access: anyone; nothing about the caller is read or kept.
#[utoipa::path(
    get,
    path = "/m/{token}",
    params(("token" = String, Path, description = "The token from the message, followed by `.gif`.")),
    responses(
        (status = 200, description = "One transparent pixel, whatever the token.", body = Vec<u8>, content_type = "image/gif"),
    ),
)]
pub(crate) async fn get_open_image(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> Response {
    if tokio::time::timeout(COUNT_WITHIN, count(&state, &token))
        .await
        .is_err()
    {
        warn!("an open image was not counted in time");
    }
    picture()
}

/// Describes the picture in a message about books, without counting it.
///
/// Some mail services ask this way before they load a picture. Nobody sees
/// anything, so it is never counted.
///
/// Access: anyone; nothing about the caller is read or kept.
#[utoipa::path(
    head,
    path = "/m/{token}",
    params(("token" = String, Path, description = "The token from the message, followed by `.gif`.")),
    responses(
        (status = 200, description = "The headers of the picture, whatever the token.", content_type = "image/gif"),
    ),
)]
pub(crate) async fn head_open_image() -> Response {
    picture()
}

/// The picture and its headers, the same for every request.
fn picture() -> Response {
    let mut res = PIXEL.into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/gif"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex"),
    );
    res
}

/// Counts one load, if its token opens and it is the first.
///
/// # Arguments
///
/// * `file` - The last part of the path, from anyone.
async fn count(state: &AppState, file: &str) {
    let Ok(dek) = bookclerk_library::require_master_key(None) else {
        return;
    };
    let now = u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0);
    let Some(image) = file
        .strip_suffix(OPEN_IMAGE_SUFFIX)
        .and_then(|token| open_message_token(&OpenImageKey::from_master(&dek), token, now))
    else {
        return;
    };
    let Ok(_permit) = COUNTING.acquire().await else {
        return;
    };
    let library = state.library_snapshot().await;
    if let Err(err) = library.record_open_image_fetched(&image).await {
        warn!(error = %err, "could not count an open image");
    }
}
