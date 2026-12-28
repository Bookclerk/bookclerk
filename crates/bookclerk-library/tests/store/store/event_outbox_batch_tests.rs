//! Dispatching, leasing and acking deliveries in batches: what each batch
//! holds, and that its cost does not grow with the backlog.

use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

use super::{UndispatchedEvent, CORE_EVENTS_QUEUE};
use crate::models::{
    EventCatalogSubscription, EventDeliveryRecord, EventSubscriber, PublishDomainEventOutcome,
    PublishDomainEventSpec,
};
use crate::test_support::{sqlite::memory, Profile, ProfileStore};
use crate::LibraryStore;

/// The consumer the tests lease for.
const CONSUMER: &str = "host:test-index";

/// Another subscriber of the same events.
const OTHER: &str = "host:other";

/// The node whose catalog holds both subscribers.
const NODE: &str = "node-a";

/// A library whose node subscribes `CONSUMER` and `OTHER` to
/// `edition_updated`, and `CONSUMER` to `holding_added` as well.
async fn library(profile: Profile) -> ProfileStore {
    let library = memory(profile).await;
    subscribe(library.store()).await;
    library
}

/// Subscribes both consumers on [`NODE`], as [`library`] says.
async fn subscribe(store: &LibraryStore) {
    let subs = |types: &[&str]| -> Vec<EventCatalogSubscription> {
        types
            .iter()
            .map(|event_type| EventCatalogSubscription::new(*event_type, vec![1]))
            .collect()
    };
    for (consumer, types) in [
        (CONSUMER, &["edition_updated", "holding_added"][..]),
        (OTHER, &["edition_updated"][..]),
    ] {
        store
            .upsert_event_subscriber(NODE, consumer, &subs(types), true)
            .await
            .unwrap();
    }
}

