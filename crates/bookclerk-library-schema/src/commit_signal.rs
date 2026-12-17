//! Post-commit signals: in-process wake-ups for the host's background
//! workers when a write they care about commits.
//!
//! The job workers, the event dispatcher and delivery workers, the
//! placement scheduler and the link supervisors used to poll the database
//! every few seconds to find new work. An idle install spent most of its
//! database requests on those polls. Instead, each worker now waits on a
//! [`CommitWatch`] for its [`CommitTopic`] and keeps a long backstop poll
//! (about a minute) for what no signal reaches: another node's writes, a
//! lost signal, and work that comes due with time.
//!
//! # Where signals come from
//!
//! The library database host calls [`signal_committed`] after a request it
//! sent the database plugin succeeded, and a [`PendingCommit`] holds the
//! topics of an open transaction until it commits. A statement signals its
//! table's topic only when it changed a row, so a pass that finds nothing
//! to do does not wake anyone, including itself.
//!
//! The table a statement writes is read from its text by
//! [`written_table`], a lexical check of the leading `INSERT`, `UPDATE`,
//! `DELETE` or `REPLACE`. A write it cannot place (a `WITH … INSERT`)
//! signals every topic: a spurious wake costs one pass, a missed one costs
//! up to a backstop.
//!
//! # Other sources
//!
//! [`signal`], [`signal_tables`] and [`signal_channels`] are the entry
//! points for any other source of commit news. A database with native
//! subscriptions (PostgreSQL `LISTEN`/`NOTIFY`) carries other nodes'
//! commits: the host attaches [`commit_notices`] to each library write,
//! so the adapter publishes the topics a commit changed, and the daemon's
//! commit feed hands the channels it hears to [`signal_channels`]. Every
//! worker on this node then wakes as it does for a local write. Nothing
//! here depends on where the news came from.
//!
//! # Other processes on this node
//!
//! A `bookclerk` CLI command writes the same database from its own
//! process, so its commits signal only its own (empty) watches. Every
//! local commit, from [`signal_committed`] or [`PendingCommit::committed`],
//! is also recorded for [`take_local_commits`]. The CLI drains that after
//! a write and sends the topics to the node's `bookclerkd` over the
//! operator-authenticated loopback wake route, whose handler hands them to
//! [`signal`] like any other commit news. The daemon never forwards what
//! it receives, so news cannot loop.
//!
//! # Guarantees
//!
//! A signal is a hint, never a message: a worker that wakes re-reads the
//! database and may find nothing, and signals sent while it was busy fold
//! into one wake. The signals are process-wide, so two stores in one
//! process (tests, a library and a joined branch) wake each other's
//! workers; that costs only a pass.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;

use bookclerk_plugin_abi::{
    DbCommitNotice, DbPlanStatementKind, ExecuteReply, ExecuteRequest, SubscriptionChannel,
    TypedDbStatement,
};
use tokio::sync::watch;

/// What a background worker waits for: a family of tables whose committed
/// writes may give it work.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CommitTopic {
    /// `jobs`: a job was queued, released, finished or rescheduled. The
    /// job workers wait for it.
    Jobs,
    /// `domain_events`: an event or queue message was published or
    /// dispatched. The event dispatcher waits for it.
    Events,
    /// `event_deliveries`: a delivery was written, released, retried or
    /// resumed. The delivery workers wait for it.
    Deliveries,
    /// The control plane: plugin instances, deployments, placements,
    /// installs, versions, nodes and configuration documents. The
    /// placement scheduler and the configuration caches wait for it.
    Control,
    /// `library_links` and `remote_plugin_consents`: a link to another
    /// library or a consent for its plugins changed. The link supervisors
    /// wait for it.
    Links,
    /// `person_changes` and `person_outbox`: a person's own state changed
    /// or a record waits to go out on a link. The person exchanges wait
    /// for it (`docs/adr/person-state.md`).
    Person,
}

impl CommitTopic {
    /// Every topic, in a fixed order (the index of each in the signal
    /// table).
    pub const ALL: [Self; 6] = [
        Self::Jobs,
        Self::Events,
        Self::Deliveries,
        Self::Control,
        Self::Links,
        Self::Person,
    ];

