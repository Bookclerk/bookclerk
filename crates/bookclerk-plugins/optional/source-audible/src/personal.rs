//! `readPersonalState` and `writePersonalState`: the account holder's own
//! listening position, finished marks, star ratings and review on Audible
//! (`docs/adr/store-personal-state.md`). A position travels with the
//! recording's runtime from Audible's catalog, so the host can check both
//! sides time the same recording.
//!
//! The requests go out here; their bodies are built and their replies read
//! by the sans-IO [`bookclerk_audible_catalog::personal`] module, which the
//! `audible_personal` fuzz target drives. The guest reads all four fields
//! and writes the finished mark, ratings and review. A position write needs
//! the book's sidecar identity from Audible, which the one-book live check
//! settles first, so it is not declared yet.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use audible_rs::api::client::Client;
use bookclerk_audible_catalog::personal::{
    finished_events_body, finished_start_date, parse_finished_page, parse_last_positions,
    parse_user_review, review_request_body, review_saved, FinishedRead, FinishedWrite, ReviewWrite,
};
use bookclerk_audible_catalog::{parse_catalog_products, CatalogList};
use bookclerk_plugin_abi::MAX_PERSONAL_TIMELINE_MS;
use bookclerk_plugin_sdk::http::{Method, StatusCode};
use bookclerk_plugin_sdk::{
    FinishedState, PersonalFields, PersonalStateChange, PersonalStateEntry, PersonalWriteOutcome,
    PersonalWriteStatus, PluginError, PluginErrorCode, ReadPersonalStateParams,
    ReadPersonalStateResult, WritePersonalStateParams, WritePersonalStateResult,
};
use bookclerk_storefront::abi::credentials_from_bytes;
use futures::{stream, StreamExt as _};
use serde_json::Value;

use crate::error::AudibleError;
use crate::guest::{capturing_authenticator, client_for, internal};

/// The fields this guest reads.
#[must_use]
pub fn reads() -> PersonalFields {
    PersonalFields {
        position: true,
        finished: true,
        ratings: true,
        review: true,
    }
}

/// The fields this guest writes; the position waits for the live check of
/// the sidecar write.
#[must_use]
pub fn writes() -> PersonalFields {
    PersonalFields {
        position: false,
        finished: true,
        ratings: true,
        review: true,
    }
}

/// Most review lookups in flight at once; one call reads at most
/// `maxPersonalStateBatch` titles, one request each.
const REVIEW_LOOKUPS_IN_FLIGHT: usize = 4;

/// Most pages of finished marks one listing follows.
const MAX_FINISHED_PAGES: usize = 200;

/// How long one account's finished marks are reused: one sync reads its
/// titles in batches, and each batch would otherwise list them all again.
const FINISHED_REUSE: Duration = Duration::from_secs(120);

/// The finished marks listed per account, with when they were listed.
type FinishedCache = HashMap<String, (Instant, HashMap<String, FinishedRead>)>;

/// The finished marks this process listed lately, per account.
fn finished_cache() -> &'static Mutex<FinishedCache> {
    static CACHE: OnceLock<Mutex<FinishedCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drops the finished marks this process listed for `account_id`.
fn forget_finished(account_id: &str) {
    if let Ok(mut cache) = finished_cache().lock() {
        cache.remove(account_id);
    }
}

