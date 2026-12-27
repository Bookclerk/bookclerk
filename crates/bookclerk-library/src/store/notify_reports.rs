//! What became of sent notifications: recording a send that reached (or may
//! have reached) somebody, and the reports a notifier's service makes later.
//!
//! A delivery's `state` is what the submission came to; its `report` is
//! what the service said afterwards. The two never overwrite each other,
//! except that a report about a message whose send ended with no answer
//! proves the service had it, so it turns `ambiguous` into `accepted`.
//!
//! Reports are scoped to the notifier instance that makes them: a message
//! is looked up only among the ones that instance sent. Each event id is
//! applied once, in the same batch as its effect, and a report only ever
//! raises what is known (`outranked_by`), so repeats and reports out of
//! order change nothing whichever node handles them.

use std::collections::BTreeMap;

use bookclerk_plugin_abi::notifications::{sanitize_reason, SentMessage, SentResult, WholeState};
use bookclerk_plugin_abi::{
    DbValue, NotificationAudience, NotifyDeliveryReport, NotifyRecipientResult, NotifyReportKind,
    NotifySendState, TypedDbStatement,
};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::notifications::fenced;
use super::LibraryStore;
use crate::entities::{
    account_mail, notifications, notify_deliveries, notify_delivery_recipients,
    notify_provider_ids, notify_report_events,
};
use crate::error::{LibraryError, Result};
use crate::models::JobFence;
use crate::notifications::{
    resends_ambiguous, DeliveryRecipient, DeliveryReport, DeliveryState, FailedAttempt,
    Remaining, ReportEffect, SentEffect, MAX_AMBIGUOUS_ANSWERS,
};
use crate::store_support::batch;
use crate::token_hash::hash_token;

/// The delivery-log reason of a send that ended with no answer.
pub(super) const NO_ANSWER: &str =
    "the message was handed over but no answer came back, so it may or may not have been sent";

/// Most deliveries one report's message id is looked for among. An id names
/// one message; more matches are only read to tell that it does not.
const MAX_CANDIDATES: u64 = 8;

/// A stored report from its columns; `None` when there is none.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when the stored kind is unknown.
pub(super) fn report(
    kind: Option<String>,
    code: Option<String>,
    at: Option<String>,
) -> Result<Option<DeliveryReport>> {
    kind.map(|kind| {
        Ok(DeliveryReport {
            kind: NotifyReportKind::from_wire_name(&kind).ok_or_else(|| {
                LibraryError::Invalid(format!("stored delivery report `{kind}` is unknown"))
            })?,
            code,
            at: at.unwrap_or_default(),
        })
    })
    .transpose()
}

/// Parses a stored recipient state.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when it is unknown.
fn recipient_state(state: &str) -> Result<NotifySendState> {
    NotifySendState::from_wire_name(state)
        .ok_or_else(|| LibraryError::Invalid(format!("stored recipient state `{state}` is unknown")))
}

/// A recipient from its row.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when a stored state or report is unknown.
pub(super) fn recipient(row: notify_delivery_recipients::Model) -> Result<DeliveryRecipient> {
    Ok(DeliveryRecipient {
        state: recipient_state(&row.state)?,
        report: report(row.report, row.report_code, row.reported_at)?,
        recipient: row.recipient,
        label: row.label,
        code: row.code,
    })
}

/// Whether a recipient is tried again: the service put it off, or gave no
/// answer and the message is one sent again after that
/// ([`resends_ambiguous`]).
fn is_outstanding(state: NotifySendState, answers: i64, audience: NotificationAudience) -> bool {
    match state {
        NotifySendState::Deferred => true,
        NotifySendState::Ambiguous => resends_ambiguous(audience, answers),
        NotifySendState::Accepted | NotifySendState::Delivered | NotifySendState::Rejected => false,
    }
}

/// Who the next attempt is for, from the recipients known so far.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when a stored state is unknown.
pub(super) fn remaining(
    rows: &[notify_delivery_recipients::Model],
    audience: NotificationAudience,
) -> Result<Remaining> {
    if rows.is_empty() {
        return Ok(Remaining::Everyone);
    }
    let keys = outstanding(rows, audience)?;
    Ok(if keys.is_empty() {
        Remaining::Nobody
    } else {
        Remaining::Only(keys)
    })
}

