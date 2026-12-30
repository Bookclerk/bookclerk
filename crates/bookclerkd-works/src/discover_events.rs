//! Discover's host consumer of taste events.
//!
//! Stored shelves go stale when someone's taste changes: a wish is added,
//! refined or dropped (`wishlist_*`), a patron follows a series or person
//! (`follow_*`), finishes a book (`progress_finished`) or rates one
//! (`rating_*`), someone opens a recommended book and lets that count
//! (`host:recommendation_visited`), a listening sync shows someone started or finished a book
//! (`progress_synced`), or the household acquires a book
//! (`book_acquired`). The daemon registers one library-wide consumer,
//! [`DISCOVER_CONSUMER_ID`], on the durable outbox for those types, and each
//! delivery queues the Discover jobs the change affects, each claimable only
//! after [`EVENT_DEBOUNCE`] so a burst of changes folds into one refresh per
//! person. Every event also queues one ranking of the shared request queue
//! ([`crate::request_queue_job`]). See `docs/internals/discovery.md`, *Taste
//! events*.

use std::time::Duration;

use bookclerk_library::{
    DiscoverSubject, DomainEventRecord, EventCatalogSubscription, EventDeliveryRecord, JobKind,
    JobPayload, JobTrigger, LibraryStore, BOOK_ACQUIRED, FOLLOW_ADDED, FOLLOW_REMOVED,
    FOLLOW_UPDATED, HOLDING_ADDED, HOLDING_REMOVED, PROGRESS_FINISHED, PROGRESS_SYNCED,
    RATING_REMOVED, RATING_SAVED, RECOMMENDATION_VISITED, WISHLIST_ADDED, WISHLIST_REMOVED,
    WISHLIST_UPDATED,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use tracing::{debug, warn};

use crate::api::AppState;
use crate::discover_jobs::{enqueue_discover_candidates, enqueue_discover_feed};
use crate::jobs::{starts_too_soon, AdmitJob};
use crate::request_queue_job::{enqueue_request_queue_rank, request_queue_ranked_since};

/// Catalog id of Discover's consumer. The `host:` scheme is not a plugin
/// key provenance (`cargo:`, `platform:`, `path:` …) nor a node consumer
/// (`node:`), so it never collides with a plugin's deliveries. Every node
/// registers the same id; the catalog collapses them into one subscriber,
/// so each event is handled once in the library.
pub const DISCOVER_CONSUMER_ID: &str = "host:discover";

/// How long a queued refresh waits before it may run, so the changes of
/// one sync or one browsing session fold into a single job per person.
pub const EVENT_DEBOUNCE: Duration = Duration::from_secs(30);

/// How long the wish owner's own fetch waits: they are looking at the page,
/// so their shelves follow their wish quickly, while wishes clicked in a
/// row still fold into one job.
pub const OWNER_DEBOUNCE: Duration = Duration::from_secs(2);

/// How long an owner's wish waits before it is tried again when the fetch
/// it needs had already started (it may have read the wishlist before the
/// wish). Shorter than [`EVENT_DEBOUNCE`], so a wish clicked during a fetch
/// gets its own fetch soon after; `MAX_RETRIES` of these still outlast a
/// slow fetch (a store's 20 s deadline plus the ranking).
pub const OWNER_RETRY: Duration = Duration::from_secs(5);

/// Redeliveries before a delivery is dead-lettered. A delivery is retried
/// (after [`EVENT_DEBOUNCE`]) only while a job it needs has already started,
/// so twenty retries cover ten minutes of a slow storefront fetch.
const MAX_RETRIES: u32 = 20;

/// The event types that change what Discover shows someone.
///
/// A holding added or removed changes which works the household holds,
/// so it moves seeds and owned titles like an acquire does.
///
/// A follow changes only the follower's seeds and their "From what you
/// follow" row, and a finished or rated book only the seeds of the patron
/// who read it.
pub const TASTE_EVENT_TYPES: [&str; 14] = [
    WISHLIST_ADDED,
    WISHLIST_UPDATED,
    WISHLIST_REMOVED,
    FOLLOW_ADDED,
    FOLLOW_UPDATED,
    FOLLOW_REMOVED,
    PROGRESS_FINISHED,
    RATING_SAVED,
    RATING_REMOVED,
    PROGRESS_SYNCED,
    BOOK_ACQUIRED,
    HOLDING_ADDED,
    HOLDING_REMOVED,
    RECOMMENDATION_VISITED,
];

/// True when `plugin_id` is Discover's consumer.
#[must_use]
pub fn is_discover_consumer_id(plugin_id: &str) -> bool {
    plugin_id == DISCOVER_CONSUMER_ID
}

/// The consumer's catalog subscriptions: schema 1 of each taste event.
#[must_use]
pub fn catalog_subscriptions() -> Vec<EventCatalogSubscription> {
    TASTE_EVENT_TYPES
        .iter()
        .map(|event_type| {
            let mut sub = EventCatalogSubscription::new(*event_type, vec![1]);
            sub.max_retries = Some(MAX_RETRIES);
            sub
        })
        .collect()
}

/// Heartbeats this node's row for Discover's consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    if let Err(err) = library
        .upsert_event_subscriber(
            node_id,
            DISCOVER_CONSUMER_ID,
            &catalog_subscriptions(),
            true,
        )
        .await
    {
        warn!(error = %err, "discover consumer catalog upsert failed");
    }
}