/// Publishes one event of `event_type` on `ordering_key`; answers its id.
async fn publish(
    store: &LibraryStore,
    event_type: &str,
    ordering_key: &str,
    dedup: &str,
) -> String {
    let outcome = store
        .publish_domain_event(PublishDomainEventSpec {
            id: String::new(),
            event_type: event_type.into(),
            schema_version: 1,
            account_id: String::new(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: dedup.into(),
            payload: "{}".into(),
            ordering_key: ordering_key.into(),
            queue_name: CORE_EVENTS_QUEUE.into(),
            ..PublishDomainEventSpec::default()
        })
        .await
        .unwrap();
    match outcome {
        PublishDomainEventOutcome::Created { id } => id,
        PublishDomainEventOutcome::Duplicate { existing_id } => panic!("duplicate {existing_id}"),
    }
}

/// Dispatches everything undispatched to its catalog subscribers in
/// batches; answers how many deliveries were created.
async fn dispatch(store: &LibraryStore) -> u64 {
    let catalog = store.list_live_event_subscribers().await.unwrap();
    let mut created = 0;
    loop {
        let (events, more) = store.undispatched_events(32).await.unwrap();
        let events: Vec<(UndispatchedEvent, Vec<EventSubscriber>)> = events
            .into_iter()
            .map(|pending| {
                let subs = crate::models::catalog_subscribers_for_event(&catalog, &pending.event);
                (pending, subs)
            })
            .collect();
        created += store.dispatch_events(&events).await.unwrap();
        if !more {
            return created;
        }
    }
}

/// Leases up to `limit` ready deliveries of `CONSUMER` as `owner`.
async fn lease(
    store: &LibraryStore,
    owner: &str,
    held: Option<&str>,
    limit: usize,
) -> Vec<EventDeliveryRecord> {
    store
        .lease_ready_event_deliveries(owner, 60, CONSUMER, NODE, held, limit)
        .await
        .unwrap()
        .into_iter()
        .map(|(event, delivery)| {
            assert_eq!(event.id, delivery.event_id);
            delivery
        })
        .collect()
}

/// The event ids of `deliveries`, in order.
fn events_of(deliveries: &[EventDeliveryRecord]) -> Vec<String> {
    deliveries.iter().map(|d| d.event_id.clone()).collect()
}

/// A batch dispatch gives each event its own subscribers and keeps the
/// order of one ordering key, for single claims as well; running it again
/// adds nothing.
#[tokio::test]
async fn a_dispatched_batch_keeps_subscribers_and_order() {
    for profile in Profile::ALL {
        let name = profile.name();
        let library = library(profile).await;
        let store = library.store();
        let mut published = Vec::new();
        for n in 0..40 {
            // `holding_added` has one subscriber, `edition_updated` two.
            let event_type = if n % 4 == 0 {
                "holding_added"
            } else {
                "edition_updated"
            };
            published.push(publish(store, event_type, "one-lane", &format!("d{n}")).await);
        }
        let (stale, _) = store.undispatched_events(4).await.unwrap();
        assert_eq!(dispatch(store).await, 40 + 30, "{name}");
        assert!(store.next_undispatched_event().await.unwrap().is_none());
        // A second dispatcher that read the events before writes nothing.
        // It counts nothing either.
        let again: Vec<_> = stale
            .into_iter()
            .map(|pending| (pending, vec![EventSubscriber::plugin("host:late")]))
            .collect();
        assert_eq!(store.dispatch_events(&again).await.unwrap(), 0, "{name}");
        let stats = crate::entities::event_outbox_stats::Entity::find_by_id(1i64)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stats.dispatch_count, 40, "{name}");
        assert!(stats.dispatch_latency_ms_sum >= 0, "{name}");

        for expected in &published {
            let claimed = store
                .lease_next_event_delivery(
                    "single",
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    &[CONSUMER.to_string()],
                    8,
                    NODE,
                )
                .await
                .unwrap()
                .expect("a ready delivery");
            assert_eq!(&claimed.event_id, expected, "{name}: lane order");
            assert_eq!(claimed.attempt_count, 1, "{name}");
            // The lane is held back while its head runs.
            assert!(
                store
                    .lease_next_event_delivery(
                        "second",
                        60,
                        &uuid::Uuid::new_v4().to_string(),
                        &[CONSUMER.to_string()],
                        8,
                        NODE,
                    )
                    .await
                    .unwrap()
                    .is_none(),
                "{name}: the lane's head is running"
            );
            assert!(store.ack_event_delivery(&claimed.fence()).await.unwrap());
        }
        let metrics = store.event_delivery_metrics().await.unwrap();
        assert_eq!(metrics.pending, 30, "{name}: the other subscriber's");
    }
}

/// A backlog whose events all go to many subscribers is split into requests
/// the database takes, with every lane still in order.
#[tokio::test]
async fn a_wide_backlog_is_dispatched_in_requests_that_fit() {
    const EVENTS: usize = 32;
    let subscribers: Vec<EventSubscriber> = (0..64)
        .map(|n| EventSubscriber::plugin(format!("host:wide-{n}")))
        .collect();
    for profile in Profile::ALL {
        let name = profile.name();
        let library = library(profile).await;
        let store = library.store();
        let mut published = Vec::new();
        for n in 0..EVENTS {
            published.push(publish(store, "edition_updated", "lane", &format!("w{n}")).await);
        }
        let (events, _) = store.undispatched_events(64).await.unwrap();
        let events: Vec<_> = events
            .into_iter()
            .map(|pending| (pending, subscribers.clone()))
            .collect();
        let created = store.dispatch_events(&events).await.unwrap();
        assert_eq!(created, (EVENTS * subscribers.len()) as u64, "{name}");
        assert!(store.next_undispatched_event().await.unwrap().is_none());
        let leased = store
            .lease_ready_event_deliveries("wide", 60, "host:wide-7", "", None, 64)
            .await
            .unwrap();
        let order: Vec<_> = leased.into_iter().map(|(event, _)| event.id).collect();
        assert_eq!(order, published, "{name}");
    }
}

