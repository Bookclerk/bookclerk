//! The `notify_send` job and the sweep that keeps every delivery scheduled.
//!
//! The router ([`bookclerk_library::LibraryStore::route_notification`])
//! writes one delivery-log row per destination and enqueues its send job.
//! Each job sends one notification to one destination through its
//! notifier instance and records the outcome on the delivery:
//!
//! - accepted or delivered, for anyone: the destination's failure count
//!   resets, and recipients the service put off are tried again alone;
//! - no answer after the message was handed over: an operational message is
//!   sent once more, a patron's is not (their inbox has it), and one still
//!   without an answer ends as ambiguous;
//! - `rate_limited` or `unavailable` (or a notifier that could not be
//!   reached): the job is parked until the service's `Retry-After`, or an
//!   exponential backoff, without spending a claim; after
//!   [`MAX_SEND_ATTEMPTS`] tries the delivery fails;
//! - any other refusal: the delivery fails, the destination's failure count
//!   rises, and the destination pauses at
//!   [`bookclerk_library::notifications::PAUSE_AFTER_FAILURES`].
//!
//! A delivery whose destination is gone or paused, or whose notifier
//! instance does not run here, is dropped without a send.

use std::sync::Arc;
use std::time::Duration;
use tracing::Instrument as _;

use bookclerk_library::engagement::{
    attribution_of, is_own_email, mint_open_token, open_image_link, Attribution, OpenImageKey,
    OPEN_TOKEN_SECS,
};
use bookclerk_library::notifications::{
    link_for, DeliveryState, FailedAttempt, FailureEffect, Remaining, SendWork, SentEffect,
    StallOutcome, MAX_SEND_ATTEMPTS,
};
#[cfg(test)]
use bookclerk_library::NotifyQueueLimits;
use bookclerk_library::{JobPayload, LibraryStore};
use bookclerk_plugin_abi::notifications::{check_send_params, classify_send_reply, SendOutcome};
use bookclerk_plugin_abi::{NotifyDestination, NotifySendParams};
use tracing::{info, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{job_cancelled, JobFailedForGood, JOB_SUSPENDED_DETAIL_PREFIX};

/// First retry wait when the service names none; doubles per attempt.
const RETRY_BASE: Duration = Duration::from_secs(30);

/// Longest retry wait the backoff reaches.
const RETRY_MAX: Duration = Duration::from_secs(60 * 60);

/// How often the sweep looks for deliveries without a live send job.
pub const NOTIFY_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// Most deliveries one sweep pass schedules.
const NOTIFY_SWEEP_BATCH: u64 = 100;

/// How long a send job may stay ready to run without being claimed
/// before the sweep fails its delivery, when its notifier instance runs
/// on no live node. A send waiting this long behind other work while its
/// notifier runs is left alone.
pub const NOTIFY_STALL_AFTER: Duration = Duration::from_secs(60 * 60);

/// The delivery-log reason of a send that waited out [`NOTIFY_STALL_AFTER`].
const STALLED_REASON: &str =
    "for an hour, the notifier ran on no node that holds the library database";

/// The backoff before retry number `attempts + 1`: `RETRY_BASE` doubled
/// per attempt made, capped at `RETRY_MAX`.
///
/// # Arguments
///
/// * `attempts` - Attempts already made (1 after the first failure).
#[must_use]
pub fn retry_backoff(attempts: i64) -> Duration {
    let doublings = u32::try_from(attempts.saturating_sub(1).clamp(0, 16)).unwrap_or(16);
    RETRY_BASE
        .saturating_mul(2u32.saturating_pow(doublings))
        .min(RETRY_MAX)
}

/// The queue limits a send job is admitted under: the live `[jobs]` ones
/// (defined in core, where other crates admit notification sends too).
pub use bookclerkd_core::jobs::notify_queue_limits;

/// Runs one `notify_send` job: sends the delivery its payload names.
///
/// # Arguments
///
/// * `state` - Daemon state (library, integrations, config).
/// * `payload` - The job payload; `notify_delivery` names the delivery, or
///   `account_mail` an account mail, or `password_reset_request` a
///   self-service reset request ([`crate::account_mail`]).
/// * `ctx` - Lease and cancel token; needed to park a retry.
///
/// # Returns
///
/// A one-line summary for the job row, or the suspended marker when the
/// job was parked for a retry.
///
/// # Errors
///
/// [`JobFailedForGood`] when the delivery failed (so the job is not
/// retried: the delivery log already says why); another error when the
/// library could not be read or written, which the job's own retries
/// cover.
pub async fn run_notify_send(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    if payload.account_mail.is_some() {
        return crate::account_mail::run_account_mail_send(state, payload, ctx).await;
    }
    if payload.password_reset_request.is_some() {
        return crate::account_mail::run_password_reset_request(state, payload, ctx).await;
    }
    let delivery_id = payload
        .notify_delivery
        .as_deref()
        .ok_or_else(|| JobFailedForGood("notify_send names no delivery".into()))?;
    let library = state.library.read().await.clone();
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    // Every outcome write is fenced by this job's claim, so a send that
    // lost its lease (while a replacement job took the delivery over)
    // records nothing.
    let fence = ctx.map(|ctx| &ctx.fence);
    let Some(work) = library.notify_send_work(delivery_id).await? else {
        return Ok(format!("delivery {delivery_id} is gone"));
    };
    if work.state != DeliveryState::Pending {
        return Ok(format!(
            "delivery {delivery_id} is already {}",
            work.state.as_str()
        ));
    }
    let Some(destination) = work.destination.as_ref() else {
        library
            .record_notify_dropped(delivery_id, "the destination was removed", fence)
            .await?;
        return Ok(format!(
            "delivery {delivery_id} dropped: destination removed"
        ));
    };
    // A report settled the last recipient while the next attempt waited, so
    // there is nobody to send to; an empty list would mean everyone.
    if work.remaining == Remaining::Nobody {
        return match library.finish_notify_delivery(delivery_id, fence).await? {
            None => Ok(format!("delivery {delivery_id} finished elsewhere")),
            Some(SentEffect::Ended(state)) => {
                Ok(format!("{} by {}", sent_summary(state), destination.label))
            }
            Some(SentEffect::Failed(effect)) => {
                let reason = format!("{} refused the message", destination.label);
                ended(&work, effect, &reason)
            }
            Some(SentEffect::Retry { .. }) => {
                anyhow::bail!("delivery {delivery_id} changed while it was being finished")
            }
        };
    }
    if destination.paused_at.is_some() {
        library
            .record_notify_dropped(delivery_id, "the destination is paused", fence)
            .await?;
        return Ok(format!(
            "delivery {delivery_id} dropped: destination paused"
        ));
    }
    let notifier = {
        let integrations = state.integrations.read().await;
        integrations
            .all()
            .iter()
            .find(|i| i.plugin_instance_id() == Some(work.plugin_instance_id.as_str()))
            .cloned()
    };
    let Some(notifier) = notifier.filter(|n| n.supports_notifier()) else {
        library
            .record_notify_dropped(
                delivery_id,
                "the notifier instance is not running or no longer delivers notifications",
                fence,
            )
            .await?;
        return Ok(format!(
            "delivery {delivery_id} dropped: notifier {} not running",
            work.plugin_instance_id
        ));
    };
    let address_json = match destination.open_address() {
        Ok(address) => address,
        Err(err) => {
            // The library key is missing or is not the one that sealed the
            // address. That is the host's fault, so the delivery is dropped
            // and never counts toward a pause.
            warn!(destination = %destination.id, error = %err, "could not open a notification address");
            let reason = "the stored address could not be opened";
            library
                .record_notify_dropped(delivery_id, reason, fence)
                .await?;
            return Err(JobFailedForGood(reason.into()).into());
        }
    };
    register_address_secrets(notifier.as_ref(), &address_json);
    let Outgoing {
        params,
        decorated,
        image,
    } = send_params(state, &library, &work, &address_json).await;
    if let Err(err) = check_send_params(&params) {
        // A stored message or address the checks refuse cannot improve on
        // a retry. It is the host's fault, not the destination's, so it is
        // dropped rather than failed and never counts toward a pause.
        let reason = format!("the stored notification is not sendable: {err}");
        library
            .record_notify_dropped(delivery_id, &reason, fence)
            .await?;
        return Err(JobFailedForGood(reason).into());
    }
    // A delivery whose attempts already reached the limit (its final
    // failure write did not land) is finished without another send.
    if work.attempts >= MAX_SEND_ATTEMPTS {
        return fail(
            state,
            &work,
            &format!("gave up after {} attempts", work.attempts),
            FailedAttempt::AlreadyCounted,
            fence,
        )
        .await;
    }
    // Cancellation may have arrived while the delivery was read; no send
    // starts after it.
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    // Scrubbed before its message is cut to a reason's length: a secret cut
    // short no longer matches what is registered.
    let reply = notifier
        .notify_send(params)
        .await
        .map(|answer| answer.map_err(redact_error));
    let outcome = match &reply {
        Ok(answer) => classify_send_reply(answer),
        Err(err) => SendOutcome::Retry {
            after: None,
            reason: format!("the notifier could not be reached: {err}"),
        },
    };
    // A notifier may echo the message (its one-click unsubscribe URL
    // included) in an error; scrub secrets before the reason reaches the
    // delivery log, the job's progress or its failure.
    let outcome = redact_outcome(outcome);
    match outcome {
        SendOutcome::Sent(sent) => {
            match library
                .record_notify_sent(delivery_id, &sent, fence)
                .await?
            {
                None => Ok(format!("delivery {delivery_id} finished elsewhere")),
                Some(SentEffect::Ended(state)) => {
                    record_engagement(&library, decorated, image).await;
                    Ok(format!("{} by {}", sent_summary(state), destination.label))
                }
                Some(SentEffect::Failed(effect)) => {
                    let reason = format!("{} refused the message", destination.label);
                    ended(&work, effect, &reason)
                }
                Some(SentEffect::Retry { attempts }) => {
                    let reason = "some of it has to be sent again";
                    retry(state, &work, attempts, None, reason, ctx).await
                }
            }
        }
        SendOutcome::Failed { reason } => {
            fail(state, &work, &reason, FailedAttempt::New, fence).await
        }
        SendOutcome::Retry { after, reason } => {
            let Some(attempts) = library
                .record_notify_retry(delivery_id, &reason, fence)
                .await?
            else {
                return Ok(format!("delivery {delivery_id} finished elsewhere"));
            };
            retry(state, &work, attempts, after, &reason, ctx).await
        }
    }
}

/// How a job says a send ended as `state`.
pub(crate) fn sent_summary(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Accepted => "accepted",
        DeliveryState::Delivered => "delivered",
        DeliveryState::Ambiguous => "handed over, but not confirmed,",
        DeliveryState::Pending => "still being sent",
        DeliveryState::Failed => "refused",
        DeliveryState::Dropped => "dropped",
    }
}

