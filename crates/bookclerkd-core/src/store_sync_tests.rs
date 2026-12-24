//! Store sync's consumer and its job, against an in-memory library and a
//! scripted store.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::unimplemented)]

use std::sync::Mutex;

use async_trait::async_trait;
use bookclerk_library::{
    catalog_subscribers_for_event, ChangeOrigin, FieldEdit, JobRecord, JobState, LibraryStore,
    SourceScope, UserRole, UserStateEdit,
};
use bookclerk_plugin_abi::{
    PersonalFields, PersonalStateChange, PersonalWriteOutcome, PersonalWriteStatus,
    ReadPersonalStateResult,
};
use bookclerk_source::{
    ContentSource, PersonalStateQuery, PersonalStateSupport, PersonalWriteReply, SourceAccount,
    SourceBrand,
};

use super::*;
use crate::test_support::test_state;

/// The storefront's plugin key.
const STORE: &str = "platform:bookclerk/audible";

/// A storefront that answers reads as told and keeps what is written.
struct Scripted {
    /// The instance the storefront is registered as.
    instance: String,
    /// The error every read answers with.
    error: Option<fn() -> SourceError>,
    /// Whether the store keeps reading state at all.
    keeps_state: bool,
    /// The outcome of every write.
    outcome: PersonalWriteStatus,
    /// Every change written.
    writes: Mutex<Vec<PersonalStateChange>>,
}

#[async_trait]
impl ContentSource for Scripted {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        STORE
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        Some(&self.instance)
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: "audible",
            name: "Audible",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    fn personal_state_support(&self) -> PersonalStateSupport {
        if !self.keeps_state {
            return PersonalStateSupport::default();
        }
        let ratings = PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        };
        PersonalStateSupport {
            reads: ratings.clone(),
            writes: ratings,
            ..PersonalStateSupport::default()
        }
    }

    async fn read_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _query: &PersonalStateQuery,
    ) -> bookclerk_source::Result<Option<ReadPersonalStateResult>> {
        match self.error {
            Some(error) => Err(error()),
            None => Ok(Some(ReadPersonalStateResult {
                entries: Vec::new(),
                next_cursor: String::new(),
                sync_token: String::new(),
                refreshed_credentials: None,
            })),
        }
    }

    async fn write_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        changes: &[PersonalStateChange],
    ) -> bookclerk_source::Result<PersonalWriteReply> {
        self.writes.lock().unwrap().extend_from_slice(changes);
        Ok(PersonalWriteReply {
            outcomes: changes
                .iter()
                .map(|change| PersonalWriteOutcome {
                    product_id: change.entry.product_id.clone(),
                    status: self.outcome,
                    code: None,
                    message: None,
                })
                .collect(),
            stop: None,
        })
    }

    async fn login(
        &self,
        _scope: &SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        unimplemented!("the sync never signs in")
    }

    async fn list_accounts(
        &self,
        _scope: &SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        unimplemented!("the sync never scans")
    }

    async fn fetch_title(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        unimplemented!("the sync never downloads")
    }
}

/// A daemon whose library has Riley's linked store account with one book.
struct Daemon {
    /// The daemon's state.
    state: Arc<AppState>,
    /// Its library.
    library: LibraryStore,
    /// Riley.
    user: i64,
    /// The book's work.
    work: String,
    /// The storefront's instance.
    instance: String,
    /// The daemon's files, kept until the test ends.
    _files: tempfile::TempDir,
}