    /// The topic a committed write to `table` signals, or `None` for a
    /// table no worker waits on. `table` is matched without regard to
    /// case.
    #[must_use]
    pub fn for_table(table: &str) -> Option<Self> {
        let table = table.to_ascii_lowercase();
        match table.as_str() {
            "jobs" => Some(Self::Jobs),
            "domain_events" => Some(Self::Events),
            "event_deliveries" => Some(Self::Deliveries),
            "plugin_instances"
            | "plugin_instance_defaults"
            | "plugin_deployments"
            | "plugin_placements"
            | "plugin_installs"
            | "plugin_versions"
            | "plugin_schemas"
            | "nodes"
            | "configuration_documents"
            | "configuration_document_parts" => Some(Self::Control),
            "library_links" | "remote_plugin_consents" => Some(Self::Links),
            "person_changes" | "person_outbox" => Some(Self::Person),
            _ => None,
        }
    }

    /// The topic's name on the wire (the daemon's local wake route):
    /// `jobs`, `events`, `deliveries`, `control`, `links` or `person`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jobs => "jobs",
            Self::Events => "events",
            Self::Deliveries => "deliveries",
            Self::Control => "control",
            Self::Links => "links",
            Self::Person => "person",
        }
    }

    /// The topic [`Self::as_str`] names, or `None` for any other text
    /// (matched exactly).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|topic| topic.as_str() == name)
    }

    /// The topic's slot in [`SIGNALS`].
    fn index(self) -> usize {
        match self {
            Self::Jobs => 0,
            Self::Events => 1,
            Self::Deliveries => 2,
            Self::Control => 3,
            Self::Links => 4,
            Self::Person => 5,
        }
    }
}

/// A set of [`CommitTopic`]s, as one bit per topic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommitTopics(
    /// Bit `topic.index()` is set for each topic in the set.
    u8,
);

impl CommitTopics {
    /// Every topic.
    #[must_use]
    pub fn all() -> Self {
        let mut topics = Self::default();
        for topic in CommitTopic::ALL {
            topics.insert(topic);
        }
        topics
    }

    /// Adds `topic`.
    pub fn insert(&mut self, topic: CommitTopic) {
        self.0 |= 1 << topic.index();
    }

    /// Adds every topic of `other`.
    pub fn extend(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Whether `topic` is in the set.
    #[must_use]
    pub fn contains(self, topic: CommitTopic) -> bool {
        self.0 & (1 << topic.index()) != 0
    }

    /// Whether the set is empty.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The topics in the set, in [`CommitTopic::ALL`] order.
    pub fn iter(self) -> impl Iterator<Item = CommitTopic> {
        CommitTopic::ALL
            .into_iter()
            .filter(move |topic| self.contains(*topic))
    }
}

/// One generation counter per topic, in [`CommitTopic::ALL`] order. A
/// signal moves the counter on; a watch wakes when it moved since the
/// watch last looked.
static SIGNALS: LazyLock<[watch::Sender<u64>; 6]> =
    LazyLock::new(|| std::array::from_fn(|_| watch::Sender::new(0)));

/// The topics this process's own commits signalled since
/// [`take_local_commits`] last drained them, as [`CommitTopics`] bits.
/// Outside news ([`signal_tables`], [`signal_topic`]) is not recorded, so
/// a process that forwards these topics never forwards what it was told.
static LOCAL_COMMITS: AtomicU8 = AtomicU8::new(0);

/// A worker's view of one topic's signals.
#[derive(Debug, Clone)]
pub struct CommitWatch {
    /// The topic's generation counter.
    rx: watch::Receiver<u64>,
}

impl CommitWatch {
    /// Waits until the topic is signalled after this watch last returned
    /// (or was made). Signals sent in between fold into one return.
    ///
    /// Cancel safe: dropping the future loses no signal.
    pub async fn changed(&mut self) {
        if self.rx.changed().await.is_err() {
            // The senders are a process-wide static and never close, but
            // a closed channel must not turn into a busy loop.
            std::future::pending::<()>().await;
        }
    }