/// The write that remembers `provider_id` as an id of the message `owner`
/// sent through `instance`, so a report about any attempt finds it.
///
/// # Arguments
///
/// * `owner` - The `notify_deliveries` or `account_mail` id.
/// * `fence` - The send job's claim.
pub(super) fn provider_id_write(
    instance: &str,
    provider_id: &str,
    owner: &str,
    now: &str,
    fence: Option<&JobFence>,
) -> TypedDbStatement {
    fenced(
        "INSERT OR IGNORE INTO notify_provider_ids \
         (plugin_instance_id, provider_id, owner_id, created_at) \
         SELECT ?, ?, ?, ? WHERE 1 = 1",
        vec![
            batch::text(instance),
            batch::text(provider_id),
            batch::text(owner),
            batch::text(now),
        ],
        fence,
    )
}

/// The write that keeps `stored`, the message id an earlier attempt had,
/// as an id of the message once `sent` replaces it: a notifier may name each
/// attempt anew, and a report about the earlier one may still come.
///
/// # Arguments
///
/// * `owner` - The `notify_deliveries` or `account_mail` id.
/// * `fence` - The send job's claim.
///
/// # Returns
///
/// `None` when the id stays, or there was none.
pub(super) fn replaced_message_id_write(
    instance: &str,
    stored: Option<&str>,
    sent: Option<&str>,
    owner: &str,
    now: &str,
    fence: Option<&JobFence>,
) -> Option<TypedDbStatement> {
    let (stored, sent) = (stored?, sent?);
    (stored != sent).then(|| provider_id_write(instance, stored, owner, now, fence))
}

/// Keys of the recipients the next attempt is for.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when a stored state is unknown.
fn outstanding(
    rows: &[notify_delivery_recipients::Model],
    audience: NotificationAudience,
) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for row in rows {
        if is_outstanding(recipient_state(&row.state)?, row.ambiguous_attempts, audience) {
            keys.push(row.recipient.clone());
        }
    }
    Ok(keys)
}

/// The reports that say less than `kind`, so it may replace them. A spam
/// complaint outranks a permanent bounce, a bounce outranks a delivery (a
/// server may take a message and return it later), and a delivery outranks a
/// delay.
fn outranked_by(kind: NotifyReportKind) -> &'static [NotifyReportKind] {
    match kind {
        NotifyReportKind::Delayed => &[],
        NotifyReportKind::Delivered => &[NotifyReportKind::Delayed],
        NotifyReportKind::Bounced => &[NotifyReportKind::Delayed, NotifyReportKind::Delivered],
        NotifyReportKind::Complaint => &[
            NotifyReportKind::Delayed,
            NotifyReportKind::Delivered,
            NotifyReportKind::Bounced,
        ],
    }
}

/// SQL condition: the row's stored report may be replaced by `kind`.
fn may_become(kind: NotifyReportKind) -> String {
    let weaker: Vec<String> = outranked_by(kind)
        .iter()
        .map(|kind| format!("'{}'", kind.wire_name()))
        .collect();
    if weaker.is_empty() {
        "report IS NULL".into()
    } else {
        format!("(report IS NULL OR report IN ({}))", weaker.join(", "))
    }
}

/// `text` with the machine code of the answer, when there is one.
fn coded(text: &str, code: Option<&str>) -> String {
    match code {
        Some(code) => format!("{text} ({code})"),
        None => text.to_string(),
    }
}

/// Why a personal destination a report was about is paused; `None` for a
/// report that pauses nothing.
fn pause_reason(kind: NotifyReportKind, code: Option<&str>) -> Option<String> {
    match kind {
        NotifyReportKind::Bounced => Some(coded(
            "the service returned a message to this address for good",
            code,
        )),
        NotifyReportKind::Complaint => {
            Some("a message to this address was reported as spam".into())
        }
        NotifyReportKind::Delivered | NotifyReportKind::Delayed => None,
    }
}

/// One recipient as the delivery's later attempts and its end see it.
struct Merged {
    /// How far the copy got, over every attempt.
    state: NotifySendState,
    /// Sends that ended with no answer.
    answers: i64,
    /// Machine code of the last answer.
    code: Option<String>,
}

/// How the recipients of a delivery stand together.
struct Tally {
    /// Recipients known.
    total: usize,
    /// Recipients the next attempt is for.
    outstanding: usize,
    /// Copies accepted or delivered.
    reached: usize,
    /// Copies the recipient's own service has.
    delivered: usize,
    /// Copies with no answer.
    ambiguous: usize,
    /// Copies refused for good.
    rejected: usize,
    /// Code of one refusal.
    refusal: Option<String>,
    /// Code of one recipient to try again.
    delay: Option<String>,
}

