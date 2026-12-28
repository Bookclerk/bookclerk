//! Tests for the new-book notices: who is told, of what, and how often.

use bookclerk_control_plane::{set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule};
use bookclerk_library::notifications::{DestinationKind, NewDestination, PatronOffer, Route};
use bookclerk_library::{AcquireStatus, NewBook, UserRole};
use bookclerk_plugin_abi::NotificationSeverity;

use super::*;

/// Adds a book of the test account and returns its edition.
async fn book(library: &LibraryStore, asin: &str, title: &str) -> String {
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = library
        .upsert_book(&NewBook::minimal(asin, "acct", "us", title))
        .await
        .unwrap();
    library
        .edition_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// A destination on notifier instance `discord-1`: a shared channel, or
/// `user`'s own address.
async fn destination(library: &LibraryStore, user: Option<i64>) -> String {
    library
        .create_notify_destination(&NewDestination {
            plugin_instance_id: "discord-1".into(),
            kind: if user.is_some() {
                DestinationKind::Personal
            } else {
                DestinationKind::Channel
            },
            user_id: user,
            label: "Discord".into(),
            address_json: if user.is_some() {
                r#"{"webhook_url":"x"}"#.into()
            } else {
                String::new()
            },
        })
        .await
        .unwrap()
        .id
}

/// Routes the shared type to `channel`.
async fn route(library: &LibraryStore, channel: &str) {
    library
        .set_notify_routes(
            LIBRARY_NEW_BOOKS_NOTIFICATION_TYPE,
            &[Route {
                destination_id: channel.into(),
                min_severity: NotificationSeverity::Info,
            }],
        )
        .await
        .unwrap();
}

/// Offers the patron type to everyone, on by default.
async fn offer(library: &LibraryStore) {
    library
        .set_patron_offers(
            NEW_BOOKS_NOTIFICATION_TYPE,
            &[PatronOffer {
                plugin_instance_id: "discord-1".into(),
                default_on: true,
                min_role: UserRole::Member,
            }],
        )
        .await
        .unwrap();
}

/// The titles sent to `destination`, sorted.
async fn sent(library: &LibraryStore, destination: &str) -> Vec<String> {
    let mut titles: Vec<String> = library
        .notify_deliveries(Some(destination), None, None, 50)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|delivery| delivery.title)
        .collect();
    titles.sort();
    titles
}

#[tokio::test]
async fn nobody_is_told_until_an_administrator_turns_it_on_and_then_once() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let channel = destination(&library, None).await;
    let one = book(&library, "B0NEW00001", "One").await;
    announce(&state, &library, std::slice::from_ref(&one))
        .await
        .unwrap();
    assert!(sent(&library, &channel).await.is_empty());

    route(&library, &channel).await;
    let gone = "gone".to_owned();
    for _ in 0..2 {
        announce(&state, &library, &[one.clone(), one.clone(), gone.clone()])
            .await
            .unwrap();
    }
    assert_eq!(sent(&library, &channel).await, ["New book: One"]);
}

#[tokio::test]
async fn a_patron_is_told_only_of_books_they_may_see() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let mut addresses = Vec::new();
    for name in ["Limited", "Free"] {
        let user = library
            .create_user(UserRole::Member, Some(name), None)
            .await
            .unwrap();
        addresses.push((user.id, destination(&library, Some(user.id)).await));
    }
    offer(&library).await;
    set_patron_scope(
        &library,
        addresses[0].0,
        Some(PatronScope {
            rules: vec![ScopeRule {
                effect: RuleEffect::Exclude,
                field: ScopeField::Author,
                value: "Hidden Author".into(),
            }],
            explicit: Default::default(),
        }),
    )
    .await
    .unwrap();
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let hidden = library
        .upsert_book(&NewBook {
            authors: Some("Hidden Author".into()),
            ..NewBook::minimal("B0NEW00002", "acct", "us", "Hidden")
        })
        .await
        .unwrap();
    let hidden = library
        .edition_of_holding(&hidden.holding_id)
        .await
        .unwrap()
        .unwrap();
    let shown = book(&library, "B0NEW00003", "Shown").await;
    announce(&state, &library, &[hidden, shown]).await.unwrap();
    assert_eq!(sent(&library, &addresses[0].1).await, ["New book: Shown"]);
    assert_eq!(
        sent(&library, &addresses[1].1).await,
        ["New book: Hidden", "New book: Shown"]
    );
}

