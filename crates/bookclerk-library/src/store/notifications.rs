//! Notification routing, destinations, the delivery log and the inbox
//! ([`crate::notifications`] holds the rules).
//!
//! Every write is one atomic host batch through the canonical SQL-v1
//! contract. The router reads the routes, offers and choices first and then
//! writes the notification, its delivery-log rows and its inbox row in one
//! batch, so a notification is either stored with all its deliveries or not
//! at all. Each delivery's `notify_send` job is enqueued after that batch;
//! a delivery whose enqueue failed keeps `job_id` NULL and the daemon's
//! sweep enqueues it later ([`LibraryStore::unscheduled_notify_deliveries`]).

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_plugin_abi::notifications::{is_layout_char, sanitize_reason};
use bookclerk_plugin_abi::{
    DbValue, NotificationAlertAction, NotificationAudience, NotificationField,
    NotificationSeverity, TypedDbStatement,
};
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait,
};

use super::LibraryStore;
use crate::entities::{
    account_links, jobs, notification_works, notifications, notify_deliveries, notify_destinations,
    notify_inbox, notify_inbox_routes, notify_patron_offers, notify_patron_prefs,
    notify_patron_targets, notify_route_revisions, notify_routes, portal_identities, users,
};
use crate::error::{EntityKind, LibraryError, Result};
use crate::models::{
    EnqueueJobSpec, EnqueueOutcome, JobFence, JobKind, JobPayload, JobState, JobTrigger, UserRole,
    UserStatus,
};
use crate::notifications::{
    severity_reaches, DeliveryRecord, DeliveryState, Destination, DestinationKind, FailedAttempt,
    FailureEffect, InboxEntry, NewDestination, NewNotification, PatronChoice, PatronOffer,
    PendingDelivery, Route, Routed, SealedAddress, SendWork, StallOutcome, StalledSend,
    StoredNotification, IN_APP_DESTINATION, MAX_DESTINATION_LABEL_BYTES, MAX_ROUTES_PER_TYPE,
    NOTIFICATION_RETENTION_DAYS, PAUSE_AFTER_FAILURES,
};
use crate::store_support::{batch, bump_if_any, LiveTopic};

/// Queue limits a `notify_send` admission uses (the daemon's `[jobs]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotifyQueueLimits {
    /// Global cap on pending and running jobs.
    pub max_pending: i64,
    /// Claims before a failing send job stops.
    pub max_attempts: i64,
}

/// Most rows one page of the delivery log or the inbox returns.
pub const MAX_NOTIFY_PAGE: u64 = 200;

/// Where a page of the delivery log or an inbox starts: the last row of the
/// previous page (newest first).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyCursor {
    /// RFC 3339 creation time of the last row read.
    pub created_at: String,
    /// Id of the last row read (the notification id for an inbox).
    pub id: String,
}

impl NotifyCursor {
    /// The opaque token a page answer carries.
    #[must_use]
    pub fn encode(&self) -> String {
        use base64::Engine as _;
        // Serializing a struct of strings cannot fail.
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    }

    /// Reads a token made by [`Self::encode`].
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the token is not one: not base64url,
    /// not the JSON shape, or a field over 128 bytes.
    pub fn decode(token: &str) -> Result<Self> {
        use base64::Engine as _;
        let invalid = || LibraryError::Invalid("invalid page cursor".into());
        if token.len() > 512 {
            return Err(invalid());
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token.as_bytes())
            .map_err(|_| invalid())?;
        // A struct also reads from a JSON array; a cursor is only ever the
        // object `encode` writes.
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(invalid());
        }
        let cursor: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        // SQL-v1 refuses U+0000 in a bound text value.
        if cursor.created_at.len() > 128
            || cursor.id.len() > 128
            || cursor.created_at.contains('\0')
            || cursor.id.contains('\0')
        {
            return Err(invalid());
        }
        Ok(cursor)
    }
}

/// The stored spelling of an audience.
fn audience_str(audience: NotificationAudience) -> &'static str {
    audience.wire_name()
}

/// Parses a stored audience, failing on a value the CHECK list forbids.
fn parse_audience(s: &str) -> Result<NotificationAudience> {
    NotificationAudience::from_wire_name(s)
        .ok_or_else(|| LibraryError::Invalid(format!("stored audience `{s}` is unknown")))
}

/// Parses a stored severity.
fn parse_severity(s: &str) -> Result<NotificationSeverity> {
    NotificationSeverity::from_wire_name(s)
        .ok_or_else(|| LibraryError::Invalid(format!("stored severity `{s}` is unknown")))
}

/// Parses a stored alert action.
fn parse_alert(s: &str) -> Result<NotificationAlertAction> {
    NotificationAlertAction::from_wire_name(s)
        .ok_or_else(|| LibraryError::Invalid(format!("stored alert action `{s}` is unknown")))
}

/// Parses a stored delivery state.
fn parse_state(s: &str) -> Result<DeliveryState> {
    DeliveryState::parse(s)
        .ok_or_else(|| LibraryError::Invalid(format!("stored delivery state `{s}` is unknown")))
}

/// The send job's lease as a predicate on one outcome write: with a fence,
/// the write applies only while that claim still holds the job, so a send
/// that lost its lease (whose delivery a replacement job may have
/// reclaimed) cannot record an outcome. `None`, for a caller outside a job,
/// adds nothing. `sql` must end with its `WHERE` clause.
pub(super) fn fenced(
    sql: &str,
    mut parameters: Vec<DbValue>,
    fence: Option<&JobFence>,
) -> TypedDbStatement {
    match fence {
        Some(fence) => {
            parameters.push(batch::text(&fence.job_id));
            parameters.push(batch::text(&fence.owner));
            parameters.push(batch::int(fence.generation));
            batch::exec(
                &format!(
                    "{sql} AND EXISTS (SELECT 1 FROM jobs WHERE id = ? AND state = 'running' \
                     AND lease_owner = ? AND lease_generation = ?)"
                ),
                parameters,
            )
        }
        None => batch::exec(sql, parameters),
    }
}

/// How a pending delivery that had already reached somebody ends.
#[derive(Debug, Clone, Copy)]
struct Keep<'a> {
    /// What the last attempt said; `None` keeps the stored reason.
    reason: Option<&'a str>,
    /// Attempts this ending spends.
    attempts: i64,
}

impl<'a> Keep<'a> {
    /// Keeps the stored reason and spends no attempt.
    const AS_IS: Self = Self {
        reason: None,
        attempts: 0,
    };

    /// Records `reason` and spends one attempt.
    fn counting(reason: &'a str) -> Self {
        Self {
            reason: Some(reason),
            attempts: 1,
        }
    }
}

/// The two writes that end pending deliveries of which an earlier attempt
/// had reached some recipients (`accepted`), or may have reached someone
/// (`ambiguous`). They come first in a batch that then fails or drops what
/// is still pending, so neither claims that nothing was sent.
///
/// # Arguments
///
/// * `scope` - SQL condition choosing the deliveries.
/// * `binds` - Its bound values.
/// * `keep` - The reason and attempts to record.
/// * `now` - Time of the write.
/// * `fence` - The send job's claim, for a write made by one.
fn keep_sent(
    scope: &str,
    binds: &[DbValue],
    keep: Keep<'_>,
    now: &str,
    fence: Option<&JobFence>,
) -> Vec<TypedDbStatement> {
    let reached = |states: &str| {
        format!(
            "EXISTS (SELECT 1 FROM notify_delivery_recipients WHERE \
             notify_delivery_recipients.delivery_id = notify_deliveries.id \
             AND notify_delivery_recipients.state IN ({states}))"
        )
    };
    let write = |state: DeliveryState, condition: &str| {
        let mut parameters = vec![batch::text(state.as_str()), batch::int(keep.attempts)];
        let reason = match keep.reason {
            Some(reason) => {
                parameters.push(batch::text(reason));
                "reason = ?, "
            }
            None => "",
        };
        parameters.push(batch::text(now));
        parameters.extend(binds.iter().cloned());
        fenced(
            &format!(
                "UPDATE notify_deliveries SET state = ?, attempts = attempts + ?, {reason}\
                 updated_at = ? WHERE state = 'pending' AND {scope} AND {condition}"
            ),
            parameters,
            fence,
        )
    };
    vec![
        write(DeliveryState::Accepted, &reached("'accepted', 'delivered'")),
        write(
            DeliveryState::Ambiguous,
            &format!("(ambiguous_attempts > 0 OR {})", reached("'ambiguous'")),
        ),
    ]
}

/// What the first two writes of a batch ([`keep_sent`]) ended one delivery
/// as, when they did.
fn kept(reply: &bookclerk_plugin_abi::ExecuteReply) -> Option<DeliveryState> {
    if batch::rows_affected(reply, 0) == 1 {
        Some(DeliveryState::Accepted)
    } else if batch::rows_affected(reply, 1) == 1 {
        Some(DeliveryState::Ambiguous)
    } else {
        None
    }
}

/// A destination from its row.
fn destination(row: notify_destinations::Model) -> Result<Destination> {
    let kind = DestinationKind::parse(&row.kind).ok_or_else(|| {
        LibraryError::Invalid(format!("stored destination kind `{}` is unknown", row.kind))
    })?;
    Ok(Destination {
        id: row.id,
        plugin_instance_id: row.plugin_instance_id,
        kind,
        user_id: row.user_id,
        label: row.label,
        address: (!row.address_sealed.is_empty()).then_some(SealedAddress {
            sealed: row.address_sealed,
            nonce: row.address_nonce,
        }),
        failure_count: row.failure_count,
        paused_at: row.paused_at,
        paused_reason: row.paused_reason,
        created_at: row.created_at,
    })
}

/// A stored notification from its row.
fn stored(row: notifications::Model) -> Result<StoredNotification> {
    let fields: Vec<NotificationField> = serde_json::from_str(&row.fields_json)
        .map_err(|err| LibraryError::Invalid(format!("stored notification fields: {err}")))?;
    Ok(StoredNotification {
        id: row.id,
        notification: NewNotification {
            notification_type: row.notification_type,
            audience: parse_audience(&row.audience)?,
            severity: parse_severity(&row.severity)?,
            title: row.title,
            text: row.body_text,
            link_path: row.link_path,
            fields,
            group_key: row.group_key,
            alert_action: parse_alert(&row.alert_action)?,
            alert_key: row.alert_key,
            source: row.source,
            patron: row.user_id,
        },
        created_at: row.created_at,
    })
}

/// Checks a destination label: one non-blank line within the cap.
fn check_label(label: &str) -> Result<()> {
    if label.trim().is_empty()
        || label.len() > MAX_DESTINATION_LABEL_BYTES
        || label.chars().any(|c| c.is_control() || is_layout_char(c))
    {
        return Err(LibraryError::Invalid(format!(
            "a destination label is one line of 1 to {MAX_DESTINATION_LABEL_BYTES} bytes"
        )));
    }
    Ok(())
}

/// `created_at < ? OR (created_at = ? AND id < ?)` for a newest-first page.
pub(super) fn before_cursor<C: ColumnTrait>(created: C, id: C, cursor: &NotifyCursor) -> Condition {
    Condition::any()
        .add(created.lt(cursor.created_at.as_str()))
        .add(
            Condition::all()
                .add(created.eq(cursor.created_at.as_str()))
                .add(id.lt(cursor.id.as_str())),
        )
}

/// A page size clamped to `1..=MAX_NOTIFY_PAGE`.
fn page(limit: u64) -> u64 {
    limit.clamp(1, MAX_NOTIFY_PAGE)
}

/// What the routing rules picked for one notification.
#[derive(Debug, Default)]
struct RouteTargets {
    /// Active destinations, each once.
    destinations: Vec<Destination>,
    /// Whether an "In app" route puts it in every active Owner's and
    /// Administrator's inbox.
    staff_inbox: bool,
    /// The patron whose choice picked the destinations: each delivery is
    /// then written only while that choice still picks its destination.
    chosen_by: Option<i64>,
}

/// A follow's check time to move once a notification names what the check
/// found ([`LibraryStore::route_follow_notification`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowSeen {
    /// The follow checked.
    pub row: super::follows::FollowRow,
    /// The time titles are seen up to.
    pub at: DateTime<Utc>,
}

/// What became of a notice of lower prices
/// ([`LibraryStore::route_price_alert`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutedPrices {
    /// It was stored.
    Told {
        /// What the router did with it.
        routed: Routed,
        /// When the patron was told, for the next notice's `last`.
        at: DateTime<Utc>,
    },
    /// Not stored: an earlier notice of its group keeps it quiet.
    Quiet,
    /// Not stored: the patron was told of a price since the caller read what
    /// they know, so what is still news has to be worked out again.
    Changed,
}

/// Stores a notification only if its patron was told of no price since the
/// caller looked.
#[derive(Debug, Clone, Copy)]
struct StoredOnlyIf {
    /// The patron.
    patron: i64,
    /// When they had last been told of one; `None` for never.
    last: Option<DateTime<Utc>>,
}

/// The error for a notification stored without a condition whose row the
/// database did not count.
fn not_stored() -> LibraryError {
    LibraryError::Other(anyhow::anyhow!("the notification was not stored"))
}

/// How one listing read is sized under the database's result-row cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PageWindow {
    /// Rows the page holds: the asked size, clamped, and never more than
    /// the cap.
    pub(super) size: u64,
    /// Rows the first read asks for: one past `size` (the look-ahead that
    /// says another page follows) when the cap leaves room, else `size`.
    pub(super) read: u64,
}

impl PageWindow {
    /// The window for a page of `limit` rows under a cap of `cap` rows per
    /// read (at least 1).
    fn new(limit: u64, cap: u64) -> Self {
        let size = page(limit).min(cap.max(1));
        let read = size.saturating_add(1).min(cap.max(1));
        Self { size, read }
    }

    /// Whether a full page read without its look-ahead row needs a
    /// one-row probe past its last row to learn whether more follow.
    pub(super) fn needs_probe(self, got: usize, more: bool) -> bool {
        !more && self.read == self.size && u64::try_from(got).is_ok_and(|n| n == self.size)
    }
}

/// One page of a newest-first listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyPage<T> {
    /// The page's rows, at most the page size asked for.
    pub items: Vec<T>,
    /// Whether at least one row follows the last one: only then does the
    /// listing hand out a cursor, so a full final page ends the walk.
    pub more: bool,
}