/// What a taste event changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taste {
    /// One person's wishlist (`wishlist_*`): their seeds, and the
    /// household wish counts everyone's ranking reads.
    Wishlist {
        /// Portal identity that wished, or `None` for an operator wish
        /// (which seeds no one's storefront fetch).
        identity_id: Option<i64>,
    },
    /// One person's follows (`follow_*`): their seeds only.
    Follow(Follower),
    /// A book one patron opened from a message or a shelf
    /// (`host:recommendation_visited`), by user id: their seeds, when they
    /// let visits count.
    Visitor(i64),
    /// A book one patron finished or rated (`progress_finished`,
    /// `rating_*`), by user id: their seeds, and the household taste the
    /// request queue is ranked by.
    Reader(i64),
    /// Something the whole household reads (`progress_synced`,
    /// `book_acquired`, `holding_added`, `holding_removed`): seeds and
    /// owned books for anyone, including the household fallback.
    Household,
}

/// Whose follows changed: a Discover subject, by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follower {
    /// The operator.
    Operator,
    /// A first-party user.
    User(i64),
    /// A portal identity without a user.
    Portal(i64),
}

impl Follower {
    /// Reads a stored subject key.
    fn parse(key: &str) -> Option<Self> {
        Some(match DiscoverSubject::parse(key)? {
            DiscoverSubject::Operator => Self::Operator,
            DiscoverSubject::User(id) => Self::User(id),
            DiscoverSubject::Portal(id) => Self::Portal(id),
        })
    }

    /// The subject whose Discover the follow changes.
    fn subject(self) -> DiscoverSubject {
        match self {
            Self::Operator => DiscoverSubject::Operator,
            Self::User(id) => DiscoverSubject::User(id),
            Self::Portal(id) => DiscoverSubject::Portal(id),
        }
    }
}

/// The part of a `follow_*` payload the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowPayload {
    /// The follower's Discover subject key.
    subject_key: String,
}

/// The part of a reading event's payload the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderPayload {
    /// The patron (`users.id`).
    user_id: i64,
}

/// The part of a `wishlist_*` payload the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WishlistPayload {
    /// The entry's uuid (required, so a foreign body is refused).
    #[allow(dead_code)] // Read only to validate the payload's shape.
    request_id: String,
    /// The portal identity that wished, when any.
    #[serde(default)]
    identity_id: Option<i64>,
}

/// Parses an event into the taste it changed.
///
/// # Errors
///
/// Returns why the event cannot be handled: a type this consumer does not
/// subscribe to, or a body that is not the host's.
fn parse_taste(event: &DomainEventRecord) -> Result<Taste, String> {
    let kind = event.event_type.as_str();
    let bad = |err: serde_json::Error| format!("bad {kind} payload: {err}");
    match kind {
        WISHLIST_ADDED | WISHLIST_UPDATED | WISHLIST_REMOVED => {
            serde_json::from_str::<WishlistPayload>(&event.payload)
                .map(|p| Taste::Wishlist {
                    identity_id: p.identity_id,
                })
                .map_err(bad)
        }
        FOLLOW_ADDED | FOLLOW_UPDATED | FOLLOW_REMOVED => {
            serde_json::from_str::<FollowPayload>(&event.payload)
                .map_err(bad)
                .and_then(|p| {
                    Follower::parse(&p.subject_key)
                        .map(Taste::Follow)
                        .ok_or_else(|| format!("{kind} names no subject: {}", p.subject_key))
                })
        }
        PROGRESS_FINISHED | RATING_SAVED | RATING_REMOVED => {
            serde_json::from_str::<ReaderPayload>(&event.payload)
                .map(|p| Taste::Reader(p.user_id))
                .map_err(bad)
        }
        RECOMMENDATION_VISITED => serde_json::from_str::<ReaderPayload>(&event.payload)
            .map(|p| Taste::Visitor(p.user_id))
            .map_err(bad),
        PROGRESS_SYNCED | BOOK_ACQUIRED | HOLDING_ADDED | HOLDING_REMOVED => Ok(Taste::Household),
        other => Err(format!("not a taste event: {other}")),
    }
}