impl Daemon {
    /// A daemon, with the storefront deployed on its node when `deployed`.
    async fn new(deployed: bool) -> Self {
        use bookclerk_control_plane as cp;
        let files = tempfile::tempdir().unwrap();
        let (state, library) = test_state(&files).await;
        let user = library
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        library
            .upsert_account(STORE, "riley-acct", "us", None, true, STORE)
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user, Some("Riley"))
            .await
            .unwrap()
            .id;
        library
            .link_account(identity, STORE, "riley-acct", STORE)
            .await
            .unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("B0SYNCJOB1", "riley-acct", "us", "A Title");
        book.plugin_key = STORE.into();
        book.source = STORE.into();
        let record = library.upsert_book(&book).await.unwrap();
        let work = library
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        let actor = cp::ConfigActor::Operator {
            id: "operator".into(),
        };
        let instance = cp::create_plugin_instance(&library, &actor, STORE, "")
            .await
            .unwrap()
            .id;
        if deployed {
            let node = this_node(&library).await;
            cp::ensure_plugin_deployment(
                &library,
                &actor,
                &instance,
                &node,
                cp::DesiredState::Present,
            )
            .await
            .unwrap();
        }
        upsert_catalog_row(&library, "node-a").await;
        Self {
            state,
            library,
            user,
            work,
            instance: instance.as_str().to_owned(),
            _files: files,
        }
    }

    /// Registers a storefront that answers every read with `error`.
    async fn storefront(
        &self,
        error: Option<fn() -> SourceError>,
        keeps_state: bool,
        outcome: PersonalWriteStatus,
    ) -> Arc<Scripted> {
        let source = Arc::new(Scripted {
            instance: self.instance.clone(),
            error,
            keeps_state,
            outcome,
            writes: Mutex::new(Vec::new()),
        });
        self.state
            .sources
            .write()
            .await
            .register(Arc::clone(&source) as Arc<dyn ContentSource>);
        source
    }

    /// Riley rates the book `stars` here.
    async fn rate(&self, stars: f64) {
        self.library
            .edit_user_title_state(
                self.user,
                &self.work,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(stars),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
    }

    /// Delivers the newest event of `event_type` to the store sync's
    /// consumer; answers the delivery as it stands afterwards, or `None`
    /// when the consumer does not subscribe to the event.
    async fn deliver(&self, event_type: &str) -> Option<EventDeliveryRecord> {
        let event = self
            .library
            .list_domain_events_for_queue(bookclerk_library::CORE_EVENTS_QUEUE, 100)
            .await
            .unwrap()
            .into_iter()
            .filter(|event| event.event_type == event_type)
            .max_by_key(|event| event.occurred_at)
            .expect("an event of that type");
        self.deliver_event(&event).await
    }

    /// [`Self::deliver`] for one event.
    async fn deliver_event(&self, event: &DomainEventRecord) -> Option<EventDeliveryRecord> {
        let unique = || uuid::Uuid::new_v4().to_string();
        let catalog = self.library.list_live_event_subscribers().await.unwrap();
        let subscribers = catalog_subscribers_for_event(&catalog, event);
        if subscribers.is_empty() {
            return None;
        }
        self.library
            .dispatch_event_deliveries(&event.id, &subscribers, &unique())
            .await
            .unwrap();
        let delivery = self
            .library
            .lease_next_event_delivery(
                "test-owner",
                60,
                &unique(),
                &[STORE_SYNC_CONSUMER_ID.to_string()],
                4,
                "node-a",
            )
            .await
            .unwrap()
            .expect("a delivery");
        run_store_sync_delivery(&self.state, &self.library, event, &delivery).await;
        self.library.get_event_delivery(&delivery.id).await.unwrap()
    }

    /// Every sync job in the library.
    async fn syncs(&self) -> Vec<JobRecord> {
        self.library
            .list_jobs(100)
            .await
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::PersonalSync)
            .collect()
    }

    /// Riley's wish for `title`, made by `origin`.
    async fn wish(
        &self,
        title: &str,
        origin: ChangeOrigin<'_>,
    ) -> bookclerk_library::TitleRequestRecord {
        let identity = self
            .library
            .ensure_local_portal_identity(self.user, Some("Riley"))
            .await
            .unwrap();
        self.library
            .create_title_request_for(
                &bookclerk_library::NewTitleRequest {
                    uuid: None,
                    identity_id: Some(identity.id),
                    title: title.into(),
                    authors: Some("An Author".into()),
                    asin: None,
                    isbn: None,
                    notes: None,
                    status: bookclerk_library::RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                },
                None,
                origin,
            )
            .await
            .unwrap()
    }

    /// How many syncs of `work_id` wait; marks every sync done, so a later
    /// one is counted alone.
    async fn take_syncs_of(&self, work_id: &str) -> usize {
        let waiting = self
            .syncs()
            .await
            .into_iter()
            .filter(|job| {
                job.state == JobState::Pending && job.payload.title.as_deref() == Some(work_id)
            })
            .count();
        self.alter_job("state = 'succeeded', created_at = '2020-01-01T00:00:00+00:00'")
            .await;
        waiting
    }

    /// Runs SQL on the only sync job's row.
    async fn alter_job(&self, set: &str) {
        use sea_orm::ConnectionTrait as _;
        self.library
            .db()
            .execute_unprepared(&format!(
                "UPDATE jobs SET {set} WHERE kind = 'personal_sync'"
            ))
            .await
            .unwrap();
    }

    /// Claims the only sync job and runs it.
    async fn run(&self) -> anyhow::Result<String> {
        self.alter_job("run_after = '2020-01-01T00:00:00+00:00'")
            .await;
        let pending = self.syncs().await.remove(0);
        let job = self
            .library
            .claim_job_by_id(&pending.id, pending.lease_generation, "test-owner", 300)
            .await
            .unwrap()
            .expect("the job is due");
        let ctx = JobExecCtx {
            fence: job.fence().unwrap(),
            cancel: Arc::default(),
            attempt_count: job.attempt_count,
            dedup_key: job.dedup_key,
            lease_expires_at: job.lease_expires_at,
            checkpoint: None,
            invocation_sequence: 1,
            host: None,
            host_bindings: None,
        };
        run_personal_sync(&self.state, &job.payload, Some(&ctx)).await
    }
}