/// A batch leaves an event alone whose subscriber list another dispatcher
/// froze after the batch read it, so the rest of that list is still served.
#[tokio::test]
async fn a_batch_leaves_a_list_frozen_meanwhile_to_be_resumed() {
    for profile in Profile::ALL {
        let name = profile.name();
        let library = library(profile).await;
        let store = library.store();
        let frozen = publish(store, "edition_updated", "a", "frozen").await;
        publish(store, "edition_updated", "b", "free").await;
        let (read, _) = store.undispatched_events(8).await.unwrap();
        assert!(read.iter().all(|pending| !pending.resuming), "{name}");

        // The other dispatcher froze its list and stopped before the end.
        let list = serde_json::to_string(&[EventSubscriber::plugin(OTHER)]).unwrap();
        crate::entities::domain_events::Entity::update_many()
            .col_expr(
                crate::entities::domain_events::Column::DispatchSnapshotJson,
                sea_orm::sea_query::Expr::value(list),
            )
            .filter(crate::entities::domain_events::Column::Id.eq(&frozen))
            .exec(store.db())
            .await
            .unwrap();

        let ours: Vec<_> = read
            .into_iter()
            .map(|pending| (pending, vec![EventSubscriber::plugin(CONSUMER)]))
            .collect();
        assert_eq!(store.dispatch_events(&ours).await.unwrap(), 1, "{name}");
        let (left, _) = store.undispatched_events(8).await.unwrap();
        assert_eq!(left.len(), 1, "{name}");
        assert_eq!(left[0].event.id, frozen, "{name}");
        assert!(left[0].resuming, "{name}");

        // The next pass serves the frozen list, not its own.
        assert_eq!(dispatch(store).await, 1, "{name}");
        let served = store
            .lease_ready_event_deliveries("other", 60, OTHER, NODE, None, 8)
            .await
            .unwrap();
        assert_eq!(served.len(), 1, "{name}");
        assert_eq!(served[0].0.id, frozen, "{name}");
        assert!(store.next_undispatched_event().await.unwrap().is_none());
    }
}

/// A batch takes a whole lane in order, leaves lanes behind a running or
/// waiting delivery alone, and joins the one its caller already holds.
#[tokio::test]
async fn a_leased_batch_respects_what_holds_a_lane_back() {
    for profile in Profile::ALL {
        let name = profile.name();
        let library = library(profile).await;
        let store = library.store();
        let mut ids = Vec::new();
        for (n, lane) in ["a", "b", "a", "", "b", "a", ""].into_iter().enumerate() {
            ids.push(publish(store, "holding_added", lane, &format!("l{n}")).await);
        }
        assert_eq!(dispatch(store).await, 7, "{name}");

        // The first of lane `a` alone; without naming it, the rest of the
        // lane waits.
        let first = lease(store, "first", None, 1).await;
        assert_eq!(events_of(&first), [ids[0].clone()], "{name}");
        // Lane `b`'s head fails and waits for its retry.
        let failing = lease(store, "failing", None, 1).await;
        assert_eq!(events_of(&failing), [ids[1].clone()], "{name}");
        store
            .retry_event_delivery(
                &failing[0].fence(),
                chrono::Utc::now() + chrono::Duration::hours(1),
                "later",
            )
            .await
            .unwrap();
        let free = lease(store, "free", None, 64).await;
        assert_eq!(events_of(&free), [ids[3].clone(), ids[6].clone()], "{name}");
        // The caller that holds the head takes the rest of the lane with it.
        let rest = lease(store, "rest", Some(&first[0].id), 64).await;
        assert_eq!(events_of(&rest), [ids[2].clone(), ids[5].clone()], "{name}");

        // One write acks deliveries leased by different owners, and leaves a
        // delivery whose lease was lost alone.
        let mut fences: Vec<_> = first.iter().chain(&free).map(|d| d.fence()).collect();
        let mut lost = rest[0].fence();
        lost.generation += 1;
        fences.push(lost);
        fences.push(rest[1].fence());
        assert_eq!(store.ack_event_deliveries(&fences).await.unwrap(), 4);
        for (delivery, state) in [
            (&first[0], "acked"),
            (&free[1], "acked"),
            (&rest[0], "running"),
            (&rest[1], "acked"),
        ] {
            let row = store
                .get_event_delivery(&delivery.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.state, state, "{name}");
            assert_eq!(row.lease_owner.is_none(), state == "acked", "{name}");
        }
        assert_eq!(store.ack_event_deliveries(&[]).await.unwrap(), 0);
        // A disabled consumer's deliveries stay where they are.
        publish(store, "holding_added", "", "disabled").await;
        dispatch(store).await;
        store
            .upsert_event_subscriber(NODE, CONSUMER, &[], false)
            .await
            .unwrap();
        assert!(lease(store, "off", None, 64).await.is_empty(), "{name}");
    }
}

