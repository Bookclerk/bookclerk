//! Retention for the tables no other duty prunes: expired credentials,
//! spent invitation and enrollment tokens, finished uploads, abandoned
//! storage-scan inventories, old audit rows, old notifications, and sign-in
//! counts that are over.
//!
//! Each [`RecordPruneStep`] is one bounded delete keyed on a timestamp the
//! table already carries, so a step needs no index beyond the table's own
//! and no read of the rows it removes. The windows are fixed here rather
//! than configured: each is far longer than the row can still be used (a
//! token past its expiry, a revoked refresh token, an upload past its
//! token's life), and the grace periods only keep recent history visible.
//!
//! Timestamps are RFC 3339 text in UTC, compared as strings. The writers
//! of these tables use either `+00:00` or `Z` suffixes; the two differ only
//! after the seconds field, which no day-sized window can notice.

use chrono::{DateTime, Duration, Utc};
use sea_orm::sea_query::{Expr, ExprTrait, Query, SelectStatement};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};

use super::sign_in_throttle::{SIGN_IN_CLIENT_TTL, SIGN_IN_QUIET_PERIOD};
use super::LibraryStore;
use crate::entities::{
    bookclerk_receipts, claim_tickets, configuration_audit, configuration_changes, copy_grants,
    edition_files, listing_price_history, node_enrollment_links, node_upload_sessions, nodes,
    oidc_auth_codes, oidc_refresh_tokens, portal_sessions, price_alerts, price_watches,
    security_audit_events, sign_in_clients, sign_in_counts, store_listings, user_invites,
};
use crate::error::{LibraryError, Result};

/// Days an expired claim ticket, user invite, or node enrollment link stays
/// listed (as expired or redeemed) before it is deleted.
pub const TOKEN_HISTORY_DAYS: i64 = 30;

/// Days a committed or aborted host upload is kept past its token's expiry.
///
/// No request can use it after expiry; the day only spares a commit replay
/// racing the expiry a confusing "unknown upload". Open uploads are never
/// deleted here: an abort still needs the row to tell the receiving node
/// which copies to delete.
pub const UPLOAD_HISTORY_DAYS: i64 = 1;

/// Days without a heartbeat after which a jobless storage-scan generation
/// (a CLI scan) is treated as abandoned.
pub const STORAGE_SCAN_STALE_DAYS: i64 = 1;

/// Days `security_audit_events` and `configuration_audit` rows are kept.
pub const AUDIT_RETENTION_DAYS: i64 = 365;

/// Days `configuration_changes` notices are kept. They only signal that a
/// document changed; the document and its audit row hold the content.
pub const CONFIGURATION_CHANGE_RETENTION_DAYS: i64 = 30;