/// The Discover jobs one event queues.
#[derive(Debug, Default, PartialEq, Eq)]
struct RefreshPlan {
    /// Subjects whose storefront candidates are fetched again (each fetch
    /// then queues its own ranking).
    fetch: Vec<DiscoverSubject>,
    /// Subjects whose stored candidates are only ranked again.
    rank: Vec<DiscoverSubject>,
}

/// Decides which subjects an event refreshes, and how.
///
/// A wish changes its owner's seeds, so the owner's candidates are fetched
/// again; everyone else's shelves read household wish counts, so they are
/// re-ranked. A finished or rated book moves only its reader's seeds. A
/// household change can move anyone's seeds, so every subject
/// with stored shelves fetches again; the shared store-call cache answers
/// the calls that did not change. Apart from the wish owner, a subject with
/// no stored shelves is left to its first read.
///
/// # Arguments
///
/// * `taste` - What the event changed.
/// * `owner` - The wish owner's subject, when the identity still exists.
/// * `with_feeds` - Every subject with stored shelves.
fn plan_refresh(
    taste: Taste,
    owner: Option<DiscoverSubject>,
    with_feeds: Vec<DiscoverSubject>,
) -> RefreshPlan {
    match taste {
        Taste::Wishlist { .. } => {
            let rank = with_feeds
                .into_iter()
                .filter(|subject| Some(subject) != owner.as_ref())
                .collect();
            RefreshPlan {
                fetch: owner.into_iter().collect(),
                rank,
            }
        }
        Taste::Follow(_) => RefreshPlan {
            fetch: owner.into_iter().collect(),
            rank: Vec::new(),
        },
        Taste::Reader(user_id) | Taste::Visitor(user_id) => RefreshPlan {
            fetch: with_feeds
                .into_iter()
                .filter(|subject| *subject == DiscoverSubject::User(user_id))
                .collect(),
            rank: Vec::new(),
        },
        Taste::Household => RefreshPlan {
            fetch: with_feeds,
            rank: Vec::new(),
        },
    }
}

/// The subject a portal identity's Discover rows are stored under: its
/// user's when it is linked to one, otherwise its own.
///
/// # Errors
///
/// Returns the library error.
async fn identity_subject(
    library: &LibraryStore,
    identity_id: i64,
) -> bookclerk_library::Result<Option<DiscoverSubject>> {
    Ok(library
        .get_portal_identity_by_id(identity_id)
        .await?
        .map(|identity| match identity.user_id {
            Some(user_id) => DiscoverSubject::User(user_id),
            None => DiscoverSubject::Portal(identity.id),
        }))
}

/// What queueing a plan found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queued {
    /// Every job is new, or folded into one that has not started yet.
    Done,
    /// A job the plan needs has already started or finished (it may have read the data
    /// before this change) or the queue is full, so the delivery comes
    /// back after [`EVENT_DEBOUNCE`] to queue it again.
    Later,
}