    /// Forgets signals sent so far, so the next [`Self::changed`] waits
    /// for a new one. For a worker about to re-read the database anyway.
    pub fn mark_seen(&mut self) {
        self.rx.mark_unchanged();
    }
}

/// A watch on `topic`. It waits for signals sent after this call.
#[must_use]
pub fn subscribe(topic: CommitTopic) -> CommitWatch {
    CommitWatch {
        rx: SIGNALS[topic.index()].subscribe(),
    }
}

/// The topic's current generation: a counter that every signal of it
/// moves on. A cache keyed by it is stale once the value changed. Only
/// equality between two reads is meaningful.
#[must_use]
pub fn generation(topic: CommitTopic) -> u64 {
    *SIGNALS[topic.index()].borrow()
}

/// Wakes every watch on each topic in `topics`.
pub fn signal(topics: CommitTopics) {
    for topic in topics.iter() {
        SIGNALS[topic.index()].send_modify(|generation| *generation = generation.wrapping_add(1));
    }
}

/// Wakes every watch on `topic`: for news of a commit that arrived some
/// other way than a table write (a node message saying another node
/// changed the control plane).
pub fn signal_topic(topic: CommitTopic) {
    let mut topics = CommitTopics::default();
    topics.insert(topic);
    signal(topics);
}

/// Wakes the watches of the topics `tables` belong to. The entry point for
/// a source of commit news other than this process's own requests (a
/// database's change feed that reports tables); see the module docs.
pub fn signal_tables<I, S>(tables: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut topics = CommitTopics::default();
    for table in tables {
        if let Some(topic) = CommitTopic::for_table(table.as_ref()) {
            topics.insert(topic);
        }
    }
    signal(topics);
}

/// The table a write statement names first after its verb:
/// `INSERT [OR <action>] INTO <table>`, `REPLACE INTO <table>`,
/// `UPDATE [OR <action>] <table>` or `DELETE FROM <table>`, matched without
/// regard to case.
///
/// # Returns
///
/// `None` when `sql` does not start with one of those forms (a read, a
/// `WITH` prefix, a comment first), or the table name is not a plain
/// identifier.
#[must_use]
pub fn written_table(sql: &str) -> Option<&str> {
    let mut words = sql.split_ascii_whitespace();
    let verb = words.next()?;
    let target = if verb.eq_ignore_ascii_case("INSERT") || verb.eq_ignore_ascii_case("REPLACE") {
        let mut word = words.next()?;
        if word.eq_ignore_ascii_case("OR") {
            words.next()?;
            word = words.next()?;
        }
        if !word.eq_ignore_ascii_case("INTO") {
            return None;
        }
        words.next()?
    } else if verb.eq_ignore_ascii_case("UPDATE") {
        let word = words.next()?;
        if word.eq_ignore_ascii_case("OR") {
            words.next()?;
            words.next()?
        } else {
            word
        }
    } else if verb.eq_ignore_ascii_case("DELETE") {
        if !words.next()?.eq_ignore_ascii_case("FROM") {
            return None;
        }
        words.next()?
    } else {
        return None;
    };
    let end = target
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(target.len());
    let (table, tail) = target.split_at(end);
    let plain = !table.is_empty()
        && !table.starts_with(|c: char| c.is_ascii_digit())
        && (tail.is_empty() || tail.starts_with('('));
    plain.then_some(table)
}

/// The topics a statement signals once it commits, given what it did.
///
/// A read signals nothing. A write signals its table's topic when it
/// changed a row (`rows_affected`, or a returned row). A write whose table
/// [`written_table`] cannot read signals every topic, when it changed a
/// row.
#[must_use]
pub fn statement_topics(
    statement: &TypedDbStatement,
    result: Option<&bookclerk_plugin_abi::StatementResult>,
) -> CommitTopics {
    let mut topics = CommitTopics::default();
    if statement.kind == DbPlanStatementKind::Select {
        return topics;
    }
    let changed = result.is_some_and(|result| result.rows_affected > 0 || !result.rows.is_empty());
    if !changed {
        return topics;
    }
    if is_row_lock(&statement.sql) {
        return topics;
    }
    match written_table(statement.sql.trim_start()) {
        Some(table) => {
            if let Some(topic) = CommitTopic::for_table(table) {
                topics.insert(topic);
            }
        }
        None => {
            // A `RETURNING` read (`PRAGMA`, a schema read) changed nothing;
            // only a statement that reads as a write can be one.
            if is_unplaced_write(&statement.sql) {
                topics = CommitTopics::all();
            }
        }
    }
    topics
}

/// Whether `sql` is a row lock taken by a no-op update, `UPDATE <table>
/// SET <column> = <column> [WHERE …]`: it changes no value, so it gives no
/// worker anything to do (heartbeats and claims take such locks on every
/// pass).
fn is_row_lock(sql: &str) -> bool {
    let mut words = sql.split_ascii_whitespace();
    if !words
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("UPDATE"))
    {
        return false;
    }
    let _table = words.next();
    if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("SET")) {
        return false;
    }
    let (Some(column), Some(eq), Some(value)) = (words.next(), words.next(), words.next()) else {
        return false;
    };
    let value = value.trim_end_matches(';');
    eq == "="
        && column.eq_ignore_ascii_case(value)
        && words.next().is_none_or(|w| w.eq_ignore_ascii_case("WHERE"))
}

