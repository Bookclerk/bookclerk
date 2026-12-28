//! `readPersonalState` and `writePersonalState`: the account holder's own
//! listening position, finished marks, star ratings and review on Audible,
//! and whether a title is on their wishlist ([`crate::wishlist`])
//! (`docs/adr/store-personal-state.md`). A position travels with the
//! recording's runtime from Audible's catalog, so the host can check both
//! sides time the same recording.
//!
//! The requests go out here; their bodies are built and their replies read
//! by the sans-IO [`bookclerk_audible_catalog::personal`] module, which the
//! `audible_personal` fuzz target drives. The guest reads and writes all
//! of them. A position is written the way the Audible app saves it,
//! naming the recording by the content reference (ACR) Audible's content
//! metadata gives the title.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use audible_rs::api::client::Client;
use bookclerk_audible_catalog::personal::{
    finished_events_body, finished_start_date, parse_content_acr, parse_finished_page,
    parse_last_positions, parse_user_review, position_request_body, review_request_body,
    review_saved, FinishedRead, FinishedWrite, ReviewWrite,
};
use bookclerk_audible_catalog::{parse_catalog_products, CatalogList};
use bookclerk_plugin_abi::MAX_PERSONAL_TIMELINE_MS;
use bookclerk_plugin_sdk::http::{HeaderMap, Method, StatusCode};
use bookclerk_plugin_sdk::{
    FinishedState, PersonalFields, PersonalStateChange, PersonalStateEntry, PersonalTitleRef,
    PersonalWriteOutcome, PersonalWriteStatus, PluginError, PluginErrorCode, RatingScale,
    RatingScaleKind, ReadPersonalStateParams, ReadPersonalStateResult, WritePersonalStateParams,
    WritePersonalStateResult,
};
use bookclerk_storefront::abi::credentials_from_bytes;
use bookclerk_storefront::SourceError;
use futures::{stream, StreamExt as _};
use serde_json::Value;

use crate::error::AudibleError;
use crate::guest::{capturing_authenticator, client_for, internal};
use crate::wishlist::{names_asin, read_shelves, write_shelves};

/// The fields this guest reads.
#[must_use]
pub fn reads() -> PersonalFields {
    PersonalFields {
        position: true,
        finished: true,
        ratings: true,
        review: true,
        // Only whether a title is on the wishlist; Audible keeps no other
        // shelf and no reading dates.
        reading_status: true,
        reading_dates: false,
    }
}

/// The fields this guest writes.
#[must_use]
pub fn writes() -> PersonalFields {
    PersonalFields {
        position: true,
        finished: true,
        ratings: true,
        review: true,
        // Only whether a title is on the wishlist; Audible keeps no other
        // shelf and no reading dates.
        reading_status: true,
        reading_dates: false,
    }
}

/// The scale Audible rates on: whole stars, with the performance and the
/// story rated apart from the overall rating.
#[must_use]
pub fn rating_scale() -> RatingScale {
    RatingScale {
        kind: RatingScaleKind::WholeStars,
        steps: 0,
        dimensions: true,
    }
}

/// Most review lookups in flight at once; one call reads at most
/// `maxPersonalStateBatch` titles, one request each.
const REVIEW_LOOKUPS_IN_FLIGHT: usize = 4;

/// Most ASINs one `annotations/lastpositions` request may name; Audible
/// answers 400 ("No more than 25 asins allowed in request at once") past
/// it.
const MAX_POSITION_ASINS: usize = 25;

/// Most pages of finished marks one listing follows.
const MAX_FINISHED_PAGES: usize = 200;

/// How long one account's finished marks are reused: one sync reads its
/// titles in batches, and each batch would otherwise list them all again.
const FINISHED_REUSE: Duration = Duration::from_secs(120);

/// Whose finished marks a listing holds: the marketplace and the account.
type FinishedKey = (String, String);

/// The finished marks listed per marketplace and account, with when they
/// were listed.
type FinishedCache = HashMap<FinishedKey, (Instant, HashMap<String, FinishedRead>)>;

/// The finished marks this process listed lately, per marketplace and
/// account.
fn finished_cache() -> &'static Mutex<FinishedCache> {
    /// The process-wide cache behind [`finished_cache`].
    static CACHE: OnceLock<Mutex<FinishedCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The cache key of `account_id`'s marks in `marketplace`.
fn finished_key(marketplace: &str, account_id: &str) -> FinishedKey {
    (marketplace.to_owned(), account_id.to_owned())
}

/// Drops the finished marks this process listed for `account_id`, in every
/// marketplace.
fn forget_finished(account_id: &str) {
    if let Ok(mut cache) = finished_cache().lock() {
        cache.retain(|(_, account), _| account != account_id);
    }
}

/// The credential document of `credential`, checked against `account_id`.
///
/// # Errors
///
/// `unauthorized` when the host sent none or another account's, or a blob
/// that is not JSON.
pub(crate) fn credential_for(
    account_id: &str,
    credential: &bookclerk_plugin_sdk::AccountCredential,
) -> Result<Value, PluginError> {
    if account_id.is_empty() || credential.account_id != account_id {
        return Err(PluginError::new(
            PluginErrorCode::Unauthorized,
            format!("no credentials for account `{account_id}` from host"),
        ));
    }
    credentials_from_bytes(&credential.credentials)
        .map_err(|e| PluginError::new(PluginErrorCode::Unauthorized, e.to_string()))
}

/// A whole-call error for a failed Audible answer: `rate_limited` for 429
/// with the wait Audible asked for, `unauthorized` for 401, `unavailable`
/// for a server error, `internal` otherwise.
fn status_error(what: &str, status: StatusCode, headers: &HeaderMap) -> PluginError {
    let message = format!("Audible answered {status} to {what}");
    let retry_after = headers.get("retry-after").and_then(|v| v.to_str().ok());
    if let Some(SourceError::RateLimited(wait)) =
        SourceError::from_rate_limit(status.as_u16(), retry_after)
    {
        return PluginError::rate_limited(message, wait);
    }
    match status.as_u16() {
        401 => PluginError::new(PluginErrorCode::Unauthorized, message),
        500..=599 => PluginError::new(PluginErrorCode::Unavailable, message),
        _ => PluginError::internal(message),
    }
}