/// Queues the jobs an event's taste change needs.
///
/// # Errors
///
/// Returns a library or admission error.
async fn queue_for(
    state: &AppState,
    library: &LibraryStore,
    taste: Taste,
    since: DateTime<Utc>,
) -> anyhow::Result<Queued> {
    if let Taste::Visitor(user_id) = taste {
        if !library.engagement_consent(user_id).await?.taste {
            return Ok(Queued::Done);
        }
    }
    let owner = match taste {
        Taste::Wishlist {
            identity_id: Some(id),
        } => identity_subject(library, id).await?,
        Taste::Follow(follower) => Some(follower.subject()),
        Taste::Wishlist { identity_id: None }
        | Taste::Reader(_)
        | Taste::Visitor(_)
        | Taste::Household => None,
    };
    let with_feeds = library.list_discover_feed_subjects().await?;
    let plan = plan_refresh(taste, owner.clone(), with_feeds);
    let mut outcome = Queued::Done;
    // The jobs that wait for this change, while every one it needs does:
    // the next change the whole library reads needs only them.
    let mut waiting = Some(Vec::new());
    // Host-initiated, like the daily refresh: no person asked for it.
    // A retry skips subjects an earlier attempt already covered, so jobs
    // that finished in between are not queued again ahead of the subjects
    // still waiting for room in the queue.
    for subject in &plan.fetch {
        if covered_since(library, JobKind::DiscoverCandidates, subject, since).await? {
            waiting = None;
            continue;
        }
        // The wish owner waits less: they just acted and are watching.
        let delay = if matches!(taste, Taste::Wishlist { .. } | Taste::Follow(_))
            && Some(subject) == owner.as_ref()
        {
            OWNER_DEBOUNCE
        } else {
            EVENT_DEBOUNCE
        };
        let admitted =
            enqueue_discover_candidates(state, subject, JobTrigger::Scheduler, delay).await?;
        if starts_too_soon(library, &admitted).await? {
            outcome = Queued::Later;
        }
        note_waiting(&mut waiting, admitted);
    }
    for subject in &plan.rank {
        if covered_since(library, JobKind::DiscoverFeed, subject, since).await? {
            continue;
        }
        let admitted =
            enqueue_discover_feed(state, subject, JobTrigger::Scheduler, EVENT_DEBOUNCE).await?;
        if starts_too_soon(library, &admitted).await? {
            outcome = Queued::Later;
        }
    }
    // Every taste event but a follow and a visit can move the shared request
    // queue: a wish adds or drops an entry, an acquire or a new holding hides
    // one, listening shifts taste.
    let moves_queue = !matches!(taste, Taste::Follow(_) | Taste::Visitor(_));
    if moves_queue {
        if request_queue_ranked_since(library, since).await? {
            waiting = None;
        } else {
            let admitted =
                enqueue_request_queue_rank(state, JobTrigger::Scheduler, EVENT_DEBOUNCE).await?;
            if starts_too_soon(library, &admitted).await? {
                outcome = Queued::Later;
            }
            note_waiting(&mut waiting, admitted);
        }
    }
    if taste == Taste::Household {
        let jobs = waiting.filter(|_| outcome == Queued::Done);
        state.taste_jobs.keep(jobs.unwrap_or_default());
    }
    debug!(
        fetch = plan.fetch.len(),
        rank = plan.rank.len(),
        ?outcome,
        "discover refresh queued for a taste event"
    );
    Ok(outcome)
}

/// Adds the job `admitted` left waiting to `waiting`, or clears it when
/// there is none.
fn note_waiting(waiting: &mut Option<Vec<String>>, admitted: AdmitJob) {
    match admitted {
        AdmitJob::Created(id) | AdmitJob::Duplicate(id) => {
            if let Some(waiting) = waiting {
                waiting.push(id);
            }
        }
        AdmitJob::QueueFull => *waiting = None,
    }
}

/// True when a `kind` job for `subject` was admitted at or after `since`
/// (the event's creation), so it reads the change and needs no new job.
///
/// # Errors
///
/// Returns the library error.
async fn covered_since(
    library: &LibraryStore,
    kind: JobKind,
    subject: &DiscoverSubject,
    since: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let payload = JobPayload {
        subject: Some(subject.key()),
        ..JobPayload::default()
    };
    Ok(library
        .job_admitted_since(&kind.dedup_key(&payload), since)
        .await?)
}