/// One delete of [`LibraryStore::prune_record_step`], in run order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordPruneStep {
    /// OIDC authorization codes past their expiry (they are single-use
    /// and minutes long; consumed codes are refused by `consumed_at`
    /// until then).
    OidcAuthCodes,
    /// OIDC refresh tokens that expired or were revoked; neither is ever
    /// accepted again.
    OidcRefreshTokens,
    /// User portal sessions past their expiry.
    PortalSessions,
    /// Claim tickets expired more than [`TOKEN_HISTORY_DAYS`] ago.
    ClaimTickets,
    /// User invites expired more than [`TOKEN_HISTORY_DAYS`] ago.
    UserInvites,
    /// Node enrollment links expired more than [`TOKEN_HISTORY_DAYS`] ago.
    EnrollmentLinks,
    /// Committed or aborted uploads expired more than
    /// [`UPLOAD_HISTORY_DAYS`] ago, and uploads still waiting for their
    /// receiving node to delete their files (`discarding`) when that node
    /// was removed from the library: no one else would settle them.
    UploadSessions,
    /// Copy grants past their expiry; no download accepts one after it.
    CopyGrants,
    /// Storage-scan generations whose job is terminal or gone, and jobless
    /// ones silent for [`STORAGE_SCAN_STALE_DAYS`], with their rows.
    StorageScans,
    /// Security audit events older than [`AUDIT_RETENTION_DAYS`].
    SecurityAudit,
    /// Configuration audit rows older than [`AUDIT_RETENTION_DAYS`].
    ConfigurationAudit,
    /// Configuration change notices older than
    /// [`CONFIGURATION_CHANGE_RETENTION_DAYS`].
    ConfigurationChanges,
    /// Notifications older than
    /// [`crate::notifications::NOTIFICATION_RETENTION_DAYS`], with their
    /// inbox entries and delivery-log rows.
    Notifications,
    /// Account-mail records older than
    /// [`crate::notifications::ACCOUNT_MAIL_RETENTION_DAYS`] that are no
    /// longer pending, and expired email-verification links.
    AccountMail,
    /// Prices last seen more than [`super::price_history::PRICE_HISTORY_DAYS`]
    /// ago. A listing's history also goes with the listing.
    PriceHistory,
    /// Stores' last answers about watched books older than
    /// [`super::price_watch::PRICE_WATCH_DAYS`]: nobody waits for the book
    /// any more.
    PriceWatches,
    /// Lower prices patrons were told of more than
    /// [`super::price_watch::PRICE_ALERT_DAYS`] ago, once the sale is over
    /// for as long. One that is not known to be over stays while its
    /// product has a price history, or a sale that runs on would be told
    /// again.
    PriceAlerts,
    /// Sign-in counts without an attempt for [`SIGN_IN_QUIET_PERIOD`],
    /// once their lockout is over.
    SignInCounts,
    /// Clients an account has not seen for [`SIGN_IN_CLIENT_TTL`].
    SignInClients,
}

impl RecordPruneStep {
    /// Every step, in the order a maintenance pass runs them.
    pub const ALL: [Self; 19] = [
        Self::OidcAuthCodes,
        Self::OidcRefreshTokens,
        Self::PortalSessions,
        Self::ClaimTickets,
        Self::UserInvites,
        Self::EnrollmentLinks,
        Self::UploadSessions,
        Self::CopyGrants,
        Self::StorageScans,
        Self::SecurityAudit,
        Self::ConfigurationAudit,
        Self::ConfigurationChanges,
        Self::Notifications,
        Self::AccountMail,
        Self::PriceHistory,
        Self::PriceWatches,
        Self::PriceAlerts,
        Self::SignInCounts,
        Self::SignInClients,
    ];
}

/// RFC 3339 text for `days` before `now`.
fn days_before(now: DateTime<Utc>, days: i64) -> String {
    (now - Duration::days(days)).to_rfc3339()
}

/// The price history of the product a `price_alerts` row is of, for a
/// condition on that row.
fn alerted_price_history() -> SelectStatement {
    let same = |listing: store_listings::Column, alert: price_alerts::Column| {
        Expr::col((store_listings::Entity, listing)).equals((price_alerts::Entity, alert))
    };
    Query::select()
        .expr(Expr::val(1))
        .from(store_listings::Entity)
        .inner_join(
            listing_price_history::Entity,
            Expr::col((
                listing_price_history::Entity,
                listing_price_history::Column::ListingId,
            ))
            .equals((store_listings::Entity, store_listings::Column::Id)),
        )
        .and_where(same(
            store_listings::Column::PluginKey,
            price_alerts::Column::PluginKey,
        ))
        .and_where(same(
            store_listings::Column::Marketplace,
            price_alerts::Column::Marketplace,
        ))
        .and_where(same(
            store_listings::Column::ProductId,
            price_alerts::Column::ProductId,
        ))
        .to_owned()
}