impl Tally {
    /// Counts `merged`.
    fn of(merged: &BTreeMap<String, Merged>, audience: NotificationAudience) -> Self {
        let mut tally = Self {
            total: merged.len(),
            outstanding: 0,
            reached: 0,
            delivered: 0,
            ambiguous: 0,
            rejected: 0,
            refusal: None,
            delay: None,
        };
        for one in merged.values() {
            if is_outstanding(one.state, one.answers, audience) {
                tally.outstanding += 1;
                tally.delay = tally.delay.or_else(|| one.code.clone());
            }
            match one.state {
                NotifySendState::Accepted => tally.reached += 1,
                NotifySendState::Delivered => {
                    tally.reached += 1;
                    tally.delivered += 1;
                }
                NotifySendState::Ambiguous => tally.ambiguous += 1,
                NotifySendState::Rejected => {
                    tally.rejected += 1;
                    tally.refusal = tally.refusal.or_else(|| one.code.clone());
                }
                NotifySendState::Deferred => {}
            }
        }
        tally
    }

    /// How the delivery ends once nobody is left to try, and the reason the
    /// log keeps; the state is [`DeliveryState::Failed`] when everyone was
    /// refused.
    fn end(&self) -> (DeliveryState, Option<String>) {
        let refused = (self.rejected > 0).then(|| {
            coded(
                &format!(
                    "{} of {} recipients refused the message",
                    self.rejected, self.total
                ),
                self.refusal.as_deref(),
            )
        });
        if self.reached > 0 {
            let whole = self.delivered + self.rejected == self.total;
            let state = if whole {
                DeliveryState::Delivered
            } else {
                DeliveryState::Accepted
            };
            (state, refused)
        } else if self.ambiguous > 0 {
            (DeliveryState::Ambiguous, Some(NO_ANSWER.into()))
        } else {
            (DeliveryState::Failed, refused)
        }
    }
}

/// `new` as the state of a recipient that stood at `old`: a copy the service
/// has stays had, whatever a later attempt says.
fn merged_state(old: Option<NotifySendState>, new: NotifySendState) -> NotifySendState {
    match (old, new) {
        (Some(NotifySendState::Delivered), _) => NotifySendState::Delivered,
        (
            Some(NotifySendState::Accepted),
            NotifySendState::Accepted
            | NotifySendState::Ambiguous
            | NotifySendState::Deferred
            | NotifySendState::Rejected,
        ) => NotifySendState::Accepted,
        // It may have been sent; being refused or put off now does not say
        // that it was not.
        (
            Some(NotifySendState::Ambiguous),
            NotifySendState::Rejected | NotifySendState::Ambiguous | NotifySendState::Deferred,
        ) => NotifySendState::Ambiguous,
        (_, new) => new,
    }
}

/// The write of one recipient's new standing, applied only while its
/// delivery is pending.
///
/// A report can settle a recipient between the read `merged` came from and
/// this write, so the row's own state decides: one the service has by now
/// stays had.
fn recipient_write(
    delivery_id: &str,
    result: &NotifyRecipientResult,
    merged: &Merged,
    known: bool,
    now: &str,
    fence: Option<&JobFence>,
) -> TypedDbStatement {
    let pending = "EXISTS (SELECT 1 FROM notify_deliveries WHERE id = ? AND state = 'pending')";
    if known {
        fenced(
            &format!(
                "UPDATE notify_delivery_recipients SET label = ?, \
                 state = CASE WHEN state = 'accepted' THEN ? ELSE ? END, \
                 ambiguous_attempts = ?, code = ?, updated_at = ? \
                 WHERE delivery_id = ? AND recipient = ? AND {pending}"
            ),
            vec![
                batch::text(&result.label),
                batch::text(
                    merged_state(Some(NotifySendState::Accepted), result.state).wire_name(),
                ),
                batch::text(merged.state.wire_name()),
                batch::int(merged.answers),
                batch::text_opt(merged.code.as_deref()),
                batch::text(now),
                batch::text(delivery_id),
                batch::text(&result.recipient),
                batch::text(delivery_id),
            ],
            fence,
        )
    } else {
        fenced(
            &format!(
                "INSERT INTO notify_delivery_recipients (delivery_id, recipient, label, state, \
                 ambiguous_attempts, code, updated_at) SELECT ?, ?, ?, ?, ?, ?, ? \
                 WHERE {pending}"
            ),
            vec![
                batch::text(delivery_id),
                batch::text(&result.recipient),
                batch::text(&result.label),
                batch::text(merged.state.wire_name()),
                batch::int(merged.answers),
                batch::text_opt(merged.code.as_deref()),
                batch::text(now),
                batch::text(delivery_id),
            ],
            fence,
        )
    }
}