#[tokio::test]
async fn an_acquired_book_reaches_the_channel_through_its_event() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let node = "node-a";
    upsert_catalog_row(&library, node).await;
    let channel = destination(&library, None).await;
    route(&library, &channel).await;
    book(&library, "B0NEW00004", "Evented").await;
    library
        .set_acquire_status(
            "B0NEW00004",
            "acct",
            AcquireStatus::Acquired,
            Some("A/E.m4b"),
            None,
        )
        .await
        .unwrap();
    let consumer = NEW_BOOKS_CONSUMER_ID.to_string();
    while let Some(event) = library.next_undispatched_event().await.unwrap() {
        let catalog = library.list_live_event_subscribers().await.unwrap();
        let subscribers: Vec<_> =
            bookclerk_library::catalog_subscribers_for_event(&catalog, &event)
                .into_iter()
                .filter(|s| s.plugin_id == consumer)
                .collect();
        library
            .dispatch_event_deliveries(&event.id, &subscribers, &uuid::Uuid::new_v4().to_string())
            .await
            .unwrap();
    }
    let delivery = library
        .lease_next_event_delivery(
            "test",
            60,
            &uuid::Uuid::new_v4().to_string(),
            std::slice::from_ref(&consumer),
            4,
            node,
        )
        .await
        .unwrap()
        .expect("a delivery");
    let event = library
        .get_domain_event(&delivery.event_id)
        .await
        .unwrap()
        .expect("its event");
    let bad = DomainEventRecord {
        payload: "{}".into(),
        ..event.clone()
    };
    run_new_book_deliveries(&state, &library, node, event, delivery.clone()).await;
    assert_eq!(sent(&library, &channel).await, ["New book: Evented"]);
    let row = library.get_event_delivery(&delivery.id).await.unwrap();
    assert_eq!(row.expect("row").state, "acked");
    // An event the consumer cannot read raises nothing.
    run_new_book_deliveries(&state, &library, node, bad, delivery).await;
    assert_eq!(sent(&library, &channel).await.len(), 1);
}

#[tokio::test]
async fn a_large_burst_is_one_notice() {
    let files = tempfile::tempdir().unwrap();
    let (_state, library) = crate::node_api::tests::test_state(&files).await;
    let edition = book(&library, "B0NEW00005", "Tidy\u{202e} name").await;
    let id = library.work_of_edition(&edition).await.unwrap().unwrap();
    let work = library.get_work(&id).await.unwrap().unwrap();
    let few = notices(&[&work], None);
    assert_eq!(few[0].0.title, "New book: Tidy  name");
    assert_eq!(few[0].0.link_path, Some(format!("/books/{id}")));
    assert_eq!(few[0].1, [id]);
    let many = notices(&[&work; 12], Some(7));
    assert_eq!(many.len(), 1);
    assert_eq!(many[0].0.title, "12 new books");
    assert!(many[0].0.text.ends_with("\nand 2 more"));
    assert_eq!(many[0].0.notification_type, NEW_BOOKS_NOTIFICATION_TYPE);
    assert_eq!(many[0].1.len(), 12, "the counted ones too");
    assert!(notices(&[], None).is_empty());
}

#[tokio::test]
async fn a_book_is_named_once_across_single_and_burst_notices() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let channel = destination(&library, None).await;
    route(&library, &channel).await;
    let reader = library
        .create_user(UserRole::Member, Some("Reader"), None)
        .await
        .unwrap();
    let address = destination(&library, Some(reader.id)).await;
    offer(&library).await;
    let mut editions = Vec::new();
    for n in 0..8 {
        editions.push(book(&library, &format!("B0ONCE000{n}"), &format!("Book {n}")).await);
    }
    // One on its own, then again among six that are new, then two of those
    // again, one of them beside a book that is new.
    for arrived in [
        &editions[..1],
        &editions[..7],
        &editions[1..2],
        &editions[6..],
    ] {
        announce(&state, &library, arrived).await.unwrap();
    }
    for place in [&channel, &address] {
        assert_eq!(
            sent(&library, place).await,
            ["6 new books", "New book: Book 0", "New book: Book 7"]
        );
    }
}

/// Arrivals delivered again beside as many new ones, as after a crash before
/// they were acknowledged, still announce the new ones.
#[tokio::test]
async fn a_repeated_burst_does_not_hide_the_books_beside_it() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let channel = destination(&library, None).await;
    route(&library, &channel).await;
    let mut editions = Vec::new();
    for n in 0..12 {
        editions.push(book(&library, &format!("B0AGAIN0{n:02}"), &format!("Book {n}")).await);
    }
    for arrived in [&editions[..6], &editions[..], &editions[..]] {
        announce(&state, &library, arrived).await.unwrap();
    }
    assert_eq!(
        sent(&library, &channel).await,
        ["6 new books", "6 new books"]
    );
}