/// Sends `request` and reads its body, failing on any status but 2xx (and
/// `404` when `missing_ok`, which answers `None`).
///
/// # Errors
///
/// The [`status_error`] of a failed status, or the transport error.
pub(crate) async fn send_for_body(
    request: audible_rs::api::client::RequestBuilder<'_>,
    what: &str,
    missing_ok: bool,
) -> Result<Option<Vec<u8>>, PluginError> {
    let response = request
        .send()
        .await
        .map_err(|e| internal(AudibleError::from(e)))?;
    let status = response.status();
    if missing_ok && status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(status_error(what, status, response.headers()));
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| PluginError::internal(format!("reading Audible's {what} reply: {e}")))?;
    Ok(Some(body.to_vec()))
}

/// The positions Audible holds for `asins`, each with its change time; no
/// position for one that does not read.
///
/// # Errors
///
/// A failed request or a reply that does not read.
async fn read_positions(
    client: &Client,
    marketplace: &str,
    asins: &[String],
) -> Result<HashMap<String, (Option<u64>, u64)>, PluginError> {
    let mut out = HashMap::new();
    for chunk in asins.chunks(MAX_POSITION_ASINS) {
        let request = client
            .request(Method::GET, "/1.0/annotations/lastpositions")
            .country_code(marketplace)
            .query("asins", chunk.join(","));
        let body = send_for_body(request, "the last positions", false)
            .await?
            .unwrap_or_default();
        let positions =
            parse_last_positions(&body).map_err(|e| PluginError::internal(e.to_string()))?;
        out.extend(
            positions
                .into_iter()
                .map(|p| (p.asin, (p.position_ms, p.changed_at_ms))),
        );
    }
    Ok(out)
}

/// The runtime in milliseconds Audible's catalog gives each of `asins`
/// (whole minutes, as the catalog keeps it), for the host to check a
/// position belongs to the same recording.
///
/// # Errors
///
/// A failed request or a reply that does not read.
async fn read_runtimes(
    client: &Client,
    marketplace: &str,
    asins: &[String],
) -> Result<HashMap<String, u64>, PluginError> {
    if asins.is_empty() {
        return Ok(HashMap::new());
    }
    let request = client
        .request(Method::GET, "/1.0/catalog/products")
        .country_code(marketplace)
        .query("asins", asins.join(","))
        .query("response_groups", "product_attrs");
    let body = send_for_body(request, "the runtimes", false)
        .await?
        .unwrap_or_default();
    let products = parse_catalog_products(&body, CatalogList::Products)
        .map_err(|e| PluginError::internal(e.to_string()))?;
    Ok(products
        .into_iter()
        .filter_map(|product| {
            let minutes = u64::try_from(product.length_minutes?).ok()?;
            let ms = minutes.checked_mul(60_000)?;
            (ms > 0 && ms <= MAX_PERSONAL_TIMELINE_MS)
                .then(|| (product.asin.to_ascii_uppercase(), ms))
        })
        .collect())
}

/// Every finished mark on `account_id`, listed page by page, or the listing
/// this process made within [`FINISHED_REUSE`].
///
/// # Errors
///
/// A failed request, a reply that does not read, a next page that cannot be
/// followed (a token Audible already sent, or one that cannot be used), or
/// a listing longer than [`MAX_FINISHED_PAGES`]. A listing that fails is
/// not kept.
async fn read_finished(
    client: &Client,
    marketplace: &str,
    account_id: &str,
) -> Result<HashMap<String, FinishedRead>, PluginError> {
    if let Ok(cache) = finished_cache().lock() {
        if let Some((at, marks)) = cache.get(&finished_key(marketplace, account_id)) {
            if at.elapsed() < FINISHED_REUSE {
                return Ok(marks.clone());
            }
        }
    }
    let mut marks: HashMap<String, FinishedRead> = HashMap::new();
    let mut continuation: Option<String> = None;
    let mut followed: Vec<String> = Vec::new();
    for _ in 0..MAX_FINISHED_PAGES {
        let mut request = client
            .request(Method::GET, "/1.0/stats/status/finished")
            .country_code(marketplace)
            .query("start_date", finished_start_date(0));
        if let Some(token) = &continuation {
            request = request.query("continuation_token", token);
        }
        let body = send_for_body(request, "the finished marks", false)
            .await?
            .unwrap_or_default();
        let page = parse_finished_page(&body).map_err(|e| PluginError::internal(e.to_string()))?;
        for mark in page.marks {
            match marks.get(&mark.asin) {
                Some(held) if held.changed_at_ms > mark.changed_at_ms => {}
                _ => {
                    marks.insert(mark.asin.clone(), mark);
                }
            }
        }
        if page.unusable_continuation {
            return Err(PluginError::internal(
                "Audible's finished marks named a next page that cannot be read",
            ));
        }
        match page.continuation {
            Some(next) if followed.contains(&next) => {
                return Err(PluginError::internal(
                    "Audible's finished marks named a page already read",
                ));
            }
            Some(next) => {
                followed.push(next.clone());
                continuation = Some(next);
            }
            None => {
                if let Ok(mut cache) = finished_cache().lock() {
                    cache.insert(
                        finished_key(marketplace, account_id),
                        (Instant::now(), marks.clone()),
                    );
                }
                return Ok(marks);
            }
        }
    }
    Err(PluginError::internal(format!(
        "Audible's finished marks did not end within {MAX_FINISHED_PAGES} pages"
    )))
}