/// The id of the only node.
async fn this_node(library: &LibraryStore) -> String {
    use sea_orm::EntityTrait as _;
    bookclerk_library::entities::nodes::Entity::find()
        .one(library.db())
        .await
        .unwrap()
        .expect("the bootstrapped node")
        .node_id
}

/// A patron's rating becomes one job on the store that holds the book;
/// more ratings while it waits join it, and the store then has the last.
#[tokio::test]
async fn a_patrons_ratings_become_one_sync_with_the_store() {
    let daemon = Daemon::new(true).await;
    let source = daemon
        .storefront(None, true, PersonalWriteStatus::Applied)
        .await;
    daemon.rate(4.0).await;
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
    let jobs = daemon.syncs().await;
    let [job] = jobs.as_slice() else {
        panic!("one sync, got {jobs:?}");
    };
    assert_eq!(job.state, JobState::Pending);
    assert_eq!(job.payload.title.as_deref(), Some(daemon.work.as_str()));
    assert_eq!(job.payload.account.as_deref(), Some("riley-acct"));
    assert_eq!(
        job.payload.plugin_instance_id.as_deref(),
        Some(daemon.instance.as_str())
    );
    assert!(
        !job.payload.requires.is_empty(),
        "runs where the store does"
    );

    daemon.rate(5.0).await;
    daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(daemon.syncs().await.len(), 1, "a burst is one sync");

    let detail = daemon.run().await.expect("the sync ran");
    assert_eq!(detail, "pulled=0 pushed=1 refused=0 wished=0 unwished=0");
    let writes = source.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].entry.rating_steps,
        Some(5),
        "five stars on the store's whole-star scale"
    );
}