/// Parks the job until the delivery's next attempt, or ends the delivery
/// when it has made its last.
///
/// # Arguments
///
/// * `attempts` - Attempts made, already recorded.
/// * `after` - How long the service asked for; `None` uses the backoff.
/// * `reason` - Why it is tried again.
async fn retry(
    state: &AppState,
    work: &SendWork,
    attempts: i64,
    after: Option<Duration>,
    reason: &str,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    if attempts >= MAX_SEND_ATTEMPTS {
        return fail(
            state,
            work,
            &format!("gave up after {attempts} attempts: {reason}"),
            FailedAttempt::AlreadyCounted,
            ctx.map(|ctx| &ctx.fence),
        )
        .await;
    }
    let library = state.library.read().await.clone();
    park(&library, attempts, after, reason, ctx).await
}

/// Parks a send job until its next attempt.
///
/// # Arguments
///
/// * `attempts` - Attempts made.
/// * `after` - How long the service asked for; `None` uses the backoff.
/// * `reason` - Why it is tried again.
///
/// # Returns
///
/// The suspended marker for the job row.
///
/// # Errors
///
/// An error outside a job, or when the job's lease was lost.
pub(crate) async fn park(
    library: &bookclerk_library::LibraryStore,
    attempts: i64,
    after: Option<Duration>,
    reason: &str,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let wait = after.unwrap_or_else(|| retry_backoff(attempts));
    let Some(ctx) = ctx else {
        anyhow::bail!("{reason}");
    };
    let until =
        chrono::Utc::now() + chrono::Duration::from_std(wait).unwrap_or(chrono::Duration::hours(1));
    let progress = format!("attempt {attempts} of {MAX_SEND_ATTEMPTS}: {reason}");
    if !library.defer_job(&ctx.fence, until, &progress).await? {
        anyhow::bail!("could not park the send (lease fence lost)");
    }
    Ok(format!("{JOB_SUSPENDED_DETAIL_PREFIX}{until} ({progress})"))
}

/// Records a failed delivery and ends the job for good.
///
/// # Arguments
///
/// * `attempt` - Whether this answer spends an attempt of its own (a
///   refusal) or was already counted (the last of the retries).
/// * `fence` - The job's claim; a claim that lost the job records nothing.
async fn fail(
    state: &AppState,
    work: &SendWork,
    reason: &str,
    attempt: FailedAttempt,
    fence: Option<&bookclerk_library::JobFence>,
) -> anyhow::Result<String> {
    let library = state.library.read().await.clone();
    match library
        .record_notify_failed(&work.delivery_id, reason, attempt, fence)
        .await?
    {
        Some(effect) => ended(work, effect, reason),
        None => Err(JobFailedForGood(reason.to_string()).into()),
    }
}

/// Ends the job of a delivery whose failure was recorded: the job fails too,
/// unless an earlier attempt had reached somebody, which the summary says.
///
/// # Errors
///
/// [`JobFailedForGood`] when the delivery failed.
fn ended(work: &SendWork, effect: FailureEffect, reason: &str) -> anyhow::Result<String> {
    match effect {
        FailureEffect::Kept(state) => {
            return Ok(format!(
                "{} by some of the recipients: {reason}",
                sent_summary(state)
            ));
        }
        FailureEffect::Paused => warn!(
            destination = work.destination.as_ref().map_or("", |d| d.id.as_str()),
            notifier = %work.plugin_instance_id,
            "notification destination paused after repeated failures"
        ),
        FailureEffect::Counted => {}
    }
    Err(JobFailedForGood(reason.to_string()).into())
}

/// One message ready to send, with what to record once it was handed over.
struct Outgoing {
    /// The params of the call.
    params: NotifySendParams,
    /// The patron and what their link says about itself, when it carries
    /// campaign parameters.
    decorated: Option<(i64, Attribution)>,
    /// The open image the message carries.
    image: Option<OpenImage>,
}

/// The open image of one message.
struct OpenImage {
    /// Whose message carries it (`users.id`).
    patron: i64,
    /// The campaign and run it counts for.
    attribution: Attribution,
    /// Its random number.
    nonce: [u8; 16],
    /// When it stops counting.
    expires_at: chrono::DateTime<chrono::Utc>,
}

/// Records what a message that was handed over showed. The message is out
/// already, so a failure is logged and changes nothing about the delivery.
async fn record_engagement(
    library: &LibraryStore,
    decorated: Option<(i64, Attribution)>,
    image: Option<OpenImage>,
) {
    let now = chrono::Utc::now();
    if let Some((patron, attribution)) = decorated {
        if let Err(err) = library
            .record_engagement_shown(patron, &attribution, now)
            .await
        {
            warn!(error = %err, "could not record that a recommendation was sent");
        }
    }
    if let Some(image) = image {
        if let Err(err) = library
            .record_open_image(
                image.patron,
                &image.attribution,
                &image.nonce,
                image.expires_at,
                now,
            )
            .await
        {
            warn!(error = %err, "could not record an open image");
        }
    }
}

/// What a message about books to a patron's own email address carries
/// besides its text: campaign parameters on its link and an open image,
/// each only when both the library and the patron allow it. A failed read
/// leaves them out rather than holding up the message.
///
/// # Arguments
///
/// * `address_json` - The destination's opened address.
/// * `origin` - The library's public origin, if set.
///
/// # Returns
///
/// The patron and attribution when the link is to be decorated, and the
/// image with its address.
async fn engagement_of(
    library: &LibraryStore,
    work: &SendWork,
    address_json: &str,
    origin: Option<&str>,
) -> (Option<(i64, Attribution)>, Option<(OpenImage, String)>) {
    let stored = &work.notification;
    let created_at = chrono::DateTime::parse_from_rfc3339(&stored.created_at)
        .map_or_else(|_| chrono::Utc::now(), |at| at.with_timezone(&chrono::Utc));
    let Some((attribution, patron, destination)) = attribution_of(&stored.notification, created_at)
        .zip(stored.notification.patron)
        .zip(work.destination.as_ref())
        .map(|((attribution, patron), destination)| (attribution, patron, destination))
    else {
        return (None, None);
    };
    if !is_own_email(destination, address_json, patron) {
        return (None, None);
    }
    let exposed = library
        .engagement_exposed(patron, &attribution)
        .await
        .unwrap_or_else(|err| {
            warn!(error = %err, "could not read what was recorded for a recommendation");
            false
        });
    let image = match open_image(library, patron, &attribution, origin).await {
        Ok(image) => image,
        Err(err) => {
            warn!(error = %err, "could not read whether opens are estimated");
            None
        }
    };
    (exposed.then_some((patron, attribution)), image)
}

/// The open image for one message to `patron`, with its address; `None`
/// when the library or the patron does not allow it, the library has no
/// public `https` address or no key, or it cannot be made.
///
/// # Errors
///
/// Returns the read error.
async fn open_image(
    library: &LibraryStore,
    patron: i64,
    attribution: &Attribution,
    origin: Option<&str>,
) -> bookclerk_library::Result<Option<(OpenImage, String)>> {
    if !library.engagement_settings().await?.opens
        || !library.engagement_consent(patron).await?.opens
    {
        return Ok(None);
    }
    let Ok(dek) = bookclerk_library::require_master_key(None) else {
        return Ok(None);
    };
    let nonce = *uuid::Uuid::new_v4().as_bytes();
    let seconds = i64::try_from(OPEN_TOKEN_SECS).unwrap_or(0);
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(seconds);
    Ok(mint_open_token(
        &OpenImageKey::from_master(&dek),
        attribution,
        nonce,
        u64::try_from(expires_at.timestamp()).unwrap_or(0),
    )
    .and_then(|token| open_image_link(origin, &token))
    .map(|url| {
        let image = OpenImage {
            patron,
            attribution: attribution.clone(),
            nonce,
            expires_at,
        };
        (image, url)
    }))
}