/// The credential document of `credential`, checked against `account_id`.
///
/// # Errors
///
/// `unauthorized` when the host sent none or another account's, or a blob
/// that is not JSON.
fn credential_for(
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

/// A whole-call error for a failed Audible answer: `rate_limited` for 429,
/// `unauthorized` for 401, `unavailable` for a server error, `internal`
/// otherwise.
fn status_error(what: &str, status: StatusCode) -> PluginError {
    let message = format!("Audible answered {status} to {what}");
    match status.as_u16() {
        429 => PluginError::rate_limited(message, None),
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
async fn send_for_body(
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
        return Err(status_error(what, status));
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| PluginError::internal(format!("reading Audible's {what} reply: {e}")))?;
    Ok(Some(body.to_vec()))
}

/// The positions Audible holds for `asins`.
///
/// # Errors
///
/// A failed request or a reply that does not read.
async fn read_positions(
    client: &Client,
    marketplace: &str,
    asins: &[String],
) -> Result<HashMap<String, (u64, u64)>, PluginError> {
    let request = client
        .request(Method::GET, "/1.0/annotations/lastpositions")
        .country_code(marketplace)
        .query("asins", asins.join(","));
    let body = send_for_body(request, "the last positions", false)
        .await?
        .unwrap_or_default();
    let positions =
        parse_last_positions(&body).map_err(|e| PluginError::internal(e.to_string()))?;
    Ok(positions
        .into_iter()
        .map(|p| (p.asin, (p.position_ms, p.changed_at_ms)))
        .collect())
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
/// A failed request, a reply that does not read, or a listing longer than
/// [`MAX_FINISHED_PAGES`].
async fn read_finished(
    client: &Client,
    marketplace: &str,
    account_id: &str,
) -> Result<HashMap<String, FinishedRead>, PluginError> {
    if let Ok(cache) = finished_cache().lock() {
        if let Some((at, marks)) = cache.get(account_id) {
            if at.elapsed() < FINISHED_REUSE {
                return Ok(marks.clone());
            }
        }
    }
    let mut marks: HashMap<String, FinishedRead> = HashMap::new();
    let mut continuation: Option<String> = None;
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
        match page.continuation {
            Some(next) if continuation.as_deref() != Some(next.as_str()) => {
                continuation = Some(next);
            }
            _ => {
                if let Ok(mut cache) = finished_cache().lock() {
                    cache.insert(account_id.to_owned(), (Instant::now(), marks.clone()));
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
    if asins.is_empty() {
        return Ok(ReadPersonalStateResult::default());
    }
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    let entries = read_entries(&client, &marketplace, params, &asins).await?;
    Ok(ReadPersonalStateResult {
        entries,
        next_cursor: String::new(),
        sync_token: String::new(),
        refreshed_credentials: refreshed.hand_back(&creds),
    })
}

/// The entries for `asins` (valid, upper-cased, each once), read with
/// `client`: one entry per title Audible holds any asked-for state for.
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
        .filter(|a| positions.contains_key(*a))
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
        let mut any = false;
        if let Some((position_ms, at)) = positions.get(asin) {
            entry.position_ms = Some(*position_ms);
            entry.runtime_ms = runtimes.get(asin).copied();
            entry.position_changed_at_unix_ms = Some(*at).filter(|at| *at > 0);
            any = true;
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
fn outcome(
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

/// The outcome of a change Audible answered `status` to: 429 and server
/// errors fail (the host retries), any other refusal is refused.
fn refusal(product_id: &str, what: &str, status: StatusCode) -> PersonalWriteOutcome {
    let message = Some(format!("Audible answered {status} to {what}"));
    match status.as_u16() {
        429 => outcome(
            product_id,
            PersonalWriteStatus::Failed,
            Some(PluginErrorCode::RateLimited),
            message,
        ),
        500..=599 => outcome(
            product_id,
            PersonalWriteStatus::Failed,
            Some(PluginErrorCode::Unavailable),
            message,
        ),
        _ => outcome(
            product_id,
            PersonalWriteStatus::Refused,
            Some(PluginErrorCode::InvalidParams),
            message,
        ),
    }
}

/// The rating and review part of one change, or the refusal when Audible
/// cannot save it: a review cannot be removed through Audible's API.
fn review_write(asin: &str, change: &PersonalStateChange) -> Result<Option<ReviewWrite>, String> {
    let fields = &change.fields;
    if !fields.ratings && !fields.review {
        return Ok(None);
    }
    let entry = &change.entry;
    let mut write = ReviewWrite {
        asin: asin.to_owned(),
        ..ReviewWrite::default()
    };
    if fields.ratings {
        // Audible keeps a rating it has; a 0 (cleared) is left out.
        write.overall = entry.rating_overall.filter(|r| *r > 0);
        write.performance = entry.rating_performance.filter(|r| *r > 0);
        write.story = entry.rating_story.filter(|r| *r > 0);
    }
    if fields.review {
        let title = entry.review_title.clone().filter(|t| !t.trim().is_empty());
        let text = entry.review_text.clone().filter(|t| !t.trim().is_empty());
        if title.is_none() && text.is_none() {
            return Err("Audible has no way to remove a review".into());
        }
        write.title = title;
        write.text = text;
    }
    let nothing = write.overall.is_none()
        && write.performance.is_none()
        && write.story.is_none()
        && write.title.is_none()
        && write.text.is_none();
    Ok((!nothing).then_some(write))
}

/// Saves one title's ratings and review with `PUT catalog/review`.
async fn put_review(
    client: &Client,
    marketplace: &str,
    write: &ReviewWrite,
) -> PersonalWriteOutcome {
    let asin = write.asin.as_str();
    let request = client
        .request(Method::PUT, "/1.0/catalog/review")
        .country_code(marketplace)
        .body(review_request_body(write));
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            return outcome(
                asin,
                PersonalWriteStatus::Failed,
                Some(PluginErrorCode::Unavailable),
                Some(format!(
                    "sending the review failed: {}",
                    AudibleError::from(err)
                )),
            )
        }
    };
    let status = response.status();
    if !status.is_success() {
        return refusal(asin, "the review", status);
    }
    match response.bytes().await {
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
    }
}

/// Saves `marks` with one `PUT stats/events`, giving each its outcome.
async fn put_finished(
    client: &Client,
    marketplace: &str,
    marks: &[FinishedWrite],
) -> Vec<PersonalWriteOutcome> {
    let request = client
        .request(Method::PUT, "/1.0/stats/events")
        .country_code(marketplace)
        .body(finished_events_body(marks));
    let each = |make: &dyn Fn(&str) -> PersonalWriteOutcome| -> Vec<PersonalWriteOutcome> {
        marks.iter().map(|m| make(&m.asin)).collect()
    };
    match request.send().await {
        Ok(response) if response.status().is_success() => {
            each(&|asin| outcome(asin, PersonalWriteStatus::Applied, None, None))
        }
        Ok(response) => {
            let status = response.status();
            each(&|asin| refusal(asin, "the finished mark", status))
        }
        Err(err) => {
            let message = format!(
                "sending the finished marks failed: {}",
                AudibleError::from(err)
            );
            each(&|asin| {
                outcome(
                    asin,
                    PersonalWriteStatus::Failed,
                    Some(PluginErrorCode::Unavailable),
                    Some(message.clone()),
                )
            })
        }
    }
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

/// `writePersonalState`: saves each change's finished mark, ratings and
/// review on Audible. A position is not written (the guest does not
/// declare it), and a change naming no ASIN is refused.
///
/// # Errors
///
/// `unauthorized` for a missing or foreign credential, or when the sign-in
/// cannot be used.
pub async fn guest_write_personal_state(
    params: &WritePersonalStateParams,
) -> Result<WritePersonalStateResult, PluginError> {
    let creds = credential_for(&params.account_id, &params.credential)?;
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    let outcomes = write_changes(&client, &marketplace, &params.changes).await;
    if params.changes.iter().any(|c| c.fields.finished) {
        // A listing from before this write would answer the old marks.
        forget_finished(&params.account_id);
    }
    Ok(WritePersonalStateResult {
        outcomes,
        refreshed_credentials: refreshed.hand_back(&creds),
    })
}

/// Saves `changes` with `client`, one outcome per product id.
async fn write_changes(
    client: &Client,
    marketplace: &str,
    changes: &[PersonalStateChange],
) -> Vec<PersonalWriteOutcome> {
    let mut outcomes: Vec<PersonalWriteOutcome> = Vec::new();
    let mut record = |later: PersonalWriteOutcome| match outcomes
        .iter_mut()
        .find(|o| o.product_id == later.product_id)
    {
        Some(held) => merge_outcome(held, later),
        None => outcomes.push(later),
    };
    let mut marks = Vec::new();
    let mut reviews = Vec::new();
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
        match review_write(&asin, change) {
            Ok(Some(write)) => {
                reviews.push((id.to_owned(), write));
                wrote = true;
            }
            Ok(None) => {}
            Err(reason) => {
                record(outcome(
                    id,
                    PersonalWriteStatus::Refused,
                    Some(PluginErrorCode::Unsupported),
                    Some(reason),
                ));
                wrote = true;
            }
        }
        if !wrote {
            // Nothing Audible can save (a position, or cleared ratings it
            // keeps): the change has nothing left to do.
            record(outcome(id, PersonalWriteStatus::Applied, None, None));
        }
    }
    if !marks.is_empty() {
        let writes: Vec<FinishedWrite> = marks.iter().map(|(_, w)| w.clone()).collect();
        for (result, (id, _)) in put_finished(client, marketplace, &writes)
            .await
            .into_iter()
            .zip(&marks)
        {
            record(PersonalWriteOutcome {
                product_id: id.clone(),
                ..result
            });
        }
    }
    for (id, write) in &reviews {
        let result = put_review(client, marketplace, write).await;
        record(PersonalWriteOutcome {
            product_id: id.clone(),
            ..result
        });
    }
    outcomes
}

#[cfg(test)]
#[path = "personal_tests.rs"]
mod tests;