/// What a sync, an import or a linked library wrote does not go back to
/// the stores from here.
#[tokio::test]
async fn only_the_patrons_own_changes_are_sent_on() {
    let daemon = Daemon::new(true).await;
    daemon
        .storefront(None, true, PersonalWriteStatus::Applied)
        .await;
    for origin in [
        ChangeOrigin::Store(STORE),
        ChangeOrigin::Library,
        ChangeOrigin::Import,
    ] {
        let before = daemon
            .library
            .personal_state(daemon.user, "a-work-nobody-read")
            .await
            .unwrap();
        daemon.rate(3.0).await;
        daemon
            .library
            .publish_personal_changes(daemon.user, &daemon.work, &before, origin)
            .await;
        let event = daemon
            .library
            .list_domain_events_for_queue(bookclerk_library::CORE_EVENTS_QUEUE, 100)
            .await
            .unwrap()
            .into_iter()
            .find(|event| {
                event
                    .payload
                    .contains(&format!("\"origin\":\"{}\"", origin.as_str()))
            })
            .expect("the event");
        assert!(daemon.deliver_event(&event).await.is_none(), "{origin:?}");
    }
    assert!(daemon.syncs().await.is_empty());
}

/// A change that comes while the store is being read may have been missed,
/// so its delivery waits and comes back.
#[tokio::test]
async fn a_change_during_a_running_sync_comes_back() {
    let daemon = Daemon::new(true).await;
    daemon
        .storefront(None, true, PersonalWriteStatus::Applied)
        .await;
    daemon.rate(4.0).await;
    daemon.deliver(RATING_SAVED).await.expect("subscribed");
    daemon
        .alter_job("state = 'running', created_at = '2020-01-01T00:00:00+00:00'")
        .await;
    daemon.rate(2.0).await;
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert!(delivery.lease_owner.is_none(), "{delivery:?}");
    assert_ne!(delivery.state.as_str(), "acked");
    assert_ne!(delivery.state.as_str(), "dead_letter");
}

/// A storefront deployed only on a branch with its own database gets no
/// job, since no node could ever claim it.
#[tokio::test]
async fn a_storefront_only_on_a_branch_queues_nothing() {
    use sea_orm::ActiveModelTrait as _;
    let daemon = Daemon::new(true).await;
    bookclerk_library::entities::nodes::ActiveModel {
        node_id: sea_orm::ActiveValue::Unchanged(this_node(&daemon.library).await),
        kind: sea_orm::ActiveValue::Set("branch".into()),
        ..Default::default()
    }
    .update(daemon.library.db())
    .await
    .unwrap();
    daemon.rate(4.0).await;
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
    assert!(daemon.syncs().await.is_empty());
}

/// Nothing is queued for a store that keeps no reading state, for one
/// deployed nowhere, or for a work the library does not know.
#[tokio::test]
async fn a_change_no_store_takes_queues_nothing() {
    let daemon = Daemon::new(false).await;
    daemon.rate(4.0).await;
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
    assert!(daemon.syncs().await.is_empty(), "deployed nowhere");

    daemon
        .storefront(None, false, PersonalWriteStatus::Applied)
        .await;
    daemon.rate(3.0).await;
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
    assert!(daemon.syncs().await.is_empty(), "keeps no reading state");

    for (user_id, work_id) in [(Some(daemon.user), None), (None, Some(daemon.work.clone()))] {
        let unknown = Change {
            user_id,
            work_id,
            origin: Origin::Patron,
            previous_work_id: None,
        };
        assert!(queue_syncs(
            &daemon.state,
            &daemon.library,
            &unknown,
            EDIT_DELAY,
            Utc::now()
        )
        .await
        .unwrap());
    }
    assert!(daemon.syncs().await.is_empty());
}