/// The account holder's review of `asin`, if any.
///
/// # Errors
///
/// A failed request or a reply that does not read.
async fn read_review(
    client: &Client,
    marketplace: &str,
    asin: &str,
) -> Result<Option<bookclerk_audible_catalog::personal::ReviewRead>, PluginError> {
    let request = client
        .request(Method::GET, format!("/1.0/library/reviews/{asin}"))
        .country_code(marketplace);
    let Some(body) = send_for_body(request, "the review", true).await? else {
        return Ok(None);
    };
    parse_user_review(&body).map_err(|e| PluginError::internal(e.to_string()))
}

/// `readPersonalState`: the account holder's state for the titles asked
/// for. Audible has no listing of titles with changed state, so a call with
/// no product ids answers nothing; the host always names its titles.
///
/// # Errors
///
/// `unauthorized` for a missing or foreign credential, `invalid_cursor`
/// for any cursor (one call answers in one page), and the error of a
/// failed Audible request.
pub async fn guest_read_personal_state(
    params: &ReadPersonalStateParams,
) -> Result<ReadPersonalStateResult, PluginError> {
    if !params.cursor.is_empty() {
        return Err(PluginError::invalid_cursor(
            "this plugin answers in one page",
        ));
    }
    let creds = credential_for(&params.account_id, &params.credential)?;
    let asins: Vec<String> = params
        .product_ids
        .iter()
        .map(|id| id.trim().to_ascii_uppercase())
        .filter(|id| bookclerk_audible_catalog::is_valid_asin(id))
        .fold(Vec::new(), |mut kept, id| {
            if !kept.contains(&id) {
                kept.push(id);
            }
            kept
        });
    let titles = if params.fields.reading_status {
        asked_titles(params)
    } else {
        Vec::new()
    };
    let shelves = titles.iter().any(names_asin);
    if asins.is_empty() && !shelves {
        return Ok(ReadPersonalStateResult::default());
    }
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    let mut entries = if asins.is_empty() {
        Vec::new()
    } else {
        read_entries(&client, &marketplace, params, &asins).await?
    };
    if shelves {
        for shelf in read_shelves(&client, &marketplace, &titles).await? {
            match entries
                .iter_mut()
                .find(|e| e.product_id == shelf.product_id)
            {
                Some(entry) => {
                    entry.reading_status = shelf.reading_status;
                    entry.reading_status_changed_at_unix_ms =
                        shelf.reading_status_changed_at_unix_ms;
                    entry.store_ref = shelf.store_ref;
                }
                None => entries.push(shelf),
            }
        }
    }
    Ok(ReadPersonalStateResult {
        entries,
        next_cursor: String::new(),
        sync_token: String::new(),
        refreshed_credentials: refreshed.hand_back(&creds),
    })
}

/// The titles `params` asks for by identifiers, or by their product ids
/// (which are ASINs) when it names none.
fn asked_titles(params: &ReadPersonalStateParams) -> Vec<PersonalTitleRef> {
    if !params.titles.is_empty() {
        return params.titles.clone();
    }
    params
        .product_ids
        .iter()
        .map(|id| PersonalTitleRef {
            product_id: id.clone(),
            store_ref: id.clone(),
            identifiers: Vec::new(),
        })
        .collect()
}