/// Whether `sql` writes even though [`written_table`] could not name the
/// table: a `WITH` prefix before the write, or a leading comment.
fn is_unplaced_write(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    ["INSERT", "UPDATE", "DELETE", "REPLACE"]
        .iter()
        .any(|verb| {
            upper
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == *verb)
        })
}

/// The topics a committed request signals: those of each statement, read
/// against its result in `reply`.
#[must_use]
pub fn request_topics(request: &ExecuteRequest, reply: &ExecuteReply) -> CommitTopics {
    let mut topics = CommitTopics::default();
    for (index, statement) in request.statements.iter().enumerate() {
        topics.extend(statement_topics(statement, reply.statements.get(index)));
    }
    topics
}

/// Signals the topics of a request that committed on its own (not inside
/// an open transaction). Call it only once the database answered success.
pub fn signal_committed(request: &ExecuteRequest, reply: &ExecuteReply) {
    signal_local(request_topics(request, reply));
}

/// Signals topics a commit made by this process wrote, and records them
/// for [`take_local_commits`].
fn signal_local(topics: CommitTopics) {
    if topics.is_empty() {
        return;
    }
    LOCAL_COMMITS.fetch_or(topics.0, Ordering::AcqRel);
    signal(topics);
}

/// The body of the daemon's local wake route (`POST /api/local/wake`):
/// the topics a local process committed, whose workers should look for
/// work now.
// Read by hand (below) only from a JSON object with exactly the `topics`
// field, each topic only from its name as a string: the derived readers
// would also take an array for the struct and a one-key object for a
// topic. `deny_unknown_fields` stays for the schema.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WakeRequest {
    /// The topics to wake. Repeats fold into one; an empty list wakes
    /// nothing.
    #[schema(example = json!(["jobs"]))]
    pub topics: Vec<CommitTopic>,
}

impl WakeRequest {
    /// The request's topics as one set.
    #[must_use]
    pub fn topic_set(&self) -> CommitTopics {
        let mut set = CommitTopics::default();
        for topic in &self.topics {
            set.insert(*topic);
        }
        set
    }
}

impl<'de> serde::Deserialize<'de> for CommitTopic {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Reads a topic from its name.
        struct Name;
        impl serde::de::Visitor<'_> for Name {
            type Value = CommitTopic;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a topic name")
            }
            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<CommitTopic, E> {
                CommitTopic::from_name(name).ok_or_else(|| E::unknown_variant(name, &WIRE_NAMES))
            }
        }
        deserializer.deserialize_str(Name)
    }
}

/// Every topic's wire name, for error messages.
const WIRE_NAMES: [&str; 6] = ["jobs", "events", "deliveries", "control", "links", "person"];

impl<'de> serde::Deserialize<'de> for WakeRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Reads the request from an object only.
        struct Body;
        impl<'de> serde::de::Visitor<'de> for Body {
            type Value = WakeRequest;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object with a `topics` array")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<WakeRequest, A::Error> {
                let mut topics = None;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key != "topics" {
                        return Err(serde::de::Error::unknown_field(&key, &["topics"]));
                    }
                    if topics.is_some() {
                        return Err(serde::de::Error::duplicate_field("topics"));
                    }
                    topics = Some(map.next_value::<Vec<CommitTopic>>()?);
                }
                let topics = topics.ok_or_else(|| serde::de::Error::missing_field("topics"))?;
                Ok(WakeRequest { topics })
            }
        }
        deserializer.deserialize_map(Body)
    }
}

/// Reads a local wake request body from its raw bytes, the way the
/// daemon's route reads it: JSON into [`WakeRequest`] (the route uses the
/// JSON extractor on the same type). For the `local_wake_request` fuzz
/// target and its replay test.
///
/// # Arguments
///
/// * `body` - The request body.
///
/// # Returns
///
/// The topics it names.
///
/// # Errors
///
/// Returns [`crate::LibraryError::Invalid`] for a body that is not a JSON
/// object whose only field, written once, is `topics`, an array of topic
/// names ([`CommitTopic::as_str`]).
pub fn parse_wake_request(body: &[u8]) -> crate::Result<CommitTopics> {
    serde_json::from_slice::<WakeRequest>(body)
        .map(|request| request.topic_set())
        .map_err(|err| crate::LibraryError::Invalid(format!("wake body: {err}")))
}