impl LibraryStore {
    /// Removes up to `limit` replay receipts whose window closed before
    /// `now`, oldest first, and answers how many it removed.
    ///
    /// Receipts are no longer pruned by the batches that write them: this
    /// is the library's only receipt expiry, run by scheduled maintenance
    /// in bounded steps. It removes what [`crate::expired_receipt_prune`]
    /// removes on a plugin database binding, and like it keeps an
    /// unresolved claim (`claimed`, `applied`) past its expiry. A caller drains a
    /// backlog by calling again while a step removes a full `limit`.
    ///
    /// # Arguments
    ///
    /// * `now` - The time the replay windows are measured against.
    /// * `limit` - Most receipts this step removes.
    ///
    /// # Errors
    ///
    /// Returns a database error when the delete fails.
    pub async fn prune_expired_receipts(&self, now: DateTime<Utc>, limit: u32) -> Result<u64> {
        use sea_orm::sea_query::{Order, Query};
        let expired = Query::select()
            .column(bookclerk_receipts::Column::OperationId)
            .from(bookclerk_receipts::Entity)
            .and_where(bookclerk_receipts::Column::ExpiresAt.lte(now.to_rfc3339()))
            .and_where(bookclerk_receipts::Column::Status.is_not_in([
                bookclerk_db_exec::GUEST_RECEIPT_STATUS_CLAIMED,
                bookclerk_db_exec::GUEST_RECEIPT_STATUS_APPLIED,
            ]))
            .order_by(bookclerk_receipts::Column::ExpiresAt, Order::Asc)
            .limit(u64::from(limit))
            .to_owned();
        let done = bookclerk_receipts::Entity::delete_many()
            .filter(bookclerk_receipts::Column::OperationId.in_subquery(expired))
            .exec(&self.db)
            .await?;
        Ok(done.rows_affected)
    }

