//! SeaORM entity for `notify_deliveries`: the delivery log, one row per
//! notification and destination.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_deliveries")]
pub struct Model {
    /// Random UUID; the `notify_send` job's payload names it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The notification sent.
    pub notification_id: String,
    /// Where it goes.
    pub destination_id: String,
    /// Notifier instance that sends it (the destination's, when routed).
    pub plugin_instance_id: String,
    /// `pending`, `accepted`, `delivered`, `ambiguous`, `failed` or
    /// `dropped`.
    pub state: String,
    /// Send attempts made.
    pub attempts: i64,
    /// Sends that ended with no answer.
    pub ambiguous_attempts: i64,
    /// The service's id for the last attempt that got one; every one is in
    /// `notify_sent_ids`.
    pub provider_id: Option<String>,
    /// Where the message landed in the service (`discord:channel:1234`),
    /// when its notifier says; never a secret.
    pub place: Option<String>,
    /// The id the notifier gave the message itself (its `Message-ID`).
    pub message_id: Option<String>,
    /// What the service reported later: `delayed`, `delivered`, `bounced`
    /// or `complaint`.
    pub report: Option<String>,
    /// Machine code of the report.
    pub report_code: Option<String>,
    /// RFC 3339 time the reported event happened.
    pub reported_at: Option<String>,
    /// Last failure or retry reason, one sanitised line.
    pub reason: Option<String>,
    /// The `notify_send` job enqueued for it; `None` until enqueued.
    pub job_id: Option<String>,
    /// RFC 3339 creation time.
    pub created_at: String,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