/// The params of one send: the stored message with its link, home page and
/// (for a patron's own address) one-click unsubscribe link built from the
/// public origin, and the destination with its opened address (empty for a
/// channel). A message about books to a patron's own email address also gets
/// what [`engagement_of`] says.
async fn send_params(
    state: &AppState,
    library: &LibraryStore,
    work: &SendWork,
    address_json: &str,
) -> Outgoing {
    let origin = state.config.read().await.integrations.public_origin.clone();
    let stored = &work.notification;
    let (decorated, image) = engagement_of(library, work, address_json, origin.as_deref()).await;
    let link = link_for(origin.as_deref(), stored.notification.link_path.as_deref()).map(|link| {
        match &decorated {
            Some((_, attribution)) => attribution.decorate(&link),
            None => link,
        }
    });
    let destination = work
        .destination
        .as_ref()
        .map_or_else(NotifyDestination::default, |d| NotifyDestination {
            kind: d.kind.wire(),
            destination_id: d.id.clone(),
            address_json: address_json.to_owned(),
        });
    let mut message =
        stored
            .notification
            .message(&stored.id, link, link_for(origin.as_deref(), Some("/")));
    message.unsubscribe_url = work.destination.as_ref().and_then(|d| {
        // The token key comes from the master key; without it the message
        // goes out with no unsubscribe link rather than not at all.
        let dek = bookclerk_library::require_master_key(None).ok()?;
        let issued_at = u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0);
        bookclerk_library::notifications::unsubscribe_link(
            origin.as_deref(),
            &stored.notification,
            d,
            &bookclerk_library::unsubscribe::UnsubscribeKey::from_master(&dek),
            issued_at,
        )
    });
    let (image, open_image_url) = image.unzip();
    message.open_image_url = open_image_url;
    Outgoing {
        params: NotifySendParams {
            message,
            destination,
            theme: bookclerk_control_plane::current_message_theme(&state.library_snapshot().await)
                .await,
            recipients: match &work.remaining {
                Remaining::Only(keys) => keys.clone(),
                Remaining::Everyone | Remaining::Nobody => Vec::new(),
            },
        },
        decorated,
        image,
    }
}

/// Starts the sweep: every [`NOTIFY_SWEEP_INTERVAL`] it drops deliveries
/// whose send job ended without a result and enqueues the send job of each
/// delivery that has none (its enqueue failed or found the queue full).
///
/// Every daemon runs it; the send jobs are deduplicated per delivery, so
/// two daemons sweeping at once enqueue each job once.
pub fn spawn_notify_sweep(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("notify_sweep", async move {
        loop {
            tokio::time::sleep(NOTIFY_SWEEP_INTERVAL).await;
            if let Err(err) = sweep_once(&state)
                .instrument(bookclerk_config::task::pass_span("notify_sweep"))
                .await
            {
                warn!(error = %err, "notification sweep failed");
            }
        }
    });
}

/// One sweep pass.
///
/// # Errors
///
/// An error when a library read or write fails.
pub async fn sweep_once(state: &AppState) -> anyhow::Result<()> {
    // Hold off a database swap while this pass works on its snapshot, so
    // nothing it writes or enqueues lands on a superseded store. Account
    // mail the recovery pass sends goes into the same snapshot under this
    // permit rather than asking for another.
    let _permit = crate::jobs::admission_permit(state).await?;
    let library = state.library_snapshot().await;
    sweep_deliveries(state, &library).await?;
    crate::recovery::sweep_once(state, &library, NOTIFY_SWEEP_BATCH).await
}

/// The deliveries and account-mail part of a sweep pass; the caller holds
/// an admission permit and took `library` under it.
///
/// # Errors
///
/// An error when a library read or write fails.
async fn sweep_deliveries(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
) -> anyhow::Result<()> {
    let dropped = library.drop_orphaned_notify_deliveries().await?;
    if dropped > 0 {
        info!(
            dropped,
            "dropped deliveries whose send job ended without a result"
        );
    }
    // A failed stall check is logged and the pass goes on, so unscheduled
    // deliveries are still enqueued.
    let stall = chrono::Duration::from_std(NOTIFY_STALL_AFTER)?;
    if let Err(err) = fail_stalled_sends(library, chrono::Utc::now(), stall).await {
        warn!(error = %err, "could not check for stalled notification sends");
    }
    let limits = notify_queue_limits(state).await;
    for delivery in library
        .unscheduled_notify_deliveries(NOTIFY_SWEEP_BATCH)
        .await?
    {
        // A send job that ended before its link was written means the
        // delivery is finished (cancelled or failed), not unscheduled.
        match library
            .drop_notify_delivery_if_job_ended(&delivery.id)
            .await
        {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                warn!(delivery = %delivery.id, error = %err, "notification sweep skipped a delivery");
                continue;
            }
        }
        match library.enqueue_notify_send(&delivery, limits).await {
            Ok(Some(_)) => {}
            // The queue is full; the next pass tries again.
            Ok(None) => break,
            // One delivery's failed write does not hold up the rest of the
            // page; the next pass tries it again.
            Err(err) => {
                warn!(delivery = %delivery.id, error = %err, "notification sweep skipped a delivery");
            }
        }
    }
    crate::account_mail::sweep_once(state, library, NOTIFY_SWEEP_BATCH).await
}

/// Fails the deliveries whose send job has been ready to run for longer
/// than `stall` without being claimed because its notifier instance runs
/// on no live node: the job is cancelled and the delivery counts as a
/// failed attempt, so the destination pauses as it would for any other run
/// of failures. A job whose notifier is running somewhere is only waiting
/// behind other work and is left to run. A job with no pending delivery
/// left is cancelled, since it has nothing to send.
///
/// # Errors
///
/// An error when a read of stalled sends or of a notifier's deployments
/// fails; sends handled before it keep their writes.
async fn fail_stalled_sends(
    library: &bookclerk_library::LibraryStore,
    now: chrono::DateTime<chrono::Utc>,
    stall: chrono::Duration,
) -> anyhow::Result<()> {
    let ready_before = now - stall;
    let now_ms = now.timestamp_millis();
    // Whether each notifier runs, read once per pass.
    let mut running: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    let mut after: Option<String> = None;
    loop {
        let (page, next) = library
            .stalled_notify_sends(ready_before, after.as_deref(), NOTIFY_SWEEP_BATCH)
            .await?;
        for stalled in page {
            if let Some(notifier) = stalled.notifier.as_deref() {
                let up = match running.get(notifier) {
                    Some(up) => *up,
                    None => {
                        let up = bookclerk_control_plane::instance_running_on_database_node(
                            library, notifier, now_ms,
                        )
                        .await?;
                        running.insert(notifier.to_string(), up);
                        up
                    }
                };
                if up {
                    continue;
                }
            }
            // One write cancels the job and fails its delivery; a claim that
            // got there first leaves both alone.
            match library
                .fail_stalled_notify_send(&stalled, STALLED_REASON)
                .await
            {
                Ok(StallOutcome::Failed(FailureEffect::Paused)) => warn!(
                    job = %stalled.job_id,
                    "notification destination paused after repeated failures"
                ),
                Ok(StallOutcome::Failed(FailureEffect::Counted | FailureEffect::Kept(_)))
                | Ok(StallOutcome::Dropped)
                | Ok(StallOutcome::Cancelled)
                | Ok(StallOutcome::NotStalled) => {}
                Err(err) => {
                    warn!(job = %stalled.job_id, error = %err, "could not fail a stalled send");
                }
            }
        }
        match next {
            Some(next) => after = Some(next),
            None => return Ok(()),
        }
    }
}

/// Shortest part of a secret address that is scrubbed on its own: a token in
/// a link, not a word such as `webhooks`.
const MIN_ADDRESS_TOKEN_CHARS: usize = 16;

/// Registers the secrets of a patron's address with redaction, so neither a
/// log line nor a notifier that quotes them in an error can show them. A
/// secret that is a link also registers each long part of its path and
/// query, since an error may quote the token alone.
///
/// # Arguments
///
/// * `notifier` - The notifier the address is for; it says which fields are
///   secrets.
/// * `address_json` - The address document; empty for a channel.
pub(crate) fn register_address_secrets(
    notifier: &dyn bookclerk_integrations::Integration,
    address_json: &str,
) {
    let Ok(address) = bookclerk_plugin_abi::notifications::parse_address_document(address_json)
    else {
        return;
    };
    let plain = notifier.plain_address_fields();
    for key in address.keys().filter(|k| !plain.iter().any(|p| p == k)) {
        let Some(value) = address.get(key) else {
            continue;
        };
        bookclerk_config::register_secret(value);
        let Ok(link) = url::Url::parse(value) else {
            continue;
        };
        let path = link.path_segments().into_iter().flatten().map(String::from);
        let query = link.query_pairs().map(|(_, value)| value.into_owned());
        bookclerk_config::register_secrets(
            path.chain(query)
                .filter(|part| part.chars().count() >= MIN_ADDRESS_TOKEN_CHARS),
        );
    }
}

/// `err` with secrets scrubbed from its message.
fn redact_error(err: bookclerk_plugin_abi::PluginError) -> bookclerk_plugin_abi::PluginError {
    bookclerk_plugin_abi::PluginError {
        message: bookclerk_config::redact_str(&err.message),
        ..err
    }
}