/// The message a report is about.
enum Subject {
    /// A notification's delivery, or one recipient of it.
    Delivery {
        /// The delivery.
        row: Box<notify_deliveries::Model>,
        /// The recipient's key, when the delivery tells recipients apart
        /// and the report names one.
        recipient: Option<String>,
    },
    /// An account-mail message.
    AccountMail {
        /// Its id.
        id: String,
    },
}

impl LibraryStore {
    /// The recipient rows of `deliveries`, by delivery and key.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub(super) async fn delivery_recipients(
        &self,
        deliveries: &[String],
    ) -> Result<Vec<notify_delivery_recipients::Model>> {
        if deliveries.is_empty() {
            return Ok(Vec::new());
        }
        super::library_model::find_chunked_paged::<notify_delivery_recipients::Entity, _>(
            self,
            deliveries,
            &[
                notify_delivery_recipients::Column::DeliveryId,
                notify_delivery_recipients::Column::Recipient,
            ],
            |chunk| {
                notify_delivery_recipients::Entity::find()
                    .filter(notify_delivery_recipients::Column::DeliveryId.is_in(chunk.to_vec()))
            },
        )
        .await
    }

    /// Records a send the notifier handed over, whole or recipient by
    /// recipient.
    ///
    /// While some recipients are still to be tried (put off, or with no
    /// answer when [`resends_ambiguous`] says so) the delivery stays pending
    /// and the next attempt is for those alone. Otherwise it ends: accepted
    /// when anyone was reached (the destination's failure count resets),
    /// delivered when every copy not refused is with its recipient's own
    /// service, ambiguous when nobody was reached and somebody may have
    /// been, and failed, counting a failure, when everyone was refused.
    ///
    /// # Arguments
    ///
    /// * `delivery_id` - The delivery.
    /// * `sent` - The notifier's checked answer.
    /// * `fence` - The send job's claim; nothing is written (and the answer
    ///   is `None`) once that claim lost the job.
    ///
    /// # Returns
    ///
    /// What it came to; `None` when the delivery was no longer pending.
    ///
    /// # Errors
    ///
    /// An error when a read or a batch fails.
    pub async fn record_notify_sent(
        &self,
        delivery_id: &str,
        sent: &SentMessage,
        fence: Option<&JobFence>,
    ) -> Result<Option<SentEffect>> {
        self.settle_delivery(delivery_id, Some(sent), fence).await
    }

    /// Ends a delivery with nobody left to try ([`Remaining::Nobody`]),
    /// without another attempt, as [`Self::record_notify_sent`] would have.
    ///
    /// # Arguments
    ///
    /// * `fence` - The send job's claim, as for a send.
    ///
    /// # Returns
    ///
    /// What it came to; `None` when the delivery was no longer pending.
    ///
    /// # Errors
    ///
    /// An error when a read or a batch fails.
    pub async fn finish_notify_delivery(
        &self,
        delivery_id: &str,
        fence: Option<&JobFence>,
    ) -> Result<Option<SentEffect>> {
        self.settle_delivery(delivery_id, None, fence).await
    }

    /// Writes how a pending delivery stands after `sent`, or, without one,
    /// from its recipients as they are.
    ///
    /// # Errors
    ///
    /// An error when a read or a batch fails.
    async fn settle_delivery(
        &self,
        delivery_id: &str,
        sent: Option<&SentMessage>,
        fence: Option<&JobFence>,
    ) -> Result<Option<SentEffect>> {
        let Some(row) = notify_deliveries::Entity::find_by_id(delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .filter(|row| row.state == DeliveryState::Pending.as_str())
        else {
            return Ok(None);
        };
        let Some(note) = notifications::Entity::find_by_id(&row.notification_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let audience = NotificationAudience::from_wire_name(&note.audience).ok_or_else(|| {
            LibraryError::Invalid(format!("stored audience `{}` is unknown", note.audience))
        })?;
        // Besides reports, only the job that holds the delivery writes its
        // recipients' standing. The writes below allow for a report that
        // lands after this read.
        let known = self
            .delivery_recipients(std::slice::from_ref(&row.id))
            .await?;
        let results: Vec<NotifyRecipientResult> = match sent.map(|sent| &sent.result) {
            None => Vec::new(),
            Some(SentResult::Recipients(results)) => results.clone(),
            // An answer about the whole message is about everyone it was for.
            Some(SentResult::Whole(whole)) => {
                let keys = outstanding(&known, audience)?;
                known
                    .iter()
                    .filter(|r| keys.contains(&r.recipient))
                    .map(|r| NotifyRecipientResult {
                        recipient: r.recipient.clone(),
                        label: r.label.clone(),
                        state: whole_state(*whole),
                        code: None,
                    })
                    .collect()
            }
        };
        let now = super::now_str();
        let mut merged: BTreeMap<String, Merged> = BTreeMap::new();
        for row in &known {
            merged.insert(
                row.recipient.clone(),
                Merged {
                    state: recipient_state(&row.state)?,
                    answers: row.ambiguous_attempts,
                    code: row.code.clone(),
                },
            );
        }
        let mut statements = Vec::new();
        for result in &results {
            let old = merged.get(&result.recipient);
            let answers = old.map_or(0, |o| o.answers);
            let standing = Merged {
                state: merged_state(old.map(|o| o.state), result.state),
                answers: match result.state {
                    NotifySendState::Ambiguous => answers + 1,
                    // Refused for good: whatever the unanswered send came
                    // to, another one gets nowhere.
                    NotifySendState::Rejected => MAX_AMBIGUOUS_ANSWERS,
                    NotifySendState::Accepted
                    | NotifySendState::Delivered
                    | NotifySendState::Deferred => answers,
                },
                code: result.code.clone(),
            };
            statements.push(recipient_write(
                delivery_id,
                result,
                &standing,
                old.is_some(),
                &now,
                fence,
            ));
            merged.insert(result.recipient.clone(), standing);
        }
        let mut whole_ambiguous = false;
        // `None` keeps the delivery pending for another attempt.
        let (ends, reason) = if merged.is_empty() {
            match sent.map(|sent| &sent.result) {
                None => return Ok(None),
                Some(SentResult::Whole(WholeState::Accepted)) => {
                    (Some(DeliveryState::Accepted), None)
                }
                Some(SentResult::Whole(WholeState::Delivered)) => {
                    (Some(DeliveryState::Delivered), None)
                }
                Some(SentResult::Whole(WholeState::Ambiguous) | SentResult::Recipients(_)) => {
                    whole_ambiguous = true;
                    let again = resends_ambiguous(audience, row.ambiguous_attempts + 1);
                    (
                        (!again).then_some(DeliveryState::Ambiguous),
                        Some(NO_ANSWER.to_string()),
                    )
                }
            }
        } else {
            let tally = Tally::of(&merged, audience);
            if tally.outstanding > 0 {
                let text = format!(
                    "{} of {} recipients are tried again",
                    tally.outstanding, tally.total
                );
                (None, Some(coded(&text, tally.delay.as_deref())))
            } else {
                let (state, reason) = tally.end();
                (Some(state), reason)
            }
        };
        let reason = reason.map(|reason| sanitize_reason(&reason));
        if ends == Some(DeliveryState::Failed) {
            // The failure's own batch counts it; the recipients' standing is
            // written first, so a failure between the two only means the
            // attempt is made again.
            self.execute_host_batch(batch::request(
                &format!("notify-refused-{delivery_id}-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
            return Ok(self
                .record_notify_failed(
                    delivery_id,
                    reason.as_deref().unwrap_or("the message was refused"),
                    FailedAttempt::New,
                    fence,
                )
                .await?
                .map(SentEffect::Failed));
        }
        // One recipient reached is a destination that works, whoever else is
        // still tried again.
        let reached_someone = results.iter().any(|result| {
            matches!(
                result.state,
                NotifySendState::Accepted | NotifySendState::Delivered
            )
        });
        if reached_someone
            || matches!(
                ends,
                Some(DeliveryState::Accepted | DeliveryState::Delivered)
            )
        {
            statements.push(fenced(
                "UPDATE notify_destinations SET failure_count = 0, updated_at = ? \
                 WHERE id IN (SELECT destination_id FROM notify_deliveries \
                 WHERE id = ? AND state = 'pending')",
                vec![batch::text(&now), batch::text(delivery_id)],
                fence,
            ));
        }
        let provider_id = sent.and_then(|sent| sent.provider_id.as_deref());
        let message_id = sent.and_then(|sent| sent.message_id.as_deref());
        if let Some(id) = provider_id {
            statements.push(provider_id_write(
                &row.plugin_instance_id,
                id,
                delivery_id,
                &now,
                fence,
            ));
        }
        statements.extend(replaced_message_id_write(
            &row.plugin_instance_id,
            row.message_id.as_deref(),
            message_id,
            delivery_id,
            &now,
            fence,
        ));
        let settle = statements.len();
        // Nobody known to be reached may be out of date by now, like the
        // recipients' own standing ([`recipient_write`]).
        let reached = "? = 'ambiguous' AND EXISTS (SELECT 1 FROM notify_delivery_recipients \
                       WHERE delivery_id = ? AND state = 'accepted')";
        let ended = ends.unwrap_or(DeliveryState::Pending).as_str();
        statements.push(fenced(
            &format!(
                "UPDATE notify_deliveries SET \
                 state = CASE WHEN {reached} THEN 'accepted' ELSE ? END, \
                 attempts = attempts + ?, ambiguous_attempts = ambiguous_attempts + ?, \
                 provider_id = ?, message_id = ?, \
                 reason = CASE WHEN {reached} THEN NULL ELSE ? END, \
                 updated_at = ? WHERE id = ? AND state = 'pending'"
            ),
            vec![
                batch::text(ended),
                batch::text(delivery_id),
                batch::text(ended),
                batch::int(i64::from(sent.is_some())),
                batch::int(i64::from(whole_ambiguous)),
                batch::text_opt(provider_id.or(row.provider_id.as_deref())),
                batch::text_opt(message_id.or(row.message_id.as_deref())),
                batch::text(ended),
                batch::text(delivery_id),
                batch::text_opt(reason.as_deref()),
                batch::text(&now),
                batch::text(delivery_id),
            ],
            fence,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-sent-{delivery_id}-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, settle) != 1 {
            return Ok(None);
        }
        Ok(Some(match ends {
            Some(state) => SentEffect::Ended(state),
            None => SentEffect::Retry {
                attempts: row.attempts + 1,
            },
        }))
    }

    /// Applies one report a notifier made about a message it had sent.
    ///
    /// The message is looked for only among the ones `instance_id` sent, by
    /// the service's ids first (each attempt may have its own) and the
    /// notifier's own second. A bounce or a
    /// complaint pauses the patron's own address it was about, unless they
    /// resumed it after the message was sent; a library channel stays on,
    /// since one address of its list is not the channel. Account mail is
    /// never held back by a report: it is how a person gets back in, so the
    /// report is only shown where the address can be corrected.
    ///
    /// # Arguments
    ///
    /// * `instance_id` - The notifier instance reporting.
    /// * `report` - The report, already checked
    ///   ([`bookclerk_plugin_abi::notifications::check_report_params`]).
    /// * `now` - The time; a report from later is recorded as now.
    ///
    /// # Returns
    ///
    /// What it did.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn record_notify_report(
        &self,
        instance_id: &str,
        report: &NotifyDeliveryReport,
        now: DateTime<Utc>,
    ) -> Result<ReportEffect> {
        let event_hash = hash_token(&report.event_id);
        let seen = notify_report_events::Entity::find()
            .filter(notify_report_events::Column::PluginInstanceId.eq(instance_id))
            .filter(notify_report_events::Column::EventHash.eq(&event_hash))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_some();
        if seen {
            return Ok(ReportEffect::Ignored);
        }
        let Some(subject) = self.report_subject(instance_id, report).await? else {
            return Ok(ReportEffect::Unmatched);
        };
        let code = report.code.as_deref().filter(|code| !code.is_empty());
        let at = i64::try_from(report.occurred_at_ms)
            .ok()
            .filter(|ms| *ms > 0)
            .and_then(DateTime::<Utc>::from_timestamp_millis)
            .filter(|at| *at < now)
            .unwrap_or(now)
            .to_rfc3339();
        let written = now.to_rfc3339();
        let batch_id = uuid::Uuid::new_v4().to_string();
        // The rest of the batch applies only when this write recorded the
        // event, so two nodes handling one event apply it once.
        let first = "EXISTS (SELECT 1 FROM notify_report_events WHERE plugin_instance_id = ? \
                     AND event_hash = ? AND batch_id = ?)";
        let first_binds = || -> [DbValue; 3] {
            [
                batch::text(instance_id),
                batch::text(&event_hash),
                batch::text(&batch_id),
            ]
        };
        let may = may_become(report.kind);
        let said = |scope: &str, table: &str, keys: Vec<DbValue>| {
            let mut parameters = vec![
                batch::text(report.kind.wire_name()),
                batch::text_opt(code),
                batch::text(&at),
                batch::text(&written),
            ];
            parameters.extend(keys);
            parameters.extend(first_binds());
            batch::exec(
                &format!(
                    "UPDATE {table} SET report = ?, report_code = ?, reported_at = ?, \
                     updated_at = ? WHERE {scope} AND {may} AND {first}"
                ),
                parameters,
            )
        };
        let mut statements = vec![batch::exec(
            "INSERT OR IGNORE INTO notify_report_events \
             (plugin_instance_id, event_hash, batch_id, created_at) VALUES (?, ?, ?, ?)",
            vec![
                batch::text(instance_id),
                batch::text(&event_hash),
                batch::text(&batch_id),
                batch::text(&written),
            ],
        )];
        // Runs `sql`, which ends in its own condition, when the event is new.
        let gated = |sql: &str, mut parameters: Vec<DbValue>| {
            parameters.extend(first_binds());
            batch::exec(&format!("{sql} AND {first}"), parameters)
        };
        match &subject {
            Subject::Delivery { row, recipient } => {
                match recipient {
                    Some(key) => {
                        statements.push(said(
                            "delivery_id = ? AND recipient = ?",
                            "notify_delivery_recipients",
                            vec![batch::text(&row.id), batch::text(key)],
                        ));
                        statements.push(gated(
                            "UPDATE notify_delivery_recipients SET state = 'accepted' \
                             WHERE delivery_id = ? AND recipient = ? AND state = 'ambiguous'",
                            vec![batch::text(&row.id), batch::text(key)],
                        ));
                        statements.push(gated(
                            "UPDATE notify_deliveries SET state = 'accepted', reason = NULL, \
                             updated_at = ? WHERE id = ? AND state = 'ambiguous'",
                            vec![batch::text(&written), batch::text(&row.id)],
                        ));
                    }
                    None => {
                        statements.push(said(
                            "id = ?",
                            "notify_deliveries",
                            vec![batch::text(&row.id)],
                        ));
                        // The service had it after all, so nobody it gave
                        // no answer about is sent it again. Recipients it
                        // put off stay waiting: this says nothing of them.
                        statements.push(gated(
                            "UPDATE notify_delivery_recipients SET state = 'accepted' \
                             WHERE delivery_id = ? AND state = 'ambiguous'",
                            vec![batch::text(&row.id)],
                        ));
                        statements.push(gated(
                            "UPDATE notify_deliveries SET state = 'accepted', reason = NULL, \
                             updated_at = ? WHERE id = ? AND (state = 'ambiguous' OR \
                             (state = 'pending' AND ambiguous_attempts > 0))",
                            vec![batch::text(&written), batch::text(&row.id)],
                        ));
                    }
                }
                if let Some(reason) = pause_reason(report.kind, code) {
                    statements.push(gated(
                        "UPDATE notify_destinations SET paused_at = ?, paused_reason = ?, \
                         updated_at = ? WHERE id = ? AND kind = 'personal' \
                         AND paused_at IS NULL AND (resumed_at IS NULL OR resumed_at < ?)",
                        vec![
                            batch::text(&written),
                            batch::text(&reason),
                            batch::text(&written),
                            batch::text(&row.destination_id),
                            batch::text(&row.created_at),
                        ],
                    ));
                }
            }
            Subject::AccountMail { id } => {
                statements.push(said("id = ?", "account_mail", vec![batch::text(id)]));
                statements.push(gated(
                    "UPDATE account_mail SET state = 'accepted', reason = NULL, updated_at = ? \
                     WHERE id = ? AND (state = 'ambiguous' OR \
                     (state = 'pending' AND ambiguous_attempts > 0))",
                    vec![batch::text(&written), batch::text(id)],
                ));
            }
        }
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-report-{batch_id}"),
                statements,
            ))
            .await?;
        Ok(if batch::rows_affected(&reply, 1) == 1 {
            ReportEffect::Recorded
        } else {
            ReportEffect::Ignored
        })
    }

    /// The message a report names among the ones `instance_id` sent; `None`
    /// when there is none, or more than one that fits.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    async fn report_subject(
        &self,
        instance_id: &str,
        report: &NotifyDeliveryReport,
    ) -> Result<Option<Subject>> {
        let message = report.message.as_str();
        let key = report.recipient.as_deref().filter(|key| !key.is_empty());
        let owners: Vec<String> = notify_provider_ids::Entity::find()
            .filter(notify_provider_ids::Column::PluginInstanceId.eq(instance_id))
            .filter(notify_provider_ids::Column::ProviderId.eq(message))
            .order_by_desc(notify_provider_ids::Column::CreatedAt)
            .order_by_desc(notify_provider_ids::Column::OwnerId)
            .limit(MAX_CANDIDATES.min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| row.owner_id)
            .collect();
        let candidates = notify_deliveries::Entity::find()
            .filter(notify_deliveries::Column::PluginInstanceId.eq(instance_id))
            .filter(if owners.is_empty() {
                notify_deliveries::Column::MessageId.eq(message)
            } else {
                notify_deliveries::Column::Id.is_in(owners.clone())
            })
            .order_by_desc(notify_deliveries::Column::CreatedAt)
            .order_by_desc(notify_deliveries::Column::Id)
            .limit(MAX_CANDIDATES.min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if !candidates.is_empty() {
            let ids: Vec<String> = candidates.iter().map(|row| row.id.clone()).collect();
            let recipients = self.delivery_recipients(&ids).await?;
            let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for row in recipients {
                keys.entry(row.delivery_id).or_default().push(row.recipient);
            }
            // A report naming a recipient is about the delivery that has
            // them, or one that tells no recipients apart.
            let mut fits = candidates.into_iter().filter_map(|row| {
                let recipient = match (key, keys.get(&row.id)) {
                    (None, _) | (Some(_), None) => None,
                    (Some(key), Some(known)) if known.iter().any(|k| k == key) => {
                        Some(key.to_string())
                    }
                    (Some(_), Some(_)) => return None,
                };
                Some(Subject::Delivery {
                    row: Box::new(row),
                    recipient,
                })
            });
            let only = fits.next();
            return Ok(if fits.next().is_some() { None } else { only });
        }
        let mut mails = account_mail::Entity::find()
            .filter(account_mail::Column::PluginInstanceId.eq(instance_id))
            .filter(if owners.is_empty() {
                account_mail::Column::MessageId.eq(message)
            } else {
                account_mail::Column::Id.is_in(owners)
            })
            .limit(2)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(match (mails.pop(), mails.pop()) {
            (Some(mail), None) => Some(Subject::AccountMail { id: mail.id }),
            _ => None,
        })
    }

    /// What is wrong with a user's current address, as their newest finished
    /// account mail says: a permanent bounce or a spam complaint. A later
    /// message without one clears it.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user.
    /// * `address` - Their address now; older messages to another one say
    ///   nothing about it.
    ///
    /// # Errors
    ///
    /// An error when the read fails or a stored value is unknown.
    pub async fn account_address_problem(
        &self,
        user_id: i64,
        address: &str,
    ) -> Result<Option<DeliveryReport>> {
        let newest = account_mail::Entity::find()
            .filter(account_mail::Column::UserId.eq(user_id))
            .filter(account_mail::Column::Address.eq(address))
            .filter(account_mail::Column::State.is_in([
                DeliveryState::Accepted.as_str(),
                DeliveryState::Delivered.as_str(),
            ]))
            .order_by_desc(account_mail::Column::CreatedAt)
            .order_by_desc(account_mail::Column::Id)
            .limit(1)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let Some(row) = newest else {
            return Ok(None);
        };
        Ok(
            report(row.report, row.report_code, row.reported_at)?.filter(|r| match r.kind {
                NotifyReportKind::Bounced | NotifyReportKind::Complaint => true,
                NotifyReportKind::Delivered | NotifyReportKind::Delayed => false,
            }),
        )
    }
}

impl LibraryStore {
    /// [`Self::account_address_problem`] for every user who has one.
    ///
    /// # Arguments
    ///
    /// * `users` - The users, as just read; one without an address has no
    ///   problem.
    ///
    /// # Returns
    ///
    /// The problems by user id.
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored value is unknown.
    pub async fn account_address_problems(
        &self,
        users: &[crate::models::UserRecord],
    ) -> Result<BTreeMap<i64, DeliveryReport>> {
        // Few addresses ever bounce, so the reports pick the users to look at.
        let ids: Vec<i64> = users
            .iter()
            .filter(|user| user.email.is_some())
            .map(|user| user.id)
            .collect();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = super::library_model::find_chunked_paged_by::<i64, account_mail::Entity, _>(
            self,
            &ids,
            &[account_mail::Column::Id],
            |chunk| {
                account_mail::Entity::find()
                    .filter(account_mail::Column::UserId.is_in(chunk.to_vec()))
                    .filter(account_mail::Column::Report.is_in([
                        NotifyReportKind::Bounced.wire_name(),
                        NotifyReportKind::Complaint.wire_name(),
                    ]))
            },
        )
        .await?;
        let mut problems = BTreeMap::new();
        for user in users {
            let Some(address) = user.email.as_deref() else {
                continue;
            };
            if rows
                .iter()
                .any(|row| row.user_id == user.id && row.address == address)
            {
                if let Some(problem) = self.account_address_problem(user.id, address).await? {
                    problems.insert(user.id, problem);
                }
            }
        }
        Ok(problems)
    }
}

/// The recipient state a whole answer stands for.
fn whole_state(whole: WholeState) -> NotifySendState {
    match whole {
        WholeState::Accepted => NotifySendState::Accepted,
        WholeState::Delivered => NotifySendState::Delivered,
        WholeState::Ambiguous => NotifySendState::Ambiguous,
    }
}
