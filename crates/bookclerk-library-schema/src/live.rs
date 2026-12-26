//! Live-socket topics and the counter bumps a write batch carries.
//!
//! The statement builders behind the store's live revisions (see the
//! library's `store_support::live`): each write to a live table bumps its
//! topic's `live_topic_revisions` counter in the same atomic batch. They
//! live here because the named atomic operations in [`crate::sql_plan`]
//! build them too.

use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, DbValue, ExecuteReply, TypedDbStatement,
};
use sea_orm::QueryTrait;

use crate::batch::{exec, query, text};
use crate::error::{LibraryError, Result};

/// A topic of the live socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LiveTopic {
    /// The library's titles: holdings, editions and their acquire state.
    /// No table stamps it; its writes bump it (see [`Self::stamp_column`]).
    Library,
    /// Jobs (`jobs`).
    Jobs,
    /// Event deliveries (`event_deliveries`).
    Deliveries,
    /// Node heartbeats (`node_status`).
    Nodes,
    /// Library configuration documents (`configuration_changes`).
    Config,
    /// Owner-plugin consent on this host (`remote_plugin_consents`).
    Consents,
    /// Owner libraries this host joined, and their state (`library_links`).
    Libraries,
    /// Users (`users`).
    Users,
    /// Stored Discover shelves (`discover_feeds`): a ranking job wrote or
    /// dropped someone's shelves, or a role, a scope or a patron control
    /// changed what someone may see on them.
    Discover,
    /// Listening progress and bookmarks (`edition_progress`, `bookmarks`):
    /// someone started, stopped or finished an edition, or changed a
    /// bookmark. Position syncs while a session plays do not move it.
    Playback,
    /// Notification inboxes (`notify_inbox`): a notification reached
    /// someone's inbox, or someone marked entries read.
    Notifications,
    /// Store connections (`account_links`, and the connection status on
    /// `accounts`): a store account was connected to someone, signed in
    /// again, or disconnected. Deleting a user takes their connections
    /// along without moving it, since nobody is left to show them to.
    Accounts,
    /// The library's look (the `core.theme` document): an administrator
    /// chose another theme, or went back to the classic one.
    Theme,
}

impl LiveTopic {
    /// Every topic.
    pub const ALL: [Self; 13] = [
        Self::Library,
        Self::Jobs,
        Self::Deliveries,
        Self::Nodes,
        Self::Config,
        Self::Consents,
        Self::Libraries,
        Self::Users,
        Self::Discover,
        Self::Playback,
        Self::Notifications,
        Self::Accounts,
        Self::Theme,
    ];

    /// The topic's wire name, also its key in `live_topic_revisions`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Jobs => "jobs",
            Self::Deliveries => "deliveries",
            Self::Nodes => "nodes",
            Self::Config => "config",
            Self::Consents => "consents",
            Self::Libraries => "libraries",
            Self::Users => "users",
            Self::Discover => "discover",
            Self::Playback => "playback",
            Self::Notifications => "notifications",
            Self::Accounts => "accounts",
            Self::Theme => "theme",
        }
    }

    /// The topic for a wire name, or `None` for a name no topic has.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|topic| topic.as_str() == name)
    }

    /// The table behind the topic and its change-stamp column, which every
    /// write to the table sets to the time of the write.
    ///
    /// `None` for `library`, whose writes span the library model's tables,
    /// for `library_links`, which has no change stamp, for
    /// `configuration_changes`, an append-only log whose stamp is not
    /// indexed, for `playback`, which has two tables and moves only on
    /// some of their writes, for `notifications`, whose inbox rows carry no
    /// change stamp, for `accounts`, whose links are deleted and carry
    /// none, and for `theme`, which is one configuration document; their
    /// writes bump on a probe or outright instead.
    #[must_use]
    pub fn stamp_column(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Library => None,
            Self::Jobs => Some(("jobs", "updated_at")),
            Self::Deliveries => Some(("event_deliveries", "updated_at")),
            Self::Nodes => Some(("node_status", "heartbeat_at")),
            Self::Config => None,
            Self::Consents => Some(("remote_plugin_consents", "updated_at")),
            Self::Libraries => None,
            Self::Users => Some(("users", "updated_at")),
            Self::Discover => Some(("discover_feeds", "computed_at")),
            Self::Playback => None,
            Self::Notifications => None,
            Self::Accounts => None,
            Self::Theme => None,
        }
    }
}

/// One topic's revision: a counter that every write to the topic's table
/// moves forward by at least one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveRevision(
    /// The topic's counter: 0 when seeded, one more for each committed
    /// write that bumped it. Only equality between two reads is meaningful.
    pub i64,
);

/// Every topic's revision, in [`LiveTopic::ALL`] order.
pub type LiveRevisions = Vec<(LiveTopic, LiveRevision)>;

/// The counter bump, unconditional: for inserts, deletes of a known row,
/// and writes that always change a row.
#[must_use]
pub fn bump(topic: LiveTopic) -> TypedDbStatement {
    exec(BUMP_SQL, vec![text(topic.as_str())])
}