/// A delivery the limit cuts off holds its lane back, also when the next
/// page fills the place of one this node does not subscribe to any more.
#[tokio::test]
async fn a_delivery_past_the_limit_is_not_overtaken_by_its_lane() {
    let library = library(Profile::FirstParty).await;
    let store = library.store();
    let mut ids = Vec::new();
    for (n, (event_type, lane)) in [
        ("edition_updated", "gone"),
        ("holding_added", "x"),
        ("holding_added", "a"),
        ("holding_added", "a"),
        ("holding_added", "free"),
    ]
    .into_iter()
    .enumerate()
    {
        ids.push(publish(store, event_type, lane, &format!("p{n}")).await);
    }
    dispatch(store).await;
    store
        .upsert_event_subscriber(
            NODE,
            CONSUMER,
            &[EventCatalogSubscription::new("holding_added", vec![1])],
            true,
        )
        .await
        .unwrap();
    // The first page holds the unsubscribed one, `x` and the head of `a`,
    // of which the limit takes two.
    super::set_claim_page_for_test(Some(3));
    let batch = lease(store, "small", None, 2).await;
    super::set_claim_page_for_test(None);
    assert_eq!(events_of(&batch), [ids[1].clone(), ids[4].clone()]);
}

/// A lost reply to the lease write does not lose the batch.
#[tokio::test]
async fn a_batch_whose_lease_reply_is_lost_is_still_answered() {
    let library = library(Profile::FirstParty).await;
    let store = library.store();
    for n in 0..3 {
        publish(store, "holding_added", "", &format!("r{n}")).await;
    }
    dispatch(store).await;
    library.lose_next_replies(1);
    let batch = lease(store, "lossy", None, 64).await;
    assert_eq!(
        library.replies_left_to_lose(),
        0,
        "the lease lost its reply"
    );
    assert_eq!(batch.len(), 3);
    assert!(batch.iter().all(|d| d.lease_generation == 1));
}

/// Dispatching, leasing and acking 64 events of a few lanes costs a few
/// statements, however many there are.
#[tokio::test]
async fn a_backlog_costs_a_few_requests() {
    let mut costs = Vec::new();
    for count in [16usize, 64] {
        let library = library(Profile::FirstParty).await;
        let store = library.store();
        for n in 0..count {
            let lane = format!("lane-{}", n % 5);
            publish(store, "edition_updated", &lane, &format!("c{n}")).await;
        }
        let catalog = store.list_live_event_subscribers().await.unwrap();
        let reads = library.read_tally();
        let batches = library.batch_sizes().len();
        let (events, _) = store.undispatched_events(64).await.unwrap();
        let events: Vec<_> = events
            .into_iter()
            .map(|pending| {
                let subs = crate::models::catalog_subscribers_for_event(&catalog, &pending.event);
                (pending, subs)
            })
            .collect();
        store.dispatch_events(&events).await.unwrap();
        let deliveries = lease(store, "cost", None, 64).await;
        assert_eq!(deliveries.len(), count);
        let fences: Vec<_> = deliveries.iter().map(|d| d.fence()).collect();
        store.ack_event_deliveries(&fences).await.unwrap();
        // Nobody waits for these events, so the wake pass settles them
        // together.
        let wakes = store.process_pending_wakes(64, "", 60).await.unwrap();
        assert_eq!(usize::try_from(wakes.claimed).unwrap(), count);
        costs.push((
            library.read_tally().since(&reads).statements,
            library.batch_sizes().len() - batches,
        ));
    }
    assert_eq!(costs[0], costs[1], "the cost grew with the backlog");
    let (reads, batches) = costs[1];
    assert!(reads <= 10, "{reads} reads");
    assert!(batches <= 5, "{batches} batches");
}