/// Splits `rows`, read with one row beyond `size`, into a page.
pub(super) fn split_page<T>(mut rows: Vec<T>, size: u64) -> (Vec<T>, bool) {
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let more = rows.len() > size;
    rows.truncate(size);
    (rows, more)
}

impl LibraryStore {
    /// The read window for a listing page of `limit` rows under this
    /// database's result-row cap.
    pub(super) fn page_window(&self, limit: u64) -> PageWindow {
        PageWindow::new(limit, self.result_row_cap())
    }

    /// Accepts a notification: stores it, writes one delivery-log row per
    /// destination the routing rules pick and, for a patron, the inbox row,
    /// in one batch; then enqueues one `notify_send` job per delivery.
    ///
    /// # Arguments
    ///
    /// * `new` - The notification, already rendered.
    /// * `limits` - The queue limits the send jobs are admitted under.
    ///
    /// # Returns
    ///
    /// The stored id and the deliveries made.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the notification breaks a message
    /// rule; [`LibraryError::NotFound`] when its patron does not exist;
    /// [`LibraryError::Conflict`] when route replacements kept landing while
    /// it was routed; an error when a read or the batch fails. A failed
    /// enqueue is not an error: the delivery waits for the sweep.
    pub async fn route_notification(
        &self,
        new: &NewNotification,
        limits: NotifyQueueLimits,
    ) -> Result<Routed> {
        let id = uuid::Uuid::new_v4().to_string();
        self.route_with(id, new, Vec::new(), limits).await
    }

    /// [`Self::route_notification`] for an alert that may be raised over and
    /// over: an operational one is stored only when an administrator routes
    /// its type, and any only when no notification of its group (for the
    /// same patron) was stored within `quiet`.
    ///
    /// Two nodes that raise the same alert at the same moment may both store
    /// it: the check is a read before the write, not a lock.
    ///
    /// # Arguments
    ///
    /// * `new` - The alert, already rendered, with a `group_key`.
    /// * `quiet` - How long one alert keeps the rest of its group quiet.
    /// * `limits` - The queue limits the send jobs are admitted under.
    ///
    /// # Returns
    ///
    /// The stored id and its deliveries, or `None` when nothing was stored.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the alert has no `group_key`;
    /// otherwise as [`Self::route_notification`].
    pub async fn route_alert(
        &self,
        new: &NewNotification,
        quiet: Duration,
        limits: NotifyQueueLimits,
    ) -> Result<Option<Routed>> {
        self.route_alert_with(new, &[], quiet, limits).await
    }

    /// [`Self::route_alert`], keeping `works` as the works the notification
    /// announces.
    async fn route_alert_with(
        &self,
        new: &NewNotification,
        works: &[String],
        quiet: Duration,
        limits: NotifyQueueLimits,
    ) -> Result<Option<Routed>> {
        let announced = |id: &str| {
            works
                .iter()
                .map(|work| {
                    batch::exec(
                        "INSERT INTO notification_works (notification_id, work_id) VALUES (?, ?)",
                        vec![batch::text(id), batch::text(work)],
                    )
                })
                .collect()
        };
        if self.is_quiet(new, quiet).await? {
            return Ok(None);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let also = announced(&id);
        self.route_with(id, new, also, limits).await.map(Some)
    }

    /// Whether alert `new` is not to be stored: an operational one no
    /// administrator routes, or one whose group was heard of (by the same
    /// patron) within `quiet`.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the alert has no `group_key`, or an
    /// error when a read fails.
    async fn is_quiet(&self, new: &NewNotification, quiet: Duration) -> Result<bool> {
        let Some(group) = new.group_key.as_deref().filter(|g| !g.is_empty()) else {
            return Err(LibraryError::Invalid("an alert needs a group key".into()));
        };
        if new.audience == NotificationAudience::Operational
            && !self
                .notify_routes()
                .await?
                .contains_key(&new.notification_type)
        {
            return Ok(true);
        }
        let since = (Utc::now() - quiet).to_rfc3339();
        let recent = notifications::Entity::find()
            .filter(notifications::Column::CreatedAt.gt(since))
            .filter(notifications::Column::GroupKey.eq(group))
            .filter(notifications::Column::NotificationType.eq(&new.notification_type))
            .filter(match new.patron {
                Some(patron) => notifications::Column::UserId.eq(patron),
                None => notifications::Column::UserId.is_null(),
            })
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(recent.is_some())
    }

    /// The works of `ids` that a notice of new books already announced to
    /// the same reader, on its own or among others.
    ///
    /// # Arguments
    ///
    /// * `notification_type` - The notices' type.
    /// * `patron` - The patron they were for; `None` for shared channels.
    /// * `ids` - The works to look up.
    /// * `quiet` - How far back to look.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn announced_works(
        &self,
        notification_type: &str,
        patron: Option<i64>,
        ids: &[String],
        quiet: Duration,
    ) -> Result<BTreeSet<String>> {
        let since = (Utc::now() - quiet).to_rfc3339();
        let rows = super::library_model::find_chunked(self, ids, |part| {
            let notices = notifications::Entity::find()
                .select_only()
                .column(notifications::Column::Id)
                .filter(notifications::Column::CreatedAt.gt(since.as_str()))
                .filter(notifications::Column::NotificationType.eq(notification_type))
                .filter(match patron {
                    Some(patron) => notifications::Column::UserId.eq(patron),
                    None => notifications::Column::UserId.is_null(),
                });
            notification_works::Entity::find()
                .filter(notification_works::Column::WorkId.is_in(part.iter().cloned()))
                .filter(
                    notification_works::Column::NotificationId.in_subquery(notices.into_query()),
                )
        })
        .await?;
        Ok(rows.into_iter().map(|row| row.work_id).collect())
    }

    /// [`Self::route_alert`] for a notice of new books, also keeping which
    /// works it announces (`notification_works`), so none is announced again
    /// ([`Self::announced_works`]) and a plugin that posts to the same
    /// channel can tell what is already there.
    ///
    /// # Arguments
    ///
    /// * `new` - The notice, already rendered, with its group key.
    /// * `works` - Ids of every work it announces, those it only counts
    ///   included.
    /// * `quiet` - How long an earlier notice of the group keeps it quiet.
    /// * `limits` - The queue limits the send jobs are admitted under.
    ///
    /// # Errors
    ///
    /// As [`Self::route_alert`].
    pub async fn route_new_books(
        &self,
        new: &NewNotification,
        works: &[String],
        quiet: Duration,
        limits: NotifyQueueLimits,
    ) -> Result<Option<Routed>> {
        self.route_alert_with(new, works, quiet, limits).await
    }

    /// [`Self::route_notification`] for the new titles of a follow: the
    /// follow's check time moves in the batch that stores the notification,
    /// so a failed write leaves both undone and a retry never names the
    /// titles twice.
    ///
    /// # Arguments
    ///
    /// * `new` - The notification, already rendered.
    /// * `seen` - The follow and the time it is checked up to.
    /// * `limits` - The queue limits the send jobs are admitted under.
    ///
    /// # Errors
    ///
    /// As [`Self::route_notification`]; the check time has then not moved.
    pub async fn route_follow_notification(
        &self,
        new: &NewNotification,
        seen: &FollowSeen,
        limits: NotifyQueueLimits,
    ) -> Result<Routed> {
        let moved = super::follows::follow_seen_statement(&seen.row, seen.at);
        let id = uuid::Uuid::new_v4().to_string();
        self.route_with(id, new, vec![moved], limits).await
    }

    /// [`Self::route_alert`] for lower prices, also keeping what the patron
    /// was told (`price_alerts`), in the batch that stores the
    /// notification. That batch stores nothing when the patron was told of
    /// any price since the caller read what they know, so two nodes that
    /// find one sale at the same moment tell it once.
    ///
    /// # Arguments
    ///
    /// * `new` - The notice, already rendered, with its patron and group key.
    /// * `told` - The price of every book it names or counts, at most
    ///   [`MAX_TOLD_PRICES`](super::price_watch::MAX_TOLD_PRICES): they are
    ///   written in one batch.
    /// * `last` - When the patron was last told of a price
    ///   ([`Self::last_price_alert`]), read before what they were told.
    /// * `quiet` - How long an earlier notice of the group keeps it quiet.
    /// * `limits` - The queue limits the send jobs are admitted under.
    ///
    /// # Returns
    ///
    /// Whether the notice was stored, and if not, whether what it tells has
    /// to be worked out again.
    ///
    /// # Errors
    ///
    /// As [`Self::route_alert`], and [`LibraryError::Invalid`] when the
    /// notice is for no patron or tells too many prices.
    pub async fn route_price_alert(
        &self,
        new: &NewNotification,
        told: &[super::price_watch::ToldPrice],
        last: Option<DateTime<Utc>>,
        quiet: Duration,
        limits: NotifyQueueLimits,
    ) -> Result<RoutedPrices> {
        let Some(patron) = new.patron else {
            return Err(LibraryError::Invalid("a price alert needs a patron".into()));
        };
        if told.len() > super::price_watch::MAX_TOLD_PRICES {
            return Err(LibraryError::Invalid(
                "a price alert tells too many prices at once".into(),
            ));
        }
        if self.is_quiet(new, quiet).await? {
            return Ok(RoutedPrices::Quiet);
        }
        // Always later than the last one, whatever this node's clock says:
        // that is how another node sees that the patron was told.
        let at = last.map_or_else(Utc::now, |last| {
            Utc::now().max(last + Duration::microseconds(1))
        });
        let id = uuid::Uuid::new_v4().to_string();
        let kept = told
            .iter()
            .flat_map(|told| super::price_watch::told_statements(patron, told, at, &id))
            .collect();
        self.check_routed(&id, new).await?;
        let targets = self.route_targets(new).await?;
        let only_if = StoredOnlyIf { patron, last };
        let routed = self
            .store_notification(id, new, &targets, kept, Some(only_if), limits)
            .await?;
        Ok(match routed {
            Some(routed) => RoutedPrices::Told { routed, at },
            None => RoutedPrices::Changed,
        })
    }

    /// Checks notification `new` under id `id` before it is routed.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when it breaks a message rule,
    /// [`LibraryError::NotFound`] when its patron does not exist, or an
    /// error when the read fails.
    async fn check_routed(&self, id: &str, new: &NewNotification) -> Result<()> {
        new.check(id)
            .map_err(|err| LibraryError::Invalid(format!("notification: {err}")))?;
        if let Some(patron) = new.patron {
            self.require_user(patron).await?;
        }
        Ok(())
    }

    /// [`Self::route_notification`] under the fresh id `id`, with `also`
    /// written in the batch that stores the notification.
    async fn route_with(
        &self,
        id: String,
        new: &NewNotification,
        also: Vec<TypedDbStatement>,
        limits: NotifyQueueLimits,
    ) -> Result<Routed> {
        self.check_routed(&id, new).await?;
        let targets = self.route_targets(new).await?;
        self.store_notification(id, new, &targets, also, None, limits)
            .await?
            .ok_or_else(not_stored)
    }

    /// Stores `new` with one delivery to destination `destination_id`
    /// alone, whatever the routes say: an administrator's test of a
    /// destination.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the notification breaks a message
    /// rule; [`LibraryError::NotFound`] when the destination does not
    /// exist; an error when a read or the batch fails.
    pub async fn route_notification_to(
        &self,
        new: &NewNotification,
        destination_id: &str,
        limits: NotifyQueueLimits,
    ) -> Result<Routed> {
        let id = uuid::Uuid::new_v4().to_string();
        new.check(&id)
            .map_err(|err| LibraryError::Invalid(format!("notification: {err}")))?;
        let target = self
            .notify_destination(destination_id)
            .await?
            .ok_or_else(|| {
                LibraryError::not_found(EntityKind::NotifyDestination, destination_id)
            })?;
        let targets = RouteTargets {
            destinations: vec![target],
            staff_inbox: false,
            chosen_by: None,
        };
        self.store_notification(id, new, &targets, Vec::new(), None, limits)
            .await?
            .ok_or_else(not_stored)
    }