/// Reads a topic counter inside the same transaction as preceding writes.
pub fn read_topic_counter(topic: LiveTopic) -> TypedDbStatement {
    query(
        "SELECT revision FROM live_topic_revisions WHERE topic = ?",
        vec![text(topic.as_str())],
        1,
    )
}

/// Reads the result of a trailing [`read_topic_counter`].
pub fn committed_topic_counter(reply: &ExecuteReply) -> Result<i64> {
    match reply
        .statements
        .last()
        .and_then(|s| s.rows.first())
        .and_then(|row| row.values.first())
    {
        Some(DbValue::Int64(revision)) => Ok(*revision),
        None
        | Some(
            DbValue::Null(_)
            | DbValue::Text(_)
            | DbValue::Bytes(_)
            | DbValue::Boolean(_)
            | DbValue::Float64(_),
        ) => Err(LibraryError::Invalid("missing live topic revision".into())),
    }
}

/// The counter bump every form shares; conditional forms append
/// ` AND EXISTS (...)`.
const BUMP_SQL: &str = "UPDATE live_topic_revisions SET revision = revision + 1 WHERE topic = ?";

/// Runs [`bump`] on `conn`, for the in-process fallbacks that write inside
/// an open local transaction (local tools and tests without a database
/// plugin); the bump commits or rolls back with that transaction.
///
/// # Errors
///
/// Returns the write error.
pub async fn bump_on<C: sea_orm::ConnectionTrait>(conn: &C, topic: LiveTopic) -> Result<()> {
    use sea_orm::sea_query::{Alias, Expr, ExprTrait, Query};
    // Built with SeaORM so the connection renders it in its own dialect;
    // a local transaction may be on any engine the in-process tools open.
    let update = Query::update()
        .table(Alias::new("live_topic_revisions"))
        .value(
            Alias::new("revision"),
            Expr::col(Alias::new("revision")).add(1),
        )
        .and_where(Expr::col(Alias::new("topic")).eq(topic.as_str()))
        .to_owned();
    conn.execute(&update).await.map_err(LibraryError::Orm)?;
    Ok(())
}

/// The counter bump, taken only when a row of the topic's table carries
/// `stamp` in its change-stamp column. Placed after a write that sets the
/// stamp, it bumps exactly when the write changed a row (the stamp columns
/// are indexed or the tables small, so the check is one seek).
///
/// # Errors
///
/// Returns [`LibraryError::Other`] for a topic without a change stamp
/// (`libraries`, `config`).
pub fn bump_if_stamped(topic: LiveTopic, stamp: &str) -> Result<TypedDbStatement> {
    let (table, column) = topic.stamp_column().ok_or_else(|| {
        LibraryError::Other(anyhow::anyhow!(
            "live topic `{}` has no change stamp",
            topic.as_str()
        ))
    })?;
    Ok(exec(
        &format!("{BUMP_SQL} AND EXISTS (SELECT 1 FROM {table} WHERE {column} = ?)"),
        vec![text(topic.as_str()), text(stamp)],
    ))
}

/// The counter bump, taken only when `probe` (a `SELECT`) finds a row.
///
/// Place it after the batch's data writes, with a probe that is true after
/// the write exactly when it took effect (a receipt row, the row it just
/// wrote), so the counter row is always locked last. A delete, whose rows
/// are gone afterwards, uses `Bump::IfAny` instead.
#[must_use]
pub fn bump_if_any(topic: LiveTopic, probe: TypedDbStatement) -> TypedDbStatement {
    let mut parameters = vec![text(topic.as_str())];
    parameters.extend(probe.parameters);
    exec(
        &format!("{BUMP_SQL} AND EXISTS ({})", probe.sql),
        parameters,
    )
}

/// A SeaORM query as a canonical batch statement of `Execute` kind.
///
/// SeaORM renders SQLite-shaped SQL; its quoted identifiers are dropped as
/// the plugin host's SeaORM proxy drops them, and adapters lower the rest.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when a bind has no canonical type.
pub fn sea_exec<Q: QueryTrait>(statement: &Q) -> Result<TypedDbStatement> {
    let built = bookclerk_db_exec::build_canonical(statement);
    let parameters = built
        .values
        .map(|values| values.0)
        .unwrap_or_default()
        .iter()
        .map(bookclerk_db_exec::db_value_from_sea)
        .collect::<std::result::Result<Vec<DbValue>, String>>()
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("live bump bind: {err}")))?;
    Ok(exec(
        &crate::unquote_sea_identifiers(&built.sql),
        parameters,
    ))
}

/// A SeaORM `SELECT` as a one-row probe for `Bump::IfAny`.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when a bind has no canonical type.
pub fn sea_probe<Q: QueryTrait>(select: &Q) -> Result<TypedDbStatement> {
    let mut probe = sea_exec(select)?;
    probe.kind = DbPlanStatementKind::Select;
    probe.max_rows = 1;
    probe.result_selection = DbResultSelection::Rows;
    Ok(probe)
}