    /// Runs one retention delete as of `now` and answers how many rows
    /// (for [`RecordPruneStep::StorageScans`], generations) it removed.
    ///
    /// # Arguments
    ///
    /// * `step` - Which table and rule to apply.
    /// * `now` - The instant the windows are measured back from; the
    ///   maintenance duty passes the current time, tests a fixed one.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or delete fails; rows the
    /// step had not reached yet are left for the next pass.
    pub async fn prune_record_step(
        &self,
        step: RecordPruneStep,
        now: DateTime<Utc>,
    ) -> Result<u64> {
        let now_text = now.to_rfc3339();
        let token_cutoff = || days_before(now, TOKEN_HISTORY_DAYS);
        let audit_cutoff = || days_before(now, AUDIT_RETENTION_DAYS);
        let deleted = match step {
            RecordPruneStep::OidcAuthCodes => {
                oidc_auth_codes::Entity::delete_many()
                    .filter(oidc_auth_codes::Column::ExpiresAt.lte(now_text))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::OidcRefreshTokens => {
                oidc_refresh_tokens::Entity::delete_many()
                    .filter(
                        Condition::any()
                            .add(oidc_refresh_tokens::Column::ExpiresAt.lte(now_text))
                            .add(oidc_refresh_tokens::Column::RevokedAt.is_not_null()),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::PortalSessions => {
                portal_sessions::Entity::delete_many()
                    .filter(portal_sessions::Column::ExpiresAt.lte(now_text))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::ClaimTickets => {
                claim_tickets::Entity::delete_many()
                    .filter(claim_tickets::Column::ExpiresAt.lte(token_cutoff()))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::UserInvites => {
                user_invites::Entity::delete_many()
                    .filter(user_invites::Column::ExpiresAt.lte(token_cutoff()))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::PriceHistory => {
                listing_price_history::Entity::delete_many()
                    .filter(
                        listing_price_history::Column::LastSeenAt
                            .lte(days_before(now, super::price_history::PRICE_HISTORY_DAYS)),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::PriceWatches => {
                price_watches::Entity::delete_many()
                    .filter(
                        price_watches::Column::AskedAt
                            .lte(days_before(now, super::price_watch::PRICE_WATCH_DAYS)),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::PriceAlerts => {
                let old = days_before(now, super::price_watch::PRICE_ALERT_DAYS);
                let forgotten = Condition::all()
                    .add(price_alerts::Column::EndedAt.is_null())
                    .add(Expr::exists(alerted_price_history()).not());
                price_alerts::Entity::delete_many()
                    .filter(price_alerts::Column::AlertedAt.lte(old.clone()))
                    .filter(
                        Condition::any()
                            .add(price_alerts::Column::EndedAt.lte(old))
                            .add(forgotten),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::EnrollmentLinks => {
                node_enrollment_links::Entity::delete_many()
                    .filter(node_enrollment_links::Column::ExpiresAt.lte(token_cutoff()))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::UploadSessions => {
                // A branch's catalog offer stays while a file record names
                // it as writer: it is how those files are known to be that
                // branch's (detached counts, Remove, and redelivery).
                let referenced = sea_orm::sea_query::Query::select()
                    .column(edition_files::Column::Writer)
                    .from(edition_files::Entity)
                    .and_where(edition_files::Column::Writer.is_not_null())
                    .to_owned();
                // A `discarding` upload waits for its receiving node's
                // sweep; once that node is gone from the library, its files
                // went with it (or are beyond reach), so it is history too.
                let removed_receiver = Condition::all()
                    .add(node_upload_sessions::Column::State.eq("discarding"))
                    .add(
                        node_upload_sessions::Column::ReceivingNodeId.not_in_subquery(
                            sea_orm::sea_query::Query::select()
                                .column(nodes::Column::NodeId)
                                .from(nodes::Entity)
                                .to_owned(),
                        ),
                    );
                node_upload_sessions::Entity::delete_many()
                    .filter(
                        Condition::any()
                            .add(
                                node_upload_sessions::Column::State.is_in(["committed", "aborted"]),
                            )
                            .add(removed_receiver),
                    )
                    .filter(
                        Condition::any()
                            .add(
                                node_upload_sessions::Column::JobId
                                    .ne(bookclerk_node_proto::CATALOG_ITEM),
                            )
                            .add(
                                node_upload_sessions::Column::UploadId.not_in_subquery(referenced),
                            ),
                    )
                    .filter(
                        node_upload_sessions::Column::ExpiresAt
                            .lte(days_before(now, UPLOAD_HISTORY_DAYS)),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::CopyGrants => {
                copy_grants::Entity::delete_many()
                    .filter(copy_grants::Column::ExpiresAt.lte(now_text))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::StorageScans => {
                return self
                    .storage_scan_reclaim_abandoned(&days_before(now, STORAGE_SCAN_STALE_DAYS))
                    .await;
            }
            RecordPruneStep::SecurityAudit => {
                security_audit_events::Entity::delete_many()
                    .filter(security_audit_events::Column::At.lte(audit_cutoff()))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::ConfigurationAudit => {
                configuration_audit::Entity::delete_many()
                    .filter(configuration_audit::Column::RecordedAt.lte(audit_cutoff()))
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::ConfigurationChanges => {
                configuration_changes::Entity::delete_many()
                    .filter(
                        configuration_changes::Column::CommittedAt
                            .lte(days_before(now, CONFIGURATION_CHANGE_RETENTION_DAYS)),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::Notifications => return self.prune_notifications(now).await,
            RecordPruneStep::AccountMail => return self.prune_account_mail(now).await,
            RecordPruneStep::SignInCounts => {
                let quiet = (now - SIGN_IN_QUIET_PERIOD).timestamp_millis();
                sign_in_counts::Entity::delete_many()
                    .filter(sign_in_counts::Column::LastAttemptMs.lte(quiet))
                    .filter(
                        Condition::any()
                            .add(sign_in_counts::Column::LockedUntilMs.is_null())
                            .add(sign_in_counts::Column::LockedUntilMs.lte(now.timestamp_millis())),
                    )
                    .exec(&self.db)
                    .await
            }
            RecordPruneStep::SignInClients => {
                let unseen = (now - SIGN_IN_CLIENT_TTL).timestamp_millis();
                sign_in_clients::Entity::delete_many()
                    .filter(sign_in_clients::Column::LastUsedMs.lte(unseen))
                    .exec(&self.db)
                    .await
            }
        };
        Ok(deleted.map_err(LibraryError::Orm)?.rows_affected)
    }
}