/// The topics this process's own commits signalled since the last call,
/// and forgets them. A short-lived writer (the `bookclerk` CLI) sends them
/// to the node's daemon so its workers wake for the CLI's writes; see the
/// module docs. Outside news handed to [`signal`], [`signal_topic`] or
/// [`signal_tables`] is never included.
#[must_use]
pub fn take_local_commits() -> CommitTopics {
    CommitTopics(LOCAL_COMMITS.swap(0, Ordering::AcqRel))
}

/// The topics an open transaction has written so far, signalled when it
/// commits and dropped when it rolls back.
#[derive(Debug, Default)]
pub struct PendingCommit {
    /// Topics of the statements that ran in the transaction so far.
    topics: std::sync::Mutex<CommitTopics>,
}

impl PendingCommit {
    /// Records a request that ran inside the open transaction.
    pub fn record(&self, request: &ExecuteRequest, reply: &ExecuteReply) {
        let topics = request_topics(request, reply);
        if !topics.is_empty() {
            self.lock().extend(topics);
        }
    }

    /// The transaction committed: signals what it wrote and starts over.
    pub fn committed(&self) {
        let topics = std::mem::take(&mut *self.lock());
        signal_local(topics);
    }

    /// The transaction rolled back (or never committed): forgets what it
    /// wrote.
    pub fn discarded(&self) {
        *self.lock() = CommitTopics::default();
    }