/// A wish the patron makes, or that a follow makes for them, reaches their
/// stores, and so does taking it back; one read from a store's own list,
/// from a linked library or from the command line does not.
#[tokio::test]
async fn a_patrons_wishes_become_syncs() {
    let daemon = Daemon::new(true).await;
    daemon
        .storefront(None, true, PersonalWriteStatus::Applied)
        .await;
    for (origin, added, removed) in [
        (ChangeOrigin::Patron, 1, 1),
        (ChangeOrigin::Host, 1, 0),
        (ChangeOrigin::Store(STORE), 0, 0),
        (ChangeOrigin::Library, 0, 0),
        (ChangeOrigin::Import, 0, 0),
    ] {
        let wish = daemon.wish(&format!("Wished by {origin:?}"), origin).await;
        let delivery = daemon.deliver(WISHLIST_ADDED).await.expect("subscribed");
        assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
        assert_eq!(
            daemon.take_syncs_of(&wish.work_id).await,
            added,
            "{origin:?}"
        );
        daemon
            .library
            .update_title_request_status(
                &wish.uuid,
                bookclerk_library::RequestStatus::Cancelled,
                None,
                origin,
            )
            .await
            .unwrap();
        let delivery = daemon.deliver(WISHLIST_REMOVED).await.expect("subscribed");
        assert_eq!(delivery.state.as_str(), "acked", "{delivery:?}");
        assert_eq!(
            daemon.take_syncs_of(&wish.work_id).await,
            removed,
            "{origin:?}"
        );
    }
}