/// The entries for `asins` (valid, upper-cased, each once), read with
/// `client`: one entry per title Audible holds any asked-for state for, and
/// for every title when the position is asked, since an entry without one is
/// what lets the host send Bookclerk's.
///
/// # Errors
///
/// The error of a failed Audible request or a reply that does not read.
async fn read_entries(
    client: &Client,
    marketplace: &str,
    params: &ReadPersonalStateParams,
    asins: &[String],
) -> Result<Vec<PersonalStateEntry>, PluginError> {
    let fields = &params.fields;

    let positions = if fields.position {
        read_positions(client, marketplace, asins).await?
    } else {
        HashMap::new()
    };
    // A position is of no use to the host without the recording's runtime.
    let placed: Vec<String> = asins
        .iter()
        .filter(|a| positions.get(*a).is_some_and(|(ms, _)| ms.is_some()))
        .cloned()
        .collect();
    let runtimes = read_runtimes(client, marketplace, &placed).await?;
    let finished = if fields.finished {
        read_finished(client, marketplace, &params.account_id).await?
    } else {
        HashMap::new()
    };
    let mut reviews = HashMap::new();
    if fields.ratings || fields.review {
        let mut lookups = stream::iter(asins.iter().cloned())
            .map(|asin| async move {
                let review = read_review(client, marketplace, &asin).await;
                (asin, review)
            })
            .buffer_unordered(REVIEW_LOOKUPS_IN_FLIGHT);
        while let Some((asin, review)) = lookups.next().await {
            if let Some(review) = review? {
                reviews.insert(asin, review);
            }
        }
    }

    let mut entries = Vec::new();
    for asin in asins {
        let mut entry = PersonalStateEntry {
            product_id: asin.clone(),
            ..PersonalStateEntry::default()
        };
        let mut any = fields.position;
        match positions.get(asin) {
            Some((Some(position_ms), at)) => {
                entry.position_ms = Some(*position_ms);
                entry.runtime_ms = runtimes.get(asin).copied();
                entry.position_changed_at_unix_ms = Some(*at).filter(|at| *at > 0);
            }
            // A time without a runtime: there is a position, but not one
            // the host can use.
            Some((None, at)) => entry.position_changed_at_unix_ms = Some((*at).max(1)),
            None => {}
        }
        if let Some(mark) = finished.get(asin) {
            entry.finished = if mark.finished {
                FinishedState::Finished
            } else {
                FinishedState::Unfinished
            };
            entry.finished_changed_at_unix_ms = Some(mark.changed_at_ms).filter(|at| *at > 0);
            any = true;
        }
        if let Some(review) = reviews.get(asin) {
            let at = Some(review.changed_at_ms).filter(|at| *at > 0);
            if fields.ratings
                && (review.overall.is_some()
                    || review.performance.is_some()
                    || review.story.is_some())
            {
                entry.rating_overall = review.overall;
                entry.rating_performance = review.performance;
                entry.rating_story = review.story;
                entry.ratings_changed_at_unix_ms = at;
                any = true;
            }
            if fields.review && (review.title.is_some() || review.text.is_some()) {
                entry.review_title.clone_from(&review.title);
                entry.review_text.clone_from(&review.text);
                entry.review_changed_at_unix_ms = at;
                any = true;
            }
        }
        if any {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// An outcome for `product_id`.
pub(crate) fn outcome(
    product_id: &str,
    status: PersonalWriteStatus,
    code: Option<PluginErrorCode>,
    message: Option<String>,
) -> PersonalWriteOutcome {
    PersonalWriteOutcome {
        product_id: product_id.to_owned(),
        status,
        code: code.map(|c| c.as_str().to_owned()),
        message,
    }
}

/// The outcome of a change Audible answered with a failed status: a server
/// error fails (the host keeps the change and retries), any other refusal
/// is refused.
///
/// # Errors
///
/// [`Halted`] for 429 and 401, which every later request would get too.
pub(crate) fn refusal(
    product_id: &str,
    what: &str,
    status: StatusCode,
    headers: &HeaderMap,
) -> Result<PersonalWriteOutcome, Halted> {
    let err = status_error(what, status, headers);
    if stops_batch(&err) {
        return Err(Halted(err));
    }
    let (status, code) = if status.is_server_error() {
        (PersonalWriteStatus::Failed, PluginErrorCode::Unavailable)
    } else {
        (PersonalWriteStatus::Refused, PluginErrorCode::InvalidParams)
    };
    Ok(outcome(product_id, status, Some(code), Some(err.message)))
}

/// Whether `err` would meet every later request of the batch too: Audible
/// asked to slow down, or the sign-in is refused (or has expired and
/// another install keeps it).
fn stops_batch(err: &PluginError) -> bool {
    matches!(
        err.code,
        PluginErrorCode::RateLimited | PluginErrorCode::Unauthorized
    )
}

/// What one change's ratings and review ask of Audible.
#[derive(Debug, Default)]
struct ReviewPlan {
    /// The ratings and review to save; `None` when there is nothing to send.
    write: Option<ReviewWrite>,
    /// Why part of the change cannot be saved: Audible's API can neither
    /// clear an overall rating nor remove a review. The rest is still sent.
    refused: Option<String>,
    /// The performance and story ratings the change leaves unrated. Such a
    /// rating is either one the patron cleared or one never given; only
    /// Audible's own review tells them apart, so it is read before the save.
    unrated: UnratedDimensions,
}

/// Which of a change's performance and story ratings are unrated.
#[derive(Debug, Default, Clone, Copy)]
struct UnratedDimensions {
    /// The performance rating is unrated.
    performance: bool,
    /// The story rating is unrated.
    story: bool,
}

impl UnratedDimensions {
    /// Whether `held` (Audible's review) has a rating the change clears,
    /// which Audible cannot remove.
    fn clears(self, held: Option<&bookclerk_audible_catalog::personal::ReviewRead>) -> bool {
        held.is_some_and(|held| {
            (self.performance && held.performance.is_some()) || (self.story && held.story.is_some())
        })
    }
}

/// The rating and review part of one change. An unrated overall rating or
/// an empty review asks Audible to remove what it holds, which its API
/// cannot do, so that part is refused while the rest is sent. An unrated
/// performance or story rating is not sent; when Audible holds one, the
/// patron cleared it and that part is refused too (see
/// [`UnratedDimensions`]).
fn review_write(asin: &str, change: &PersonalStateChange) -> ReviewPlan {
    let fields = &change.fields;
    if !fields.ratings && !fields.review {
        return ReviewPlan::default();
    }
    let entry = &change.entry;
    let mut write = ReviewWrite {
        asin: asin.to_owned(),
        ..ReviewWrite::default()
    };
    let mut refused: Vec<&str> = Vec::new();
    if fields.ratings {
        write.overall = entry.rating_overall.filter(|r| *r > 0);
        write.performance = entry.rating_performance.filter(|r| *r > 0);
        write.story = entry.rating_story.filter(|r| *r > 0);
        if write.overall.is_none() {
            refused.push("Audible has no way to clear a rating");
        }
    }
    if fields.review {
        write.title = entry.review_title.clone().filter(|t| !t.trim().is_empty());
        write.text = entry.review_text.clone().filter(|t| !t.trim().is_empty());
        if write.title.is_none() && write.text.is_none() {
            refused.push("Audible has no way to remove a review");
        }
    }
    let nothing = write.overall.is_none()
        && write.performance.is_none()
        && write.story.is_none()
        && write.title.is_none()
        && write.text.is_none();
    let unrated = UnratedDimensions {
        performance: fields.ratings && write.performance.is_none(),
        story: fields.ratings && write.story.is_none(),
    };
    ReviewPlan {
        write: (!nothing).then_some(write),
        refused: (!refused.is_empty()).then(|| refused.join("; ")),
        unrated,
    }
}

/// How long one write call may spend on Audible: under the host's 60 s
/// deadline for the call, so every title's outcome reaches the host.
const WRITE_BUDGET: Duration = Duration::from_secs(45);

/// How much longer it may spend on the wishlist first; with
/// [`WRITE_BUDGET`] still under the host's deadline.
const SHELF_BUDGET: Duration = Duration::from_secs(12);

/// Why Audible takes nothing more in this call ([`stops_batch`]): the whole
/// call fails with it, or its reply says so once a change was answered.
#[derive(Debug)]
pub(crate) struct Halted(pub(crate) PluginError);

/// The outcome of a send that failed before Audible answered, or the
/// [`Halted`] stop when the access token expired and another install keeps
/// the sign-in.
pub(crate) fn send_failure(
    asin: &str,
    what: &str,
    err: audible_rs::api::client::ApiError,
) -> Result<PersonalWriteOutcome, Halted> {
    let err = AudibleError::from(err);
    if err.is_refresh_kept_elsewhere() {
        return Err(Halted(internal(err)));
    }
    Ok(outcome(
        asin,
        PersonalWriteStatus::Failed,
        Some(PluginErrorCode::Unavailable),
        Some(format!("sending the {what} failed: {err}")),
    ))
}

/// Saves one title's ratings and review with `PUT catalog/review`.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in.
async fn put_review(
    client: &Client,
    marketplace: &str,
    write: &ReviewWrite,
) -> Result<PersonalWriteOutcome, Halted> {
    let asin = write.asin.as_str();
    let request = client
        .request(Method::PUT, "/1.0/catalog/review")
        .country_code(marketplace)
        .body(review_request_body(write));
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => return send_failure(asin, "review", err),
    };
    let status = response.status();
    if !status.is_success() {
        return refusal(asin, "the review", response.status(), response.headers());
    }
    Ok(match response.bytes().await {
        Ok(body) if review_saved(&body) => outcome(asin, PersonalWriteStatus::Applied, None, None),
        Ok(_) => outcome(
            asin,
            PersonalWriteStatus::Failed,
            Some(PluginErrorCode::Internal),
            Some("Audible's reply named no saved review".into()),
        ),
        Err(err) => outcome(
            asin,
            PersonalWriteStatus::Unknown,
            None,
            Some(format!("reading Audible's review reply failed: {err}")),
        ),
    })
}

/// Saves `marks` with one `PUT stats/events`, giving each its outcome.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in.
async fn put_finished(
    client: &Client,
    marketplace: &str,
    marks: &[FinishedWrite],
) -> Result<Vec<PersonalWriteOutcome>, Halted> {
    let request = client
        .request(Method::PUT, "/1.0/stats/events")
        .country_code(marketplace)
        .body(finished_events_body(marks));
    let each = |make: &dyn Fn(&str) -> PersonalWriteOutcome| -> Vec<PersonalWriteOutcome> {
        marks.iter().map(|m| make(&m.asin)).collect()
    };
    match request.send().await {
        Ok(response) if response.status().is_success() => Ok(each(&|asin| {
            outcome(asin, PersonalWriteStatus::Applied, None, None)
        })),
        Ok(response) => {
            let answer = refusal(
                "",
                "the finished mark",
                response.status(),
                response.headers(),
            )?;
            Ok(each(&|asin| PersonalWriteOutcome {
                product_id: asin.to_owned(),
                ..answer.clone()
            }))
        }
        Err(err) => {
            // One send failed for all; its outcome is copied to each mark.
            let failed = send_failure("", "finished marks", err)?;
            Ok(each(&|asin| PersonalWriteOutcome {
                product_id: asin.to_owned(),
                ..failed.clone()
            }))
        }
    }
}

/// The outcome of a send still pending when the call's budget ran out:
/// Audible may have saved it.
fn timed_out(product_id: &str) -> PersonalWriteOutcome {
    outcome(
        product_id,
        PersonalWriteStatus::Unknown,
        None,
        Some(format!(
            "Audible did not answer within {} s",
            WRITE_BUDGET.as_secs()
        )),
    )
}

/// The outcome of a change not sent because Audible stopped the batch or the
/// call's budget ran out.
fn not_sent(product_id: &str) -> PersonalWriteOutcome {
    outcome(
        product_id,
        PersonalWriteStatus::Failed,
        Some(PluginErrorCode::Unavailable),
        Some(format!(
            "not sent: Audible stopped the call, or it ran past its {} s",
            WRITE_BUDGET.as_secs()
        )),
    )
}

/// Folds a later outcome for the same title into `held`: the worse status
/// wins (failed over unknown over refused over applied) and keeps its
/// reason.
fn merge_outcome(held: &mut PersonalWriteOutcome, later: PersonalWriteOutcome) {
    /// How bad a status is, for keeping the worse of two.
    fn rank(status: PersonalWriteStatus) -> u8 {
        match status {
            PersonalWriteStatus::Applied => 0,
            PersonalWriteStatus::Refused => 1,
            PersonalWriteStatus::Unknown => 2,
            PersonalWriteStatus::Failed => 3,
        }
    }
    if rank(later.status) > rank(held.status) {
        *held = later;
    }
}

/// Merges `later` into the outcome `outcomes` holds for its title, or adds
/// it ([`merge_outcome`]).
fn fold_outcome(outcomes: &mut Vec<PersonalWriteOutcome>, later: PersonalWriteOutcome) {
    match outcomes
        .iter_mut()
        .find(|o| o.product_id == later.product_id)
    {
        Some(held) => merge_outcome(held, later),
        None => outcomes.push(later),
    }
}

/// Whether [`write_changes`] has something to save for `change`, beside or
/// instead of its place on the wishlist.
fn has_more_than_shelf(change: &PersonalStateChange) -> bool {
    let f = &change.fields;
    f.position || f.finished || f.ratings || f.review || !f.reading_status
}

/// `writePersonalState`: saves each change's position, finished mark,
/// ratings, review and place on the wishlist on Audible. A change naming no ASIN is refused.
///
/// # Errors
///
/// `unauthorized` for a missing or foreign credential, or when the sign-in
/// cannot be used; `rate_limited` or `unauthorized` when Audible asked to
/// slow down or refused the sign-in before any change was answered.
pub async fn guest_write_personal_state(
    params: &WritePersonalStateParams,
) -> Result<WritePersonalStateResult, PluginError> {
    let creds = credential_for(&params.account_id, &params.credential)?;
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    if params.changes.iter().any(|c| c.fields.finished) {
        // A listing from before this write would answer the old marks; it
        // goes first so a call cut short cannot keep it.
        forget_finished(&params.account_id);
    }
    let written = write_all(&client, &marketplace, &params.changes).await?;
    let stop = written.stop.as_ref();
    Ok(WritePersonalStateResult {
        outcomes: written.outcomes,
        refreshed_credentials: refreshed.hand_back(&creds),
        stop_code: stop.map(|err| err.code.as_str().to_owned()),
        stop_message: stop.map(|err| err.message.clone()),
        stop_retry_after_ms: stop
            .and_then(PluginError::retry_after)
            .and_then(|wait| u64::try_from(wait.as_millis()).ok()),
    })
}

/// Saves `changes`: which titles are on the wishlist first, then everything
/// else ([`write_changes`]). A title in both has one outcome, the worse of
/// the two.
///
/// # Errors
///
/// As [`write_changes`].
pub(crate) async fn write_all(
    client: &Client,
    marketplace: &str,
    changes: &[PersonalStateChange],
) -> Result<Written, PluginError> {
    let shelved: Vec<&PersonalStateChange> =
        changes.iter().filter(|c| c.fields.reading_status).collect();
    if shelved.is_empty() {
        return write_changes(client, marketplace, changes).await;
    }
    let mut written = Written::default();
    let wrote = tokio::time::timeout(
        SHELF_BUDGET,
        write_shelves(client, marketplace, &shelved, &mut written.outcomes),
    )
    .await;
    match wrote {
        Ok(Ok(())) => {}
        Ok(Err(Halted(err))) => {
            if written.outcomes.is_empty() {
                return Err(err);
            }
            // A saved shelf says nothing of the change's other fields, which
            // were not sent.
            for change in changes {
                let id = change.entry.product_id.as_str();
                if has_more_than_shelf(change)
                    || !written.outcomes.iter().any(|o| o.product_id == id)
                {
                    fold_outcome(&mut written.outcomes, not_sent(id));
                }
            }
            written.stop = Some(err);
            return Ok(written);
        }
        Err(_) => {
            for change in &shelved {
                let id = change.entry.product_id.as_str();
                if !written.outcomes.iter().any(|o| o.product_id == id) {
                    written.outcomes.push(timed_out(id));
                }
            }
        }
    }
    let rest: Vec<PersonalStateChange> = changes
        .iter()
        .filter(|c| has_more_than_shelf(c))
        .cloned()
        .collect();
    if rest.is_empty() {
        return Ok(written);
    }
    match write_changes(client, marketplace, &rest).await {
        Ok(more) => {
            for later in more.outcomes {
                fold_outcome(&mut written.outcomes, later);
            }
            written.stop = more.stop;
        }
        Err(err) => {
            for change in &rest {
                fold_outcome(&mut written.outcomes, not_sent(&change.entry.product_id));
            }
            written.stop = Some(err);
        }
    }
    Ok(written)
}

/// What [`write_changes`] did.
#[derive(Debug, Default)]
pub(crate) struct Written {
    /// One outcome per product id.
    pub(crate) outcomes: Vec<PersonalWriteOutcome>,
    /// Why Audible took no more changes part-way, when it did.
    pub(crate) stop: Option<PluginError>,
}

/// One save waiting to go out for a title, with the change's product id.
#[derive(Debug)]
enum TitleWrite {
    /// The listening position.
    Position {
        /// The change's product id.
        id: String,
        /// The title's ASIN.
        asin: String,
        /// Milliseconds from the start.
        position_ms: u64,
    },
    /// The ratings and review, and which sub-ratings the change leaves
    /// unrated.
    Review {
        /// The change's product id.
        id: String,
        /// What to send.
        write: ReviewWrite,
        /// The sub-ratings the change leaves unrated.
        unrated: UnratedDimensions,
    },
}

impl TitleWrite {
    /// The change's product id.
    fn id(&self) -> &str {
        match self {
            Self::Position { id, .. } | Self::Review { id, .. } => id,
        }
    }
}

/// Most ACRs the process keeps (a few hundred KiB at most).
const MAX_KEPT_ACRS: usize = 4_096;

/// Whose recording an ACR names: the marketplace and the ASIN.
type AcrKey = (String, String);

/// The ACRs this process looked up, per marketplace and ASIN. An ACR
/// changes only with a new file version, which a refused position write
/// notices (see [`put_position`]).
fn acr_cache() -> &'static Mutex<HashMap<AcrKey, String>> {
    /// The process-wide cache behind [`acr_cache`].
    static CACHE: OnceLock<Mutex<HashMap<AcrKey, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The ACR this process holds for `asin` in `marketplace`.
fn cached_acr(marketplace: &str, asin: &str) -> Option<String> {
    acr_cache()
        .lock()
        .ok()?
        .get(&(marketplace.to_owned(), asin.to_owned()))
        .cloned()
}

/// Keeps `acr` for `asin` in `marketplace`, or forgets it (`None`).
fn keep_acr(marketplace: &str, asin: &str, acr: Option<&str>) {
    if let Ok(mut cache) = acr_cache().lock() {
        let key = (marketplace.to_owned(), asin.to_owned());
        match acr {
            Some(acr) => {
                if cache.len() >= MAX_KEPT_ACRS && !cache.contains_key(&key) {
                    // Bounded: start over rather than grow with the library.
                    cache.clear();
                }
                cache.insert(key, acr.to_owned());
            }
            None => {
                cache.remove(&key);
            }
        }
    }
}

/// Looks up `asin`'s ACR with `GET content/{asin}/metadata`.
///
/// # Errors
///
/// The outcome for change `id` when Audible fails or names no ACR, or the
/// [`Halted`] stop.
async fn read_acr(
    client: &Client,
    marketplace: &str,
    id: &str,
    asin: &str,
) -> Result<Result<String, PersonalWriteOutcome>, Halted> {
    let request = client
        .request(Method::GET, format!("/1.0/content/{asin}/metadata"))
        .country_code(marketplace)
        .query("response_groups", "content_reference");
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => return send_failure(id, "content lookup", err).map(Err),
    };
    let status = response.status();
    if !status.is_success() {
        return refusal(
            id,
            "the content lookup",
            response.status(),
            response.headers(),
        )
        .map(Err);
    }
    let failed = |message: String| {
        outcome(
            id,
            PersonalWriteStatus::Failed,
            Some(PluginErrorCode::Internal),
            Some(message),
        )
    };
    let body = match response.bytes().await {
        Ok(body) => body,
        Err(err) => {
            return Ok(Err(failed(format!(
                "reading Audible's content reply failed: {err}"
            ))))
        }
    };
    Ok(match parse_content_acr(&body) {
        Ok(Some(acr)) => {
            keep_acr(marketplace, asin, Some(&acr));
            Ok(acr)
        }
        Ok(None) => Err(failed(
            "Audible's content reply names no content reference".into(),
        )),
        Err(err) => Err(failed(format!("Audible's content reply: {err}"))),
    })
}

/// Saves one title's position with `PUT lastpositions/{asin}`, naming the
/// recording by its ACR. A cached ACR that Audible refuses (the title got
/// a new file version) is looked up again and the save sent once more.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in.
async fn put_position(
    client: &Client,
    marketplace: &str,
    id: &str,
    asin: &str,
    position_ms: u64,
) -> Result<PersonalWriteOutcome, Halted> {
    let mut cached = cached_acr(marketplace, asin);
    loop {
        let from_cache = cached.is_some();
        let acr = match cached.take() {
            Some(acr) => acr,
            None => match read_acr(client, marketplace, id, asin).await? {
                Ok(acr) => acr,
                Err(outcome) => return Ok(outcome),
            },
        };
        let request = client
            .request(Method::PUT, format!("/1.0/lastpositions/{asin}"))
            .country_code(marketplace)
            .body(position_request_body(asin, &acr, position_ms));
        let response = match request.send().await {
            Ok(response) => response,
            Err(err) => return send_failure(id, "position", err),
        };
        let status = response.status();
        if status.is_success() {
            return Ok(outcome(id, PersonalWriteStatus::Applied, None, None));
        }
        if status == StatusCode::BAD_REQUEST {
            // The ACR may be stale; never keep one Audible refused.
            keep_acr(marketplace, asin, None);
            if from_cache {
                continue;
            }
        }
        return refusal(id, "the position", response.status(), response.headers());
    }
}

/// Saves `changes` with `client`, one outcome per product id, within
/// [`WRITE_BUDGET`]. The finished marks go in one request; each title's
/// position and its ratings and review go in
/// requests of their own, a few titles at a time and one title's in the
/// order given.
///
/// # Errors
///
/// Why Audible stopped the batch ([`stops_batch`]) when no change was saved
/// or refused yet; after that the reply says so ([`Written::stop`]) and the
/// changes left fail, so the answered ones are still reported.
async fn write_changes(
    client: &Client,
    marketplace: &str,
    changes: &[PersonalStateChange],
) -> Result<Written, PluginError> {
    let deadline = tokio::time::Instant::now() + WRITE_BUDGET;
    let mut outcomes: Vec<PersonalWriteOutcome> = Vec::new();
    let mut record = |later: PersonalWriteOutcome| match outcomes
        .iter_mut()
        .find(|o| o.product_id == later.product_id)
    {
        Some(held) => merge_outcome(held, later),
        None => outcomes.push(later),
    };
    let mut marks = Vec::new();
    // Each title's position and review writes, titles in first-seen order.
    let mut titles: Vec<(String, Vec<TitleWrite>)> = Vec::new();
    let mut queue =
        |asin: &str, write: TitleWrite| match titles.iter_mut().find(|(held, _)| held == asin) {
            Some((_, writes)) => writes.push(write),
            None => titles.push((asin.to_owned(), vec![write])),
        };
    for change in changes {
        let id = change.entry.product_id.as_str();
        let asin = id.trim().to_ascii_uppercase();
        if !bookclerk_audible_catalog::is_valid_asin(&asin) {
            record(outcome(
                id,
                PersonalWriteStatus::Refused,
                Some(PluginErrorCode::InvalidParams),
                Some("not an Audible ASIN".into()),
            ));
            continue;
        }
        let mut wrote = false;
        if change.fields.position {
            wrote = true;
            // The wire carries a position of zero as no position: a dated
            // one is the host sending the patron back to the start.
            let restart = change
                .entry
                .position_changed_at_unix_ms
                .is_some_and(|at| at > 0)
                .then_some(0);
            match change.entry.position_ms.or(restart) {
                Some(position_ms) if position_ms <= MAX_PERSONAL_TIMELINE_MS => queue(
                    &asin,
                    TitleWrite::Position {
                        id: id.to_owned(),
                        asin: asin.clone(),
                        position_ms,
                    },
                ),
                Some(_) => record(outcome(
                    id,
                    PersonalWriteStatus::Refused,
                    Some(PluginErrorCode::InvalidParams),
                    Some("the position is past the longest timeline".into()),
                )),
                None => record(outcome(
                    id,
                    PersonalWriteStatus::Refused,
                    Some(PluginErrorCode::Unsupported),
                    Some("a position without a change time asks to clear it, which Audible cannot do".into()),
                )),
            }
        }
        if change.fields.finished && change.entry.finished != FinishedState::Unknown {
            marks.push((
                id.to_owned(),
                FinishedWrite {
                    asin: asin.clone(),
                    finished: change.entry.finished == FinishedState::Finished,
                    at_ms: change.entry.finished_changed_at_unix_ms.unwrap_or(0),
                    runtime_ms: change.entry.runtime_ms,
                },
            ));
            wrote = true;
        }
        let plan = review_write(&asin, change);
        if let Some(reason) = plan.refused {
            record(outcome(
                id,
                PersonalWriteStatus::Refused,
                Some(PluginErrorCode::Unsupported),
                Some(reason),
            ));
            wrote = true;
        }
        if let Some(write) = plan.write {
            queue(
                &asin,
                TitleWrite::Review {
                    id: id.to_owned(),
                    write,
                    unrated: plan.unrated,
                },
            );
            wrote = true;
        }
        if !wrote {
            // The change names no field Audible keeps: nothing to do.
            record(outcome(id, PersonalWriteStatus::Applied, None, None));
        }
    }

    let mut saved_any = false;
    let mut stopped: Option<Halted> = None;
    let mut left_ids: Vec<String> = Vec::new();
    if !marks.is_empty() {
        let writes: Vec<FinishedWrite> = marks.iter().map(|(_, w)| w.clone()).collect();
        match tokio::time::timeout_at(deadline, put_finished(client, marketplace, &writes)).await {
            Ok(Ok(results)) => {
                for (result, (id, _)) in results.into_iter().zip(&marks) {
                    saved_any |= result.status == PersonalWriteStatus::Applied;
                    record(PersonalWriteOutcome {
                        product_id: id.clone(),
                        ..result
                    });
                }
            }
            Ok(Err(halt)) => {
                stopped = Some(halt);
                left_ids.extend(marks.iter().map(|(id, _)| id.clone()));
            }
            Err(_) => {
                for (id, _) in &marks {
                    record(timed_out(id));
                }
            }
        }
    }

    // Set once Audible stopped the batch: titles not started yet send
    // nothing.
    let halted = &AtomicBool::new(stopped.is_some());
    let title_results: Vec<Vec<(String, Result<PersonalWriteOutcome, Halted>)>> =
        stream::iter(titles.iter())
            .map(|(_, writes)| async move {
                let mut results = Vec::new();
                for title_write in writes {
                    let id = title_write.id().to_owned();
                    let id = &id;
                    if halted.load(Ordering::Relaxed) || tokio::time::Instant::now() >= deadline {
                        results.push((id.clone(), Ok(not_sent(id))));
                        continue;
                    }
                    let (write, unrated) = match title_write {
                        TitleWrite::Position {
                            asin, position_ms, ..
                        } => {
                            match tokio::time::timeout_at(
                                deadline,
                                put_position(client, marketplace, id, asin, *position_ms),
                            )
                            .await
                            {
                                Ok(Ok(result)) => results.push((id.clone(), Ok(result))),
                                Ok(Err(halt)) => {
                                    results.push((id.clone(), Err(halt)));
                                    halted.store(true, Ordering::Relaxed);
                                }
                                Err(_) => results.push((id.clone(), Ok(timed_out(id)))),
                            }
                            continue;
                        }
                        TitleWrite::Review { write, unrated, .. } => (write, unrated),
                    };
                    if unrated.performance || unrated.story {
                        let held = tokio::time::timeout_at(
                            deadline,
                            read_review(client, marketplace, &write.asin),
                        )
                        .await;
                        match held {
                            Ok(Ok(held)) if unrated.clears(held.as_ref()) => results.push((
                                id.clone(),
                                Ok(outcome(
                                    id,
                                    PersonalWriteStatus::Refused,
                                    Some(PluginErrorCode::Unsupported),
                                    Some("Audible has no way to clear a rating".into()),
                                )),
                            )),
                            Ok(Ok(_)) => {}
                            Ok(Err(err)) if stops_batch(&err) => {
                                results.push((id.clone(), Err(Halted(err))));
                                halted.store(true, Ordering::Relaxed);
                                continue;
                            }
                            Ok(Err(err)) => {
                                // Without Audible's review a clear cannot be
                                // told apart; the change waits for a retry.
                                results.push((
                                    id.clone(),
                                    Ok(outcome(
                                        id,
                                        PersonalWriteStatus::Failed,
                                        Some(err.code),
                                        Some(err.message),
                                    )),
                                ));
                                continue;
                            }
                            Err(_) => {
                                results.push((id.clone(), Ok(not_sent(id))));
                                continue;
                            }
                        }
                    }
                    match tokio::time::timeout_at(deadline, put_review(client, marketplace, write))
                        .await
                    {
                        Ok(Ok(result)) => results.push((id.clone(), Ok(result))),
                        Ok(Err(halt)) => {
                            results.push((id.clone(), Err(halt)));
                            halted.store(true, Ordering::Relaxed);
                        }
                        Err(_) => results.push((id.clone(), Ok(timed_out(id)))),
                    }
                }
                results
            })
            .buffer_unordered(REVIEW_LOOKUPS_IN_FLIGHT)
            .collect()
            .await;
    for (id, result) in title_results.into_iter().flatten() {
        match result {
            Ok(result) => {
                saved_any |= result.status == PersonalWriteStatus::Applied;
                record(PersonalWriteOutcome {
                    product_id: id,
                    ..result
                });
            }
            Err(halt) => {
                stopped.get_or_insert(halt);
                left_ids.push(id);
            }
        }
    }
    let stop = stopped.map(|Halted(err)| err);
    if let Some(err) = stop.as_ref() {
        for id in left_ids {
            record(outcome(
                &id,
                PersonalWriteStatus::Failed,
                Some(err.code),
                Some(err.message.clone()),
            ));
        }
    }
    let answered = saved_any
        || outcomes
            .iter()
            .any(|o| o.status == PersonalWriteStatus::Refused);
    match stop {
        Some(err) if !answered => Err(err),
        stop => Ok(Written { outcomes, stop }),
    }
}

/// Wiremock tests of the reads and writes against a stand-in Audible.
#[cfg(test)]
#[path = "personal_tests.rs"]
pub(crate) mod tests;