/// `outcome` with secrets (registered values and known token shapes, such
/// as a quoted `/unsubscribe/{token}`) scrubbed from its reason.
pub(crate) fn redact_outcome(outcome: SendOutcome) -> SendOutcome {
    match outcome {
        SendOutcome::Sent(sent) => SendOutcome::Sent(sent),
        SendOutcome::Failed { reason } => SendOutcome::Failed {
            reason: bookclerk_config::redact_str(&reason),
        },
        SendOutcome::Retry { after, reason } => SendOutcome::Retry {
            after,
            reason: bookclerk_config::redact_str(&reason),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::notifications::{SentMessage, WholeState};
    use std::sync::Mutex;

    use async_trait::async_trait;
    use bookclerk_integrations::{Integration, IntegrationContext, IntegrationHealth};
    use bookclerk_library::notifications::{
        DestinationKind, NewDestination, NewNotification, Route, PAUSE_AFTER_FAILURES,
    };
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_abi::{
        DomainEvent, EventResult, NotificationAlertAction, NotificationAudience,
        NotificationSeverity, NotifySent, PluginError,
    };

    /// A notifier that answers each send with the next scripted reply and
    /// records what it was sent.
    struct FakeNotifier {
        /// Replies, first one next.
        replies: Mutex<Vec<Result<NotifySent, PluginError>>>,
        /// Every send it received.
        sent: Mutex<Vec<NotifySendParams>>,
        /// The plugin instance it runs as.
        instance: String,
    }

    #[async_trait]
    impl Integration for FakeNotifier {
        fn id(&self) -> &str {
            "fake-notifier"
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            Some(&self.instance)
        }

        fn supports_notifier(&self) -> bool {
            true
        }

        async fn notify_send(
            &self,
            params: NotifySendParams,
        ) -> bookclerk_integrations::Result<Result<NotifySent, PluginError>> {
            self.sent.lock().expect("sent").push(params);
            Ok(self.replies.lock().expect("replies").remove(0))
        }

        async fn start(&self, _ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn deliver_domain_event(
            &self,
            _event: DomainEvent,
        ) -> bookclerk_integrations::Result<EventResult> {
            Ok(EventResult::Ack)
        }

        async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: "fake-notifier".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }
    }

    /// A daemon with `replies` scripted on a running notifier `fake-1`,
    /// and a channel on it routed for `test`; answers the state, the
    /// notifier and the channel.
    async fn daemon(
        replies: Vec<Result<NotifySent, PluginError>>,
    ) -> (Arc<AppState>, Arc<FakeNotifier>, String) {
        let (state, library) =
            crate::test_support::phase2_state_unseeded("op-token-notify-send").await;
        let fake = Arc::new(FakeNotifier {
            replies: Mutex::new(replies),
            sent: Mutex::new(Vec::new()),
            instance: "fake-1".into(),
        });
        state.integrations.write().await.register(fake.clone());
        let channel = library
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "fake-1".into(),
                kind: DestinationKind::Channel,
                user_id: None,
                label: "Ops".into(),
                address_json: String::new(),
            })
            .await
            .expect("channel")
            .id;
        library
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: channel.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .expect("routes");
        (state, fake, channel)
    }

    /// Routes one `test` notification; answers the payload of its send job.
    async fn routed(library: &LibraryStore) -> JobPayload {
        routed_under(library, 1_000).await
    }

    /// [`routed`] with a queue that admits `max_pending` jobs.
    async fn routed_under(library: &LibraryStore, max_pending: i64) -> JobPayload {
        let delivery = library
            .route_notification(
                &NewNotification {
                    notification_type: "test".into(),
                    audience: NotificationAudience::Operational,
                    severity: NotificationSeverity::Warning,
                    title: "Scan failed".into(),
                    text: "The scan stopped.".into(),
                    link_path: Some("/jobs".into()),
                    fields: Vec::new(),
                    group_key: None,
                    alert_action: NotificationAlertAction::None,
                    alert_key: None,
                    source: String::new(),
                    patron: None,
                },
                NotifyQueueLimits {
                    max_pending,
                    max_attempts: 3,
                },
            )
            .await
            .expect("routed")
            .deliveries
            .remove(0);
        JobPayload {
            notify_delivery: Some(delivery.id),
            ..JobPayload::default()
        }
    }

    #[test]
    fn a_link_cut_at_the_reason_limit_keeps_none_of_its_token() {
        use bookclerk_plugin_abi::notifications::classify_send_reply;
        let token = "AQAAAABnAAAAAAAAAAAAAAcS3jVVVVVVVVVVVVVVVVVVVVVVYm9va19yZWFkeQ";
        // Pad so the reason limit falls a few characters into the token,
        // whatever the code prefix: every cut point from 1 to 30 token
        // characters in.
        for into in 1..30 {
            for reply in [
                PluginError::rate_limited("x", None),
                PluginError::invalid_params("x"),
            ] {
                let prefix_len = format!("{}: ", reply.code).len();
                let link = "https://l.example/unsubscribe/";
                let pad = 512usize.saturating_sub(prefix_len + link.len() + into);
                let message = format!("{}{link}{token}", "p".repeat(pad));
                let err = PluginError { message, ..reply };
                let reason = match redact_outcome(classify_send_reply(&Err(err))) {
                    SendOutcome::Failed { reason } | SendOutcome::Retry { reason, .. } => reason,
                    SendOutcome::Sent(_) => panic!("an error reply was sent"),
                };
                // The whole `/unsubscribe/<prefix>` is replaced, however
                // few token characters survived the cut.
                assert!(!reason.contains("/unsubscribe/"), "{into}: {reason}");
                assert!(
                    reason.ends_with(bookclerk_config::REDACTED),
                    "{into}: {reason}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_echoed_address_secret_never_reaches_the_delivery_log() {
        bookclerk_library::master_key::ensure_shared_test_dek();
        let link = "https://hooks.example/in/1234/not-a-real-webhook-token";
        // The link, its token alone, and the token cut by the reason's limit.
        let replies = [
            format!("rejected {link}"),
            "no hook not-a-real-webhook-token".to_owned(),
            format!("{} not-a-real-webhook-token", "p".repeat(480)),
        ];
        let (state, _, _) = daemon(
            replies
                .into_iter()
                .map(|message| Err(PluginError::invalid_params(message)))
                .collect(),
        )
        .await;
        let library = state.library_snapshot().await;
        let user = library
            .create_user(bookclerk_library::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap()
            .id;
        let address = library
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "fake-1".into(),
                kind: DestinationKind::Personal,
                user_id: Some(user),
                label: "Mine".into(),
                address_json: format!(r#"{{"webhook_url":"{link}"}}"#),
            })
            .await
            .unwrap()
            .id;
        for _ in 0..3 {
            let delivery = library
                .route_notification_to(
                    &NewNotification {
                        notification_type: "test".into(),
                        audience: NotificationAudience::Operational,
                        severity: NotificationSeverity::Info,
                        title: "Test".into(),
                        text: "Test.".into(),
                        link_path: None,
                        fields: Vec::new(),
                        group_key: None,
                        alert_action: NotificationAlertAction::None,
                        alert_key: None,
                        source: String::new(),
                        patron: None,
                    },
                    &address,
                    NotifyQueueLimits {
                        max_pending: 1_000,
                        max_attempts: 3,
                    },
                )
                .await
                .unwrap()
                .deliveries
                .remove(0);
            let payload = JobPayload {
                notify_delivery: Some(delivery.id),
                ..JobPayload::default()
            };
            let err = run_notify_send(&state, &payload, None).await.unwrap_err();
            assert!(!err.to_string().contains("not-a-"), "{err}");
        }
        let log = library
            .notify_deliveries(None, None, None, 10)
            .await
            .unwrap();
        assert_eq!(log.items.len(), 3);
        for delivery in log.items {
            let reason = delivery.reason.expect("a reason");
            assert!(!reason.contains("not-a-"), "{reason}");
        }
    }

    #[test]
    fn an_echoed_unsubscribe_link_is_scrubbed_from_the_reason() {
        let link =
            "https://library.example/unsubscribe/AQAAAABnAAAAAAAAAAAAAAcS3jVVVVVVVVVVVVVVVVVVVV";
        let scrubbed = |outcome| match redact_outcome(outcome) {
            SendOutcome::Failed { reason } | SendOutcome::Retry { reason, .. } => reason,
            SendOutcome::Sent(_) => String::new(),
        };
        let failed = scrubbed(SendOutcome::Failed {
            reason: format!("rejected {link}"),
        });
        assert!(!failed.contains("AQAAAABn"), "{failed}");
        assert!(failed.starts_with("rejected "), "{failed}");
        let retry = scrubbed(SendOutcome::Retry {
            after: None,
            reason: format!("busy: {link}"),
        });
        assert!(!retry.contains("AQAAAABn"), "{retry}");
        let sent = SentMessage::whole(WholeState::Accepted);
        assert_eq!(
            redact_outcome(SendOutcome::Sent(sent.clone())),
            SendOutcome::Sent(sent)
        );
    }

    #[tokio::test]
    async fn a_delivered_send_is_recorded_with_its_link() {
        let (state, fake, _) = daemon(vec![Ok(NotifySent {
            provider_id: Some("msg-1".into()),
            state: bookclerk_plugin_abi::NotifySendState::Delivered,
            place: Some("discord:channel:7".into()),
            ..NotifySent::default()
        })])
        .await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let payload = routed(&library).await;
        let id = payload.notify_delivery.clone().unwrap();
        run_notify_send(&state, &payload, None).await.expect("sent");
        let work = library.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Delivered);
        let log = library
            .notify_deliveries(None, None, None, 10)
            .await
            .unwrap();
        assert_eq!(log.items[0].provider_id.as_deref(), Some("msg-1"));
        assert_eq!(log.items[0].place.as_deref(), Some("discord:channel:7"));
        let link = fake.sent.lock().unwrap()[0].message.link.clone();
        assert_eq!(link.as_deref(), Some("https://library.example/jobs"));
        // A second run of the same job sends nothing more.
        run_notify_send(&state, &payload, None)
            .await
            .expect("no-op");
        assert_eq!(fake.sent.lock().unwrap().len(), 1);
    }

    /// A patron with a destination holding `address`, who was shown a series
    /// page under `attribution`, and the send job of their notification
    /// about it.
    async fn book_message(
        library: &LibraryStore,
        address: &str,
        consent: bookclerk_library::engagement::EngagementConsent,
    ) -> (i64, JobPayload) {
        use bookclerk_library::engagement::weekly_run;
        use bookclerk_library::notifications::PatronOffer;
        use sea_orm::ConnectionTrait as _;

        let patron = library
            .create_user(bookclerk_library::UserRole::Member, Some("Pat"), None)
            .await
            .expect("patron")
            .id;
        library
            .set_engagement_consent(patron, consent)
            .await
            .expect("consent");
        library
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "fake-1".into(),
                kind: DestinationKind::Personal,
                user_id: Some(patron),
                label: "Mine".into(),
                address_json: address.into(),
            })
            .await
            .expect("address");
        library
            .set_patron_offers(
                "follow_new_title",
                &[PatronOffer {
                    plugin_instance_id: "fake-1".into(),
                    default_on: true,
                    min_role: bookclerk_library::UserRole::Member,
                }],
            )
            .await
            .expect("offers");
        if consent.visits {
            let now = chrono::Utc::now();
            library
                .db()
                .execute_unprepared(&format!(
                    "INSERT INTO engagement_exposures (id, user_id, surface, campaign, run, \
                     placement, landing, created_at) VALUES ('x', {patron}, 'email', \
                     'follow_new_title', '{}', 'series-se_1', '/series/se_1', '{}')",
                    weekly_run(now),
                    now.to_rfc3339(),
                ))
                .await
                .expect("exposure");
        }
        let delivery = library
            .route_notification(
                &NewNotification {
                    notification_type: "follow_new_title".into(),
                    audience: NotificationAudience::Patron,
                    severity: NotificationSeverity::Info,
                    title: "New in a series".into(),
                    text: "Out now.".into(),
                    link_path: Some("/series/se_1".into()),
                    fields: Vec::new(),
                    group_key: None,
                    alert_action: NotificationAlertAction::None,
                    alert_key: None,
                    source: String::new(),
                    patron: Some(patron),
                },
                NotifyQueueLimits {
                    max_pending: 1_000,
                    max_attempts: 3,
                },
            )
            .await
            .expect("routed")
            .deliveries
            .remove(0);
        let payload = JobPayload {
            notify_delivery: Some(delivery.id),
            ..JobPayload::default()
        };
        (patron, payload)
    }

    /// A book message says where it is from, and carries the open image,
    /// only to the email address of a patron who allows it, and only while
    /// the library does.
    #[tokio::test]
    async fn only_a_patron_who_agrees_gets_an_attributed_book_email() {
        use bookclerk_library::engagement::{weekly_run, EngagementConsent, EngagementSettings};
        const EMAIL: &str = r#"{"email":"pat@example.com"}"#;
        let all = EngagementConsent {
            visits: true,
            taste: false,
            opens: true,
        };
        let on = EngagementSettings {
            visits: true,
            opens: true,
        };
        let off = EngagementSettings {
            visits: false,
            opens: false,
        };
        for (address, consent, settings, attributed) in [
            (EMAIL, all, on, true),
            (EMAIL, EngagementConsent::default(), on, false),
            (EMAIL, all, off, false),
            (r#"{"chat_id":"7"}"#, all, on, false),
        ] {
            let (state, fake, _) = daemon(vec![Ok(NotifySent::default())]).await;
            state.config.write().await.integrations.public_origin =
                Some("https://library.example".into());
            let library = state.library_snapshot().await;
            library.set_engagement_settings(settings).await.unwrap();
            let (_, payload) = book_message(&library, address, consent).await;
            run_notify_send(&state, &payload, None).await.expect("sent");
            let message = fake.sent.lock().unwrap()[0].message.clone();
            let plain = "https://library.example/series/se_1";
            let link = message.link.expect("link");
            let totals = library.engagement_totals(10).await.unwrap();
            if attributed {
                let run = weekly_run(chrono::Utc::now());
                assert_eq!(
                    link,
                    format!(
                        "{plain}?utm_source=bookclerk&utm_medium=email\
                         &utm_campaign=follow_new_title&utm_id={run}&utm_content=series-se_1"
                    )
                );
                let image = message.open_image_url.expect("image");
                assert!(image.starts_with("https://library.example/m/"), "{image}");
                assert_eq!((totals[0].exposures, totals[0].open_images), (1, 1));
            } else {
                assert_eq!(link, plain, "{address} {consent:?} {settings:?}");
                assert_eq!(message.open_image_url, None);
                assert_eq!(totals, []);
            }
            // What signs nobody in or out is never attributed.
            let unsubscribe = message.unsubscribe_url.expect("unsubscribe link");
            assert!(!unsubscribe.contains("utm_"), "{unsubscribe}");
        }
    }

    /// A message nobody took shows nothing, so nothing is counted.
    #[tokio::test]
    async fn a_refused_book_email_counts_nothing() {
        use bookclerk_library::engagement::{EngagementConsent, EngagementSettings};
        let (state, _, _) = daemon(vec![Err(PluginError::invalid_params("no"))]).await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        library
            .set_engagement_settings(EngagementSettings {
                visits: true,
                opens: true,
            })
            .await
            .unwrap();
        let consent = EngagementConsent {
            visits: true,
            taste: false,
            opens: true,
        };
        let (_, payload) = book_message(&library, r#"{"email":"pat@example.com"}"#, consent).await;
        assert!(run_notify_send(&state, &payload, None).await.is_err());
        assert_eq!(library.engagement_totals(10).await.unwrap(), []);
    }

    #[tokio::test]
    async fn a_delivery_settled_by_a_report_is_not_sent_again() {
        use bookclerk_plugin_abi::notifications::SentResult;
        use bookclerk_plugin_abi::{
            NotifyDeliveryReport, NotifyRecipientResult, NotifyReportKind, NotifySendState,
        };
        let (state, fake, _) = daemon(vec![Ok(NotifySent::default())]).await;
        let library = state.library_snapshot().await;
        let payload = routed(&library).await;
        let id = payload.notify_delivery.clone().unwrap();
        let one = |recipient: &str, state| NotifyRecipientResult {
            recipient: recipient.into(),
            label: recipient.into(),
            state,
            code: None,
        };
        let sent = SentMessage {
            provider_id: Some("m-1".into()),
            message_id: None,
            place: None,
            result: SentResult::Recipients(vec![
                one("a", NotifySendState::Accepted),
                one("b", NotifySendState::Ambiguous),
            ]),
        };
        library.record_notify_sent(&id, &sent, None).await.unwrap();
        let report = NotifyDeliveryReport {
            event_id: "e-1".into(),
            message: "m-1".into(),
            recipient: Some("b".into()),
            kind: NotifyReportKind::Delivered,
            ..NotifyDeliveryReport::default()
        };
        library
            .record_notify_report("fake-1", &report, chrono::Utc::now())
            .await
            .unwrap();
        run_notify_send(&state, &payload, None)
            .await
            .expect("finished");
        assert!(fake.sent.lock().unwrap().is_empty());
        let work = library.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Accepted);
    }

    #[tokio::test]
    async fn a_retry_counts_an_attempt_and_a_refusal_fails_for_good() {
        let mut replies = vec![Err(PluginError::rate_limited(
            "slow down",
            Some(std::time::Duration::from_secs(5)),
        ))];
        for _ in 0..PAUSE_AFTER_FAILURES {
            replies.push(Err(PluginError::invalid_params("bad webhook")));
        }
        let (state, _fake, channel) = daemon(replies).await;
        let library = state.library_snapshot().await;
        let payload = routed(&library).await;
        let id = payload.notify_delivery.clone().unwrap();
        // Without a lease the parked retry falls back to the job's own retry.
        assert!(run_notify_send(&state, &payload, None).await.is_err());
        let work = library.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Pending);
        assert_eq!(work.attempts, 1);

        let err = run_notify_send(&state, &payload, None).await.unwrap_err();
        assert!(err.downcast_ref::<JobFailedForGood>().is_some());
        let work = library.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Failed);
        for _ in 1..PAUSE_AFTER_FAILURES {
            let payload = routed(&library).await;
            let _ = run_notify_send(&state, &payload, None).await;
        }
        let paused = library.notify_destination(&channel).await.unwrap().unwrap();
        assert!(paused.paused_at.is_some());
    }

    #[tokio::test]
    async fn a_paused_destination_or_a_missing_notifier_drops_the_send() {
        let (state, fake, channel) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        let payload = routed(&library).await;
        let id = payload.notify_delivery.clone().unwrap();
        let _retired = state.integrations.write().await.take_instance("fake-1");
        run_notify_send(&state, &payload, None)
            .await
            .expect("dropped");
        let work = library.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Dropped);

        state.integrations.write().await.register(fake.clone());
        let payload = routed(&library).await;
        let id = payload.notify_delivery.clone().unwrap();
        library.delete_notify_destination(&channel).await.unwrap();
        run_notify_send(&state, &payload, None).await.expect("gone");
        assert!(library.notify_send_work(&id).await.unwrap().is_none());
        assert!(fake.sent.lock().unwrap().is_empty());
    }

    /// Runs the stall check with sends ready before `ready_before` counted
    /// as having waited too long.
    async fn sweep_stalls(library: &LibraryStore, ready_before: chrono::DateTime<chrono::Utc>) {
        let now = chrono::Utc::now();
        fail_stalled_sends(library, now, now - ready_before)
            .await
            .expect("stall pass");
    }

    /// The pending send jobs ready before `ready_before`, first page.
    async fn stalled(
        library: &LibraryStore,
        ready_before: chrono::DateTime<chrono::Utc>,
    ) -> Vec<bookclerk_library::notifications::StalledSend> {
        library
            .stalled_notify_sends(ready_before, None, 10)
            .await
            .expect("stalled sends")
            .0
    }

    #[tokio::test]
    async fn a_send_no_notifier_claims_fails_and_counts_toward_a_pause() {
        let (state, fake, channel) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        let payload = routed_under(&library, 1_000).await;
        let delivery = payload.notify_delivery.expect("delivery");
        // Within the wait, nothing is failed.
        sweep_stalls(&library, chrono::Utc::now() - chrono::Duration::hours(1)).await;
        let work = library.notify_send_work(&delivery).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Pending);
        // Once the job has waited past the cutoff with its notifier running
        // on no node, it is cancelled and its delivery fails like any other
        // failed attempt.
        let later = chrono::Utc::now() + chrono::Duration::minutes(1);
        sweep_stalls(&library, later).await;
        let work = library.notify_send_work(&delivery).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Failed);
        assert_eq!(work.attempts, 1);
        let dest = work.destination.expect("destination");
        assert_eq!(dest.id, channel);
        assert_eq!(dest.failure_count, 1);
        assert!(fake.sent.lock().unwrap().is_empty());
        // Its job was cancelled, so nothing is left to claim it.
        assert!(stalled(&library, later).await.is_empty());
    }

    #[tokio::test]
    async fn a_send_waiting_behind_other_work_is_not_a_stall() {
        let (state, _fake, channel) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        // A notifier that runs on a live node: its send can still be
        // claimed, however long it has waited.
        let instance = bookclerk_control_plane::create_plugin_instance(
            &library,
            &bookclerk_control_plane::ConfigActor::Operator {
                id: "operator".into(),
            },
            "path:file:///tmp/notifier#notifier",
            "",
        )
        .await
        .expect("instance");
        let deployment = bookclerk_control_plane::ensure_plugin_deployment(
            &library,
            &bookclerk_control_plane::ConfigActor::Bootstrap,
            &instance.id,
            "node-a",
            bookclerk_control_plane::DesiredState::Present,
        )
        .await
        .expect("deployment");
        bookclerk_control_plane::upsert_observation(
            &library,
            &bookclerk_control_plane::DeploymentObservation {
                deployment_id: deployment.deployment_id,
                node_id: "node-a".into(),
                incarnation: "test".into(),
                status: bookclerk_control_plane::DeploymentStatus::Running,
                detail: String::new(),
                applied_config_revision: None,
                observed_at: chrono::Utc::now().to_rfc3339(),
            },
        )
        .await
        .expect("observation");
        bookclerk_library::test_support::register_test_node(&library, "node-a").await;
        bookclerk_control_plane::record_node_heartbeat(
            &library,
            "node-a",
            &bookclerk_control_plane::NodeHeartbeat {
                incarnation: "test".into(),
                started_at: chrono::Utc::now().to_rfc3339(),
                interval: std::time::Duration::from_secs(15),
                cpu_millicores: 1000,
                memory_bytes: None,
                cpu_used_millicores: None,
                memory_available_bytes: None,
                files_dir_free_bytes: None,
                cache: None,
                public_origin: None,
                budget_share: None,
            },
        )
        .await
        .expect("heartbeat");
        let busy = library
            .create_notify_destination(&NewDestination {
                plugin_instance_id: instance.id.as_str().to_string(),
                kind: DestinationKind::Channel,
                user_id: None,
                label: "Busy".into(),
                address_json: String::new(),
            })
            .await
            .expect("channel")
            .id;
        library
            .set_notify_routes(
                "test",
                &[
                    Route {
                        destination_id: channel.clone(),
                        min_severity: NotificationSeverity::Info,
                    },
                    Route {
                        destination_id: busy.clone(),
                        min_severity: NotificationSeverity::Info,
                    },
                ],
            )
            .await
            .expect("routes");
        routed_under(&library, 1_000).await;
        let later = chrono::Utc::now() + chrono::Duration::minutes(1);
        sweep_stalls(&library, later).await;
        // Only the send whose notifier runs nowhere was failed; the other
        // is still pending, and its destination counts no failure.
        let left = stalled(&library, later).await;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].notifier.as_deref(), Some(instance.id.as_str()));
        let waiting = library
            .notify_send_work(left[0].delivery_id.as_deref().expect("delivery"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(waiting.state, DeliveryState::Pending);
        assert_eq!(waiting.destination.map(|d| d.failure_count), Some(0));
        let ops = library.notify_destination(&channel).await.unwrap().unwrap();
        assert_eq!(ops.failure_count, 1);
    }

    #[tokio::test]
    async fn a_stalled_job_without_a_delivery_is_cancelled_and_a_claimed_one_is_left_alone() {
        let (state, _fake, _) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        let later = chrono::Utc::now() + chrono::Duration::minutes(1);
        // A job whose delivery already finished is still cancelled, so such
        // jobs cannot fill every page ahead of ones that have a delivery.
        let orphan = routed_under(&library, 1_000)
            .await
            .notify_delivery
            .expect("delivery");
        assert!(library
            .record_notify_dropped(&orphan, "gone", None)
            .await
            .unwrap());
        let live = routed_under(&library, 1_000)
            .await
            .notify_delivery
            .expect("delivery");
        let read = stalled(&library, later).await;
        assert_eq!(read.len(), 2);
        assert_eq!(
            read.iter().filter(|s| s.delivery_id.is_none()).count(),
            1,
            "the finished delivery's job is listed without it"
        );
        let snapshot = read
            .iter()
            .find(|s| s.delivery_id.as_deref() == Some(live.as_str()))
            .expect("live job")
            .clone();
        // A worker claims the job after the sweep read it: the stale
        // snapshot changes nothing, and the claim keeps its lease.
        let claimed = library
            .claim_job_by_id(&snapshot.job_id, snapshot.lease_generation, "worker", 60)
            .await
            .unwrap()
            .expect("claimed");
        assert_eq!(
            library
                .fail_stalled_notify_send(&snapshot, STALLED_REASON)
                .await
                .unwrap(),
            StallOutcome::NotStalled
        );
        let job = library.get_job(&snapshot.job_id).await.unwrap().unwrap();
        assert_eq!(job.state, bookclerk_library::JobState::Running);
        assert_eq!(job.lease_owner.as_deref(), Some("worker"));
        let work = library.notify_send_work(&live).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Pending);
        // Handed back to the queue without a new run time, the job is
        // pending again at its old readiness; only its lease generation
        // tells the snapshot is stale, and that alone keeps it untouched.
        assert!(library
            .release_job_claim(&claimed.fence().expect("fence"), false)
            .await
            .unwrap());
        let job = library.get_job(&snapshot.job_id).await.unwrap().unwrap();
        assert_eq!(job.state, bookclerk_library::JobState::Pending);
        assert_eq!(
            stalled(&library, later)
                .await
                .into_iter()
                .find(|s| s.job_id == snapshot.job_id)
                .expect("still listed")
                .run_after,
            snapshot.run_after
        );
        assert_eq!(
            library
                .fail_stalled_notify_send(&snapshot, STALLED_REASON)
                .await
                .unwrap(),
            StallOutcome::NotStalled
        );
        let work = library.notify_send_work(&live).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Pending);
        // The sweep cancels both and fails only the live delivery.
        sweep_stalls(&library, later).await;
        assert!(stalled(&library, later).await.is_empty());
        let work = library.notify_send_work(&live).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Failed);
        let work = library.notify_send_work(&orphan).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Dropped);
    }

    #[tokio::test]
    async fn the_sweep_schedules_unscheduled_deliveries() {
        let (state, _fake, _) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        routed_under(&library, 0).await;
        assert_eq!(
            library
                .unscheduled_notify_deliveries(10)
                .await
                .unwrap()
                .len(),
            1
        );
        sweep_once(&state).await.expect("sweep");
        assert!(library
            .unscheduled_notify_deliveries(10)
            .await
            .unwrap()
            .is_empty());
    }

    /// A daemon with `replies` scripted on a running notifier whose
    /// installed package opts into account mail; answers the state, the
    /// notifier, its instance id and the files directory to keep alive.
    async fn mail_daemon(
        replies: Vec<Result<NotifySent, PluginError>>,
    ) -> (Arc<AppState>, Arc<FakeNotifier>, String, tempfile::TempDir) {
        let (state, library) =
            crate::test_support::phase2_state_unseeded("op-token-account-mail").await;
        let (instance, files) = crate::test_support::install_mail_notifier(&state, &library).await;
        let fake = Arc::new(FakeNotifier {
            replies: Mutex::new(replies),
            sent: Mutex::new(Vec::new()),
            instance: instance.clone(),
        });
        state.integrations.write().await.register(fake.clone());
        (state, fake, instance, files)
    }

    /// A user with `email`, and an account mail of `kind` queued for them
    /// through `instance`; answers the user id and the send job's payload.
    async fn queued_mail(
        library: &LibraryStore,
        instance: &str,
        kind: bookclerk_library::notifications::AccountMailKind,
        email: &str,
    ) -> (i64, JobPayload) {
        let user = library
            .create_user_with_profile(
                bookclerk_library::UserRole::Member,
                Some("Sam"),
                None,
                Some(email),
                None,
            )
            .await
            .expect("user");
        let limits = NotifyQueueLimits {
            max_pending: 1_000,
            max_attempts: 3,
        };
        let id = library
            .queue_account_mail(kind, user.id, email, instance, limits)
            .await
            .expect("queued");
        (
            user.id,
            JobPayload {
                account_mail: Some(id),
                ..JobPayload::default()
            },
        )
    }

    /// The value of `name` in the query of `link`.
    fn query_value(link: &str, name: &str) -> String {
        let query = link.split_once('?').expect("query").1;
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .expect("value")
            .to_string()
    }

    #[tokio::test]
    async fn an_invite_names_the_administrator_who_asked_for_it() {
        use bookclerk_library::notifications::AccountMailKind;
        let (state, fake, instance, _files) = mail_daemon(vec![Ok(NotifySent::default())]).await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let admin = library
            .create_user_with_profile(
                bookclerk_library::UserRole::Administrator,
                Some("  Alex   Rivera "),
                None,
                Some("alex@example.com"),
                None,
            )
            .await
            .expect("admin")
            .id;
        let user = library
            .create_user_with_profile(
                bookclerk_library::UserRole::Member,
                Some("Sam"),
                None,
                Some("sam@example.com"),
                None,
            )
            .await
            .expect("user")
            .id;
        let id = library
            .queue_account_mail_unless_since(
                bookclerk_library::notifications::AccountMailRequest {
                    kind: AccountMailKind::Invite,
                    user_id: user,
                    address: "sam@example.com",
                    requested_by: Some(admin),
                },
                &instance,
                NotifyQueueLimits {
                    max_pending: 1_000,
                    max_attempts: 3,
                },
                None,
            )
            .await
            .expect("queued")
            .expect("recorded");
        let payload = JobPayload {
            account_mail: Some(id),
            ..JobPayload::default()
        };
        run_notify_send(&state, &payload, None).await.expect("sent");
        let sent = fake.sent.lock().unwrap()[0].clone();
        assert_eq!(
            sent.message.title,
            "Alex Rivera has invited you to a Bookclerk library"
        );
        assert_eq!(sent.message.fields.len(), 1);
        assert_eq!(sent.message.fields[0].name, "Invited by");
        assert_eq!(sent.message.fields[0].value, "Alex Rivera");
    }

    #[tokio::test]
    async fn an_invite_mints_its_ticket_at_send_and_only_the_newest_works() {
        use bookclerk_library::notifications::AccountMailKind;
        let (state, fake, instance, _files) = mail_daemon(vec![
            Err(PluginError::rate_limited("slow down", None)),
            Ok(NotifySent::default()),
        ])
        .await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let (user_id, payload) = queued_mail(
            &library,
            &instance,
            AccountMailKind::Invite,
            "sam@example.com",
        )
        .await;
        let id = payload.account_mail.clone().unwrap();
        // Without a lease the parked retry falls back to the job's own
        // retry; the attempt is counted.
        assert!(run_notify_send(&state, &payload, None).await.is_err());
        run_notify_send(&state, &payload, None).await.expect("sent");
        let mail = library.account_mail(&id).await.unwrap().unwrap();
        assert_eq!(mail.state, DeliveryState::Accepted);
        assert_eq!(mail.attempts, 2);
        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        for params in &sent {
            assert!(params.message.sensitive);
            // No one asked for this one, so it names no inviter.
            assert_eq!(params.message.notification_type, "account_invite");
            assert_eq!(
                params.message.title,
                "You're invited to a Bookclerk library"
            );
            assert!(params.message.fields.is_empty());
            assert!(params.message.text.starts_with("Set up your sign-in"));
            assert_eq!(
                params.message.library_origin.as_deref(),
                Some("https://library.example/")
            );
            assert_eq!(
                params.destination.kind,
                bookclerk_plugin_abi::NotifyDestinationKind::Personal
            );
            assert_eq!(
                params.destination.address_json,
                r#"{"email":"sam@example.com"}"#
            );
        }
        let links: Vec<String> = sent
            .iter()
            .map(|p| p.message.link.clone().expect("link"))
            .collect();
        assert!(links[1].starts_with("https://library.example/invite?ticket="));
        let first = query_value(&links[0], "ticket");
        let newest = query_value(&links[1], "ticket");
        assert_ne!(first, newest, "a retry mints a new ticket");
        let hash = |raw: &str| bookclerk_library::hash_token(raw);
        // The retry voided the first ticket.
        assert!(library
            .get_claim_ticket_by_hash(&hash(&first))
            .await
            .unwrap()
            .is_none());
        let ticket = library
            .get_claim_ticket_by_hash(&hash(&newest))
            .await
            .unwrap()
            .expect("ticket");
        assert_eq!(ticket.emailed_to.as_deref(), Some("sam@example.com"));
        // Using it proves the address.
        assert!(library
            .verify_user_email_if(user_id, "sam@example.com")
            .await
            .unwrap());
        assert!(
            library
                .get_user(user_id)
                .await
                .unwrap()
                .unwrap()
                .email_verified
        );
    }

    #[tokio::test]
    async fn a_refusal_that_quotes_an_account_link_keeps_no_token() {
        use bookclerk_library::notifications::AccountMailKind;
        let token = "5f1c9a2e-7b3d-4e6f-8a90-1b2c3d4e5f60";
        let (state, _fake, instance, _files) = mail_daemon(vec![Err(PluginError::invalid_params(
            format!("554 refused https://library.example/invite?ticket={token}"),
        ))])
        .await;
        let library = state.library_snapshot().await;
        let (_, payload) = queued_mail(
            &library,
            &instance,
            AccountMailKind::Test,
            "rio@example.com",
        )
        .await;
        let err = run_notify_send(&state, &payload, None)
            .await
            .expect_err("refused");
        // A failure here must not print what it found: it may be the token.
        assert!(
            !err.to_string().contains(token),
            "the error names the token"
        );
        let log = library.account_mail_log(None, 1).await.unwrap();
        let reason = log.items[0].mail.reason.clone().expect("reason");
        assert!(reason.contains("554 refused"), "the refusal is not named");
        assert!(!reason.contains(token), "the log names the token");
    }

    #[tokio::test]
    async fn a_reset_link_is_minted_at_send_only_for_a_verified_address() {
        use bookclerk_library::notifications::{parse_password_reset_link, AccountMailKind};
        let (state, fake, instance, _files) =
            mail_daemon(vec![Ok(NotifySent::default()), Ok(NotifySent::default())]).await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let (user_id, payload) = queued_mail(
            &library,
            &instance,
            AccountMailKind::PasswordReset,
            "rio@example.com",
        )
        .await;
        // The address is not verified: the mail is dropped, not sent.
        run_notify_send(&state, &payload, None).await.expect("ran");
        assert!(fake.sent.lock().unwrap().is_empty());

        assert!(library
            .verify_user_email_if(user_id, "rio@example.com")
            .await
            .unwrap());
        let id = library
            .queue_account_mail(
                AccountMailKind::PasswordReset,
                user_id,
                "rio@example.com",
                &instance,
                NotifyQueueLimits {
                    max_pending: 1_000,
                    max_attempts: 3,
                },
            )
            .await
            .expect("queued");
        let payload = JobPayload {
            account_mail: Some(id),
            ..JobPayload::default()
        };
        run_notify_send(&state, &payload, None).await.expect("sent");
        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].message.sensitive);
        assert_eq!(sent[0].message.title, "Reset your password");
        let link = sent[0].message.link.clone().expect("link");
        assert!(link.starts_with("https://library.example/reset-password?token="));
        let body = format!(r#"{{"token":"{}"}}"#, query_value(&link, "token"));
        let token = parse_password_reset_link(body.as_bytes()).expect("token");
        assert_eq!(
            library
                .password_reset_user(&token, chrono::Utc::now())
                .await
                .unwrap(),
            Some(user_id)
        );

        // The password-changed notice carries no link.
        let id = library
            .queue_account_mail(
                AccountMailKind::PasswordChanged,
                user_id,
                "rio@example.com",
                &instance,
                NotifyQueueLimits {
                    max_pending: 1_000,
                    max_attempts: 3,
                },
            )
            .await
            .expect("queued");
        let payload = JobPayload {
            account_mail: Some(id),
            ..JobPayload::default()
        };
        run_notify_send(&state, &payload, None).await.expect("sent");
        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].message.title, "Your password was changed");
        assert!(sent[1].message.link.is_none());
    }

    #[tokio::test]
    async fn a_recovery_notice_carries_a_working_cancel_link_and_the_others_none() {
        use bookclerk_library::notifications::{
            parse_password_reset_link, parse_recovery_cancel, AccountMailKind,
        };
        let (state, fake, instance, _files) = mail_daemon(vec![
            Ok(NotifySent::default()),
            Ok(NotifySent::default()),
            Ok(NotifySent::default()),
        ])
        .await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let limits = NotifyQueueLimits {
            max_pending: 1_000,
            max_attempts: 3,
        };
        let (user_id, payload) = queued_mail(
            &library,
            &instance,
            AccountMailKind::RecoveryStarted,
            "rio@example.com",
        )
        .await;
        // No recovery yet: nothing to cancel, so nothing is sent.
        assert!(library
            .verify_user_email_if(user_id, "rio@example.com")
            .await
            .unwrap());
        run_notify_send(&state, &payload, None).await.expect("ran");
        assert!(fake.sent.lock().unwrap().is_empty());

        library
            .insert_webauthn_credential(user_id, "cred-rio", "{}", None)
            .await
            .unwrap();
        let reset = library
            .mint_password_reset(user_id, "rio@example.com", None)
            .await
            .unwrap()
            .expect("minted");
        let reset =
            parse_password_reset_link(format!(r#"{{"token":"{}"}}"#, reset.expose()).as_bytes())
                .unwrap();
        let now = chrono::Utc::now();
        assert!(library
            .start_recovery(
                &reset,
                user_id,
                bookclerk_library::UserRole::Member,
                "hash",
                Some(now + chrono::Duration::days(3)),
                now
            )
            .await
            .unwrap());
        let send = |kind| {
            let library = library.clone();
            let instance = instance.clone();
            async move {
                let id = library
                    .queue_account_mail(kind, user_id, "rio@example.com", &instance, limits)
                    .await
                    .expect("queued");
                JobPayload {
                    account_mail: Some(id),
                    ..JobPayload::default()
                }
            }
        };
        let payload = send(AccountMailKind::RecoveryStarted).await;
        run_notify_send(&state, &payload, None).await.expect("sent");
        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].message.title, "A recovery of your account started");
        assert!(sent[0].message.sensitive);
        assert_eq!(sent[0].message.fields[0].name, "Completes");
        let link = sent[0].message.link.clone().expect("link");
        assert!(link.starts_with("https://library.example/cancel-recovery?token="));
        let token = parse_recovery_cancel(
            format!(r#"{{"token":"{}"}}"#, query_value(&link, "token")).as_bytes(),
        )
        .expect("token");
        assert_eq!(
            library.cancel_recovery_by_link(&token).await.unwrap(),
            Some(user_id)
        );

        for (kind, title) in [
            (
                AccountMailKind::RecoveryCompleted,
                "Your account was recovered",
            ),
            (
                AccountMailKind::RecoveryAlert,
                "An administrator account is being recovered",
            ),
        ] {
            let payload = send(kind).await;
            run_notify_send(&state, &payload, None).await.expect("sent");
            let sent = fake.sent.lock().unwrap().clone();
            let last = sent.last().expect("sent");
            assert_eq!(last.message.title, title);
            if kind == AccountMailKind::RecoveryCompleted {
                assert!(last.message.link.is_none());
            } else {
                // The alert points Owners at the settings, with no token.
                assert_eq!(
                    last.message.link.as_deref(),
                    Some("https://library.example/settings")
                );
            }
        }
    }

    #[tokio::test]
    async fn a_verification_link_works_once_for_the_address_it_was_sent_to() {
        use bookclerk_library::notifications::{parse_verify_email_request, AccountMailKind};
        let (state, fake, instance, _files) =
            mail_daemon(vec![Ok(NotifySent::default()), Ok(NotifySent::default())]).await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example/".into());
        let library = state.library_snapshot().await;
        let (user_id, payload) = queued_mail(
            &library,
            &instance,
            AccountMailKind::VerifyEmail,
            "kim@example.com",
        )
        .await;
        run_notify_send(&state, &payload, None).await.expect("sent");
        let link = fake.sent.lock().unwrap()[0].message.link.clone().unwrap();
        assert!(link.starts_with("https://library.example/verify-email?token="));
        let body = format!(r#"{{"token":"{}"}}"#, query_value(&link, "token"));
        let token = parse_verify_email_request(body.as_bytes()).expect("token");
        let now = chrono::Utc::now();
        assert_eq!(
            library.use_email_verification(&token, now).await.unwrap(),
            Some(user_id)
        );
        assert!(
            library
                .get_user(user_id)
                .await
                .unwrap()
                .unwrap()
                .email_verified
        );
        assert_eq!(
            library.use_email_verification(&token, now).await.unwrap(),
            None
        );

        // A link for an address the patron has since changed verifies
        // nothing, and changing it clears the mark.
        let id = library
            .queue_account_mail(
                AccountMailKind::VerifyEmail,
                user_id,
                "kim@example.com",
                &instance,
                NotifyQueueLimits {
                    max_pending: 1_000,
                    max_attempts: 3,
                },
            )
            .await
            .unwrap();
        library
            .set_user_email(user_id, Some("kim@example.org"))
            .await
            .unwrap();
        assert!(
            !library
                .get_user(user_id)
                .await
                .unwrap()
                .unwrap()
                .email_verified
        );
        let payload = JobPayload {
            account_mail: Some(id.clone()),
            ..JobPayload::default()
        };
        run_notify_send(&state, &payload, None)
            .await
            .expect("dropped");
        let mail = library.account_mail(&id).await.unwrap().unwrap();
        assert_eq!(mail.state, DeliveryState::Dropped);
        assert_eq!(fake.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn mail_through_a_notifier_that_no_longer_opts_in_is_dropped() {
        use bookclerk_library::notifications::AccountMailKind;
        // `fake-1` runs, but no installed package opts it into account mail.
        let (state, fake, _) = daemon(vec![Ok(NotifySent::default())]).await;
        state.config.write().await.integrations.public_origin =
            Some("https://library.example".into());
        let library = state.library_snapshot().await;
        let (_, payload) =
            queued_mail(&library, "fake-1", AccountMailKind::Invite, "d@example.com").await;
        run_notify_send(&state, &payload, None)
            .await
            .expect("dropped");
        let mail = library
            .account_mail(payload.account_mail.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(mail.state, DeliveryState::Dropped);
        assert!(fake.sent.lock().unwrap().is_empty(), "no invite was sent");
    }

    #[tokio::test]
    async fn a_test_needs_no_public_origin_but_an_invite_does() {
        use bookclerk_library::notifications::AccountMailKind;
        let (state, fake, instance, _files) = mail_daemon(vec![Ok(NotifySent::default())]).await;
        let library = state.library_snapshot().await;
        library
            .set_account_mail_instance(Some(&instance))
            .await
            .unwrap();
        let (_, invite) = queued_mail(
            &library,
            &instance,
            AccountMailKind::Invite,
            "a@example.com",
        )
        .await;
        run_notify_send(&state, &invite, None)
            .await
            .expect("dropped");
        let mail = library
            .account_mail(invite.account_mail.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(mail.state, DeliveryState::Dropped);
        assert!(fake.sent.lock().unwrap().is_empty());

        let (_, test) =
            queued_mail(&library, &instance, AccountMailKind::Test, "b@example.com").await;
        run_notify_send(&state, &test, None).await.expect("sent");
        let sent = fake.sent.lock().unwrap()[0].clone();
        assert!(sent.message.link.is_none());
        assert!(sent.message.sensitive);
        let settings = library.account_mail_settings().await.unwrap().unwrap();
        assert!(
            settings.tested_at.is_some(),
            "a delivered test marks the notifier tested"
        );
    }

    #[tokio::test]
    async fn an_account_mail_no_notifier_claims_fails_after_the_stall_wait() {
        use bookclerk_library::notifications::AccountMailKind;
        let (state, _fake, _) = daemon(Vec::new()).await;
        let library = state.library_snapshot().await;
        let (_, payload) =
            queued_mail(&library, "fake-1", AccountMailKind::Test, "c@example.com").await;
        let id = payload.account_mail.unwrap();
        let later = chrono::Utc::now() + chrono::Duration::minutes(1);
        let found = stalled(&library, later).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].account_mail_id.as_deref(), Some(id.as_str()));
        assert_eq!(found[0].notifier.as_deref(), Some("fake-1"));
        sweep_stalls(&library, later).await;
        let mail = library.account_mail(&id).await.unwrap().unwrap();
        assert_eq!(mail.state, DeliveryState::Failed);
        assert!(stalled(&library, later).await.is_empty());
    }

    #[test]
    fn the_backoff_doubles_and_stops_at_an_hour() {
        assert_eq!(retry_backoff(0), RETRY_BASE);
        assert_eq!(retry_backoff(1), RETRY_BASE);
        assert_eq!(retry_backoff(2), RETRY_BASE * 2);
        assert_eq!(retry_backoff(3), RETRY_BASE * 4);
        assert_eq!(retry_backoff(9), RETRY_MAX);
        assert_eq!(retry_backoff(i64::MAX), RETRY_MAX);
    }
}