/// A claim page that names many subscribers and many lanes looks up only the
/// lanes it names, not every lane of every subscriber.
#[tokio::test]
async fn a_claim_across_many_subscribers_reads_only_its_own_lanes() {
    const EACH: usize = 32;
    let subscribers: Vec<String> = (0..EACH).map(|n| format!("host:sub-{n}")).collect();
    for profile in Profile::ALL {
        let name = profile.name();
        let library = library(profile).await;
        let store = library.store();
        // The first page: each lane once for two of the subscribers. Behind
        // it, every lane again for all of them.
        for round in ["first", "behind"] {
            for lane in 0..EACH {
                let dedup = format!("{round}-{lane}");
                publish(store, "edition_updated", &format!("lane-{lane}"), &dedup).await;
            }
            let (events, _) = store.undispatched_events(64).await.unwrap();
            assert_eq!(events.len(), EACH, "{name}");
            let events: Vec<_> = events
                .into_iter()
                .enumerate()
                .map(|(lane, pending)| {
                    let subs = subscribers.iter().enumerate().filter(|(n, _)| {
                        round == "behind" || *n == lane || *n == (lane + 1) % EACH
                    });
                    let subs = subs.map(|(_, id)| EventSubscriber::plugin(id)).collect();
                    (pending, subs)
                })
                .collect();
            store.dispatch_events(&events).await.unwrap();
        }
        let before = library.read_tally();
        let claimed = store
            .lease_next_event_delivery(
                "wide",
                60,
                &uuid::Uuid::new_v4().to_string(),
                &subscribers,
                8,
                "",
            )
            .await
            .unwrap()
            .expect("a ready delivery");
        assert_eq!(claimed.ordering_key, "lane-0", "{name}");
        // The page, one row for each of its lanes, and the claim itself.
        let rows = library.read_tally().since(&before).rows;
        assert!(rows <= 160, "{name}: {rows} rows for a page of 64");
    }
}

/// The batch statements on PostgreSQL: dispatched once, leased in order,
/// acked together and settled by one wake pass.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_batch_goes_out_and_comes_back() {
    let store = crate::store::tests::postgres_test_store().await;
    subscribe(&store).await;
    let mut ids = Vec::new();
    for n in 0..6 {
        let lane = if n % 3 == 0 { "" } else { "lane" };
        ids.push(publish(&store, "edition_updated", lane, &format!("pg{n}")).await);
    }
    let catalog = store.list_live_event_subscribers().await.unwrap();
    let (events, _) = store.undispatched_events(64).await.unwrap();
    let events: Vec<_> = events
        .into_iter()
        .map(|pending| {
            let subs = crate::models::catalog_subscribers_for_event(&catalog, &pending.event);
            (pending, subs)
        })
        .collect();
    assert_eq!(store.dispatch_events(&events).await.unwrap(), 12);
    assert_eq!(store.dispatch_events(&events).await.unwrap(), 0);
    let stats = crate::entities::event_outbox_stats::Entity::find_by_id(1i64)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stats.dispatch_count, 6);
    let batch = lease(&store, "pg", None, 64).await;
    assert_eq!(events_of(&batch), ids);
    let fences: Vec<_> = batch.iter().map(|d| d.fence()).collect();
    assert_eq!(store.ack_event_deliveries(&fences).await.unwrap(), 6);
    let wakes = store.process_pending_wakes(64, "", 60).await.unwrap();
    assert_eq!(wakes.claimed, 6);
}