    /// Writes notification `id`, its inbox rows, one delivery per target
    /// and the statements of `also` in one batch, then enqueues the send
    /// jobs.
    ///
    /// When the patron's choice picked the targets, the batch takes the
    /// lock every choice write takes and writes each delivery only while
    /// the choice still picks it, so an address the patron turned off while
    /// this was routed gets nothing. The choice that replaced it is then
    /// followed ([`Self::follow_changed_choice`]).
    ///
    /// # Returns
    ///
    /// `None` when `only_if` no longer held, and then nothing was stored:
    /// every other statement here, those of `also` included, writes only
    /// beside the notification's row.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a cell the database can't hold, or an
    /// error when the batch fails.
    async fn store_notification(
        &self,
        id: String,
        new: &NewNotification,
        targets: &RouteTargets,
        also: Vec<TypedDbStatement>,
        only_if: Option<StoredOnlyIf>,
        limits: NotifyQueueLimits,
    ) -> Result<Option<Routed>> {
        let now = super::now_str();
        let fields_json = serde_json::to_string(&new.fields)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("notification fields: {err}")))?;
        // Every stored cell must read back on this database: a value wider
        // than the advertised cell limit is refused here, with the typed
        // limit, rather than stored and failing every later read of the
        // inbox or the delivery log (#1271). The statement's own size is
        // checked by the database when the batch is admitted.
        self.check_notification_cells(&[
            ("title", new.title.as_str()),
            ("body_text", new.text.as_str()),
            ("fields_json", fields_json.as_str()),
            ("link_path", new.link_path.as_deref().unwrap_or_default()),
            ("group_key", new.group_key.as_deref().unwrap_or_default()),
            ("alert_key", new.alert_key.as_deref().unwrap_or_default()),
            ("source", new.source.as_str()),
        ])?;
        let mut statements = Vec::new();
        let locked = only_if.as_ref().map(|only_if| only_if.patron);
        if let Some(patron) = targets.chosen_by.or(locked) {
            statements.push(lock_patron_choices(patron));
        }
        let mut row = vec![
            batch::text(&id),
            batch::text(&new.notification_type),
            batch::text(audience_str(new.audience)),
            batch::text(new.severity.wire_name()),
            batch::text(&new.title),
            batch::text(&new.text),
            batch::text_opt(new.link_path.as_deref().filter(|p| !p.is_empty())),
            batch::text(&fields_json),
            batch::text_opt(new.group_key.as_deref().filter(|g| !g.is_empty())),
            batch::text(new.alert_action.wire_name()),
            batch::text_opt(new.alert_key.as_deref().filter(|k| !k.is_empty())),
            batch::text(&new.source),
            batch::int_opt(new.patron),
            batch::text(&now),
        ];
        let values = match &only_if {
            None => "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            Some(StoredOnlyIf { patron, last }) => {
                row.push(batch::int(*patron));
                row.push(batch::text(
                    &last.map(super::price_watch::alert_time).unwrap_or_default(),
                ));
                "SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE NOT EXISTS (SELECT 1 FROM price_alerts \
                   WHERE user_id = ? AND alerted_at > ?)"
            }
        };
        let stored = statements.len();
        statements.push(batch::exec(
            &format!(
                "INSERT INTO notifications (id, notification_type, audience, severity, title, \
                 body_text, link_path, fields_json, group_key, alert_action, alert_key, source, \
                 user_id, created_at) {values}"
            ),
            row,
        ));
        statements.extend(also);
        let inboxed = match (new.audience, new.patron) {
            (NotificationAudience::Patron, Some(patron)) => {
                statements.push(batch::exec(
                    "INSERT INTO notify_inbox (user_id, notification_id, read_at, created_at) \
                     SELECT ?, id, NULL, ? FROM notifications WHERE id = ?",
                    vec![batch::int(patron), batch::text(&now), batch::text(&id)],
                ));
                true
            }
            _ => false,
        };
        let inboxed = if targets.staff_inbox {
            // Every active Owner and Administrator, read in the same batch
            // so a role change between the route read and this write cannot
            // inbox someone who no longer holds the role.
            statements.push(batch::exec(
                "INSERT INTO notify_inbox (user_id, notification_id, read_at, created_at) \
                 SELECT id, ?, NULL, ? FROM users \
                 WHERE role IN ('owner', 'administrator') AND status = 'active' \
                 AND EXISTS (SELECT 1 FROM notifications WHERE id = ?)",
                vec![batch::text(&id), batch::text(&now), batch::text(&id)],
            ));
            true
        } else {
            inboxed
        };
        if inboxed {
            statements.push(bump_if_any(
                LiveTopic::Notifications,
                batch::exec(
                    "SELECT 1 FROM notify_inbox WHERE notification_id = ?",
                    vec![batch::text(&id)],
                ),
            ));
        }
        let planned = plan_deliveries(&mut statements, &id, new, targets, &now);
        let reply = self
            .execute_host_batch(batch::request(&format!("notify-route-{id}"), statements))
            .await?;
        if batch::rows_affected(&reply, stored) == 0 {
            return Ok(None);
        }
        let wanted = planned.len();
        let mut deliveries = written_deliveries(planned, &reply);
        if targets.chosen_by.is_some() && deliveries.len() < wanted {
            // The notification is stored, so a failure here must not make
            // the caller send it again: it is in the inbox.
            match self.follow_changed_choice(&id, new).await {
                Ok(more) => deliveries.extend(more),
                Err(err) => tracing::warn!(
                    notification = %id,
                    error = %err,
                    "a changed notification choice could not be followed"
                ),
            }
        }
        for delivery in &deliveries {
            if let Err(err) = self.enqueue_notify_send(delivery, limits).await {
                tracing::warn!(
                    delivery = %delivery.id,
                    error = %err,
                    "notify_send enqueue failed; the sweep retries it"
                );
            }
        }
        Ok(Some(Routed {
            notification_id: id,
            deliveries,
            inboxed,
        }))
    }

    /// Writes the deliveries of the stored notification `id` that its
    /// patron's choice picks now and that it does not have yet: the choice
    /// it was routed by changed before the notification was stored, so the
    /// new one applies whole. Tries again while the choice keeps changing,
    /// up to three times.
    ///
    /// # Errors
    ///
    /// An error when a read or a batch fails.
    async fn follow_changed_choice(
        &self,
        id: &str,
        new: &NewNotification,
    ) -> Result<Vec<PendingDelivery>> {
        let mut deliveries = Vec::new();
        for attempt in 0..3 {
            let mut targets = self.route_targets(new).await?;
            let reached: BTreeSet<String> = crate::store::keyset::read_keyset(
                self,
                notify_deliveries::Entity::find()
                    .filter(notify_deliveries::Column::NotificationId.eq(id)),
                &[notify_deliveries::Column::Id],
            )
            .await?
            .into_iter()
            .map(|row| row.destination_id)
            .collect();
            targets.destinations.retain(|d| !reached.contains(&d.id));
            let Some(patron) = targets
                .chosen_by
                .filter(|_| !targets.destinations.is_empty())
            else {
                break;
            };
            let mut statements = vec![lock_patron_choices(patron)];
            let planned = plan_deliveries(&mut statements, id, new, &targets, &super::now_str());
            let reply = self
                .execute_host_batch(batch::request(
                    &format!("notify-reroute-{id}-{attempt}"),
                    statements,
                ))
                .await?;
            let wanted = planned.len();
            let written = written_deliveries(planned, &reply);
            let whole = written.len() == wanted;
            deliveries.extend(written);
            if whole {
                break;
            }
        }
        Ok(deliveries)
    }

    /// Refuses a notification whose stored cells would not read back:
    /// each `(column, value)` must fit the database's advertised cell
    /// limit (no limit when it advertises none).
    ///
    /// # Errors
    ///
    /// [`LibraryError::LimitExceeded`] (`maxCellBytes`) naming the first
    /// value that is too wide.
    fn check_notification_cells(&self, cells: &[(&str, &str)]) -> Result<()> {
        let cap = self.db_capabilities().max_cell_bytes;
        if cap == 0 {
            return Ok(());
        }
        let room = usize::try_from(cap).unwrap_or(usize::MAX);
        for (column, value) in cells {
            if value.len() > room {
                let used = u64::try_from(value.len()).unwrap_or(u64::MAX);
                tracing::debug!(column, used, cap, "notification cell over the cell limit");
                return Err(LibraryError::LimitExceeded(
                    bookclerk_plugin_abi::LimitExceeded::new("maxCellBytes", u64::from(cap), used),
                ));
            }
        }
        Ok(())
    }

    /// The ids of patron `patron`'s active personal addresses that a
    /// notification of `notification_type` goes to: with no saved choice,
    /// every address on a default-on notifier (`defaults`); with the type
    /// turned off, none; otherwise the chosen addresses on an offered
    /// notifier (`offered`).
    ///
    /// Each page of addresses carries the patron's preference (its
    /// `enabled` and the `updated_at` every save rewrites) and whether each
    /// address is chosen, read in the same statement, so the choice and the
    /// addresses it picks from are one snapshot. Pages are read by id under
    /// the row cap; when the saved choice differs between pages (a save
    /// landed between them, even one that kept `enabled`), the read starts
    /// over, up to three times, and then routes by the last page's choice.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    async fn patron_picks(
        &self,
        patron: i64,
        notification_type: &str,
        offered: &BTreeSet<String>,
        defaults: &BTreeSet<String>,
    ) -> Result<Vec<String>> {
        /// One active personal address with the patron's choice beside it.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct PickRow {
            /// The address (`notify_destinations.id`).
            id: String,
            /// Its notifier instance.
            plugin_instance_id: String,
            /// The saved preference's `enabled`, `None` with no choice.
            pref_enabled: Option<i64>,
            /// The saved preference's `updated_at`, `None` with no choice.
            /// Every save rewrites the row with a fresh nanosecond
            /// timestamp, so it identifies one saved choice.
            pref_saved_at: Option<String>,
            /// 1 when the patron chose this address for the type.
            chosen: i64,
        }
        use sea_orm::sea_query::Expr;
        let page = self.result_row_cap().clamp(1, MAX_NOTIFY_PAGE);
        let mut attempt = 0;
        'read: loop {
            attempt += 1;
            let mut picked = Vec::new();
            let mut pref: Option<(Option<i64>, Option<String>)> = None;
            let mut after: Option<String> = None;
            loop {
                let mut query = notify_destinations::Entity::find()
                    .select_only()
                    .column(notify_destinations::Column::Id)
                    .column(notify_destinations::Column::PluginInstanceId)
                    .column_as(
                        Expr::cust_with_values(
                            "(SELECT enabled FROM notify_patron_prefs \
                              WHERE user_id = ? AND notification_type = ?)",
                            [
                                sea_orm::Value::from(patron),
                                sea_orm::Value::from(notification_type),
                            ],
                        ),
                        "pref_enabled",
                    )
                    .column_as(
                        Expr::cust_with_values(
                            "(SELECT updated_at FROM notify_patron_prefs \
                              WHERE user_id = ? AND notification_type = ?)",
                            [
                                sea_orm::Value::from(patron),
                                sea_orm::Value::from(notification_type),
                            ],
                        ),
                        "pref_saved_at",
                    )
                    .column_as(
                        Expr::cust_with_values(
                            "CASE WHEN EXISTS (SELECT 1 FROM notify_patron_targets \
                              WHERE user_id = ? AND notification_type = ? \
                                AND destination_id = notify_destinations.id) \
                             THEN 1 ELSE 0 END",
                            [
                                sea_orm::Value::from(patron),
                                sea_orm::Value::from(notification_type),
                            ],
                        ),
                        "chosen",
                    )
                    .filter(notify_destinations::Column::UserId.eq(patron))
                    .filter(notify_destinations::Column::Kind.eq("personal"))
                    .filter(notify_destinations::Column::PausedAt.is_null())
                    .order_by_asc(notify_destinations::Column::Id)
                    .limit(page);
                if let Some(after) = &after {
                    query = query.filter(notify_destinations::Column::Id.gt(after.clone()));
                }
                let rows = query
                    .into_model::<PickRow>()
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?;
                let full = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= page;
                after = rows.last().map(|row| row.id.clone());
                for row in rows {
                    let saved = (row.pref_enabled, row.pref_saved_at.clone());
                    match &pref {
                        None => pref = Some(saved),
                        Some(seen) if *seen != saved && attempt < 3 => continue 'read,
                        Some(_) => {}
                    }
                    if !offered.contains(&row.plugin_instance_id) {
                        continue;
                    }
                    let take = match row.pref_enabled {
                        None => defaults.contains(&row.plugin_instance_id),
                        Some(0) => false,
                        Some(_) => row.chosen != 0,
                    };
                    if take {
                        picked.push(row.id);
                    }
                }
                if !full || after.is_none() {
                    return Ok(picked);
                }
            }
        }
    }

    /// The ids of patron `patron`'s active addresses a notification of
    /// `notification_type` goes to: what their choice picks
    /// ([`Self::patron_picks`]) among the offers open to their role. A
    /// disabled patron has none.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    async fn patron_targets(&self, patron: i64, notification_type: &str) -> Result<Vec<String>> {
        let offers = self.offers_open_to(patron, notification_type).await?;
        if offers.is_empty() {
            return Ok(Vec::new());
        }
        let offered: BTreeSet<String> = offers
            .iter()
            .map(|o| o.plugin_instance_id.clone())
            .collect();
        let defaults: BTreeSet<String> = offers
            .iter()
            .filter(|o| o.default_on)
            .map(|o| o.plugin_instance_id.clone())
            .collect();
        // The patron's choice and their eligible addresses come from one
        // statement (#1280): a choice switched from one address to another
        // mid-route then picks one of the two configurations, never the old
        // choice over the new list.
        self.patron_picks(patron, notification_type, &offered, &defaults)
            .await
    }

    /// The offers of `notification_type` open to patron `patron`'s role now;
    /// none for a patron who is disabled or gone.
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored role is malformed.
    async fn offers_open_to(
        &self,
        patron: i64,
        notification_type: &str,
    ) -> Result<Vec<PatronOffer>> {
        let role = users::Entity::find_by_id(patron)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .filter(|user| user.status != UserStatus::Disabled.as_str())
            .and_then(|user| UserRole::parse(&user.role));
        let Some(role) = role else {
            return Ok(Vec::new());
        };
        let mut open = Vec::new();
        for row in crate::store::keyset::read_keyset(
            self,
            notify_patron_offers::Entity::find()
                .filter(notify_patron_offers::Column::NotificationType.eq(notification_type)),
            &[notify_patron_offers::Column::PluginInstanceId],
        )
        .await?
        {
            let offer = patron_offer(row)?;
            if role.reaches(offer.min_role) {
                open.push(offer);
            }
        }
        Ok(open)
    }

    /// The patrons a notification of `notification_type` would reach at an
    /// address of their own now, so a notice about the whole library is
    /// raised only for those who asked for it.
    ///
    /// # Arguments
    ///
    /// * `notification_type` - A patron type.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub async fn patrons_reached_by(&self, notification_type: &str) -> Result<Vec<i64>> {
        let offered = sea_orm::sea_query::Query::select()
            .column(notify_patron_offers::Column::PluginInstanceId)
            .from(notify_patron_offers::Entity)
            .and_where(notify_patron_offers::Column::NotificationType.eq(notification_type))
            .to_owned();
        let candidates: BTreeSet<i64> = crate::store::keyset::read_keyset(
            self,
            notify_destinations::Entity::find()
                .filter(notify_destinations::Column::Kind.eq("personal"))
                .filter(notify_destinations::Column::PausedAt.is_null())
                .filter(notify_destinations::Column::PluginInstanceId.in_subquery(offered)),
            &[notify_destinations::Column::Id],
        )
        .await?
        .into_iter()
        .filter_map(|row| row.user_id)
        .collect();
        let mut reached = Vec::new();
        for patron in candidates {
            if !self
                .patron_targets(patron, notification_type)
                .await?
                .is_empty()
            {
                reached.push(patron);
            }
        }
        Ok(reached)
    }

    /// Whether patron `patron` asked for a type that is off until they do
    /// ([`crate::notifications::is_asked_for`]): they turned it on, or
    /// chose nothing and it goes to an address of theirs by default, paused
    /// or not.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub async fn patron_asked_for(&self, patron: i64, notification_type: &str) -> Result<bool> {
        let choice = notify_patron_prefs::Entity::find()
            .filter(notify_patron_prefs::Column::UserId.eq(patron))
            .filter(notify_patron_prefs::Column::NotificationType.eq(notification_type))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match choice {
            Some(choice) => Ok(choice.enabled != 0),
            None => self.reached_by_default(patron, notification_type).await,
        }
    }

    /// Whether patron `patron` has an address on a notifier that offers
    /// `notification_type` by default. A paused address counts: a pause
    /// holds messages back, and is no answer about what the patron wants.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    async fn reached_by_default(&self, patron: i64, notification_type: &str) -> Result<bool> {
        let defaults: BTreeSet<String> = self
            .offers_open_to(patron, notification_type)
            .await?
            .into_iter()
            .filter(|offer| offer.default_on)
            .map(|offer| offer.plugin_instance_id)
            .collect();
        if defaults.is_empty() {
            return Ok(false);
        }
        let addresses = crate::store::keyset::read_keyset(
            self,
            notify_destinations::Entity::find()
                .filter(notify_destinations::Column::UserId.eq(patron))
                .filter(notify_destinations::Column::Kind.eq("personal")),
            &[notify_destinations::Column::Id],
        )
        .await?;
        Ok(addresses
            .iter()
            .any(|address| defaults.contains(&address.plugin_instance_id)))
    }

    /// The active destinations the routing rules pick for `new`, each once,
    /// and whether an "In app" route puts it in the staff inbox.
    ///
    /// # Errors
    ///
    /// An error when a read fails, and [`LibraryError::Conflict`] when route
    /// replacements kept landing between the reads.
    async fn route_targets(&self, new: &NewNotification) -> Result<RouteTargets> {
        let mut out: BTreeMap<String, Destination> = BTreeMap::new();
        let mut staff_inbox = false;
        match (new.audience, new.patron) {
            (NotificationAudience::Operational, _) => {
                // The channel routes and the In app route are two reads. A
                // replacement writes both, and a fresh revision, in one
                // batch; the revision is read before and after them, and
                // equal revisions (never reused) mean no replacement landed
                // between the reads. Routing follows one complete
                // configuration: after three tries that each saw a
                // replacement, the notification is refused rather than
                // routed by a mixed pair.
                let read_revision = || {
                    notify_route_revisions::Entity::find_by_id(new.notification_type.clone())
                        .one(&self.db)
                };
                let mut attempt = 0;
                let (routes, in_app) = loop {
                    attempt += 1;
                    let before = read_revision().await.map_err(LibraryError::Orm)?;
                    let routes = crate::store::keyset::read_keyset(
                        self,
                        notify_routes::Entity::find().filter(
                            notify_routes::Column::NotificationType.eq(&new.notification_type),
                        ),
                        &[notify_routes::Column::DestinationId],
                    )
                    .await?;
                    let in_app =
                        notify_inbox_routes::Entity::find_by_id(new.notification_type.clone())
                            .one(&self.db)
                            .await
                            .map_err(LibraryError::Orm)?;
                    let after = read_revision().await.map_err(LibraryError::Orm)?;
                    if before == after {
                        break (routes, in_app);
                    }
                    if attempt >= 3 {
                        return Err(LibraryError::Conflict(
                            "the notification routes changed while this notification was routed"
                                .into(),
                        ));
                    }
                };
                let reaches = |min: &str| {
                    NotificationSeverity::from_wire_name(min)
                        .is_some_and(|min| severity_reaches(new.severity, min))
                };
                let wanted: Vec<String> = routes
                    .into_iter()
                    .filter(|r| reaches(&r.min_severity))
                    .map(|r| r.destination_id)
                    .collect();
                staff_inbox = in_app.is_some_and(|r| reaches(&r.min_severity));
                if !wanted.is_empty() {
                    for row in super::library_model::find_chunked::<notify_destinations::Entity, _>(
                        self,
                        &wanted,
                        |chunk| {
                            notify_destinations::Entity::find()
                                .filter(notify_destinations::Column::Id.is_in(chunk.to_vec()))
                                .filter(notify_destinations::Column::Kind.eq("channel"))
                                .filter(notify_destinations::Column::PausedAt.is_null())
                        },
                    )
                    .await?
                    {
                        let dest = destination(row)?;
                        out.insert(dest.id.clone(), dest);
                    }
                }
            }
            (NotificationAudience::Patron, Some(patron)) => {
                let picked = self.patron_targets(patron, &new.notification_type).await?;
                for row in super::library_model::find_chunked::<notify_destinations::Entity, _>(
                    self,
                    &picked,
                    |chunk| {
                        notify_destinations::Entity::find()
                            .filter(notify_destinations::Column::Id.is_in(chunk.to_vec()))
                            .filter(notify_destinations::Column::PausedAt.is_null())
                    },
                )
                .await?
                {
                    let dest = destination(row)?;
                    out.insert(dest.id.clone(), dest);
                }
            }
            // `check` refuses a patron audience without a patron; account
            // mail is enqueued by its own flow, not routed.
            (NotificationAudience::Patron, None) | (NotificationAudience::Account, _) => {}
        }
        Ok(RouteTargets {
            destinations: out.into_values().collect(),
            staff_inbox,
            chosen_by: new
                .patron
                .filter(|_| new.audience == NotificationAudience::Patron),
        })
    }

    /// Fails with [`LibraryError::NotFound`] unless user `id` exists.
    async fn require_user(&self, id: i64) -> Result<()> {
        let found = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match found {
            Some(_) => Ok(()),
            None => Err(LibraryError::not_found(EntityKind::User, id)),
        }
    }

    /// Whether user `user_id` holds store account (`plugin_key`,
    /// `account_id`) through one of their linked identities: the check a
    /// plugin's patron raise must pass inside its invocation's account
    /// scope.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub async fn user_holds_account(
        &self,
        user_id: i64,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<bool> {
        // One `EXISTS` over the patron's identities and their links, so
        // the check reads one row however many identities the patron has
        // (#1276).
        let link = account_links::Entity::find()
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .filter(
                account_links::Column::IdentityId.in_subquery(
                    sea_orm::sea_query::Query::select()
                        .column(portal_identities::Column::Id)
                        .from(portal_identities::Entity)
                        .and_where(portal_identities::Column::UserId.eq(user_id))
                        .to_owned(),
                ),
            )
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(link.is_some())
    }

    /// The notifications with the given ids, read in chunks that fit the
    /// backend's bind and result limits.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    async fn notifications_by_id(&self, ids: &[String]) -> Result<Vec<notifications::Model>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        super::library_model::find_chunked::<notifications::Entity, _>(self, ids, |chunk| {
            notifications::Entity::find().filter(notifications::Column::Id.is_in(chunk.to_vec()))
        })
        .await
    }

    /// Enqueues the `notify_send` job of one delivery and records its id.
    ///
    /// # Returns
    ///
    /// The job id, or `None` when the queue is full (the sweep tries again).
    ///
    /// # Errors
    ///
    /// An error when the enqueue or the write fails.
    pub async fn enqueue_notify_send(
        &self,
        delivery: &PendingDelivery,
        limits: NotifyQueueLimits,
    ) -> Result<Option<String>> {
        let outcome = self
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::NotifySend,
                payload: JobPayload {
                    plugin_instance_id: Some(delivery.plugin_instance_id.clone()),
                    requires: vec![delivery.plugin_instance_id.clone()],
                    trigger: JobTrigger::Scheduler,
                    notify_delivery: Some(delivery.id.clone()),
                    ..JobPayload::default()
                },
                priority: 0,
                max_attempts: limits.max_attempts.max(1),
                max_pending: limits.max_pending,
                run_after: None,
            })
            .await?;
        let job_id = match outcome {
            EnqueueOutcome::Created { id } | EnqueueOutcome::Duplicate { existing_id: id } => id,
            EnqueueOutcome::QueueFull => return Ok(None),
        };
        // A fresh operation id: the first enqueue and a sweep can both link
        // the same job, and the second write must not be refused as a
        // reused operation with another request.
        self.execute_host_batch(batch::request(
            &format!("notify-job-{}-{}", delivery.id, uuid::Uuid::new_v4()),
            vec![batch::exec(
                "UPDATE notify_deliveries SET job_id = ?, updated_at = ? \
                 WHERE id = ? AND state = 'pending'",
                vec![
                    batch::text(&job_id),
                    batch::text(&super::now_str()),
                    batch::text(&delivery.id),
                ],
            )],
        ))
        .await?;
        Ok(Some(job_id))
    }

    /// Pending deliveries no send job was recorded for, oldest first: the
    /// ones whose enqueue failed or found the queue full.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn unscheduled_notify_deliveries(&self, limit: u64) -> Result<Vec<PendingDelivery>> {
        Ok(notify_deliveries::Entity::find()
            .filter(notify_deliveries::Column::State.eq(DeliveryState::Pending.as_str()))
            .filter(notify_deliveries::Column::JobId.is_null())
            .order_by_asc(notify_deliveries::Column::CreatedAt)
            .order_by_asc(notify_deliveries::Column::Id)
            .limit(page(limit).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| PendingDelivery {
                id: row.id,
                plugin_instance_id: row.plugin_instance_id,
            })
            .collect())
    }

    /// Drops pending deliveries whose send job ended without recording a
    /// result (an operator cancelled it, or it failed on a host error), so
    /// the sweep does not send them again behind the operator's back and
    /// the delivery log says what happened.
    ///
    /// # Returns
    ///
    /// How many deliveries were dropped.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn drop_orphaned_notify_deliveries(&self) -> Result<u64> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-orphans-{}", uuid::Uuid::new_v4()),
                {
                    let now = super::now_str();
                    let orphaned = "job_id IS NOT NULL AND job_id NOT IN \
                                    (SELECT id FROM jobs WHERE state IN ('pending', 'running'))";
                    let mut statements = keep_sent(orphaned, &[], Keep::AS_IS, &now, None);
                    statements.push(batch::exec(
                        &format!(
                            "UPDATE notify_deliveries SET state = 'dropped', \
                             reason = 'the send job ended without a result', updated_at = ? \
                             WHERE state = 'pending' AND {orphaned}"
                        ),
                        vec![batch::text(&now)],
                    ));
                    statements
                },
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 2))
    }

    /// One page of send jobs still pending although they have been ready
    /// to run since before `ready_before`, with the pending delivery and
    /// notifier instance of each when it still has one. Whether a job is
    /// stalled or only waiting behind other work depends on whether its
    /// notifier runs anywhere, which the caller decides.
    ///
    /// Pending send jobs are walked by id, `after` the last id of the
    /// previous page (`None` for the first), at most `limit` rows a page;
    /// the second value is the cursor of the next page, `None` after the
    /// last. Only the id, readiness, lease generation and dedup key columns
    /// are read, so a page stays narrow under the database's result-size
    /// cap, and a page the database still refuses for its size is read
    /// again at half the rows. Readiness is compared here rather than in
    /// SQL because stored timestamps carry a varying number of fractional
    /// digits, so they do not order as text.
    ///
    /// The delivery comes from the job's dedup key (it names the delivery
    /// the job was enqueued for), not from the delivery's `job_id`, so a
    /// job whose link write failed is still matched with its delivery.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub async fn stalled_notify_sends(
        &self,
        ready_before: DateTime<Utc>,
        after: Option<&str>,
        limit: u64,
    ) -> Result<(Vec<StalledSend>, Option<String>)> {
        /// The columns of a pending send job the stall check needs.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct PendingSendRow {
            /// Job id.
            id: String,
            /// When the job became ready to run, as stored.
            run_after: String,
            /// Lease generation when read.
            lease_generation: i64,
            /// Dedup key; names the delivery the job sends.
            dedup_key: Option<String>,
            /// The job's payload; read only for a reset request, whose
            /// notifier is named there rather than by a delivery or mail.
            payload: String,
        }
        let mut rows = page(limit).min(self.result_row_cap());
        let page_rows = loop {
            let mut query = jobs::Entity::find()
                .select_only()
                .column(jobs::Column::Id)
                .column(jobs::Column::RunAfter)
                .column(jobs::Column::LeaseGeneration)
                .column(jobs::Column::DedupKey)
                .column(jobs::Column::Payload)
                .filter(jobs::Column::Kind.eq(JobKind::NotifySend.as_str()))
                .filter(jobs::Column::State.eq(JobState::Pending.as_str()));
            if let Some(after) = after {
                query = query.filter(jobs::Column::Id.gt(after));
            }
            match query
                .order_by_asc(jobs::Column::Id)
                .limit(rows)
                .into_model::<PendingSendRow>()
                .all(&self.db)
                .await
            {
                Ok(found) => break found,
                Err(err)
                    if rows > 1
                        && bookclerk_plugin_abi::LimitExceeded::from_message(&err.to_string())
                            .is_some() =>
                {
                    rows /= 2;
                }
                Err(err) => return Err(LibraryError::Orm(err)),
            }
        };
        let next = if u64::try_from(page_rows.len()).unwrap_or(u64::MAX) < rows {
            None
        } else {
            page_rows.last().map(|row| row.id.clone())
        };
        let stalled: Vec<PendingSendRow> = page_rows
            .into_iter()
            .filter(|job| {
                DateTime::parse_from_rfc3339(&job.run_after)
                    .is_ok_and(|ready| ready.with_timezone(&Utc) < ready_before)
            })
            .collect();
        if stalled.is_empty() {
            return Ok((Vec::new(), next));
        }
        let prefix = crate::models::notify_send_dedup_key("");
        let delivery_ids: Vec<String> = stalled
            .iter()
            .filter_map(|job| job.dedup_key.as_deref()?.strip_prefix(prefix.as_str()))
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let deliveries: BTreeMap<String, notify_deliveries::Model> =
            super::library_model::find_chunked::<notify_deliveries::Entity, _>(
                self,
                &delivery_ids,
                |chunk| {
                    notify_deliveries::Entity::find()
                        .filter(notify_deliveries::Column::Id.is_in(chunk.to_vec()))
                        .filter(
                            notify_deliveries::Column::State.eq(DeliveryState::Pending.as_str()),
                        )
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id.clone(), row))
            .collect();
        let reset_prefix = crate::models::password_reset_request_dedup_key("");
        let mail_prefix = crate::models::account_mail_dedup_key("");
        let mail_ids: Vec<String> = stalled
            .iter()
            .filter_map(|job| job.dedup_key.as_deref()?.strip_prefix(mail_prefix.as_str()))
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mails: BTreeMap<String, crate::entities::account_mail::Model> =
            super::library_model::find_chunked::<crate::entities::account_mail::Entity, _>(
                self,
                &mail_ids,
                |chunk| {
                    crate::entities::account_mail::Entity::find()
                        .filter(crate::entities::account_mail::Column::Id.is_in(chunk.to_vec()))
                        .filter(
                            crate::entities::account_mail::Column::State
                                .eq(DeliveryState::Pending.as_str()),
                        )
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id.clone(), row))
            .collect();
        Ok((
            stalled
                .into_iter()
                .map(|job| {
                    // A delivery linked to another job is not this job's.
                    let delivery = job
                        .dedup_key
                        .as_deref()
                        .and_then(|key| key.strip_prefix(prefix.as_str()))
                        .and_then(|id| deliveries.get(id))
                        .filter(|d| d.job_id.as_deref().is_none_or(|linked| linked == job.id));
                    // Nor is an account mail linked to another job.
                    let mail = job
                        .dedup_key
                        .as_deref()
                        .and_then(|key| key.strip_prefix(mail_prefix.as_str()))
                        .and_then(|id| mails.get(id))
                        .filter(|m| m.job_id.as_deref().is_none_or(|linked| linked == job.id));
                    // A reset request names its notifier in its payload, so
                    // the caller checks that instance before cancelling it.
                    let reset_notifier = job
                        .dedup_key
                        .as_deref()
                        .is_some_and(|key| key.starts_with(reset_prefix.as_str()))
                        .then(|| serde_json::from_str::<crate::models::JobPayload>(&job.payload))
                        .and_then(|payload| payload.ok()?.plugin_instance_id);
                    StalledSend {
                        delivery_id: delivery.map(|d| d.id.clone()),
                        account_mail_id: mail.map(|m| m.id.clone()),
                        notifier: delivery
                            .map(|d| d.plugin_instance_id.clone())
                            .or_else(|| mail.map(|m| m.plugin_instance_id.clone()))
                            .or(reset_notifier),
                        job_id: job.id,
                        run_after: job.run_after,
                        lease_generation: job.lease_generation,
                    }
                })
                .collect(),
            next,
        ))
    }

    /// Cancels one stalled send job and fails its pending delivery in a
    /// single atomic write, so a claim racing the sweep either wins (and
    /// nothing changes) or loses (and the failure is counted toward the
    /// destination's pause), and the cancel never lands without the count.
    /// A delivery whose destination is already paused is dropped instead,
    /// with no attempt or failure counted, as a send would drop it. Only
    /// call this for a job whose notifier runs nowhere; a job that is only
    /// waiting for a worker is not a notifier failure. A stalled account
    /// mail fails the same way; it has no destination to pause.
    ///
    /// # Returns
    ///
    /// What happened; [`StallOutcome::NotStalled`] when the job was
    /// claimed, retried or ended since it was read.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn fail_stalled_notify_send(
        &self,
        stalled: &StalledSend,
        reason: &str,
    ) -> Result<StallOutcome> {
        let reason = sanitize_reason(reason);
        let now = super::now_str();
        let mut statements = vec![batch::exec(
            "UPDATE jobs SET state = 'cancelled', cancel_requested = 1, \
             error_kind = 'notify_stalled', error_message = ?, lease_owner = NULL, \
             lease_expires_at = NULL, finished_at = ?, updated_at = ? \
             WHERE id = ? AND state = 'pending' AND run_after = ? AND lease_generation = ?",
            vec![
                batch::text(&reason),
                batch::text(&now),
                batch::text(&now),
                batch::text(&stalled.job_id),
                batch::text(&stalled.run_after),
                batch::int(stalled.lease_generation),
            ],
        )];
        // Each delivery write applies only when this batch's own cancel
        // took (the job now carries this commit's stamp), and only to a
        // pending delivery that is this job's: linked to it, or not linked
        // to any job yet (its link write failed).
        let gate = "EXISTS (SELECT 1 FROM jobs WHERE id = ? AND state = 'cancelled' \
                    AND error_kind = 'notify_stalled' AND updated_at = ?)";
        let ours = "state = 'pending' AND (job_id IS NULL OR job_id = ?)";
        if let Some(delivery_id) = &stalled.delivery_id {
            // One that had reached somebody already ends as that.
            statements.extend(keep_sent(
                &format!("id = ? AND (job_id IS NULL OR job_id = ?) AND {gate}"),
                &[
                    batch::text(delivery_id),
                    batch::text(&stalled.job_id),
                    batch::text(&stalled.job_id),
                    batch::text(&now),
                ],
                Keep::counting(&reason),
                &now,
                None,
            ));
            // A paused destination's delivery is dropped, as a send would
            // drop it: no attempt and no failure are counted.
            statements.push(batch::exec(
                &format!(
                    "UPDATE notify_deliveries SET state = 'dropped', reason = ?, updated_at = ? \
                     WHERE id = ? AND {ours} AND destination_id IN (SELECT id FROM \
                     notify_destinations WHERE paused_at IS NOT NULL) AND {gate}"
                ),
                vec![
                    batch::text("the destination is paused"),
                    batch::text(&now),
                    batch::text(delivery_id),
                    batch::text(&stalled.job_id),
                    batch::text(&stalled.job_id),
                    batch::text(&now),
                ],
            ));
            // The rest only sees the delivery while it is still pending,
            // so after the drop above none of it applies.
            statements.push(batch::exec(
                &format!(
                    "UPDATE notify_destinations SET failure_count = failure_count + 1, \
                     updated_at = ? WHERE paused_at IS NULL AND id IN (SELECT destination_id \
                     FROM notify_deliveries WHERE id = ? AND {ours}) AND {gate}"
                ),
                vec![
                    batch::text(&now),
                    batch::text(delivery_id),
                    batch::text(&stalled.job_id),
                    batch::text(&stalled.job_id),
                    batch::text(&now),
                ],
            ));
            statements.push(batch::exec(
                &format!(
                    "UPDATE notify_destinations SET paused_at = ?, paused_reason = ? \
                     WHERE paused_at IS NULL AND failure_count >= ? AND id IN \
                     (SELECT destination_id FROM notify_deliveries \
                     WHERE id = ? AND {ours}) AND {gate}"
                ),
                vec![
                    batch::text(&now),
                    batch::text(&reason),
                    batch::int(PAUSE_AFTER_FAILURES),
                    batch::text(delivery_id),
                    batch::text(&stalled.job_id),
                    batch::text(&stalled.job_id),
                    batch::text(&now),
                ],
            ));
            statements.push(batch::exec(
                &format!(
                    "UPDATE notify_deliveries SET state = 'failed', attempts = attempts + 1, \
                     reason = ?, updated_at = ? WHERE id = ? AND {ours} AND {gate}"
                ),
                vec![
                    batch::text(&reason),
                    batch::text(&now),
                    batch::text(delivery_id),
                    batch::text(&stalled.job_id),
                    batch::text(&stalled.job_id),
                    batch::text(&now),
                ],
            ));
        } else if let Some(mail_id) = &stalled.account_mail_id {
            for (state, extra) in [
                (DeliveryState::Ambiguous, " AND ambiguous_attempts > 0"),
                (DeliveryState::Failed, ""),
            ] {
                statements.push(batch::exec(
                    &format!(
                        "UPDATE account_mail SET state = ?, attempts = attempts + 1, \
                         reason = ?, updated_at = ? WHERE id = ? AND {ours} AND {gate}{extra}"
                    ),
                    vec![
                        batch::text(state.as_str()),
                        batch::text(&reason),
                        batch::text(&now),
                        batch::text(mail_id),
                        batch::text(&stalled.job_id),
                        batch::text(&stalled.job_id),
                        batch::text(&now),
                    ],
                ));
            }
        }
        statements.push(crate::store_support::bump_if_stamped(
            crate::store_support::LiveTopic::Jobs,
            &now,
        )?);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-stalled-{}-{}", stalled.job_id, uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, 0) != 1 {
            return Ok(StallOutcome::NotStalled);
        }
        // The statements after the cancel: two that keep a delivery that
        // reached somebody, the drop, the count, the pause, the failure.
        if stalled.delivery_id.is_some() && batch::rows_affected(&reply, 3) == 1 {
            return Ok(StallOutcome::Dropped);
        }
        if stalled.delivery_id.is_some() && batch::rows_affected(&reply, 6) == 1 {
            return Ok(StallOutcome::Failed(
                if batch::rows_affected(&reply, 5) == 1 {
                    FailureEffect::Paused
                } else {
                    FailureEffect::Counted
                },
            ));
        }
        if stalled.account_mail_id.is_some() && batch::rows_affected(&reply, 2) == 1 {
            // Account mail has no destination to pause.
            return Ok(StallOutcome::Failed(FailureEffect::Counted));
        }
        Ok(StallOutcome::Cancelled)
    }

    /// Drops a pending delivery no send job is linked to when a send job
    /// for it already ended: its enqueue succeeded but the link write did
    /// not, and the job was then cancelled or failed. Without this the
    /// sweep would queue a second send behind the operator's back, since
    /// the ended job no longer blocks a new one with the same dedup key.
    ///
    /// # Returns
    ///
    /// Whether the delivery was dropped (and must not be enqueued again).
    ///
    /// # Errors
    ///
    /// An error when the read or the batch fails.
    pub async fn drop_notify_delivery_if_job_ended(&self, delivery_id: &str) -> Result<bool> {
        let ended = jobs::Entity::find()
            .filter(jobs::Column::DedupKey.eq(crate::models::notify_send_dedup_key(delivery_id)))
            .filter(
                jobs::Column::State
                    .is_not_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
            )
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_some();
        if !ended {
            return Ok(false);
        }
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-unlinked-{delivery_id}-{}", uuid::Uuid::new_v4()),
                {
                    let now = super::now_str();
                    let id = [batch::text(delivery_id)];
                    let mut statements =
                        keep_sent("id = ? AND job_id IS NULL", &id, Keep::AS_IS, &now, None);
                    statements.push(batch::exec(
                        "UPDATE notify_deliveries SET state = 'dropped', \
                         reason = 'the send job ended without a result', updated_at = ? \
                         WHERE id = ? AND state = 'pending' AND job_id IS NULL",
                        vec![batch::text(&now), batch::text(delivery_id)],
                    ));
                    statements
                },
            ))
            .await?;
        Ok((0..3).any(|step| batch::rows_affected(&reply, step) == 1))
    }

    /// Everything the send job of `delivery_id` needs; `None` when the row
    /// is gone (pruned, or its notification or destination removed).
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored value is malformed.
    pub async fn notify_send_work(&self, delivery_id: &str) -> Result<Option<SendWork>> {
        let Some(row) = notify_deliveries::Entity::find_by_id(delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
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
        let dest = notify_destinations::Entity::find_by_id(&row.destination_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(destination)
            .transpose()?;
        let recipients = self
            .delivery_recipients(std::slice::from_ref(&row.id))
            .await?;
        let audience = parse_audience(&note.audience)?;
        Ok(Some(SendWork {
            remaining: super::notify_reports::remaining(&recipients, audience)?,
            delivery_id: row.id,
            state: parse_state(&row.state)?,
            attempts: row.attempts,
            plugin_instance_id: row.plugin_instance_id,
            notification: stored(note)?,
            destination: dest,
        }))
    }

    /// Records a send attempt the notifier asked to retry.
    ///
    /// # Returns
    ///
    /// The attempts made, this one included; `None` when the delivery was
    /// no longer pending.
    ///
    /// # Arguments
    ///
    /// * `fence` - The send job's claim; the write is skipped (and answers
    ///   as if the delivery were no longer pending) once that claim has lost
    ///   the job.
    ///
    /// # Errors
    ///
    /// An error when the batch or the read fails.
    pub async fn record_notify_retry(
        &self,
        delivery_id: &str,
        reason: &str,
        fence: Option<&JobFence>,
    ) -> Result<Option<i64>> {
        let reason = sanitize_reason(reason);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-retry-{delivery_id}-{}", uuid::Uuid::new_v4()),
                vec![fenced(
                    "UPDATE notify_deliveries SET attempts = attempts + 1, reason = ?, \
                     updated_at = ? WHERE id = ? AND state = 'pending'",
                    vec![
                        batch::text(&reason),
                        batch::text(&super::now_str()),
                        batch::text(delivery_id),
                    ],
                    fence,
                )],
            ))
            .await?;
        if batch::rows_affected(&reply, 0) != 1 {
            return Ok(None);
        }
        Ok(notify_deliveries::Entity::find_by_id(delivery_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| row.attempts))
    }

    /// Records a send the notifier refused for good (or that ran out of
    /// attempts): the delivery fails and its destination's failure count
    /// rises, pausing it at [`PAUSE_AFTER_FAILURES`]. A delivery an earlier
    /// attempt got to some recipients, or may have, ends as accepted or
    /// ambiguous instead and counts as no failure.
    ///
    /// # Returns
    ///
    /// Whether this failure paused the destination, or what the delivery
    /// was kept as; `None` when the delivery was no longer pending.
    ///
    /// # Arguments
    ///
    /// * `fence` - The send job's claim; the write is skipped (and answers
    ///   as if the delivery were no longer pending) once that claim has lost
    ///   the job.
    /// * `attempt` - Whether this answer spends an attempt of its own.
    ///
    /// # Errors
    ///
    /// An error when the batch or the read fails.
    pub async fn record_notify_failed(
        &self,
        delivery_id: &str,
        reason: &str,
        attempt: FailedAttempt,
        fence: Option<&JobFence>,
    ) -> Result<Option<FailureEffect>> {
        let reason = sanitize_reason(reason);
        let now = super::now_str();
        let spent = match attempt {
            FailedAttempt::New => 1,
            FailedAttempt::AlreadyCounted => 0,
        };
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-failed-{delivery_id}-{}", uuid::Uuid::new_v4()),
                [
                    keep_sent(
                        "id = ?",
                        &[batch::text(delivery_id)],
                        Keep {
                            reason: Some(&reason),
                            attempts: spent,
                        },
                        &now,
                        fence,
                    ),
                    vec![
                        fenced(
                            "UPDATE notify_destinations SET failure_count = failure_count + 1, \
                         updated_at = ? WHERE id IN (SELECT destination_id FROM \
                         notify_deliveries WHERE id = ? AND state = 'pending')",
                            vec![batch::text(&now), batch::text(delivery_id)],
                            fence,
                        ),
                        fenced(
                            "UPDATE notify_destinations SET paused_at = ?, paused_reason = ? \
                         WHERE paused_at IS NULL AND failure_count >= ? AND id IN \
                         (SELECT destination_id FROM notify_deliveries \
                         WHERE id = ? AND state = 'pending')",
                            vec![
                                batch::text(&now),
                                batch::text(&reason),
                                batch::int(PAUSE_AFTER_FAILURES),
                                batch::text(delivery_id),
                            ],
                            fence,
                        ),
                        fenced(
                            "UPDATE notify_deliveries SET state = 'failed', \
                         attempts = attempts + ?, reason = ?, updated_at = ? \
                         WHERE id = ? AND state = 'pending'",
                            vec![
                                batch::int(spent),
                                batch::text(&reason),
                                batch::text(&now),
                                batch::text(delivery_id),
                            ],
                            fence,
                        ),
                    ],
                ]
                .concat(),
            ))
            .await?;
        if let Some(kept) = kept(&reply) {
            return Ok(Some(FailureEffect::Kept(kept)));
        }
        if batch::rows_affected(&reply, 4) != 1 {
            return Ok(None);
        }
        Ok(Some(if batch::rows_affected(&reply, 3) == 1 {
            FailureEffect::Paused
        } else {
            FailureEffect::Counted
        }))
    }

    /// Records a delivery that was not sent (its destination is paused or
    /// gone, or its notifier instance is gone). The destination's failure
    /// count is untouched. A delivery an earlier attempt got to some
    /// recipients, or may have, ends as accepted or ambiguous instead.
    ///
    /// # Returns
    ///
    /// `false` when the delivery was no longer pending.
    ///
    /// # Arguments
    ///
    /// * `fence` - The send job's claim; the write is skipped (and answers
    ///   as if the delivery were no longer pending) once that claim has lost
    ///   the job.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn record_notify_dropped(
        &self,
        delivery_id: &str,
        reason: &str,
        fence: Option<&JobFence>,
    ) -> Result<bool> {
        let reason = sanitize_reason(reason);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-dropped-{delivery_id}-{}", uuid::Uuid::new_v4()),
                {
                    let now = super::now_str();
                    let id = [batch::text(delivery_id)];
                    let keep = Keep {
                        reason: Some(&reason),
                        attempts: 0,
                    };
                    let mut statements = keep_sent("id = ?", &id, keep, &now, fence);
                    statements.push(fenced(
                        "UPDATE notify_deliveries SET state = 'dropped', reason = ?, \
                         updated_at = ? WHERE id = ? AND state = 'pending'",
                        vec![
                            batch::text(&reason),
                            batch::text(&now),
                            batch::text(delivery_id),
                        ],
                        fence,
                    ));
                    statements
                },
            ))
            .await?;
        Ok((0..3).any(|step| batch::rows_affected(&reply, step) == 1))
    }

    /// Creates a destination.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a bad label, a channel with an owner or
    /// an address, a personal destination without an owner, or one past
    /// the owner's [`MAX_ROUTES_PER_TYPE`] addresses;
    /// [`LibraryError::NotFound`] when the owner does not exist; an error
    /// when the library key that seals a personal address is unavailable or
    /// the batch fails.
    pub async fn create_notify_destination(&self, new: &NewDestination) -> Result<Destination> {
        check_label(&new.label)?;
        if new.plugin_instance_id.trim().is_empty() {
            return Err(LibraryError::Invalid(
                "a destination names its notifier instance".into(),
            ));
        }
        let owner = match (new.kind, new.user_id) {
            (DestinationKind::Channel, None) if new.address_json.is_empty() => None,
            (DestinationKind::Channel, _) => {
                return Err(LibraryError::Invalid(
                    "a channel destination has no owner and no address".into(),
                ));
            }
            (DestinationKind::Personal, Some(user)) => {
                self.require_user(user).await?;
                Some(user)
            }
            (DestinationKind::Personal, None) => {
                return Err(LibraryError::Invalid(
                    "a personal destination belongs to a patron".into(),
                ));
            }
        };
        let too_long = |what: &str, len: usize, max: usize| {
            LibraryError::Invalid(format!(
                "the {what} is {len} bytes; this library stores at most {max}"
            ))
        };
        let max = crate::notifications::MAX_ADDRESS_BYTES;
        if new.address_json.len() > max {
            return Err(too_long("address", new.address_json.len(), max));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let address = owner
            .map(|user| SealedAddress::seal(&new.address_json, &id, &new.plugin_instance_id, user))
            .transpose()?;
        // A stored address must read back on every database: refuse one
        // past the advertised cell limit instead of storing a row that
        // later reads fail on. Zero means the database advertises none.
        let cell_cap = usize::try_from(self.db_capabilities().max_cell_bytes).unwrap_or(0);
        if let Some(sealed) = &address {
            if cell_cap > 0 && sealed.sealed.len() > cell_cap {
                return Err(too_long("sealed address", sealed.sealed.len(), cell_cap));
            }
        }
        let now = super::now_str();
        // A patron's default fanout is every one of their addresses on a
        // default-on notifier, written in the routing batch with the
        // notification and inbox rows: the cap keeps that batch within the
        // strictest database's statement limit. The count is part of the
        // insert, so two requests racing for the last slot cannot both
        // take it. A channel's owner is NULL, which no count matches.
        //
        // Under PostgreSQL `READ COMMITTED` two inserts could still both
        // count 31, so a personal address first takes its owner's `users`
        // row lock with a no-op update: the second request's count then
        // runs after the first committed (#1271).
        let mut statements = Vec::new();
        if let Some(user) = new.user_id {
            statements.push(batch::exec(
                "UPDATE users SET updated_at = updated_at WHERE id = ?",
                vec![batch::int(user)],
            ));
        }
        let insert_index = statements.len();
        statements.push(batch::exec(
            "INSERT INTO notify_destinations (id, plugin_instance_id, kind, user_id, \
                     label, address_sealed, address_nonce, failure_count, created_at, updated_at) \
                     SELECT ?, ?, ?, ?, ?, ?, ?, 0, ?, ? WHERE ? = 'channel' OR \
                     (SELECT COUNT(*) FROM notify_destinations \
                     WHERE kind = 'personal' AND user_id = ?) < ?",
            vec![
                batch::text(&id),
                batch::text(&new.plugin_instance_id),
                batch::text(new.kind.as_str()),
                batch::int_opt(new.user_id),
                batch::text(new.label.trim()),
                batch::text(address.as_ref().map_or("", |a| a.sealed.as_str())),
                batch::text(address.as_ref().map_or("", |a| a.nonce.as_str())),
                batch::text(&now),
                batch::text(&now),
                batch::text(new.kind.as_str()),
                batch::int_opt(new.user_id),
                batch::int(i64::try_from(MAX_ROUTES_PER_TYPE).unwrap_or(i64::MAX)),
            ],
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-destination-{id}"),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, insert_index) != 1 {
            return Err(LibraryError::Invalid(format!(
                "a patron keeps at most {MAX_ROUTES_PER_TYPE} notification addresses"
            )));
        }
        // Built from what was written rather than read back, so a failed
        // read after the commit cannot answer an error for a destination
        // that exists (and invite a retry that makes a second one).
        Ok(Destination {
            id,
            plugin_instance_id: new.plugin_instance_id.clone(),
            kind: new.kind,
            user_id: new.user_id,
            label: new.label.trim().to_string(),
            address,
            failure_count: 0,
            paused_at: None,
            paused_reason: None,
            created_at: now,
        })
    }

    /// One destination by id.
    ///
    /// # Errors
    ///
    /// An error when the read fails or the row is malformed.
    pub async fn notify_destination(&self, id: &str) -> Result<Option<Destination>> {
        notify_destinations::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(destination)
            .transpose()
    }

    /// Every library channel, oldest first.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn notify_channels(&self) -> Result<Vec<Destination>> {
        crate::store::keyset::read_keyset(
            self,
            notify_destinations::Entity::find()
                .filter(notify_destinations::Column::Kind.eq(DestinationKind::Channel.as_str())),
            &[
                notify_destinations::Column::CreatedAt,
                notify_destinations::Column::Id,
            ],
        )
        .await?
        .into_iter()
        .map(destination)
        .collect()
    }

    /// One patron's personal destinations, oldest first.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn personal_destinations(&self, user_id: i64) -> Result<Vec<Destination>> {
        crate::store::keyset::read_keyset(
            self,
            notify_destinations::Entity::find()
                .filter(notify_destinations::Column::Kind.eq(DestinationKind::Personal.as_str()))
                .filter(notify_destinations::Column::UserId.eq(user_id)),
            &[
                notify_destinations::Column::CreatedAt,
                notify_destinations::Column::Id,
            ],
        )
        .await?
        .into_iter()
        .map(destination)
        .collect()
    }

    /// Renames a destination.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a bad label;
    /// [`LibraryError::NotFound`] when the destination does not exist.
    pub async fn rename_notify_destination(&self, id: &str, label: &str) -> Result<()> {
        check_label(label)?;
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-rename-{id}-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE notify_destinations SET label = ?, updated_at = ? WHERE id = ?",
                    vec![
                        batch::text(label.trim()),
                        batch::text(&super::now_str()),
                        batch::text(id),
                    ],
                )],
            ))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            return Err(LibraryError::not_found(EntityKind::NotifyDestination, id));
        }
        Ok(())
    }

    /// Resumes a paused destination and clears its failure count. A later
    /// report about a message sent before this does not pause it again.
    ///
    /// # Errors
    ///
    /// [`LibraryError::NotFound`] when the destination does not exist.
    pub async fn resume_notify_destination(&self, id: &str) -> Result<()> {
        let now = super::now_str();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-resume-{id}-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE notify_destinations SET paused_at = NULL, paused_reason = NULL, \
                     failure_count = 0, resumed_at = ?, updated_at = ? WHERE id = ?",
                    vec![batch::text(&now), batch::text(&now), batch::text(id)],
                )],
            ))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            return Err(LibraryError::not_found(EntityKind::NotifyDestination, id));
        }
        Ok(())
    }

    /// Deletes a destination with its routes, patron targets and delivery
    /// log rows.
    ///
    /// # Errors
    ///
    /// [`LibraryError::NotFound`] when the destination does not exist.
    pub async fn delete_notify_destination(&self, id: &str) -> Result<()> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-delete-{id}-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                        "DELETE FROM notify_routes WHERE destination_id = ?",
                        vec![batch::text(id)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_patron_targets WHERE destination_id = ?",
                        vec![batch::text(id)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_delivery_recipients WHERE delivery_id IN \
                         (SELECT id FROM notify_deliveries WHERE destination_id = ?)",
                        vec![batch::text(id)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_deliveries WHERE destination_id = ?",
                        vec![batch::text(id)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_destinations WHERE id = ?",
                        vec![batch::text(id)],
                    ),
                ],
            ))
            .await?;
        if batch::rows_affected(&reply, 4) == 0 {
            return Err(LibraryError::not_found(EntityKind::NotifyDestination, id));
        }
        Ok(())
    }

    /// Every operational route, by type; an "In app" route comes first in
    /// its type's list under [`IN_APP_DESTINATION`].
    ///
    /// # Errors
    ///
    /// An error when the read fails or a stored severity is malformed.
    pub async fn notify_routes(&self) -> Result<BTreeMap<String, Vec<Route>>> {
        let mut out: BTreeMap<String, Vec<Route>> = BTreeMap::new();
        for row in crate::store::keyset::read_keyset(
            self,
            notify_routes::Entity::find(),
            &[
                notify_routes::Column::NotificationType,
                notify_routes::Column::DestinationId,
            ],
        )
        .await?
        {
            out.entry(row.notification_type).or_default().push(Route {
                destination_id: row.destination_id,
                min_severity: parse_severity(&row.min_severity)?,
            });
        }
        for row in crate::store::keyset::read_keyset(
            self,
            notify_inbox_routes::Entity::find(),
            &[notify_inbox_routes::Column::NotificationType],
        )
        .await?
        {
            // The built-in target leads its type's list.
            out.entry(row.notification_type).or_default().insert(
                0,
                Route {
                    destination_id: IN_APP_DESTINATION.to_owned(),
                    min_severity: parse_severity(&row.min_severity)?,
                },
            );
        }
        Ok(out)
    }

    /// Replaces the routes of one operational type. A route to
    /// [`IN_APP_DESTINATION`] is the staff inbox, not a stored destination.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for too many routes, a repeated destination
    /// or one that is not a channel; [`LibraryError::NotFound`] when a
    /// destination does not exist.
    pub async fn set_notify_routes(&self, notification_type: &str, routes: &[Route]) -> Result<()> {
        if routes.len() > MAX_ROUTES_PER_TYPE {
            return Err(LibraryError::Invalid(format!(
                "a type has at most {MAX_ROUTES_PER_TYPE} routes"
            )));
        }
        let mut seen = BTreeSet::new();
        for route in routes {
            if !seen.insert(route.destination_id.as_str()) {
                return Err(LibraryError::Invalid(format!(
                    "destination {} is routed twice",
                    route.destination_id
                )));
            }
            if route.destination_id == IN_APP_DESTINATION {
                continue;
            }
            let dest = self
                .notify_destination(&route.destination_id)
                .await?
                .ok_or_else(|| {
                    LibraryError::not_found(EntityKind::NotifyDestination, &route.destination_id)
                })?;
            if dest.kind != DestinationKind::Channel {
                return Err(LibraryError::Invalid(format!(
                    "destination {} is personal; routes go to channels",
                    dest.id
                )));
            }
        }
        let now = super::now_str();
        let mut statements = vec![
            batch::exec(
                "DELETE FROM notify_route_revisions WHERE notification_type = ?",
                vec![batch::text(notification_type)],
            ),
            batch::exec(
                "INSERT INTO notify_route_revisions (notification_type, revision) VALUES (?, ?)",
                vec![
                    batch::text(notification_type),
                    batch::text(&uuid::Uuid::new_v4().to_string()),
                ],
            ),
            batch::exec(
                "DELETE FROM notify_routes WHERE notification_type = ?",
                vec![batch::text(notification_type)],
            ),
            batch::exec(
                "DELETE FROM notify_inbox_routes WHERE notification_type = ?",
                vec![batch::text(notification_type)],
            ),
        ];
        for route in routes {
            if route.destination_id == IN_APP_DESTINATION {
                statements.push(batch::exec(
                    "INSERT INTO notify_inbox_routes (notification_type, min_severity, \
                     created_at) VALUES (?, ?, ?)",
                    vec![
                        batch::text(notification_type),
                        batch::text(route.min_severity.wire_name()),
                        batch::text(&now),
                    ],
                ));
                continue;
            }
            statements.push(batch::exec(
                "INSERT INTO notify_routes (notification_type, destination_id, min_severity, \
                 created_at) VALUES (?, ?, ?, ?)",
                vec![
                    batch::text(notification_type),
                    batch::text(&route.destination_id),
                    batch::text(route.min_severity.wire_name()),
                    batch::text(&now),
                ],
            ));
        }
        self.execute_host_batch(batch::request(
            &format!("notify-routes-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Every patron offer, by type.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn patron_offers(&self) -> Result<BTreeMap<String, Vec<PatronOffer>>> {
        let mut out: BTreeMap<String, Vec<PatronOffer>> = BTreeMap::new();
        for row in crate::store::keyset::read_keyset(
            self,
            notify_patron_offers::Entity::find(),
            &[
                notify_patron_offers::Column::NotificationType,
                notify_patron_offers::Column::PluginInstanceId,
            ],
        )
        .await?
        {
            out.entry(row.notification_type.clone())
                .or_default()
                .push(patron_offer(row)?);
        }
        Ok(out)
    }

    /// Replaces the instances offered to patrons for one patron type.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for too many offers, a repeated instance or
    /// an offer to a role below the type's
    /// [`lowest_role`](crate::notifications::lowest_role).
    pub async fn set_patron_offers(
        &self,
        notification_type: &str,
        offers: &[PatronOffer],
    ) -> Result<()> {
        if offers.len() > MAX_ROUTES_PER_TYPE {
            return Err(LibraryError::Invalid(format!(
                "a type has at most {MAX_ROUTES_PER_TYPE} offers"
            )));
        }
        let mut seen = BTreeSet::new();
        for offer in offers {
            if offer.plugin_instance_id.trim().is_empty()
                || !seen.insert(offer.plugin_instance_id.as_str())
            {
                return Err(LibraryError::Invalid(format!(
                    "instance `{}` is empty or offered twice",
                    offer.plugin_instance_id
                )));
            }
            let lowest = crate::notifications::lowest_role(notification_type);
            if !offer.min_role.reaches(lowest) {
                return Err(LibraryError::Invalid(format!(
                    "`{notification_type}` is never offered below the {lowest} role"
                )));
            }
        }
        let now = super::now_str();
        let mut statements = vec![batch::exec(
            "DELETE FROM notify_patron_offers WHERE notification_type = ?",
            vec![batch::text(notification_type)],
        )];
        for offer in offers {
            statements.push(batch::exec(
                "INSERT INTO notify_patron_offers (notification_type, plugin_instance_id, \
                 default_on, min_role, created_at) VALUES (?, ?, ?, ?, ?)",
                vec![
                    batch::text(notification_type),
                    batch::text(&offer.plugin_instance_id),
                    batch::int(i64::from(offer.default_on)),
                    batch::text(offer.min_role.as_str()),
                    batch::text(&now),
                ],
            ));
        }
        self.execute_host_batch(batch::request(
            &format!("notify-offers-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// One patron's choices, by type.
    ///
    /// # Errors
    ///
    /// An error when a read fails.
    pub async fn patron_choices(&self, user_id: i64) -> Result<Vec<PatronChoice>> {
        let mut targets: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in crate::store::keyset::read_keyset(
            self,
            notify_patron_targets::Entity::find()
                .filter(notify_patron_targets::Column::UserId.eq(user_id)),
            &[
                notify_patron_targets::Column::NotificationType,
                notify_patron_targets::Column::DestinationId,
            ],
        )
        .await?
        {
            targets
                .entry(row.notification_type)
                .or_default()
                .push(row.destination_id);
        }
        Ok(crate::store::keyset::read_keyset(
            self,
            notify_patron_prefs::Entity::find()
                .filter(notify_patron_prefs::Column::UserId.eq(user_id)),
            &[notify_patron_prefs::Column::NotificationType],
        )
        .await?
        .into_iter()
        .map(|row| PatronChoice {
            destination_ids: targets.remove(&row.notification_type).unwrap_or_default(),
            notification_type: row.notification_type,
            enabled: row.enabled != 0,
        })
        .collect())
    }

    /// Stores one patron's choice for one patron type, replacing the last.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for too many or repeated destinations, or,
    /// when the choice is enabled, one on a notifier not offered for the
    /// type;
    /// [`LibraryError::NotFound`] when a destination does not exist.
    pub async fn set_patron_choice(&self, user_id: i64, choice: &PatronChoice) -> Result<()> {
        if choice.destination_ids.len() > MAX_ROUTES_PER_TYPE {
            return Err(LibraryError::Invalid(format!(
                "a type goes to at most {MAX_ROUTES_PER_TYPE} destinations"
            )));
        }
        // Only a notifier offered for the type can carry it: routing skips
        // any other, so such a pick would quietly leave the inbox alone.
        let offered: BTreeSet<String> = self
            .offers_open_to(user_id, &choice.notification_type)
            .await?
            .into_iter()
            .map(|o| o.plugin_instance_id)
            .collect();
        let mut seen = BTreeSet::new();
        for id in &choice.destination_ids {
            if !seen.insert(id.as_str()) {
                return Err(LibraryError::Invalid(format!(
                    "destination {id} is chosen twice"
                )));
            }
            let dest = self
                .notify_destination(id)
                .await?
                .ok_or_else(|| LibraryError::not_found(EntityKind::NotifyDestination, id))?;
            if dest.kind != DestinationKind::Personal || dest.user_id != Some(user_id) {
                // Someone else's destination answers like a missing one.
                return Err(LibraryError::not_found(EntityKind::NotifyDestination, id));
            }
            if choice.enabled && !offered.contains(&dest.plugin_instance_id) {
                return Err(LibraryError::Invalid(format!(
                    "destination {id} is on a notifier not offered for `{}`",
                    choice.notification_type
                )));
            }
        }
        let now = super::now_str();
        let mut statements = vec![
            lock_patron_choices(user_id),
            batch::exec(
                "DELETE FROM notify_patron_targets WHERE user_id = ? AND notification_type = ?",
                vec![batch::int(user_id), batch::text(&choice.notification_type)],
            ),
            batch::exec(
                "DELETE FROM notify_patron_prefs WHERE user_id = ? AND notification_type = ?",
                vec![batch::int(user_id), batch::text(&choice.notification_type)],
            ),
            batch::exec(
                "INSERT INTO notify_patron_prefs (user_id, notification_type, enabled, \
                 updated_at) VALUES (?, ?, ?, ?)",
                vec![
                    batch::int(user_id),
                    batch::text(&choice.notification_type),
                    batch::int(i64::from(choice.enabled)),
                    batch::text(&now),
                ],
            ),
        ];
        for id in &choice.destination_ids {
            statements.push(batch::exec(
                "INSERT INTO notify_patron_targets (user_id, notification_type, destination_id) \
                 VALUES (?, ?, ?)",
                vec![
                    batch::int(user_id),
                    batch::text(&choice.notification_type),
                    batch::text(id),
                ],
            ));
        }
        self.execute_host_batch(batch::request(
            &format!("notify-choice-{user_id}-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Drops one patron's choice for a type, so the defaults apply again.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn clear_patron_choice(&self, user_id: i64, notification_type: &str) -> Result<()> {
        self.execute_host_batch(batch::request(
            &format!("notify-choice-clear-{user_id}-{}", uuid::Uuid::new_v4()),
            vec![
                lock_patron_choices(user_id),
                batch::exec(
                    "DELETE FROM notify_patron_targets WHERE user_id = ? \
                     AND notification_type = ?",
                    vec![batch::int(user_id), batch::text(notification_type)],
                ),
                batch::exec(
                    "DELETE FROM notify_patron_prefs WHERE user_id = ? AND notification_type = ?",
                    vec![batch::int(user_id), batch::text(notification_type)],
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Turns one patron notification type off at one of the patron's
    /// personal addresses: the one-click unsubscribe write (RFC 8058).
    ///
    /// One atomic batch, so it is safe to repeat and to race with the
    /// patron's own saves:
    ///
    /// 1. With no saved choice for the type (the defaults apply), it saves
    ///    the defaults as a choice: on, to every personal address of the
    ///    patron on a default-on notifier for the type.
    /// 2. It removes the address from the choice and stamps the choice's
    ///    `updated_at`, so a router paging the addresses meanwhile restarts.
    /// 3. It drops the address's pending deliveries of that type.
    ///
    /// The patron's other addresses and types keep what they had, and the
    /// patron can turn the address back on in their settings.
    ///
    /// # Arguments
    ///
    /// * `scope` - The patron, address and type an unsubscribe token names.
    ///
    /// # Returns
    ///
    /// False, with nothing written, when the address is gone or is not that
    /// patron's personal address.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn unsubscribe_patron_address(
        &self,
        scope: &crate::unsubscribe::UnsubscribeScope,
    ) -> Result<bool> {
        let destination = scope.destination_id.to_string();
        let owned = self
            .notify_destination(&destination)
            .await?
            .is_some_and(|d| {
                d.kind == DestinationKind::Personal && d.user_id == Some(scope.patron)
            });
        if !owned {
            return Ok(false);
        }
        let patron = scope.patron;
        let kind = scope.notification_type.as_str();
        let now = super::now_str();
        let owns = "EXISTS (SELECT 1 FROM notify_destinations \
                    WHERE id = ? AND user_id = ? AND kind = 'personal')";
        let no_choice = "NOT EXISTS (SELECT 1 FROM notify_patron_prefs \
                         WHERE user_id = ? AND notification_type = ?)";
        self.execute_host_batch(batch::request(
            &format!("notify-unsubscribe-{patron}-{}", uuid::Uuid::new_v4()),
            vec![
                lock_patron_choices(patron),
                batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO notify_patron_targets \
                         (user_id, notification_type, destination_id) \
                         SELECT ?, ?, id FROM notify_destinations \
                         WHERE user_id = ? AND kind = 'personal' AND id <> ? \
                         AND plugin_instance_id IN (SELECT plugin_instance_id \
                           FROM notify_patron_offers \
                           WHERE notification_type = ? AND default_on = 1) \
                         AND {no_choice} AND {owns}"
                    ),
                    vec![
                        batch::int(patron),
                        batch::text(kind),
                        batch::int(patron),
                        batch::text(&destination),
                        batch::text(kind),
                        batch::int(patron),
                        batch::text(kind),
                        batch::text(&destination),
                        batch::int(patron),
                    ],
                ),
                batch::exec(
                    &format!(
                        "INSERT INTO notify_patron_prefs \
                         (user_id, notification_type, enabled, updated_at) \
                         SELECT ?, ?, 1, ? WHERE {no_choice} AND {owns}"
                    ),
                    vec![
                        batch::int(patron),
                        batch::text(kind),
                        batch::text(&now),
                        batch::int(patron),
                        batch::text(kind),
                        batch::text(&destination),
                        batch::int(patron),
                    ],
                ),
                batch::exec(
                    "DELETE FROM notify_patron_targets WHERE user_id = ? \
                     AND notification_type = ? AND destination_id = ?",
                    vec![
                        batch::int(patron),
                        batch::text(kind),
                        batch::text(&destination),
                    ],
                ),
                batch::exec(
                    &format!(
                        "UPDATE notify_patron_prefs SET updated_at = ? \
                         WHERE user_id = ? AND notification_type = ? AND {owns}"
                    ),
                    vec![
                        batch::text(&now),
                        batch::int(patron),
                        batch::text(kind),
                        batch::text(&destination),
                        batch::int(patron),
                    ],
                ),
                batch::exec(
                    "UPDATE notify_deliveries SET state = 'dropped', \
                     reason = 'the patron unsubscribed this address', updated_at = ? \
                     WHERE destination_id = ? AND state = 'pending' \
                     AND notification_id IN (SELECT id FROM notifications \
                       WHERE user_id = ? AND notification_type = ? AND audience = 'patron')",
                    vec![
                        batch::text(&now),
                        batch::text(&destination),
                        batch::int(patron),
                        batch::text(kind),
                    ],
                ),
            ],
        ))
        .await?;
        Ok(true)
    }

    /// One page of the delivery log, newest first.
    ///
    /// # Arguments
    ///
    /// * `destination_id` - Only this destination's rows, when set.
    /// * `kind` - Only the rows of destinations of this kind, when set.
    /// * `before` - Where the page starts (the previous page's last row).
    /// * `limit` - Page size, clamped to `1..=`[`MAX_NOTIFY_PAGE`].
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored value is malformed.
    pub async fn notify_deliveries(
        &self,
        destination_id: Option<&str>,
        kind: Option<DestinationKind>,
        before: Option<&NotifyCursor>,
        limit: u64,
    ) -> Result<NotifyPage<DeliveryRecord>> {
        self.notify_deliveries_of(destination_id, None, kind, before, limit)
            .await
    }

    /// [`Self::notify_deliveries`], of one notifier instance when
    /// `instance_id` is set.
    ///
    /// # Arguments
    ///
    /// * `destination_id` - Only this destination's rows, when set.
    /// * `instance_id` - Only rows this notifier instance sends, when set.
    /// * `kind` - Only rows to channels, or only to patrons' own addresses,
    ///   when set.
    /// * `before` - Where the page starts (the previous page's last row).
    /// * `limit` - Page size, clamped to `1..=`[`MAX_NOTIFY_PAGE`].
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored value is malformed.
    pub async fn notify_deliveries_of(
        &self,
        destination_id: Option<&str>,
        instance_id: Option<&str>,
        kind: Option<DestinationKind>,
        before: Option<&NotifyCursor>,
        limit: u64,
    ) -> Result<NotifyPage<DeliveryRecord>> {
        let read = |after: Option<&NotifyCursor>, rows: u64| {
            let mut query = notify_deliveries::Entity::find()
                .order_by_desc(notify_deliveries::Column::CreatedAt)
                .order_by_desc(notify_deliveries::Column::Id)
                .limit(rows);
            if let Some(dest) = destination_id {
                query = query.filter(notify_deliveries::Column::DestinationId.eq(dest));
            }
            if let Some(instance) = instance_id {
                query = query.filter(notify_deliveries::Column::PluginInstanceId.eq(instance));
            }
            if let Some(kind) = kind {
                let of_kind = notify_destinations::Entity::find()
                    .select_only()
                    .column(notify_destinations::Column::Id)
                    .filter(notify_destinations::Column::Kind.eq(kind.as_str()));
                query = query.filter(
                    notify_deliveries::Column::DestinationId.in_subquery(of_kind.into_query()),
                );
            }
            if let Some(cursor) = after {
                query = query.filter(before_cursor(
                    notify_deliveries::Column::CreatedAt,
                    notify_deliveries::Column::Id,
                    cursor,
                ));
            }
            query
        };
        let window = self.page_window(limit);
        let rows = read(before, window.read)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let (rows, mut more) = split_page(rows, window.size);
        if window.needs_probe(rows.len(), more) {
            if let Some(last) = rows.last() {
                let next = NotifyCursor {
                    created_at: last.created_at.clone(),
                    id: last.id.clone(),
                };
                more = read(Some(&next), 1)
                    .one(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?
                    .is_some();
            }
        }
        let ids: Vec<String> = rows
            .iter()
            .map(|r| r.notification_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let notes: BTreeMap<String, notifications::Model> = self
            .notifications_by_id(&ids)
            .await?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();
        let delivery_ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        let mut recipients: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for row in self.delivery_recipients(&delivery_ids).await? {
            recipients
                .entry(row.delivery_id.clone())
                .or_default()
                .push(super::notify_reports::recipient(row)?);
        }
        let items = rows
            .into_iter()
            .map(|row| {
                let note = notes.get(&row.notification_id);
                Ok(DeliveryRecord {
                    notification_type: note
                        .map(|n| n.notification_type.clone())
                        .unwrap_or_default(),
                    title: note.map(|n| n.title.clone()).unwrap_or_default(),
                    state: parse_state(&row.state)?,
                    recipients: recipients.remove(&row.id).unwrap_or_default(),
                    message_id: row.message_id,
                    report: super::notify_reports::report(
                        row.report,
                        row.report_code,
                        row.reported_at,
                    )?,
                    id: row.id,
                    notification_id: row.notification_id,
                    destination_id: row.destination_id,
                    plugin_instance_id: row.plugin_instance_id,
                    attempts: row.attempts,
                    provider_id: row.provider_id,
                    place: row.place,
                    reason: row.reason,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(NotifyPage { items, more })
    }

    /// One page of a patron's inbox, newest first.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `before` - Where the page starts (the previous page's last entry;
    ///   its id is the notification id).
    /// * `limit` - Page size, clamped to `1..=`[`MAX_NOTIFY_PAGE`].
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored value is malformed.
    pub async fn inbox(
        &self,
        user_id: i64,
        before: Option<&NotifyCursor>,
        limit: u64,
    ) -> Result<NotifyPage<InboxEntry>> {
        Ok(self.inbox_page(user_id, before, limit).await?.0)
    }

    /// One page of `user_id`'s inbox, as [`Self::inbox`], with the
    /// patron's unread total read in the same statement as the page's
    /// rows, so the count agrees with the read state the page shows
    /// (#1280). An empty page reads the total on its own.
    ///
    /// # Returns
    ///
    /// The page and the unread total.
    ///
    /// # Errors
    ///
    /// An error when a read fails or a stored notification is malformed.
    pub async fn inbox_page(
        &self,
        user_id: i64,
        before: Option<&NotifyCursor>,
        limit: u64,
    ) -> Result<(NotifyPage<InboxEntry>, u64)> {
        /// One inbox row with the patron's unread total beside it.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct InboxRow {
            /// The notification (`notify_inbox.notification_id`).
            notification_id: String,
            /// When the row was written, the page's sort key.
            created_at: String,
            /// When the patron read it; `None` while unread.
            read_at: Option<String>,
            /// The patron's unread rows, counted in the same statement.
            unread: i64,
        }
        let read = |after: Option<&NotifyCursor>, rows: u64| {
            let mut query = notify_inbox::Entity::find()
                .select_only()
                .column(notify_inbox::Column::NotificationId)
                .column(notify_inbox::Column::CreatedAt)
                .column(notify_inbox::Column::ReadAt)
                .column_as(
                    sea_orm::sea_query::Expr::cust_with_values(
                        "(SELECT COUNT(*) FROM notify_inbox unread_rows \
                          WHERE unread_rows.user_id = ? AND unread_rows.read_at IS NULL)",
                        [user_id],
                    ),
                    "unread",
                )
                .filter(notify_inbox::Column::UserId.eq(user_id))
                .order_by_desc(notify_inbox::Column::CreatedAt)
                .order_by_desc(notify_inbox::Column::NotificationId)
                .limit(rows);
            if let Some(cursor) = after {
                query = query.filter(before_cursor(
                    notify_inbox::Column::CreatedAt,
                    notify_inbox::Column::NotificationId,
                    cursor,
                ));
            }
            query.into_model::<InboxRow>()
        };
        let window = self.page_window(limit);
        let rows = read(before, window.read)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let unread = match rows.first() {
            Some(row) => u64::try_from(row.unread).unwrap_or_default(),
            None => self.inbox_unread(user_id).await?,
        };
        let (rows, mut more) = split_page(rows, window.size);
        if window.needs_probe(rows.len(), more) {
            if let Some(last) = rows.last() {
                let next = NotifyCursor {
                    created_at: last.created_at.clone(),
                    id: last.notification_id.clone(),
                };
                more = read(Some(&next), 1)
                    .one(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?
                    .is_some();
            }
        }
        let ids: Vec<String> = rows.iter().map(|r| r.notification_id.clone()).collect();
        let mut notes: BTreeMap<String, notifications::Model> = self
            .notifications_by_id(&ids)
            .await?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();
        let mut out = Vec::new();
        for row in rows {
            if let Some(note) = notes.remove(&row.notification_id) {
                out.push(InboxEntry {
                    notification: stored(note)?,
                    read_at: row.read_at,
                });
            }
        }
        Ok((NotifyPage { items: out, more }, unread))
    }

    /// How many entries in a patron's inbox are unread.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn inbox_unread(&self, user_id: i64) -> Result<u64> {
        use sea_orm::PaginatorTrait;
        notify_inbox::Entity::find()
            .filter(notify_inbox::Column::UserId.eq(user_id))
            .filter(notify_inbox::Column::ReadAt.is_null())
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Marks one inbox entry read, or every unread one when
    /// `notification_id` is `None`.
    ///
    /// # Returns
    ///
    /// How many entries changed.
    ///
    /// # Errors
    ///
    /// [`LibraryError::NotFound`] when the named entry is not in this
    /// patron's inbox; an error when the batch fails.
    pub async fn mark_inbox_read(
        &self,
        user_id: i64,
        notification_id: Option<&str>,
    ) -> Result<u64> {
        let now = super::now_str();
        let statement = match notification_id {
            Some(id) => {
                let found = notify_inbox::Entity::find()
                    .filter(notify_inbox::Column::UserId.eq(user_id))
                    .filter(notify_inbox::Column::NotificationId.eq(id))
                    .one(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?;
                if found.is_none() {
                    return Err(LibraryError::not_found(EntityKind::Notification, id));
                }
                batch::exec(
                    "UPDATE notify_inbox SET read_at = ? WHERE user_id = ? \
                     AND notification_id = ? AND read_at IS NULL",
                    vec![batch::text(&now), batch::int(user_id), batch::text(id)],
                )
            }
            None => batch::exec(
                "UPDATE notify_inbox SET read_at = ? WHERE user_id = ? AND read_at IS NULL",
                vec![batch::text(&now), batch::int(user_id)],
            ),
        };
        // Only a read that changed a row tells this patron's other pages.
        let bumped = bump_if_any(
            LiveTopic::Notifications,
            batch::exec(
                "SELECT 1 FROM notify_inbox WHERE user_id = ? AND read_at = ?",
                vec![batch::int(user_id), batch::text(&now)],
            ),
        );
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-read-{user_id}-{}", uuid::Uuid::new_v4()),
                vec![statement, bumped],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0))
    }

    /// Deletes notifications older than [`NOTIFICATION_RETENTION_DAYS`] as
    /// of `now`, with their inbox entries and delivery-log rows, and the
    /// record of delivery reports and of services' message ids as old.
    ///
    /// # Returns
    ///
    /// How many notifications were deleted.
    ///
    /// # Errors
    ///
    /// An error when the batch fails; nothing is deleted then.
    pub async fn prune_notifications(&self, now: DateTime<Utc>) -> Result<u64> {
        let cutoff = (now - Duration::days(NOTIFICATION_RETENTION_DAYS)).to_rfc3339();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("notify-prune-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                        "DELETE FROM notify_inbox WHERE notification_id IN \
                         (SELECT id FROM notifications WHERE created_at < ?)",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_delivery_recipients WHERE delivery_id IN \
                         (SELECT id FROM notify_deliveries WHERE notification_id IN \
                         (SELECT id FROM notifications WHERE created_at < ?))",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_report_events WHERE created_at < ?",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_sent_ids WHERE created_at < ?",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM notify_deliveries WHERE notification_id IN \
                         (SELECT id FROM notifications WHERE created_at < ?)",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM notifications WHERE created_at < ?",
                        vec![batch::text(&cutoff)],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 5))
    }
}

/// Adds one delivery insert per target of `targets` to `statements`.
///
/// Each delivery is written only while its destination still exists and is
/// active: a patron removing or pausing one address while the notification
/// is routed drops that delivery alone, not the inbox entry and the other
/// deliveries (#1276). When the patron's choice picked the targets, it must
/// still pick the destination too (as [`LibraryStore::route_targets`] reads
/// it): the type is on and the address chosen, or there is no choice and
/// its notifier is offered on by default.
///
/// # Arguments
///
/// * `statements` - The batch so far.
/// * `id` - The notification.
/// * `new` - The notification's content, for its type.
/// * `targets` - The destinations picked, and whose choice picked them.
/// * `now` - The rows' time.
///
/// # Returns
///
/// Each delivery planned, with its statement's index in the batch; only
/// the rows written are to be enqueued ([`written_deliveries`]).
fn plan_deliveries(
    statements: &mut Vec<TypedDbStatement>,
    id: &str,
    new: &NewNotification,
    targets: &RouteTargets,
    now: &str,
) -> Vec<(usize, PendingDelivery)> {
    let mut planned = Vec::with_capacity(targets.destinations.len());
    for target in &targets.destinations {
        let delivery = PendingDelivery {
            id: uuid::Uuid::new_v4().to_string(),
            plugin_instance_id: target.plugin_instance_id.clone(),
        };
        let mut binds = vec![
            batch::text(&delivery.id),
            batch::text(id),
            batch::text(&target.id),
            batch::text(&delivery.plugin_instance_id),
            batch::text(now),
            batch::text(now),
            batch::text(&target.id),
            batch::text(id),
        ];
        let still_chosen = match targets.chosen_by {
            Some(patron) => {
                binds.extend([
                    batch::int(patron),
                    batch::int(patron),
                    batch::int(patron),
                    batch::text(&target.id),
                    batch::text(&new.notification_type),
                    batch::text(&delivery.plugin_instance_id),
                ]);
                " AND EXISTS (SELECT 1 FROM notify_patron_offers o \
                   JOIN users u ON u.id = ? AND u.status <> 'disabled' \
                     AND (o.min_role = 'member' OR u.role = 'owner' \
                       OR (o.min_role = 'administrator' AND u.role = 'administrator')) \
                   LEFT JOIN notify_patron_prefs p \
                     ON p.user_id = ? AND p.notification_type = o.notification_type \
                   LEFT JOIN notify_patron_targets t \
                     ON t.user_id = ? AND t.notification_type = o.notification_type \
                       AND t.destination_id = ? \
                   WHERE o.notification_type = ? AND o.plugin_instance_id = ? \
                     AND ((p.enabled IS NULL AND o.default_on = 1) \
                       OR (p.enabled = 1 AND t.destination_id IS NOT NULL)))"
            }
            None => "",
        };
        planned.push((statements.len(), delivery));
        statements.push(batch::exec(
            &format!(
                "INSERT INTO notify_deliveries (id, notification_id, destination_id, \
                 plugin_instance_id, state, attempts, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, 'pending', 0, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM notify_destinations \
                   WHERE id = ? AND paused_at IS NULL) \
                 AND EXISTS (SELECT 1 FROM notifications WHERE id = ?){still_chosen}"
            ),
            binds,
        ));
    }
    planned
}

/// A stored offer.
///
/// # Errors
///
/// An error when the stored role is malformed.
fn patron_offer(row: notify_patron_offers::Model) -> Result<PatronOffer> {
    let min_role = UserRole::parse(&row.min_role).ok_or_else(|| {
        LibraryError::Other(anyhow::anyhow!("stored role `{}` is unknown", row.min_role))
    })?;
    Ok(PatronOffer {
        plugin_instance_id: row.plugin_instance_id,
        default_on: row.default_on != 0,
        min_role,
    })
}

/// The planned deliveries whose rows `reply` says were written.
fn written_deliveries(
    planned: Vec<(usize, PendingDelivery)>,
    reply: &bookclerk_plugin_abi::ExecuteReply,
) -> Vec<PendingDelivery> {
    planned
        .into_iter()
        .filter(|(index, _)| batch::rows_affected(reply, *index) == 1)
        .map(|(_, delivery)| delivery)
        .collect()
}

/// The first statement of every batch that writes a patron's notification
/// choices or routes a notification by them: it takes the patron's `users` row lock, so on PostgreSQL (READ
/// COMMITTED) two such batches for one patron run one after the other.
///
/// Without it, two one-click unsubscribes that both find no saved choice
/// would both copy the defaults (the second then restores the address the
/// first removed) or both insert the choice row (the second fails on the
/// key). SQLite batches already run one at a time; there it is a no-op
/// write.
///
/// # Arguments
///
/// * `user_id` - The patron whose choices the batch writes.
fn lock_patron_choices(user_id: i64) -> TypedDbStatement {
    batch::exec(
        "UPDATE users SET updated_at = updated_at WHERE id = ?",
        vec![batch::int(user_id)],
    )
}