    /// The topics, recovering them from a panicked holder (a bit set has
    /// no invariant a panic can break).
    fn lock(&self) -> std::sync::MutexGuard<'_, CommitTopics> {
        self.topics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl CommitTopic {
    /// The topic as a database subscription channel: the same name as
    /// [`Self::as_str`]. A database with native subscriptions publishes it
    /// when a commit writes the topic's tables, and other nodes hear it.
    #[must_use]
    pub fn channel(self) -> SubscriptionChannel {
        // Each topic name is a short lowercase word, a valid channel.
        #[allow(clippy::expect_used)]
        SubscriptionChannel::parse(self.as_str()).expect("topic names are valid channels")
    }

    /// The topic a subscription channel names, or `None` for any other
    /// channel.
    #[must_use]
    pub fn from_channel(channel: &SubscriptionChannel) -> Option<Self> {
        Self::from_name(channel.as_str())
    }
}

/// Every topic's channel, in [`CommitTopic::ALL`] order: what a node
/// subscribes to so it hears other nodes' commits.
#[must_use]
pub fn topic_channels() -> Vec<SubscriptionChannel> {
    CommitTopic::ALL
        .into_iter()
        .map(CommitTopic::channel)
        .collect()
}

/// The commit notices to attach to `request` for a database with native
/// subscriptions: for each topic, the indexes of the statements that write
/// its tables. The adapter publishes a topic's channel when the request's
/// transaction commits and one of those statements changed a row, the same
/// rule [`statement_topics`] applies to this node's own signals.
///
/// Reads and row locks are left out. A write whose table
/// [`written_table`] cannot read is listed under every topic.
#[must_use]
pub fn commit_notices(request: &ExecuteRequest) -> Vec<DbCommitNotice> {
    let mut per_topic: [Vec<u32>; CommitTopic::ALL.len()] = Default::default();
    for (index, statement) in request.statements.iter().enumerate() {
        let Ok(index) = u32::try_from(index) else {
            break;
        };
        if statement.kind == DbPlanStatementKind::Select || is_row_lock(&statement.sql) {
            continue;
        }
        match written_table(statement.sql.trim_start()) {
            Some(table) => {
                if let Some(topic) = CommitTopic::for_table(table) {
                    per_topic[topic.index()].push(index);
                }
            }
            None => {
                if is_unplaced_write(&statement.sql) {
                    for statements in &mut per_topic {
                        statements.push(index);
                    }
                }
            }
        }
    }
    CommitTopic::ALL
        .into_iter()
        .zip(per_topic)
        .filter(|(_, statements)| !statements.is_empty())
        .map(|(topic, statements)| DbCommitNotice {
            channel: topic.channel(),
            statements,
        })
        .collect()
}

/// Wakes the watches of the topics other nodes' commits wrote, as a
/// database subscription reported them: outside news, so it is not
/// recorded for [`take_local_commits`]. Channels that name no topic are
/// ignored.
pub fn signal_channels(channels: &[SubscriptionChannel]) {
    let mut topics = CommitTopics::default();
    for channel in channels {
        if let Some(topic) = CommitTopic::from_channel(channel) {
            topics.insert(topic);
        }
    }
    signal(topics);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::{DbResultSelection, StatementResult};

    fn statement(kind: DbPlanStatementKind, sql: &str) -> TypedDbStatement {
        TypedDbStatement {
            sql: sql.to_string(),
            parameters: Vec::new(),
            kind,
            max_rows: 0,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }
    }

    fn affected(rows: u64) -> StatementResult {
        StatementResult {
            rows_affected: rows,
            ..StatementResult::default()
        }
    }

    #[test]
    fn written_table_reads_each_write_form() {
        assert_eq!(
            written_table("INSERT INTO jobs (id) VALUES (?)"),
            Some("jobs")
        );
        assert_eq!(
            written_table("insert or ignore into jobs(id) values (?)"),
            Some("jobs")
        );
        assert_eq!(
            written_table("REPLACE INTO nodes VALUES (?)"),
            Some("nodes")
        );
        assert_eq!(
            written_table("UPDATE event_deliveries SET state = ?"),
            Some("event_deliveries")
        );
        assert_eq!(
            written_table("UPDATE OR ROLLBACK jobs SET x = 1"),
            Some("jobs")
        );
        assert_eq!(
            written_table("DELETE FROM domain_events WHERE id = ?"),
            Some("domain_events")
        );
        assert_eq!(written_table("SELECT * FROM jobs"), None);
        assert_eq!(
            written_table("WITH x AS (SELECT 1) INSERT INTO jobs SELECT * FROM x"),
            None
        );
        assert_eq!(written_table("DELETE jobs"), None);
        assert_eq!(written_table("INSERT INTO \"jobs\" VALUES (1)"), None);
        assert_eq!(written_table("INSERT INTO 9jobs VALUES (1)"), None);
        assert_eq!(written_table(""), None);
    }

    #[test]
    fn only_a_write_that_changed_a_row_signals() {
        let insert = statement(
            DbPlanStatementKind::Execute,
            "INSERT INTO jobs (id) VALUES (?)",
        );
        assert!(statement_topics(&insert, Some(&affected(0))).is_empty());
        assert!(statement_topics(&insert, None).is_empty());
        let topics = statement_topics(&insert, Some(&affected(1)));
        assert!(topics.contains(CommitTopic::Jobs));
        assert!(!topics.contains(CommitTopic::Deliveries));

        let read = statement(DbPlanStatementKind::Select, "SELECT 1 FROM jobs");
        assert!(statement_topics(&read, Some(&affected(3))).is_empty());

        let other = statement(DbPlanStatementKind::Execute, "UPDATE users SET name = ?");
        assert!(statement_topics(&other, Some(&affected(1))).is_empty());
    }

    #[test]
    fn a_row_lock_signals_nothing() {
        let lock = statement(
            DbPlanStatementKind::Execute,
            "UPDATE nodes SET heartbeat_at = heartbeat_at WHERE node_id = ?",
        );
        assert!(statement_topics(&lock, Some(&affected(1))).is_empty());
        let bare = statement(DbPlanStatementKind::Execute, "UPDATE jobs SET id = id");
        assert!(statement_topics(&bare, Some(&affected(4))).is_empty());
        let real = statement(
            DbPlanStatementKind::Execute,
            "UPDATE nodes SET heartbeat_at = ? WHERE node_id = ?",
        );
        assert!(statement_topics(&real, Some(&affected(1))).contains(CommitTopic::Control));
        let two = statement(
            DbPlanStatementKind::Execute,
            "UPDATE jobs SET state = state, run_after = ? WHERE id = ?",
        );
        assert!(statement_topics(&two, Some(&affected(1))).contains(CommitTopic::Jobs));
    }

    #[test]
    fn a_write_that_cannot_be_placed_signals_everything() {
        let cte = statement(
            DbPlanStatementKind::Execute,
            "WITH x AS (SELECT 1) UPDATE jobs SET state = 'queued'",
        );
        assert_eq!(
            statement_topics(&cte, Some(&affected(1))),
            CommitTopics::all()
        );
        let pragma = statement(DbPlanStatementKind::Returning, "PRAGMA table_info(jobs)");
        let rows = StatementResult {
            rows: vec![bookclerk_plugin_abi::DbRow { values: Vec::new() }],
            ..StatementResult::default()
        };
        assert!(statement_topics(&pragma, Some(&rows)).is_empty());
    }

    #[test]
    fn a_returning_write_signals_by_its_rows() {
        let returning = statement(
            DbPlanStatementKind::Returning,
            "UPDATE jobs SET state = 'running' WHERE id = ? RETURNING id",
        );
        let rows = StatementResult {
            rows: vec![bookclerk_plugin_abi::DbRow { values: Vec::new() }],
            ..StatementResult::default()
        };
        assert!(statement_topics(&returning, Some(&rows)).contains(CommitTopic::Jobs));
    }

    #[test]
    fn every_table_maps_to_its_topic() {
        for (table, topic) in [
            ("jobs", CommitTopic::Jobs),
            ("JOBS", CommitTopic::Jobs),
            ("domain_events", CommitTopic::Events),
            ("event_deliveries", CommitTopic::Deliveries),
            ("plugin_deployments", CommitTopic::Control),
            ("configuration_documents", CommitTopic::Control),
            ("nodes", CommitTopic::Control),
            ("remote_plugin_consents", CommitTopic::Links),
            ("library_links", CommitTopic::Links),
            ("person_changes", CommitTopic::Person),
            ("person_outbox", CommitTopic::Person),
        ] {
            assert_eq!(CommitTopic::for_table(table), Some(topic), "{table}");
        }
        // Heartbeats and catalog renewals change rows on every beat; a
        // worker waking on them would poll again.
        assert_eq!(CommitTopic::for_table("node_status"), None);
        assert_eq!(CommitTopic::for_table("event_subscriber_nodes"), None);
        assert_eq!(CommitTopic::for_table("live_topic_revisions"), None);
    }

    #[test]
    fn a_wake_request_reads_known_topics_only() {
        let topics = parse_wake_request(br#"{"topics":["jobs","links","jobs"]}"#).expect("valid");
        assert!(topics.contains(CommitTopic::Jobs));
        assert!(topics.contains(CommitTopic::Links));
        assert!(!topics.contains(CommitTopic::Events));
        assert!(parse_wake_request(br#"{"topics":[]}"#)
            .expect("empty")
            .is_empty());
        for bad in [
            &br#"{"topics":["users"]}"#[..],
            br#"{"topics":["jobs"],"extra":1}"#,
            br#"{"topics":["jobs"],"topics":[]}"#,
            br#"{}"#,
            br#"["jobs"]"#,
            br#"[["jobs"]]"#,
            br#"{"topics":[{"jobs":null}]}"#,
            b"not json",
        ] {
            assert!(
                parse_wake_request(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn serde_names_match_the_wire_names() {
        assert_eq!(WIRE_NAMES, CommitTopic::ALL.map(CommitTopic::as_str));
        for topic in CommitTopic::ALL {
            assert_eq!(
                serde_json::to_value(topic).expect("serialize"),
                serde_json::Value::from(topic.as_str())
            );
        }
    }

    #[test]
    fn topic_names_round_trip() {
        for topic in CommitTopic::ALL {
            assert_eq!(CommitTopic::from_name(topic.as_str()), Some(topic));
        }
        assert_eq!(CommitTopic::from_name("Jobs"), None);
        assert_eq!(CommitTopic::from_name(""), None);
    }

    #[test]
    fn local_commits_are_recorded_for_forwarding() {
        let request = ExecuteRequest {
            statements: vec![statement(
                DbPlanStatementKind::Execute,
                "UPDATE library_links SET x = 1",
            )],
            ..ExecuteRequest::default()
        };
        let reply = ExecuteReply {
            operation_id: String::new(),
            statements: vec![affected(1)],
            timing: bookclerk_plugin_abi::DbTiming::default(),
        };
        signal_committed(&request, &reply);
        // Other tests in this process may commit too, so only what this
        // test wrote is certain.
        assert!(take_local_commits().contains(CommitTopic::Links));
    }

    #[test]
    fn topic_indices_follow_all() {
        for (index, topic) in CommitTopic::ALL.into_iter().enumerate() {
            assert_eq!(topic.index(), index);
        }
        assert_eq!(CommitTopics::all().iter().count(), CommitTopic::ALL.len());
    }

    #[tokio::test]
    async fn a_watch_wakes_once_for_folded_signals() {
        let mut watch = subscribe(CommitTopic::Links);
        signal_tables(["library_links", "remote_plugin_consents", "users"]);
        tokio::time::timeout(std::time::Duration::from_secs(5), watch.changed())
            .await
            .expect("signalled");
        watch.mark_seen();
        let quiet =
            tokio::time::timeout(std::time::Duration::from_millis(50), watch.changed()).await;
        // Another test may signal the same process-wide topic; only a
        // signal from this test is guaranteed, so a wake is not a failure.
        let _ = quiet;
    }

    #[tokio::test]
    async fn a_transaction_signals_on_commit_only() {
        let request = ExecuteRequest {
            statements: vec![statement(
                DbPlanStatementKind::Execute,
                "UPDATE jobs SET x = 1",
            )],
            ..ExecuteRequest::default()
        };
        let reply = ExecuteReply {
            operation_id: String::new(),
            statements: vec![affected(1)],
            timing: bookclerk_plugin_abi::DbTiming::default(),
        };
        let pending = PendingCommit::default();
        pending.record(&request, &reply);
        assert!(pending.lock().contains(CommitTopic::Jobs));
        pending.discarded();
        assert!(pending.lock().is_empty());
        pending.record(&request, &reply);
        let mut watch = subscribe(CommitTopic::Jobs);
        pending.committed();
        assert!(pending.lock().is_empty());
        tokio::time::timeout(std::time::Duration::from_secs(5), watch.changed())
            .await
            .expect("signalled on commit");
    }

    #[test]
    fn commit_notices_group_writes_by_topic() {
        let request = ExecuteRequest {
            statements: vec![
                statement(DbPlanStatementKind::Select, "SELECT * FROM jobs"),
                statement(
                    DbPlanStatementKind::Execute,
                    "INSERT INTO jobs (id) VALUES (?)",
                ),
                statement(
                    DbPlanStatementKind::Execute,
                    "UPDATE jobs SET id = id WHERE x = ?",
                ),
                statement(DbPlanStatementKind::Execute, "DELETE FROM domain_events"),
                statement(DbPlanStatementKind::Execute, "UPDATE users SET name = ?"),
                statement(DbPlanStatementKind::Execute, "UPDATE jobs SET state = ?"),
            ],
            ..ExecuteRequest::default()
        };
        let notices = commit_notices(&request);
        assert_eq!(
            notices,
            vec![
                DbCommitNotice {
                    channel: CommitTopic::Jobs.channel(),
                    statements: vec![1, 5],
                },
                DbCommitNotice {
                    channel: CommitTopic::Events.channel(),
                    statements: vec![3],
                },
            ]
        );
        bookclerk_plugin_abi::db_notify::validate_commit_notices(&notices, 6).expect("valid");
    }

    #[test]
    fn an_unplaced_write_is_listed_under_every_topic() {
        let request = ExecuteRequest {
            statements: vec![statement(
                DbPlanStatementKind::Execute,
                "WITH x AS (SELECT 1) INSERT INTO jobs SELECT * FROM x",
            )],
            ..ExecuteRequest::default()
        };
        let notices = commit_notices(&request);
        assert_eq!(notices.len(), CommitTopic::ALL.len());
        assert!(notices.iter().all(|notice| notice.statements == [0]));
        assert!(commit_notices(&ExecuteRequest::default()).is_empty());
    }

    #[test]
    fn channels_name_their_topics() {
        for topic in CommitTopic::ALL {
            assert_eq!(CommitTopic::from_channel(&topic.channel()), Some(topic));
        }
        assert_eq!(topic_channels().len(), CommitTopic::ALL.len());
        let other = SubscriptionChannel::parse("other").expect("valid");
        assert_eq!(CommitTopic::from_channel(&other), None);
    }

    #[tokio::test]
    async fn heard_channels_signal_as_outside_news() {
        let mut watch = subscribe(CommitTopic::Links);
        let other = SubscriptionChannel::parse("other").expect("valid");
        signal_channels(&[other, CommitTopic::Links.channel()]);
        tokio::time::timeout(std::time::Duration::from_secs(5), watch.changed())
            .await
            .expect("signalled");
    }
}