/// Handles one claimed delivery for Discover's consumer: queue the
/// refreshes, then ack; retry later when a needed job has already started;
/// dead-letter a body this consumer cannot read.
///
/// # Arguments
///
/// * `state` - Daemon state (for job admission).
/// * `library` - Open library store.
/// * `event` - The delivered event.
/// * `delivery` - The claimed delivery.
pub async fn run_discover_delivery(
    state: &AppState,
    library: &LibraryStore,
    event: &DomainEventRecord,
    delivery: &EventDeliveryRecord,
) {
    let fence = delivery.fence();
    let taste = match parse_taste(event) {
        Ok(taste) => taste,
        Err(reason) => {
            warn!(event_id = %event.id, %reason, "discover consumer refused an event");
            let _ = library.dead_letter_event_delivery(&fence, &reason).await;
            return;
        }
    };
    // A scan adds one holding per book: while the jobs the first of them
    // queued have not started, they read the rest too.
    if taste == Taste::Household
        && library
            .jobs_still_pending(&state.taste_jobs.kept())
            .await
            .unwrap_or(false)
    {
        crate::catalog_fill::note_holding(state, event);
        if let Err(err) = library.ack_event_delivery(&fence).await {
            warn!(delivery_id = %delivery.id, error = %err, "discover delivery update failed");
        }
        return;
    }
    // Catalog fill wants the series and people of a newly held or wished
    // book; best effort, apart from the delivery's outcome.
    crate::catalog_fill::on_event(state, library, event).await;
    let result = match queue_for(state, library, taste, event.created_at).await {
        Ok(Queued::Done) => library.ack_event_delivery(&fence).await,
        Ok(Queued::Later) => {
            let wait = match taste {
                Taste::Wishlist {
                    identity_id: Some(_),
                } => OWNER_RETRY,
                Taste::Follow(_) => OWNER_RETRY,
                Taste::Wishlist { identity_id: None }
                | Taste::Reader(_)
                | Taste::Visitor(_)
                | Taste::Household => EVENT_DEBOUNCE,
            };
            let run_after = chrono::Duration::from_std(wait)
                .map(|d| Utc::now() + d)
                .unwrap_or_else(|_| Utc::now());
            library
                .retry_event_delivery(
                    &fence,
                    run_after,
                    "a discover job for this change already started",
                )
                .await
        }
        Err(err) => {
            warn!(event_id = %event.id, error = %err, "discover consumer could not queue a refresh");
            library
                .fail_event_delivery(&fence, &format!("{err:#}"))
                .await
        }
    };
    if let Err(err) = result {
        warn!(delivery_id = %delivery.id, error = %err, "discover delivery update failed");
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{
        catalog_subscribers_for_event, JobKind, JobRecord, JobState, NewTitleRequest,
        PublishDomainEventSpec, RequestStatus, SeedScope,
    };

    use super::*;

    /// An outbox record with `event_type` and `payload`, for the parser.
    fn event(event_type: &str, payload: &str) -> DomainEventRecord {
        serde_json::from_value(serde_json::json!({
            "id": "e",
            "event_type": event_type,
            "schema_version": 1,
            "occurred_at": Utc::now(),
            "account_id": "",
            "correlation_id": "",
            "causation_id": "",
            "dedup_key": "",
            "payload": payload,
            "ordering_key": "",
            "dispatch_state": "pending",
            "created_at": Utc::now(),
        }))
        .expect("record")
    }

    #[test]
    fn events_parse_into_the_taste_they_changed() {
        assert_eq!(
            parse_taste(&event(
                WISHLIST_ADDED,
                r#"{"requestId":"r","identityId":4,"workId":"w"}"#
            )),
            Ok(Taste::Wishlist {
                identity_id: Some(4)
            })
        );
        assert_eq!(
            parse_taste(&event(WISHLIST_REMOVED, r#"{"requestId":"r"}"#)),
            Ok(Taste::Wishlist { identity_id: None })
        );
        assert!(parse_taste(&event(WISHLIST_UPDATED, "{}")).is_err());
        for reading in [PROGRESS_FINISHED, RATING_SAVED, RATING_REMOVED] {
            assert_eq!(
                parse_taste(&event(reading, r#"{"userId":7,"workId":"w"}"#)),
                Ok(Taste::Reader(7)),
                "{reading}"
            );
            assert!(parse_taste(&event(reading, "{}")).is_err(), "{reading}");
        }
        assert_eq!(
            parse_taste(&event(PROGRESS_SYNCED, "not json")),
            Ok(Taste::Household)
        );
        for household in ["book_acquired", "holding_added", "holding_removed"] {
            assert_eq!(
                parse_taste(&event(household, "{}")),
                Ok(Taste::Household),
                "{household}"
            );
        }
        assert!(parse_taste(&event("edition_linked", "{}")).is_err());
    }

    #[test]
    fn a_follow_change_refetches_only_its_followers_discover() {
        for (key, follower) in [
            ("operator", Follower::Operator),
            ("user:7", Follower::User(7)),
            ("portal:3", Follower::Portal(3)),
        ] {
            let body = serde_json::json!({ "subjectKey": key }).to_string();
            assert_eq!(
                parse_taste(&event(FOLLOW_ADDED, &body)),
                Ok(Taste::Follow(follower)),
                "{key}"
            );
            assert_eq!(follower.subject().key(), key);
        }
        assert!(parse_taste(&event(FOLLOW_UPDATED, "{}")).is_err());
        assert!(parse_taste(&event(FOLLOW_REMOVED, r#"{"subjectKey":"nobody"}"#)).is_err());

        let owner = DiscoverSubject::User(7);
        let plan = plan_refresh(
            Taste::Follow(Follower::User(7)),
            Some(owner.clone()),
            vec![owner.clone(), DiscoverSubject::User(8)],
        );
        assert_eq!(plan.fetch, vec![owner]);
        assert!(plan.rank.is_empty(), "no one else's ranking reads a follow");
    }

    #[test]
    fn a_wish_fetches_for_its_owner_and_reranks_everyone_else() {
        let owner = DiscoverSubject::User(1);
        let others = vec![
            owner.clone(),
            DiscoverSubject::User(2),
            DiscoverSubject::Operator,
        ];
        let wish = Taste::Wishlist {
            identity_id: Some(9),
        };
        assert_eq!(
            plan_refresh(wish, Some(owner.clone()), others.clone()),
            RefreshPlan {
                fetch: vec![owner],
                rank: vec![DiscoverSubject::User(2), DiscoverSubject::Operator],
            }
        );
        // An operator wish (or one from a deleted identity) seeds no one.
        assert_eq!(
            plan_refresh(Taste::Wishlist { identity_id: None }, None, others.clone()).fetch,
            Vec::new()
        );
        // A book someone finished moves only their own shelves, and none
        // when they have none stored.
        assert_eq!(
            plan_refresh(Taste::Reader(2), None, others.clone()).fetch,
            vec![DiscoverSubject::User(2)]
        );
        assert_eq!(
            plan_refresh(Taste::Reader(3), None, others.clone()),
            RefreshPlan::default()
        );
        assert_eq!(
            plan_refresh(Taste::Household, None, others.clone()),
            RefreshPlan {
                fetch: others,
                rank: Vec::new(),
            }
        );
    }

    #[test]
    fn the_consumer_never_collides_with_a_plugin_or_node() {
        assert!(is_discover_consumer_id(DISCOVER_CONSUMER_ID));
        assert!(!bookclerk_control_plane::is_node_consumer_id(
            DISCOVER_CONSUMER_ID
        ));
        assert!(bookclerk_plugin_catalog::PluginKey::parse(DISCOVER_CONSUMER_ID).is_err());
        let subs = catalog_subscriptions();
        let types: Vec<&str> = subs.iter().map(|s| s.event_type.as_str()).collect();
        assert_eq!(types, TASTE_EVENT_TYPES);
        assert!(subs
            .iter()
            .all(|s| s.max_attempts() == Some(MAX_RETRIES + 1)));
    }

    #[tokio::test]
    async fn only_a_pending_duplicate_absorbs_a_change() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        assert!(
            !starts_too_soon(&library, &AdmitJob::Created(String::from("j")))
                .await
                .expect("check")
        );
        assert!(starts_too_soon(&library, &AdmitJob::QueueFull)
            .await
            .expect("check"));
        // A duplicate that finished (or vanished) before the read may have
        // read its inputs before the change.
        assert!(
            starts_too_soon(&library, &AdmitJob::Duplicate(String::from("gone")))
                .await
                .expect("check")
        );
        let admitted = enqueue_discover_feed(
            &state,
            &DiscoverSubject::Operator,
            JobTrigger::Scheduler,
            EVENT_DEBOUNCE,
        )
        .await
        .expect("admit");
        let AdmitJob::Created(id) = admitted else {
            panic!("expected a new job, got {admitted:?}");
        };
        assert!(!starts_too_soon(&library, &AdmitJob::Duplicate(id))
            .await
            .expect("check"));
    }

    /// A retry skips a subject only when a job for it was admitted after the
    /// event and has not failed, so finished refreshes are not queued again.
    #[tokio::test]
    async fn a_job_admitted_after_the_event_covers_its_subject() {
        use sea_orm::ConnectionTrait;
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let subject = DiscoverSubject::Operator;
        let covered = |since| covered_since(&library, JobKind::DiscoverFeed, &subject, since);
        let before = Utc::now();
        assert!(!covered(before).await.expect("no job yet"));
        let AdmitJob::Created(id) =
            enqueue_discover_feed(&state, &subject, JobTrigger::Scheduler, EVENT_DEBOUNCE)
                .await
                .expect("admit")
        else {
            panic!("expected a new job");
        };
        assert!(covered(before).await.expect("pending"));
        // Another kind for the same subject is not the same work.
        assert!(
            !covered_since(&library, JobKind::DiscoverCandidates, &subject, before)
                .await
                .expect("other kind")
        );
        let mark = |state: &'static str| {
            let sql = format!("UPDATE jobs SET state = '{state}' WHERE id = '{id}'");
            let db = library.db().clone();
            async move { db.execute_unprepared(&sql).await.expect("mark") }
        };
        mark("succeeded").await;
        assert!(covered(before).await.expect("succeeded"));
        // A job admitted before the event may have read the old data.
        let after = Utc::now() + chrono::Duration::seconds(1);
        assert!(!covered(after).await.expect("older job"));
        mark("failed").await;
        assert!(!covered(before).await.expect("failed"));
    }

    /// Dispatches the newest outbox row of `event_type` and claims it as
    /// Discover's consumer.
    async fn claim(
        library: &LibraryStore,
        event_type: &str,
    ) -> (DomainEventRecord, EventDeliveryRecord) {
        let event = library
            .list_domain_events_for_queue(bookclerk_library::CORE_EVENTS_QUEUE, 100)
            .await
            .expect("events")
            .into_iter()
            .filter(|e| e.event_type == event_type)
            .max_by_key(|e| e.occurred_at)
            .expect("an event of that type");
        let catalog = library
            .list_live_event_subscribers()
            .await
            .expect("catalog");
        let subscribers = catalog_subscribers_for_event(&catalog, &event);
        assert_eq!(subscribers.len(), 1, "one consumer across the library");
        library
            .dispatch_event_deliveries(&event.id, &subscribers, &uuid::Uuid::new_v4().to_string())
            .await
            .expect("dispatch");
        let delivery = library
            .lease_next_event_delivery(
                "test-owner",
                60,
                &uuid::Uuid::new_v4().to_string(),
                &[DISCOVER_CONSUMER_ID.to_string()],
                4,
                "node-a",
            )
            .await
            .expect("claim")
            .expect("a delivery for the discover consumer");
        (event, delivery)
    }

    /// Pending or running Discover jobs.
    async fn discover_jobs(library: &LibraryStore) -> Vec<JobRecord> {
        library
            .list_jobs(100)
            .await
            .expect("jobs")
            .into_iter()
            .filter(|j| matches!(j.kind, JobKind::DiscoverCandidates | JobKind::DiscoverFeed))
            .filter(|j| matches!(j.state, JobState::Pending | JobState::Running))
            .collect()
    }

    #[tokio::test]
    async fn taste_events_queue_debounced_refreshes() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        // Two nodes register; the catalog keeps one subscriber.
        upsert_catalog_row(&library, "node-a").await;
        upsert_catalog_row(&library, "node-b").await;

        let alice = library
            .create_user(bookclerk_library::UserRole::Member, Some("Alice"), None)
            .await
            .expect("user");
        let bob = library
            .create_user(bookclerk_library::UserRole::Member, Some("Bob"), None)
            .await
            .expect("user");
        let identity = library
            .link_portal_identity_to_user("audiobookshelf", "u1", alice.id, Some("alice"))
            .await
            .expect("identity");
        let owner = DiscoverSubject::User(alice.id);
        let other = DiscoverSubject::User(bob.id);
        for subject in [&owner, &other] {
            library
                .put_discover_feed(subject, "{}", SeedScope::Own, None)
                .await
                .expect("feed");
        }

        // Alice wishes for a book: her candidates are fetched again, Bob's
        // shelves re-ranked, both after the debounce.
        let wish = library
            .create_title_request(&NewTitleRequest {
                uuid: None,
                identity_id: Some(identity.id),
                title: "Hail Mary".into(),
                authors: Some("Andy Weir".into()),
                asin: Some("B00HAIL".into()),
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .expect("wish");
        let (event, delivery) = claim(&library, WISHLIST_ADDED).await;
        run_discover_delivery(&state, &library, &event, &delivery).await;
        let jobs = discover_jobs(&library).await;
        let mut queued: Vec<(JobKind, String)> = jobs
            .iter()
            .map(|j| (j.kind, j.payload.subject.clone().unwrap_or_default()))
            .collect();
        queued.sort_by_key(|(kind, subject)| (kind.as_str().to_string(), subject.clone()));
        assert_eq!(
            queued,
            vec![
                (JobKind::DiscoverCandidates, owner.key()),
                (JobKind::DiscoverFeed, other.key()),
            ]
        );
        assert!(
            jobs.iter().all(|j| j.run_after > Utc::now()),
            "refreshes wait out the debounce"
        );
        // The shared request queue is ranked again too, once for everyone.
        let passes: Vec<JobRecord> = library
            .list_jobs(100)
            .await
            .expect("jobs")
            .into_iter()
            .filter(|j| j.kind == JobKind::DiscoverRequestQueue)
            .collect();
        assert_eq!(passes.len(), 1, "{passes:?}");
        assert!(
            passes[0].run_after > Utc::now(),
            "the pass waits out the debounce"
        );
        let run_after = |kind: JobKind| {
            jobs.iter()
                .find(|j| j.kind == kind)
                .map(|j| j.run_after)
                .expect("job")
        };
        assert!(
            run_after(JobKind::DiscoverCandidates) < run_after(JobKind::DiscoverFeed),
            "the wish owner's fetch waits less than the others' ranking"
        );
        let acked = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(acked.state, "acked");

        // Alice's fetch starts; dropping the wish now must not be lost in
        // the running job, so the delivery comes back later.
        let fetch = jobs
            .iter()
            .find(|j| j.kind == JobKind::DiscoverCandidates)
            .expect("fetch job");
        // Skip the debounce so the worker can claim it now.
        {
            use sea_orm::ConnectionTrait;
            library
                .db()
                .execute_unprepared(&format!(
                    "UPDATE jobs SET run_after = '{}' WHERE id = '{}'",
                    (Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                    fetch.id
                ))
                .await
                .expect("make due");
        }
        library
            .claim_job_by_id(&fetch.id, fetch.lease_generation, "worker", 60)
            .await
            .expect("claim job")
            .expect("claimed");
        library
            .update_title_request_status(
                &wish.uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .expect("cancel");
        let (event, delivery) = claim(&library, WISHLIST_REMOVED).await;
        run_discover_delivery(&state, &library, &event, &delivery).await;
        let retried = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(retried.state, "pending", "{retried:?}");
        assert!(retried.run_after > Utc::now());

        // A household change fetches again for everyone with shelves.
        library
            .publish_domain_event(PublishDomainEventSpec {
                event_type: PROGRESS_SYNCED.into(),
                schema_version: 1,
                source: String::from("audiobookshelf"),
                dedup_key: String::from("progress_synced:test"),
                payload: String::from(r#"{"provider":"audiobookshelf","identityIds":[]}"#),
                ..PublishDomainEventSpec::default()
            })
            .await
            .expect("publish");
        let (event, delivery) = claim(&library, PROGRESS_SYNCED).await;
        run_discover_delivery(&state, &library, &event, &delivery).await;
        let fetches: Vec<String> = discover_jobs(&library)
            .await
            .into_iter()
            .filter(|j| j.kind == JobKind::DiscoverCandidates)
            .filter_map(|j| j.payload.subject)
            .collect();
        assert!(fetches.contains(&other.key()), "{fetches:?}");
        let state_after = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row")
            .state;
        // Alice's fetch is still running, so this one also comes back.
        assert_eq!(state_after, "pending");

        // A wishlist body that is not the host's is parked, not retried.
        library
            .publish_domain_event(PublishDomainEventSpec {
                event_type: WISHLIST_UPDATED.into(),
                schema_version: 1,
                dedup_key: String::from("wishlist_updated:bogus"),
                payload: String::from("{}"),
                ..PublishDomainEventSpec::default()
            })
            .await
            .expect("publish");
        let (event, delivery) = claim(&library, WISHLIST_UPDATED).await;
        assert_eq!(event.dedup_key, "wishlist_updated:bogus");
        run_discover_delivery(&state, &library, &event, &delivery).await;
        let parked = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(parked.state, "dead_letter");
    }

    /// While the jobs one new holding queued wait, the next holdings only
    /// note their listing for catalog fill; once one started, the next
    /// holding queues again and takes the noted listings with it.
    #[tokio::test]
    async fn holdings_of_one_scan_queue_their_jobs_once() {
        use sea_orm::ConnectionTrait;
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        upsert_catalog_row(&library, "node-a").await;
        library
            .put_discover_feed(&DiscoverSubject::Operator, "{}", SeedScope::Own, None)
            .await
            .expect("feed");
        let hold = |listing: &'static str| {
            let (state, library) = (&state, &library);
            async move {
                library
                    .publish_domain_event(PublishDomainEventSpec {
                        event_type: HOLDING_ADDED.into(),
                        schema_version: 1,
                        dedup_key: format!("holding_added:{listing}"),
                        payload: format!(r#"{{"listingId":"{listing}"}}"#),
                        ..PublishDomainEventSpec::default()
                    })
                    .await
                    .expect("publish");
                let (event, delivery) = claim(library, HOLDING_ADDED).await;
                run_discover_delivery(state, library, &event, &delivery).await;
                library
                    .get_event_delivery(&delivery.id)
                    .await
                    .expect("read")
                    .expect("row")
                    .state
            }
        };
        assert_eq!(hold("l1").await, "acked");
        let kept = state.taste_jobs.kept();
        assert_eq!(kept.len(), 2, "one fetch and one queue ranking");
        assert_eq!(hold("l2").await, "acked");
        assert_eq!(state.taste_jobs.take_held(), ["l2"]);
        assert_eq!(state.taste_jobs.kept(), kept);

        // The fetch starts: it may have read the library already.
        library
            .db()
            .execute_unprepared(&format!(
                "UPDATE jobs SET state = 'running' WHERE id = '{}'",
                kept[0]
            ))
            .await
            .expect("start");
        assert_eq!(hold("l3").await, "pending", "comes back for a new fetch");
        assert!(state.taste_jobs.kept().is_empty());
        assert!(state.taste_jobs.take_held().is_empty());
    }
}