/// A wish the store lookups place on another work syncs that work; lookups
/// that leave it where it was sync nothing.
#[tokio::test]
async fn a_wish_that_moves_syncs_its_new_work() {
    let daemon = Daemon::new(true).await;
    daemon
        .storefront(None, true, PersonalWriteStatus::Applied)
        .await;
    let wish = daemon.wish("A Guess", ChangeOrigin::Patron).await;
    let moved = daemon
        .library
        .repoint_title_request(
            &wish.uuid,
            &bookclerk_library::WishWork {
                work_id: daemon.work.clone(),
                edition_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(moved, bookclerk_library::Repointed::Moved);
    daemon.deliver(WISHLIST_UPDATED).await.expect("subscribed");
    assert_eq!(daemon.take_syncs_of(&daemon.work).await, 1);

    let settled = Change {
        user_id: Some(daemon.user),
        work_id: Some(daemon.work.clone()),
        origin: Origin::Host,
        previous_work_id: None,
    };
    assert!(!settled.goes_to_stores(WISHLIST_UPDATED));
}

/// A payload the consumer cannot read is not tried again.
#[tokio::test]
async fn an_unreadable_event_is_dead_lettered() {
    let daemon = Daemon::new(true).await;
    daemon
        .library
        .publish_domain_event(bookclerk_library::PublishDomainEventSpec {
            event_type: RATING_SAVED.into(),
            schema_version: 1,
            dedup_key: "bad".into(),
            payload: r#"{"origin":"patron","userId":"seven"}"#.into(),
            ..bookclerk_library::PublishDomainEventSpec::default()
        })
        .await
        .unwrap();
    let delivery = daemon.deliver(RATING_SAVED).await.expect("subscribed");
    assert_eq!(delivery.state.as_str(), "dead_letter", "{delivery:?}");
}

/// A store that asks for time parks the sync; a sign-in that no longer
/// works ends it; an outage is left to the queue's retries.
#[tokio::test]
async fn a_failed_sync_waits_ends_or_retries_by_its_reason() {
    let failed_for_good = |err: &anyhow::Error| err.downcast_ref::<JobFailedForGood>().is_some();
    let daemon = Daemon::new(true).await;
    daemon.rate(4.0).await;
    let applied = PersonalWriteStatus::Applied;

    daemon
        .storefront(
            Some(|| SourceError::RateLimited(Some(Duration::from_millis(1)))),
            true,
            applied,
        )
        .await;
    daemon.deliver(RATING_SAVED).await.expect("subscribed");
    let detail = daemon.run().await.expect("parked");
    assert!(detail.starts_with(JOB_SUSPENDED_DETAIL_PREFIX), "{detail}");
    let parked = daemon.syncs().await.remove(0);
    assert_eq!(parked.state, JobState::Pending, "{parked:?}");

    daemon
        .storefront(
            Some(|| SourceError::Auth("signed out".into())),
            true,
            applied,
        )
        .await;
    let err = daemon.run().await.expect_err("signed out");
    assert!(failed_for_good(&err), "{err:#}");

    daemon
        .alter_job("state = 'pending', lease_owner = NULL")
        .await;
    daemon
        .storefront(Some(|| SourceError::Api("503".into())), true, applied)
        .await;
    let err = daemon.run().await.expect_err("the store is down");
    assert!(!failed_for_good(&err), "{err:#}");

    // The library keeps the change for the next try.
    daemon
        .alter_job("state = 'pending', lease_owner = NULL")
        .await;
    daemon
        .storefront(None, true, PersonalWriteStatus::Failed)
        .await;
    let err = daemon.run().await.expect_err("the write failed");
    assert!(!failed_for_good(&err), "{err:#}");

    daemon
        .alter_job("state = 'pending', lease_owner = NULL")
        .await;
    daemon.storefront(None, false, applied).await;
    let detail = daemon.run().await.expect("nothing to do");
    assert_eq!(detail, "the store keeps no reading state");
}

/// A job that names no account, or whose storefront stopped, says so.
#[tokio::test]
async fn a_sync_without_its_account_or_storefront_fails() {
    let daemon = Daemon::new(true).await;
    let err = run_personal_sync(&daemon.state, &JobPayload::default(), None)
        .await
        .expect_err("no account");
    assert!(err.downcast_ref::<JobFailedForGood>().is_some(), "{err:#}");
    daemon.rate(4.0).await;
    daemon.deliver(RATING_SAVED).await.expect("subscribed");
    let err = daemon.run().await.expect_err("no storefront");
    assert!(err.downcast_ref::<JobFailedForGood>().is_none(), "{err:#}");
}

/// A sync waits for the branch that keeps a sign-in as often as
/// [`KEEPER_WAITS`] says, and for a rate limit until the next scan is
/// nearer.
#[test]
fn waits_grow_and_end() {
    let minutes = |n: u64| Duration::from_secs(n * 60);
    let kept = SourceError::SignInKeptElsewhere("a branch keeps it".into());
    assert_eq!(wait_after(&kept, minutes(1)), Some(minutes(2)));
    assert_eq!(wait_after(&kept, minutes(3)), Some(minutes(5)));
    assert_eq!(wait_after(&kept, minutes(8)), Some(minutes(20)));
    assert_eq!(wait_after(&kept, minutes(28)), None);

    let limited = |wait| SourceError::RateLimited(wait);
    assert_eq!(
        wait_after(&limited(None), Duration::ZERO),
        Some(RATE_LIMIT_WAIT)
    );
    assert_eq!(
        wait_after(&limited(Some(Duration::from_secs(1))), Duration::ZERO),
        Some(EDIT_DELAY),
        "never sooner than an edit's own wait"
    );
    assert_eq!(
        wait_after(&limited(Some(minutes(600))), Duration::ZERO),
        None
    );
    assert_eq!(wait_after(&limited(None), RATE_LIMIT_GIVE_UP), None);
    assert_eq!(
        wait_after(&SourceError::Api("503".into()), Duration::ZERO),
        None
    );
}

/// Each event waits as long as the change it reports needs.
#[test]
fn listening_syncs_sooner_than_an_edit() {
    assert_eq!(delay_of(PROGRESS_UPDATED), CLOSE_DELAY);
    assert_eq!(delay_of(PROGRESS_FINISHED), CLOSE_DELAY);
    for edit in [
        READING_STATUS_CHANGED,
        RATING_SAVED,
        RATING_REMOVED,
        REVIEW_SAVED,
        REVIEW_REMOVED,
        WISHLIST_ADDED,
        WISHLIST_UPDATED,
        WISHLIST_REMOVED,
    ] {
        assert_eq!(delay_of(edit), EDIT_DELAY, "{edit}");
    }
    assert!(is_store_sync_consumer_id(STORE_SYNC_CONSUMER_ID));
    assert!(!is_store_sync_consumer_id("host:discover"));
    assert_eq!(catalog_subscriptions().len(), STORE_SYNC_EVENT_TYPES.len());
}
