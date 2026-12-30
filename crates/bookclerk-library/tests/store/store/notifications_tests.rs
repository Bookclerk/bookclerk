//! Notification routing, the delivery log and the inbox, under every
//! database profile.

use bookclerk_plugin_abi::notifications::{SentMessage, WholeState};
use bookclerk_plugin_abi::{
    NotificationAlertAction, NotificationAudience, NotificationField, NotificationSeverity,
};

use super::notifications::{NotifyCursor, NotifyQueueLimits};
use super::LibraryStore;
use crate::error::LibraryError;
use crate::models::{JobFence, JobKind, UserRole, UserStatus};
use crate::notifications::{
    DeliveryState, DestinationKind, FailedAttempt, FailureEffect, NewDestination, NewNotification,
    PatronChoice, PatronOffer, Route, SentEffect, IN_APP_DESTINATION, MAX_ADDRESS_BYTES,
    PAUSE_AFTER_FAILURES,
};
use crate::store_support::{changed_topics, live_revisions, LiveTopic};
use crate::test_support::{sqlite::memory, Profile};

/// Room for every job these tests enqueue.
const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
    max_pending: 1_000,
    max_attempts: 3,
};

/// Every delivery-log row (for one destination when given), newest first,
/// walked page by page so no read passes the profile's result-row cap.
async fn all_deliveries(
    store: &LibraryStore,
    destination: Option<&str>,
) -> Vec<crate::notifications::DeliveryRecord> {
    let mut out = Vec::new();
    let mut cursor: Option<NotifyCursor> = None;
    loop {
        let page = store
            .notify_deliveries(destination, None, cursor.as_ref(), 50)
            .await
            .unwrap();
        if let Some(last) = page.items.last() {
            cursor = Some(NotifyCursor {
                created_at: last.created_at.clone(),
                id: last.id.clone(),
            });
        }
        out.extend(page.items);
        if !page.more {
            return out;
        }
    }
}

/// A send the service took responsibility for.
fn accepted() -> SentMessage {
    SentMessage::whole(WholeState::Accepted)
}

/// An operational notification of `notification_type` at `severity`.
fn operational(notification_type: &str, severity: NotificationSeverity) -> NewNotification {
    NewNotification {
        notification_type: notification_type.into(),
        audience: NotificationAudience::Operational,
        severity,
        title: "Scan failed".into(),
        text: "The Libro.fm scan stopped.".into(),
        link_path: Some("/jobs".into()),
        fields: vec![NotificationField {
            name: "Account".into(),
            value: "libro-1".into(),
        }],
        group_key: None,
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: "host".into(),
        patron: None,
    }
}

/// A patron notification of `notification_type` for `patron`.
fn for_patron(notification_type: &str, patron: i64) -> NewNotification {
    NewNotification {
        audience: NotificationAudience::Patron,
        title: "A new book".into(),
        text: "Your wishlist book is out.".into(),
        patron: Some(patron),
        ..operational(notification_type, NotificationSeverity::Info)
    }
}

/// A channel on notifier instance `instance`.
async fn channel(store: &LibraryStore, instance: &str, label: &str) -> String {
    store
        .create_notify_destination(&NewDestination {
            plugin_instance_id: instance.into(),
            kind: DestinationKind::Channel,
            user_id: None,
            label: label.into(),
            address_json: String::new(),
        })
        .await
        .unwrap()
        .id
}

/// A personal destination of `user` on notifier instance `instance`.
async fn personal(store: &LibraryStore, user: i64, instance: &str) -> String {
    store
        .create_notify_destination(&NewDestination {
            plugin_instance_id: instance.into(),
            kind: DestinationKind::Personal,
            user_id: Some(user),
            label: "My phone".into(),
            address_json: r#"{"chatId":"42"}"#.into(),
        })
        .await
        .unwrap()
        .id
}

/// A new member.
async fn member(store: &LibraryStore, name: &str) -> i64 {
    store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn an_operational_notification_goes_to_the_routes_its_severity_reaches_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "slack-1", "Ops").await;
        let pager = channel(&store, "pagerduty-1", "Pager").await;
        let quiet = channel(&store, "slack-1", "Paused").await;
        store
            .set_notify_routes(
                "scan_failed",
                &[
                    Route {
                        destination_id: ops.clone(),
                        min_severity: NotificationSeverity::Info,
                    },
                    Route {
                        destination_id: pager.clone(),
                        min_severity: NotificationSeverity::Critical,
                    },
                    Route {
                        destination_id: quiet.clone(),
                        min_severity: NotificationSeverity::Info,
                    },
                ],
            )
            .await
            .unwrap();
        // Five refusals pause a channel; a paused channel gets nothing.
        for _ in 0..PAUSE_AFTER_FAILURES {
            let routed = store
                .route_notification(
                    &operational("scan_failed", NotificationSeverity::Warning),
                    LIMITS,
                )
                .await
                .unwrap();
            for delivery in &routed.deliveries {
                let work = store.notify_send_work(&delivery.id).await.unwrap().unwrap();
                let dest = work.destination.unwrap().id;
                if dest == quiet {
                    store
                        .record_notify_failed(
                            &delivery.id,
                            "401 from Slack",
                            FailedAttempt::New,
                            None,
                        )
                        .await
                        .unwrap();
                } else {
                    store
                        .record_notify_sent(&delivery.id, &accepted(), None)
                        .await
                        .unwrap();
                }
            }
        }
        let paused = store.notify_destination(&quiet).await.unwrap().unwrap();
        assert!(paused.paused_at.is_some(), "{name}");
        assert_eq!(
            paused.paused_reason.as_deref(),
            Some("401 from Slack"),
            "{name}"
        );

        let warning = store
            .route_notification(
                &operational("scan_failed", NotificationSeverity::Warning),
                LIMITS,
            )
            .await
            .unwrap();
        assert!(!warning.inboxed, "{name}");
        assert_eq!(warning.deliveries.len(), 1, "{name}");
        // `ops` and the paused `quiet` share `slack-1`: check the channel.
        let to = |id: String| {
            let store = &store;
            async move {
                store
                    .notify_send_work(&id)
                    .await
                    .unwrap()
                    .unwrap()
                    .destination
                    .unwrap()
                    .id
            }
        };
        assert_eq!(to(warning.deliveries[0].id.clone()).await, ops, "{name}");

        let critical = store
            .route_notification(
                &operational("scan_failed", NotificationSeverity::Critical),
                LIMITS,
            )
            .await
            .unwrap();
        let mut instances: Vec<_> = critical
            .deliveries
            .iter()
            .map(|d| d.plugin_instance_id.clone())
            .collect();
        instances.sort();
        assert_eq!(instances, ["pagerduty-1", "slack-1"], "{name}");
        let mut targets = Vec::new();
        for d in &critical.deliveries {
            targets.push(to(d.id.clone()).await);
        }
        targets.sort();
        let mut expected = vec![ops.clone(), pager.clone()];
        expected.sort();
        assert_eq!(targets, expected, "{name}");

        // Each delivery has its send job, pinned to its notifier instance.
        for delivery in &critical.deliveries {
            let work = store.notify_send_work(&delivery.id).await.unwrap().unwrap();
            assert_eq!(work.state, DeliveryState::Pending, "{name}");
            assert_eq!(work.notification.id, critical.notification_id, "{name}");
            assert_eq!(work.notification.notification.fields.len(), 1, "{name}");
        }
        assert!(store
            .unscheduled_notify_deliveries(10)
            .await
            .unwrap()
            .is_empty());
        let jobs = store.list_jobs(100).await.unwrap();
        let sends: Vec<_> = jobs
            .iter()
            .filter(|j| j.kind == JobKind::NotifySend)
            .filter(|j| {
                critical
                    .deliveries
                    .iter()
                    .any(|d| j.payload.notify_delivery.as_deref() == Some(d.id.as_str()))
            })
            .collect();
        assert_eq!(sends.len(), 2, "{name}");
        for job in sends {
            assert_eq!(
                job.payload.requires,
                [job.payload.plugin_instance_id.clone().unwrap()],
                "{name}"
            );
        }

        // An unrouted type is stored and goes nowhere.
        let nowhere = store
            .route_notification(
                &operational("other", NotificationSeverity::Critical),
                LIMITS,
            )
            .await
            .unwrap();
        assert!(nowhere.deliveries.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn a_patron_notification_follows_offers_defaults_and_choices_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let telegram = personal(&store, riley, "telegram-1").await;
        let mail = personal(&store, riley, "email-1").await;
        let unoffered = personal(&store, riley, "discord-1").await;

        // Nothing offered: the inbox only.
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert!(routed.inboxed, "{name}");
        assert!(routed.deliveries.is_empty(), "{name}");

        store
            .set_patron_offers(
                "echo:book_new",
                &[
                    PatronOffer {
                        plugin_instance_id: "telegram-1".into(),
                        default_on: true,
                        min_role: UserRole::Member,
                    },
                    PatronOffer {
                        plugin_instance_id: "email-1".into(),
                        default_on: false,
                        min_role: UserRole::Member,
                    },
                ],
            )
            .await
            .unwrap();
        // No choice yet: the default-on offers.
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(routed.deliveries.len(), 1, "{name}");
        assert_eq!(
            routed.deliveries[0].plugin_instance_id, "telegram-1",
            "{name}"
        );

        // A choice replaces the defaults.
        store
            .set_patron_choice(
                riley,
                &PatronChoice {
                    notification_type: "echo:book_new".into(),
                    enabled: true,
                    destination_ids: vec![mail.clone()],
                },
            )
            .await
            .unwrap();
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(routed.deliveries.len(), 1, "{name}");
        assert_eq!(routed.deliveries[0].plugin_instance_id, "email-1", "{name}");
        let choices = store.patron_choices(riley).await.unwrap();
        assert_eq!(choices.len(), 1, "{name}");
        assert_eq!(
            choices[0].destination_ids,
            std::slice::from_ref(&mail),
            "{name}"
        );

        // Turned off: still in the inbox, sent nowhere.
        store
            .set_patron_choice(
                riley,
                &PatronChoice {
                    notification_type: "echo:book_new".into(),
                    enabled: false,
                    destination_ids: vec![telegram.clone()],
                },
            )
            .await
            .unwrap();
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert!(routed.inboxed, "{name}");
        assert!(routed.deliveries.is_empty(), "{name}");

        store
            .clear_patron_choice(riley, "echo:book_new")
            .await
            .unwrap();
        assert!(store.patron_choices(riley).await.unwrap().is_empty());

        // Another patron's destination answers like a missing one.
        let sam = member(&store, "Sam").await;
        let err = store
            .set_patron_choice(
                sam,
                &PatronChoice {
                    notification_type: "echo:book_new".into(),
                    enabled: true,
                    destination_ids: vec![telegram.clone()],
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{name}: {err}");
        let err = store
            .set_patron_choice(
                riley,
                &PatronChoice {
                    notification_type: "echo:book_new".into(),
                    enabled: true,
                    destination_ids: vec![mail.clone(), mail.clone()],
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
        // A notifier not offered for the type cannot be picked for it,
        // though a choice that is off may still name it.
        let unoffered_pick = |enabled| PatronChoice {
            notification_type: "echo:book_new".into(),
            enabled,
            destination_ids: vec![unoffered.clone()],
        };
        let err = store
            .set_patron_choice(riley, &unoffered_pick(true))
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
        store
            .set_patron_choice(riley, &unoffered_pick(false))
            .await
            .unwrap();

        // A patron keeps a bounded number of addresses, so the default
        // fanout fits one routing batch.
        let many = member(&store, "Many").await;
        for n in 0..crate::notifications::MAX_ROUTES_PER_TYPE {
            personal(&store, many, &format!("telegram-{n}")).await;
        }
        let err = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "telegram-x".into(),
                kind: DestinationKind::Personal,
                user_id: Some(many),
                label: "One too many".into(),
                address_json: "{\"chat_id\":\"1\"}".into(),
            })
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
        assert_eq!(
            store.personal_destinations(many).await.unwrap().len(),
            crate::notifications::MAX_ROUTES_PER_TYPE,
            "{name}: the refused insert wrote nothing"
        );

        // A patron notification needs a patron who exists.
        let err = store
            .route_notification(&for_patron("echo:book_new", 9_999), LIMITS)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{name}: {err}");
        let mut orphan = for_patron("echo:book_new", riley);
        orphan.patron = None;
        let err = store.route_notification(&orphan, LIMITS).await.unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
    }
}

#[tokio::test]
async fn the_inbox_pages_newest_first_and_marks_read_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let sam = member(&store, "Sam").await;
        let mut ids = Vec::new();
        for n in 0..5 {
            let mut new = for_patron("echo:book_new", riley);
            new.title = format!("Book {n}");
            ids.push(
                store
                    .route_notification(&new, LIMITS)
                    .await
                    .unwrap()
                    .notification_id,
            );
        }
        store
            .route_notification(&for_patron("echo:book_new", sam), LIMITS)
            .await
            .unwrap();
        assert_eq!(store.inbox_unread(riley).await.unwrap(), 5, "{name}");

        // Pages never pass the profile's result-row cap; walking them
        // gives every entry newest first: (created_at, id) falls.
        let cap = match profile.capabilities().max_result_rows {
            0 => usize::MAX,
            rows => usize::try_from(rows).unwrap(),
        };
        let walk = |size: u64| {
            let store = &store;
            async move {
                let mut seen = Vec::new();
                let mut cursor: Option<NotifyCursor> = None;
                let mut pages = 0;
                loop {
                    let page = store.inbox(riley, cursor.as_ref(), size).await.unwrap();
                    pages += 1;
                    assert!(page.items.len() <= cap, "{size}: page past the cap");
                    let last = page.items.last().unwrap();
                    cursor = Some(NotifyCursor {
                        created_at: last.notification.created_at.clone(),
                        id: last.notification.id.clone(),
                    });
                    seen.extend(
                        page.items
                            .into_iter()
                            .map(|e| (e.notification.created_at, e.notification.id)),
                    );
                    if !page.more {
                        break;
                    }
                }
                (seen, pages)
            }
        };
        let (keys, pages) = walk(50).await;
        assert_eq!(pages, 5usize.div_ceil(cap.min(50)), "{name}");
        assert!(keys.windows(2).all(|w| w[0] > w[1]), "{name}: {keys:?}");
        let mut expected = ids.clone();
        expected.sort();
        let mut listed: Vec<String> = keys.iter().map(|(_, id)| id.clone()).collect();
        listed.sort();
        assert_eq!(listed, expected, "{name}");

        // Walking two at a time gives the same order, and the last page
        // hands out no cursor.
        let (two_at_a_time, pages) = walk(2).await;
        assert_eq!(pages, 5usize.div_ceil(cap.min(2)), "{name}");
        assert_eq!(two_at_a_time, keys, "{name}");
        // A full final page says no more follows.
        let two = store.inbox(sam, None, 1).await.unwrap();
        assert_eq!(two.items.len(), 1, "{name}");
        assert!(!two.more, "{name}");

        assert_eq!(
            store.mark_inbox_read(riley, Some(&ids[0])).await.unwrap(),
            1,
            "{name}"
        );
        assert_eq!(store.inbox_unread(riley).await.unwrap(), 4, "{name}");
        // Someone else's notification is not found in this inbox.
        let err = store.mark_inbox_read(sam, Some(&ids[1])).await.unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{name}: {err}");
        assert_eq!(
            store.mark_inbox_read(riley, None).await.unwrap(),
            4,
            "{name}"
        );
        assert_eq!(store.inbox_unread(riley).await.unwrap(), 0, "{name}");
        assert_eq!(store.inbox_unread(sam).await.unwrap(), 1, "{name}");
    }
}

#[tokio::test]
async fn send_outcomes_move_deliveries_once_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "slack-1", "Ops").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let route = || async {
            store
                .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
                .await
                .unwrap()
                .deliveries
                .remove(0)
                .id
        };

        let retried = route().await;
        assert_eq!(
            store
                .record_notify_retry(&retried, "429 rate limited", None)
                .await
                .unwrap(),
            Some(1),
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_retry(&retried, "again", None)
                .await
                .unwrap(),
            Some(2),
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_sent(&retried, &accepted(), None)
                .await
                .unwrap(),
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}"
        );
        // A finished delivery does not move again.
        assert_eq!(
            store
                .record_notify_sent(&retried, &accepted(), None)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_failed(&retried, "late", FailedAttempt::New, None)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_retry(&retried, "late", None)
                .await
                .unwrap(),
            None,
            "{name}"
        );

        let dropped = route().await;
        assert!(store
            .record_notify_dropped(&dropped, "destination paused", None)
            .await
            .unwrap());
        let failed = route().await;
        assert_eq!(
            store
                .record_notify_failed(&failed, "bad\naddress", FailedAttempt::New, None)
                .await
                .unwrap(),
            Some(FailureEffect::Counted),
            "{name}"
        );
        // A delivery that ran out of retries is not charged its last
        // answer twice.
        let exhausted = route().await;
        assert_eq!(
            store
                .record_notify_retry(&exhausted, "429", None)
                .await
                .unwrap(),
            Some(1),
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_failed(&exhausted, "gave up", FailedAttempt::AlreadyCounted, None)
                .await
                .unwrap(),
            Some(FailureEffect::Counted),
            "{name}"
        );
        // A send whose claim no longer holds its job records nothing.
        let stale = route().await;
        let fence = JobFence {
            job_id: "notify_send-gone".into(),
            owner: "worker".into(),
            generation: 1,
        };
        assert_eq!(
            store
                .record_notify_sent(&stale, &accepted(), Some(&fence))
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_retry(&stale, "429", Some(&fence))
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert_eq!(
            store
                .record_notify_failed(&stale, "refused", FailedAttempt::New, Some(&fence))
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert!(!store
            .record_notify_dropped(&stale, "paused", Some(&fence))
            .await
            .unwrap());

        let log = all_deliveries(&store, Some(&ops)).await;
        let state_of = |id: &str| log.iter().find(|d| d.id == id).unwrap().clone();
        let r = state_of(&retried);
        assert_eq!(r.state, DeliveryState::Accepted, "{name}");
        assert_eq!(r.attempts, 3, "{name}");
        assert_eq!(r.reason, None, "{name}");
        assert_eq!(state_of(&dropped).state, DeliveryState::Dropped, "{name}");
        let f = state_of(&failed);
        assert_eq!(f.state, DeliveryState::Failed, "{name}");
        // Reasons are one line.
        assert!(!f.reason.unwrap().contains('\n'), "{name}");
        assert_eq!(state_of(&exhausted).attempts, 1, "{name}");
        let st = state_of(&stale);
        assert_eq!(st.state, DeliveryState::Pending, "{name}");
        assert_eq!(st.attempts, 0, "{name}");
        assert_eq!(
            store
                .notify_destination(&ops)
                .await
                .unwrap()
                .unwrap()
                .failure_count,
            2,
            "{name}"
        );

        // Deleting a destination takes its routes and log rows with it.
        store.delete_notify_destination(&ops).await.unwrap();
        assert!(store.notify_destination(&ops).await.unwrap().is_none());
        assert!(store.notify_routes().await.unwrap().is_empty(), "{name}");
        assert!(store
            .notify_deliveries(None, None, None, 50)
            .await
            .unwrap()
            .items
            .is_empty());
    }
}

#[tokio::test]
async fn a_paused_destination_resumes_and_routes_refuse_bad_targets_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let ops = channel(&store, "slack-1", "Ops").await;
        let phone = personal(&store, riley, "telegram-1").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let mut effect = None;
        for _ in 0..PAUSE_AFTER_FAILURES {
            let id = store
                .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
                .await
                .unwrap()
                .deliveries
                .remove(0)
                .id;
            effect = store
                .record_notify_failed(&id, "410 gone", FailedAttempt::New, None)
                .await
                .unwrap();
        }
        assert_eq!(effect, Some(FailureEffect::Paused), "{name}");
        store.resume_notify_destination(&ops).await.unwrap();
        let resumed = store.notify_destination(&ops).await.unwrap().unwrap();
        assert!(resumed.paused_at.is_none(), "{name}");
        assert_eq!(resumed.failure_count, 0, "{name}");

        store
            .rename_notify_destination(&ops, "  Ops room ")
            .await
            .unwrap();
        assert_eq!(
            store.notify_destination(&ops).await.unwrap().unwrap().label,
            "Ops room",
            "{name}"
        );
        let err = store
            .rename_notify_destination(&ops, "two\nlines")
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");

        // Routes go to channels only, each once.
        let err = store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: phone.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, LibraryError::Invalid(_) | LibraryError::NotFound(_)),
            "{name}: {err}"
        );
        let twice = Route {
            destination_id: ops.clone(),
            min_severity: NotificationSeverity::Info,
        };
        let err = store
            .set_notify_routes("test", &[twice.clone(), twice])
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");

        // A channel has no owner; a personal destination has one.
        let err = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "slack-1".into(),
                kind: DestinationKind::Channel,
                user_id: Some(riley),
                label: "Mine".into(),
                address_json: String::new(),
            })
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
        let err = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "telegram-1".into(),
                kind: DestinationKind::Personal,
                user_id: None,
                label: "Nobody's".into(),
                address_json: "{}".into(),
            })
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Invalid(_)), "{name}: {err}");
        assert_eq!(store.notify_channels().await.unwrap().len(), 1, "{name}");
        assert_eq!(
            store.personal_destinations(riley).await.unwrap().len(),
            1,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_full_queue_leaves_deliveries_for_the_sweep_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "slack-1", "Ops").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: ops,
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let full = NotifyQueueLimits {
            max_pending: 0,
            max_attempts: 3,
        };
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), full)
            .await
            .unwrap();
        let waiting = store.unscheduled_notify_deliveries(10).await.unwrap();
        assert_eq!(waiting.len(), 1, "{name}");
        assert_eq!(waiting[0].id, routed.deliveries[0].id, "{name}");
        let job = store
            .enqueue_notify_send(&waiting[0], LIMITS)
            .await
            .unwrap()
            .expect("room in the queue");
        assert!(store
            .unscheduled_notify_deliveries(10)
            .await
            .unwrap()
            .is_empty());
        // A live job keeps its delivery; a cancelled one drops it.
        assert_eq!(
            store.drop_orphaned_notify_deliveries().await.unwrap(),
            0,
            "{name}"
        );
        store.request_job_cancel(&job).await.unwrap();
        assert_eq!(
            store.drop_orphaned_notify_deliveries().await.unwrap(),
            1,
            "{name}"
        );
        let work = store
            .notify_send_work(&waiting[0].id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.state, DeliveryState::Dropped, "{name}");

        // A send job whose link write was lost: once it ends, the sweep
        // drops the delivery instead of queueing a second send.
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), full)
            .await
            .unwrap();
        let unlinked = routed.deliveries[0].id.clone();
        let outcome = store
            .enqueue_job(crate::models::EnqueueJobSpec {
                kind: JobKind::NotifySend,
                payload: crate::models::JobPayload {
                    notify_delivery: Some(unlinked.clone()),
                    ..crate::models::JobPayload::default()
                },
                priority: 0,
                max_attempts: 1,
                max_pending: 1_000,
                run_after: None,
            })
            .await
            .unwrap();
        let crate::models::EnqueueOutcome::Created { id: lost } = outcome else {
            panic!("{name}: {outcome:?}");
        };
        assert!(!store
            .drop_notify_delivery_if_job_ended(&unlinked)
            .await
            .unwrap());
        store.request_job_cancel(&lost).await.unwrap();
        assert!(store
            .drop_notify_delivery_if_job_ended(&unlinked)
            .await
            .unwrap());
        let work = store.notify_send_work(&unlinked).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Dropped, "{name}");
    }
}

#[tokio::test]
async fn pruning_deletes_old_notifications_with_their_rows_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(
            store.prune_notifications(chrono::Utc::now()).await.unwrap(),
            0,
            "{name}"
        );
        let later = chrono::Utc::now() + chrono::Duration::days(31);
        assert_eq!(store.prune_notifications(later).await.unwrap(), 1, "{name}");
        assert!(store.inbox(riley, None, 10).await.unwrap().items.is_empty());
    }
}

#[tokio::test]
async fn a_patron_holds_an_account_through_a_linked_identity_under_every_profile() {
    use sea_orm::ConnectionTrait;
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = memory(profile).await;
        let store = kit.store();
        let riley = member(store, "Riley").await;
        let sam = member(store, "Sam").await;
        store
            .upsert_account("audible", "riley-acct", "us", None, true, "audible")
            .await
            .unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        for sql in [
            format!(
                "INSERT INTO portal_identities (id, provider, external_user_id, user_id, \
                 created_at) VALUES (501, 'local', 'riley', {riley}, '{now}')"
            ),
            format!(
                "INSERT INTO account_links (identity_id, plugin_key, account_id, source, \
                 created_at) VALUES (501, 'audible', 'riley-acct', 'audible', '{now}')"
            ),
        ] {
            kit.connection()
                .execute_unprepared(&sql)
                .await
                .unwrap_or_else(|err| panic!("{sql}: {err}"));
        }
        assert!(store
            .user_holds_account(riley, "audible", "riley-acct")
            .await
            .unwrap());
        assert!(!store
            .user_holds_account(sam, "audible", "riley-acct")
            .await
            .unwrap());
        assert!(!store
            .user_holds_account(riley, "libro", "riley-acct")
            .await
            .unwrap());
        assert!(
            !store
                .user_holds_account(riley, "audible", "other")
                .await
                .unwrap(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_test_goes_to_one_destination_whatever_the_routes_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "slack-1", "Ops").await;
        let pager = channel(&store, "pd-1", "Pager").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: pager,
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let routed = store
            .route_notification_to(
                &operational("test", NotificationSeverity::Info),
                &ops,
                LIMITS,
            )
            .await
            .unwrap();
        assert_eq!(routed.deliveries.len(), 1, "{name}");
        let sent = store
            .notify_send_work(&routed.deliveries[0].id)
            .await
            .unwrap()
            .expect("delivery");
        assert_eq!(
            sent.destination.map(|d| d.id),
            Some(ops.clone()),
            "{name}: only the requested channel, not the routed one"
        );
        let err = store
            .route_notification_to(
                &operational("test", NotificationSeverity::Info),
                "missing",
                LIMITS,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{name}: {err}");
    }
}

#[tokio::test]
async fn a_stalled_send_is_cancelled_and_failed_in_one_write_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "slack-1", "Ops").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
            .await
            .unwrap();
        let delivery = routed.deliveries[0].id.clone();
        let later = chrono::Utc::now() + chrono::Duration::minutes(1);
        let stalled = store.stalled_notify_sends(later, None, 10).await.unwrap().0;
        assert_eq!(stalled.len(), 1, "{name}");
        assert_eq!(
            stalled[0].delivery_id.as_deref(),
            Some(delivery.as_str()),
            "{name}"
        );
        let outcome = store
            .fail_stalled_notify_send(&stalled[0], "not running")
            .await
            .unwrap();
        assert_eq!(
            outcome,
            crate::notifications::StallOutcome::Failed(
                crate::notifications::FailureEffect::Counted
            ),
            "{name}"
        );
        let work = store.notify_send_work(&delivery).await.unwrap().unwrap();
        assert_eq!(
            work.state,
            crate::notifications::DeliveryState::Failed,
            "{name}"
        );
        assert_eq!(work.destination.map(|d| d.failure_count), Some(1), "{name}");
        // A second try finds the job no longer pending.
        assert_eq!(
            store
                .fail_stalled_notify_send(&stalled[0], "not running")
                .await
                .unwrap(),
            crate::notifications::StallOutcome::NotStalled,
            "{name}"
        );
        assert!(
            store
                .stalled_notify_sends(later, None, 10)
                .await
                .unwrap()
                .0
                .is_empty(),
            "{name}"
        );

        // A job whose link write never landed is still matched with its
        // delivery through its dedup key, and the failure is counted.
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
            .await
            .unwrap();
        let unlinked = routed.deliveries[0].id.clone();
        unlink(&store, &unlinked).await;
        let stalled = store.stalled_notify_sends(later, None, 10).await.unwrap().0;
        assert_eq!(stalled.len(), 1, "{name}");
        assert_eq!(
            stalled[0].delivery_id.as_deref(),
            Some(unlinked.as_str()),
            "{name}"
        );
        assert_eq!(stalled[0].notifier.as_deref(), Some("slack-1"), "{name}");
        assert_eq!(
            store
                .fail_stalled_notify_send(&stalled[0], "not running")
                .await
                .unwrap(),
            crate::notifications::StallOutcome::Failed(
                crate::notifications::FailureEffect::Counted
            ),
            "{name}"
        );
        let work = store.notify_send_work(&unlinked).await.unwrap().unwrap();
        assert_eq!(work.destination.map(|d| d.failure_count), Some(2), "{name}");

        // Once the destination is paused, a stalled delivery is dropped
        // without counting an attempt or a failure.
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
            .await
            .unwrap();
        let held = routed.deliveries[0].id.clone();
        pause(&store, &ops).await;
        let stalled = store.stalled_notify_sends(later, None, 10).await.unwrap().0;
        assert_eq!(stalled.len(), 1, "{name}");
        assert_eq!(
            store
                .fail_stalled_notify_send(&stalled[0], "not running")
                .await
                .unwrap(),
            crate::notifications::StallOutcome::Dropped,
            "{name}"
        );
        let work = store.notify_send_work(&held).await.unwrap().unwrap();
        assert_eq!(
            work.state,
            crate::notifications::DeliveryState::Dropped,
            "{name}"
        );
        assert_eq!(work.attempts, 0, "{name}");
        assert_eq!(work.destination.map(|d| d.failure_count), Some(2), "{name}");
    }
}

/// Clears the send-job link of `delivery`, as when the enqueue landed but
/// the link write did not.
async fn unlink(store: &LibraryStore, delivery: &str) {
    store
        .execute_host_batch(crate::store_support::batch::request(
            &format!("test-unlink-{delivery}"),
            vec![crate::store_support::batch::exec(
                "UPDATE notify_deliveries SET job_id = NULL WHERE id = ?",
                vec![crate::store_support::batch::text(delivery)],
            )],
        ))
        .await
        .unwrap();
}

/// Marks `destination` paused.
async fn pause(store: &LibraryStore, destination: &str) {
    store
        .execute_host_batch(crate::store_support::batch::request(
            &format!("test-pause-{destination}"),
            vec![crate::store_support::batch::exec(
                "UPDATE notify_destinations SET paused_at = ?, paused_reason = 'test' WHERE id = ?",
                vec![
                    crate::store_support::batch::text(&chrono::Utc::now().to_rfc3339()),
                    crate::store_support::batch::text(destination),
                ],
            )],
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn an_address_past_the_cell_limit_is_refused_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let cap = match usize::try_from(store.db_capabilities().max_cell_bytes).unwrap() {
            0 => MAX_ADDRESS_BYTES,
            // The stored text is base64 of the address and a 16-byte tag.
            cell => (cell / 4 * 3 - 16).min(MAX_ADDRESS_BYTES),
        };
        // `{"chatId":"…"}` around the padding.
        let overhead = r#"{"chatId":""}"#.len();
        let address = |len: usize| format!(r#"{{"chatId":"{}"}}"#, "7".repeat(len - overhead));
        let fits = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "telegram-1".into(),
                kind: DestinationKind::Personal,
                user_id: Some(riley),
                label: "Fits".into(),
                address_json: address(cap),
            })
            .await
            .unwrap_or_else(|err| panic!("{name}: an address at the limit refused: {err:?}"));
        let read = store.notify_destination(&fits.id).await.unwrap().unwrap();
        assert_eq!(read.open_address().unwrap().len(), cap, "{name}");
        let over = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "telegram-1".into(),
                kind: DestinationKind::Personal,
                user_id: Some(riley),
                label: "Too long".into(),
                address_json: address(cap + 1),
            })
            .await;
        assert!(
            matches!(over, Err(LibraryError::Invalid(_))),
            "{name}: {over:?}"
        );
        assert_eq!(
            store.personal_destinations(riley).await.unwrap().len(),
            1,
            "{name}"
        );
    }
}

/// A patron's address is stored sealed, and opens only for the row, the
/// notifier and the patron it was given for.
#[tokio::test]
async fn an_address_is_sealed_for_its_own_row_under_every_profile() {
    use crate::entities::notify_destinations;
    use crate::store_support::batch;
    use sea_orm::EntityTrait as _;
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let sam = member(&store, "Sam").await;
        let own = personal(&store, riley, "telegram-1").await;
        let other = personal(&store, sam, "telegram-1").await;
        let row = |id: String| {
            let store = &store;
            async move {
                notify_destinations::Entity::find_by_id(id)
                    .one(store.db())
                    .await
                    .unwrap()
                    .unwrap()
            }
        };
        let stored = row(own.clone()).await;
        assert!(!stored.address_sealed.is_empty(), "{name}");
        assert!(!format!("{stored:?}").contains("chatId"), "{name}");
        let opened = |id: String| {
            let store = &store;
            async move {
                let found = store.notify_destination(&id).await.unwrap().unwrap();
                found.open_address().map(|a| a.to_string())
            }
        };
        let plain = r#"{"chatId":"42"}"#;
        assert_eq!(opened(own.clone()).await.unwrap(), plain, "{name}");

        let set = |id: &str, column: &str, value: bookclerk_plugin_abi::DbValue| {
            batch::exec(
                &format!("UPDATE notify_destinations SET {column} = ? WHERE id = ?"),
                vec![value, batch::text(id)],
            )
        };
        let write = |statements| {
            let store = &store;
            async move {
                store
                    .execute_host_batch(batch::request(
                        &format!("test-{}", uuid::Uuid::new_v4()),
                        statements,
                    ))
                    .await
                    .unwrap();
            }
        };
        // Copied onto another patron's row, it does not open there.
        write(vec![
            set(
                &other,
                "address_sealed",
                batch::text(&stored.address_sealed),
            ),
            set(&other, "address_nonce", batch::text(&stored.address_nonce)),
        ])
        .await;
        assert!(opened(other.clone()).await.is_err(), "{name}");
        // Neither does a row moved to another notifier or patron.
        for (column, moved, back) in [
            (
                "plugin_instance_id",
                batch::text("discord-1"),
                batch::text("telegram-1"),
            ),
            ("user_id", batch::int(sam), batch::int(riley)),
        ] {
            write(vec![set(&own, column, moved)]).await;
            assert!(opened(own.clone()).await.is_err(), "{name}: {column}");
            write(vec![set(&own, column, back)]).await;
            assert_eq!(
                opened(own.clone()).await.unwrap(),
                plain,
                "{name}: {column}"
            );
        }
        // Text that is not base64 is an error, not a panic.
        write(vec![set(&own, "address_sealed", batch::text("%%"))]).await;
        assert!(opened(own.clone()).await.is_err(), "{name}");
    }
}

#[test]
fn a_cursor_round_trips_and_a_foreign_token_is_refused() {
    let cursor = NotifyCursor {
        created_at: "2026-11-21T10:00:00+00:00".into(),
        id: "6c1f2e8a".into(),
    };
    assert_eq!(NotifyCursor::decode(&cursor.encode()).unwrap(), cursor);
    for bad in ["", "!!", "e30", &"A".repeat(600)] {
        assert!(NotifyCursor::decode(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn an_in_app_route_inboxes_active_owners_and_administrators_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let owner = store
            .create_user(UserRole::Owner, Some("Owner"), None)
            .await
            .unwrap()
            .id;
        let admin = store
            .create_user(UserRole::Administrator, Some("Admin"), None)
            .await
            .unwrap()
            .id;
        let away = store
            .create_user(UserRole::Administrator, Some("Away"), None)
            .await
            .unwrap()
            .id;
        store
            .set_user_status(away, UserStatus::Disabled)
            .await
            .unwrap();
        let patron = member(&store, "Patron").await;
        let ops = channel(&store, "slack-1", "Ops").await;
        store
            .set_notify_routes(
                "scan_failed",
                &[
                    Route {
                        destination_id: ops.clone(),
                        min_severity: NotificationSeverity::Info,
                    },
                    Route {
                        destination_id: IN_APP_DESTINATION.into(),
                        min_severity: NotificationSeverity::Warning,
                    },
                ],
            )
            .await
            .unwrap();
        let routes = store.notify_routes().await.unwrap();
        let listed = &routes["scan_failed"];
        assert_eq!(listed.len(), 2, "{name}");
        assert_eq!(listed[0].destination_id, IN_APP_DESTINATION, "{name}");
        assert_eq!(
            listed[0].min_severity,
            NotificationSeverity::Warning,
            "{name}"
        );
        assert_eq!(listed[1].destination_id, ops, "{name}");

        // Below the In app severity: the channel only, no inbox, no bump.
        let before = live_revisions(&store).await.unwrap();
        let info = store
            .route_notification(
                &operational("scan_failed", NotificationSeverity::Info),
                LIMITS,
            )
            .await
            .unwrap();
        assert!(!info.inboxed, "{name}");
        assert_eq!(info.deliveries.len(), 1, "{name}");
        let after = live_revisions(&store).await.unwrap();
        assert!(
            !changed_topics(&before, &after).contains(&LiveTopic::Notifications),
            "{name}"
        );

        let warning = store
            .route_notification(
                &operational("scan_failed", NotificationSeverity::Warning),
                LIMITS,
            )
            .await
            .unwrap();
        assert!(warning.inboxed, "{name}");
        assert_eq!(warning.deliveries.len(), 1, "{name}");
        let inboxed = live_revisions(&store).await.unwrap();
        assert!(
            changed_topics(&after, &inboxed).contains(&LiveTopic::Notifications),
            "{name}"
        );
        for (user, want) in [(owner, 1), (admin, 1), (away, 0), (patron, 0)] {
            assert_eq!(store.inbox_unread(user).await.unwrap(), want, "{name}");
        }
        let page = store.inbox(admin, None, 10).await.unwrap();
        assert_eq!(page.items.len(), 1, "{name}");
        assert_eq!(
            page.items[0].notification.id, warning.notification_id,
            "{name}"
        );

        // Reading tells the reader's other pages; reading nothing does not.
        assert_eq!(
            store.mark_inbox_read(admin, None).await.unwrap(),
            1,
            "{name}"
        );
        let read = live_revisions(&store).await.unwrap();
        assert!(
            changed_topics(&inboxed, &read).contains(&LiveTopic::Notifications),
            "{name}"
        );
        assert_eq!(
            store.mark_inbox_read(admin, None).await.unwrap(),
            0,
            "{name}"
        );
        let again = live_revisions(&store).await.unwrap();
        assert!(
            !changed_topics(&read, &again).contains(&LiveTopic::Notifications),
            "{name}"
        );
        assert_eq!(store.inbox_unread(owner).await.unwrap(), 1, "{name}");

        // Replacing the routes without In app turns it off.
        store
            .set_notify_routes(
                "scan_failed",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        assert_eq!(store.notify_routes().await.unwrap()["scan_failed"].len(), 1);
        let quiet = store
            .route_notification(
                &operational("scan_failed", NotificationSeverity::Critical),
                LIMITS,
            )
            .await
            .unwrap();
        assert!(!quiet.inboxed, "{name}");
        // In app twice is refused like any repeated destination.
        let twice = Route {
            destination_id: IN_APP_DESTINATION.into(),
            min_severity: NotificationSeverity::Info,
        };
        assert!(
            matches!(
                store
                    .set_notify_routes("scan_failed", &[twice.clone(), twice])
                    .await,
                Err(LibraryError::Invalid(_))
            ),
            "{name}"
        );
    }
}

/// A delivery's send job is admitted once: after an operator cancels it,
/// a later enqueue for the same delivery (the sweep's, racing the cancel)
/// answers the ended job instead of admitting a replacement, and the
/// delivery is then dropped as ended (#1271).
#[tokio::test]
async fn a_cancelled_send_is_not_replaced_by_a_later_enqueue_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "webhook-1", "Ops").await;
        store
            .set_notify_routes(
                "test",
                &[Route {
                    destination_id: ops,
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let routed = store
            .route_notification(&operational("test", NotificationSeverity::Info), LIMITS)
            .await
            .unwrap();
        let delivery = routed.deliveries[0].clone();
        let first = store
            .enqueue_notify_send(&delivery, LIMITS)
            .await
            .unwrap()
            .expect("room in the queue");
        store.request_job_cancel(&first).await.unwrap();
        let again = store
            .enqueue_notify_send(&delivery, LIMITS)
            .await
            .unwrap()
            .expect("an answer");
        assert_eq!(again, first, "{name}: the ended job, not a new one");
        assert_eq!(
            store.drop_orphaned_notify_deliveries().await.unwrap(),
            1,
            "{name}"
        );
        let work = store.notify_send_work(&delivery.id).await.unwrap().unwrap();
        assert_eq!(work.state, DeliveryState::Dropped, "{name}");
    }
}

/// A notification whose stored text would not read back on this database
/// is refused with the typed cell limit, and nothing is stored (#1271).
#[tokio::test]
async fn a_notification_past_the_cell_limit_is_refused_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let cap = usize::try_from(store.db_capabilities().max_cell_bytes).unwrap();
        if cap == 0 || cap > 16 * 1024 {
            continue;
        }
        let riley = member(&store, "Riley").await;
        let mut wide = for_patron("test", riley);
        wide.text = "x".repeat(cap + 1);
        let refused = store.route_notification(&wide, LIMITS).await;
        assert!(
            matches!(&refused, Err(LibraryError::LimitExceeded(limit)) if limit.limit == "maxCellBytes"),
            "{name}: {refused:?}"
        );
        let (page, unread) = store.inbox_page(riley, None, 10).await.unwrap();
        assert!(page.items.is_empty(), "{name}");
        assert_eq!(unread, 0, "{name}");
    }
}

/// The inbox page and its unread total agree: the total is read with the
/// page's rows, and an empty page still answers it.
#[tokio::test]
async fn the_inbox_page_carries_its_unread_total_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        for _ in 0..3 {
            store
                .route_notification(&for_patron("test", riley), LIMITS)
                .await
                .unwrap();
        }
        // A page of up to two rows (one under the minimum profile's
        // row cap), with the total of all three.
        let (page, unread) = store.inbox_page(riley, None, 2).await.unwrap();
        assert!((1..=2).contains(&page.items.len()), "{name}");
        assert!(page.more, "{name}");
        assert_eq!(unread, 3, "{name}");
        assert_eq!(unread, store.inbox_unread(riley).await.unwrap(), "{name}");
        let other = member(&store, "Sam").await;
        let (empty, none) = store.inbox_page(other, None, 2).await.unwrap();
        assert!(empty.items.is_empty(), "{name}");
        assert_eq!(none, 0, "{name}");
    }
}

#[tokio::test]
async fn one_click_unsubscribe_turns_off_one_type_at_one_address_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    use crate::unsubscribe::UnsubscribeScope;
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let telegram = personal(&store, riley, "telegram-1").await;
        let mail = personal(&store, riley, "email-1").await;
        let offers = [
            PatronOffer {
                plugin_instance_id: "telegram-1".into(),
                default_on: true,
                min_role: UserRole::Member,
            },
            PatronOffer {
                plugin_instance_id: "email-1".into(),
                default_on: true,
                min_role: UserRole::Member,
            },
        ];
        store
            .set_patron_offers("echo:book_new", &offers)
            .await
            .unwrap();
        store
            .set_patron_offers("echo:book_late", &offers)
            .await
            .unwrap();
        let scope = |dest: &str, kind: &str| UnsubscribeScope {
            patron: riley,
            destination_id: dest.parse().unwrap(),
            notification_type: kind.into(),
        };
        let sent_to = |routed: &crate::notifications::Routed| {
            let mut ids: Vec<String> = routed
                .deliveries
                .iter()
                .map(|d| d.plugin_instance_id.clone())
                .collect();
            ids.sort();
            ids
        };

        // A delivery still pending when the click lands is dropped.
        let pending = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(sent_to(&pending), ["email-1", "telegram-1"], "{name}");

        // On the defaults: the defaults minus that address become a choice.
        assert!(store
            .unsubscribe_patron_address(&scope(&mail, "echo:book_new"))
            .await
            .unwrap());
        let choices = store.patron_choices(riley).await.unwrap();
        assert_eq!(choices.len(), 1, "{name}");
        assert!(choices[0].enabled, "{name}");
        assert_eq!(
            choices[0].destination_ids,
            std::slice::from_ref(&telegram),
            "{name}"
        );
        for delivery in &pending.deliveries {
            let work = store.notify_send_work(&delivery.id).await.unwrap().unwrap();
            let expected = if delivery.plugin_instance_id == "email-1" {
                DeliveryState::Dropped
            } else {
                DeliveryState::Pending
            };
            assert_eq!(work.state, expected, "{name}");
        }
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(sent_to(&routed), ["telegram-1"], "{name}");
        // The other type keeps both addresses.
        let routed = store
            .route_notification(&for_patron("echo:book_late", riley), LIMITS)
            .await
            .unwrap();
        assert_eq!(sent_to(&routed), ["email-1", "telegram-1"], "{name}");

        // A repeat click changes nothing.
        assert!(store
            .unsubscribe_patron_address(&scope(&mail, "echo:book_new"))
            .await
            .unwrap());
        assert_eq!(
            store.patron_choices(riley).await.unwrap(),
            choices,
            "{name}"
        );

        // With a saved choice, only that address leaves it.
        assert!(store
            .unsubscribe_patron_address(&scope(&telegram, "echo:book_new"))
            .await
            .unwrap());
        let routed = store
            .route_notification(&for_patron("echo:book_new", riley), LIMITS)
            .await
            .unwrap();
        assert!(routed.deliveries.is_empty(), "{name}");
        assert!(routed.inboxed, "{name}: still in the inbox");

        // Someone else's or a removed address answers false, writing nothing.
        let sam = member(&store, "Sam").await;
        let foreign = UnsubscribeScope {
            patron: sam,
            ..scope(&telegram, "echo:book_late")
        };
        assert!(!store.unsubscribe_patron_address(&foreign).await.unwrap());
        assert!(
            store.patron_choices(sam).await.unwrap().is_empty(),
            "{name}"
        );
        let gone = scope(&uuid::Uuid::new_v4().to_string(), "echo:book_late");
        assert!(!store.unsubscribe_patron_address(&gone).await.unwrap());
        let late: Vec<_> = store
            .patron_choices(riley)
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.notification_type == "echo:book_late")
            .collect();
        assert!(late.is_empty(), "{name}: the other type kept its defaults");
    }
}

/// Two one-click unsubscribes for one patron, on the defaults, on
/// PostgreSQL: the second waits on the patron's row and then sees the
/// first's choice, so it neither restores the address the first removed nor
/// fails on the choice row the first inserted.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_unsubscribes_racing_on_the_defaults_keep_both_addresses_off() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    use crate::unsubscribe::UnsubscribeScope;
    use sea_orm::{ConnectionTrait as _, TransactionTrait as _};
    let store = super::tests::postgres_test_store().await;
    let riley = member(&store, &format!("Riley {}", uuid::Uuid::new_v4())).await;
    let telegram = personal(&store, riley, "telegram-race").await;
    let mail = personal(&store, riley, "email-race").await;
    let kind = format!("echo:race_{}", uuid::Uuid::new_v4().simple());
    store
        .set_patron_offers(
            &kind,
            &[
                PatronOffer {
                    plugin_instance_id: "telegram-race".into(),
                    default_on: true,
                    min_role: UserRole::Member,
                },
                PatronOffer {
                    plugin_instance_id: "email-race".into(),
                    default_on: true,
                    min_role: UserRole::Member,
                },
            ],
        )
        .await
        .unwrap();
    // The first unsubscribe (Telegram) holds the patron's row while it
    // writes the defaults minus Telegram.
    #[allow(clippy::disallowed_methods)]
    let first = store.db().begin().await.unwrap();
    first
        .execute_unprepared(&format!(
            "SELECT 1 FROM users WHERE id = {riley} FOR UPDATE"
        ))
        .await
        .unwrap();
    let second = {
        let store = store.clone();
        let scope = UnsubscribeScope {
            patron: riley,
            destination_id: mail.parse().unwrap(),
            notification_type: kind.clone(),
        };
        bookclerk_config::task::spawn(async move { store.unsubscribe_patron_address(&scope).await })
    };
    crate::store::event_outbox::guard_tests::wait_for_a_lock_waiter(&first).await;
    first
        .execute_unprepared(&format!(
            "INSERT INTO notify_patron_prefs (user_id, notification_type, enabled, updated_at) \
               VALUES ({riley}, '{kind}', 1, '2026-12-06T00:00:00Z'); \
             INSERT INTO notify_patron_targets (user_id, notification_type, destination_id) \
               VALUES ({riley}, '{kind}', '{mail}')"
        ))
        .await
        .unwrap();
    first.commit().await.unwrap();
    assert!(second.await.unwrap().unwrap(), "the second click lands");
    let choice = store
        .patron_choices(riley)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.notification_type == kind)
        .unwrap();
    assert!(choice.enabled);
    assert!(
        choice.destination_ids.is_empty(),
        "neither address gets the type: {:?} (telegram {telegram})",
        choice.destination_ids
    );
}

/// A choice changed after the addresses were read and before the
/// notification is stored applies whole: the address turned off gets
/// nothing, and the one chosen instead gets its copy.
#[tokio::test]
async fn a_choice_changed_while_routing_is_followed_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let telegram = personal(&store, riley, "telegram-1").await;
        let mail = personal(&store, riley, "email-1").await;
        let offer = |instance: &str, default_on| PatronOffer {
            plugin_instance_id: instance.into(),
            default_on,
            min_role: UserRole::Member,
        };
        store
            .set_patron_offers(
                "echo:book_new",
                &[offer("telegram-1", true), offer("email-1", false)],
            )
            .await
            .unwrap();
        // The change lands with the notification's own row, before its
        // deliveries are written.
        let route_while = |change: String| {
            let store = &store;
            async move {
                store
                    .db()
                    .execute_unprepared(&format!(
                        "CREATE TRIGGER change_choice AFTER INSERT ON notifications \
                         BEGIN {change} END"
                    ))
                    .await
                    .unwrap();
                let routed = store
                    .route_notification(&for_patron("echo:book_new", riley), LIMITS)
                    .await
                    .unwrap();
                store
                    .db()
                    .execute_unprepared("DROP TRIGGER change_choice")
                    .await
                    .unwrap();
                assert!(routed.inboxed, "{name}");
                routed
                    .deliveries
                    .into_iter()
                    .map(|d| d.plugin_instance_id)
                    .collect::<Vec<_>>()
            }
        };
        let choose = |enabled: i64, target: &str| {
            format!(
                "DELETE FROM notify_patron_prefs WHERE user_id = {riley}; \
                 DELETE FROM notify_patron_targets WHERE user_id = {riley}; \
                 INSERT INTO notify_patron_prefs \
                   (user_id, notification_type, enabled, updated_at) \
                   VALUES ({riley}, 'echo:book_new', {enabled}, '2026-12-22T00:00:00Z'); \
                 INSERT INTO notify_patron_targets \
                   (user_id, notification_type, destination_id) \
                   VALUES ({riley}, 'echo:book_new', '{target}');"
            )
        };
        // From the defaults (Telegram) to mail, back to Telegram, then off.
        assert_eq!(route_while(choose(1, &mail)).await, ["email-1"], "{name}");
        assert_eq!(
            route_while(choose(1, &telegram)).await,
            ["telegram-1"],
            "{name}"
        );
        assert!(
            route_while(choose(0, &telegram)).await.is_empty(),
            "{name}: turned off"
        );
        assert_eq!(all_deliveries(&store, None).await.len(), 2, "{name}");
    }
}

/// A follow's notification and its check time are one write: when the time
/// cannot move nothing is stored, so the retry sends the only copy.
#[tokio::test]
async fn a_follow_notification_moves_its_check_time_with_it_under_every_profile() {
    use sea_orm::{ActiveValue::Set, ConnectionTrait as _, EntityTrait as _};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = member(&store, "Riley").await;
        let subject = crate::DiscoverSubject::User(riley);
        let before = "2026-12-01T00:00:00.000000Z".to_string();
        crate::entities::patron_follows::Entity::insert(
            crate::entities::patron_follows::ActiveModel {
                subject_key: Set(subject.key()),
                identity_id: Set(None),
                entity_kind: Set("person".into()),
                entity_id: Set("person-1".into()),
                notify: Set(1),
                wish_track: Set(None),
                wish_backlog_since: Set(None),
                seen_at: Set(before.clone()),
                created_at: Set(before.clone()),
                updated_at: Set(before.clone()),
            },
        )
        .exec_without_returning(store.db())
        .await
        .unwrap();
        let row = || async { store.follows_page(None, 10).await.unwrap().remove(0) };
        let seen = crate::FollowSeen {
            row: row().await,
            at: "2026-12-22T00:00:00Z".parse().unwrap(),
        };
        let new = for_patron("follow_new_title", riley);
        store
            .db()
            .execute_unprepared(
                "CREATE TRIGGER stuck_time BEFORE UPDATE OF seen_at ON patron_follows \
                 BEGIN SELECT RAISE(ABORT, 'injected seen time fault'); END",
            )
            .await
            .unwrap();
        store
            .route_follow_notification(&new, &[], &seen, LIMITS)
            .await
            .unwrap_err();
        assert_eq!(store.inbox_unread(riley).await.unwrap(), 0, "{name}");
        store
            .db()
            .execute_unprepared("DROP TRIGGER stuck_time")
            .await
            .unwrap();
        assert_eq!(row().await, seen.row, "{name}: nothing moved");
        store
            .route_follow_notification(&new, &[], &seen, LIMITS)
            .await
            .unwrap();
        assert_eq!(store.inbox_unread(riley).await.unwrap(), 1, "{name}");
        assert_eq!(row().await.seen_at, seen.at, "{name}");
    }
}

/// An alert is stored only while its type has a route, and then once per
/// group in the quiet time.
#[tokio::test]
async fn an_alert_is_stored_once_per_group_and_only_when_routed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let day = chrono::Duration::hours(24);
        let alert = |group: Option<&str>| NewNotification {
            group_key: group.map(str::to_owned),
            ..operational("job_failed", NotificationSeverity::Warning)
        };
        let raise = async |group: &str, quiet| {
            store
                .route_alert(&alert(Some(group)), quiet, LIMITS)
                .await
                .unwrap()
                .map(|routed| routed.deliveries.len())
        };
        assert_eq!(raise("scan:libro", day).await, None, "{name}: no route");

        let ops = channel(&store, "discord-1", "Ops").await;
        let route = Route {
            destination_id: ops,
            min_severity: NotificationSeverity::Info,
        };
        store
            .set_notify_routes("job_failed", &[route])
            .await
            .unwrap();
        assert_eq!(raise("scan:libro", day).await, Some(1), "{name}: first");
        assert_eq!(raise("scan:libro", day).await, None, "{name}: repeated");
        assert_eq!(raise("scan:chirp", day).await, Some(1), "{name}: other");
        assert_eq!(
            raise("scan:libro", chrono::Duration::zero()).await,
            Some(1),
            "{name}: after the quiet time"
        );
        for group in [None, Some("")] {
            assert!(
                matches!(
                    store.route_alert(&alert(group), day, LIMITS).await,
                    Err(LibraryError::Invalid(_))
                ),
                "{name}: an alert needs a group"
            );
        }
    }
}

/// An offer reaches only patrons of its role or above, by the role they
/// hold when the notification is routed, and never below the type's own
/// floor.
#[tokio::test]
async fn an_offer_reaches_only_the_roles_it_is_open_to_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    use crate::notifications::{NEW_BOOKS_NOTIFICATION_TYPE, STAFF_ALERTS_NOTIFICATION_TYPE};

    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let offer = |min_role| {
            [PatronOffer {
                plugin_instance_id: "discord-1".into(),
                default_on: true,
                min_role,
            }]
        };
        let mut users = Vec::new();
        for role in [UserRole::Member, UserRole::Administrator, UserRole::Owner] {
            let user = store
                .create_user(role, Some(role.as_str()), None)
                .await
                .unwrap()
                .id;
            let address = personal(&store, user, "discord-1").await;
            users.push((user, address));
        }
        let ids = |from: usize| users[from..].iter().map(|u| u.0).collect::<Vec<_>>();
        for (min_role, reached) in [
            (UserRole::Member, ids(0)),
            (UserRole::Administrator, ids(1)),
            (UserRole::Owner, ids(2)),
        ] {
            store
                .set_patron_offers(NEW_BOOKS_NOTIFICATION_TYPE, &offer(min_role))
                .await
                .unwrap();
            assert_eq!(
                store
                    .patrons_reached_by(NEW_BOOKS_NOTIFICATION_TYPE)
                    .await
                    .unwrap(),
                reached,
                "{name}: {min_role}"
            );
            for (user, _) in &users {
                let routed = store
                    .route_notification(&for_patron(NEW_BOOKS_NOTIFICATION_TYPE, *user), LIMITS)
                    .await
                    .unwrap();
                assert_eq!(
                    routed.deliveries.len(),
                    usize::from(reached.contains(user)),
                    "{name}: {min_role} offer to {user}"
                );
            }
        }
        let (member, address) = &users[0];
        assert!(
            matches!(
                store
                    .set_patron_choice(
                        *member,
                        &PatronChoice {
                            notification_type: NEW_BOOKS_NOTIFICATION_TYPE.into(),
                            enabled: true,
                            destination_ids: vec![address.clone()],
                        },
                    )
                    .await,
                Err(LibraryError::Invalid(_))
            ),
            "{name}: a Member cannot choose an Owner's offer"
        );
        assert!(
            matches!(
                store
                    .set_patron_offers(STAFF_ALERTS_NOTIFICATION_TYPE, &offer(UserRole::Member))
                    .await,
                Err(LibraryError::Invalid(_))
            ),
            "{name}: alerts are never offered to Members"
        );

        store
            .set_user_status(*member, UserStatus::Disabled)
            .await
            .unwrap();
        store
            .set_patron_offers(NEW_BOOKS_NOTIFICATION_TYPE, &offer(UserRole::Member))
            .await
            .unwrap();
        assert_eq!(
            store
                .patrons_reached_by(NEW_BOOKS_NOTIFICATION_TYPE)
                .await
                .unwrap(),
            ids(1),
            "{name}: a disabled patron gets nothing"
        );
    }
}

/// A channel's notice of new books keeps the works it announces, and a
/// delivery keeps where it landed, on its row and on its destination.
#[tokio::test]
async fn a_new_book_notice_keeps_its_works_and_where_it_landed_under_every_profile() {
    use crate::entities::{notification_works, notify_destinations};
    use sea_orm::{ColumnTrait as _, EntityTrait as _, PaginatorTrait as _, QueryFilter as _};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "discord-1", "Ops").await;
        store
            .set_notify_routes(
                "library_new_books",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        let plain = operational("library_new_books", NotificationSeverity::Info);
        let notice = NewNotification {
            group_key: Some("new_books:e1".into()),
            ..plain.clone()
        };
        // As many as one burst holds.
        let works: Vec<String> = (0..64).map(|n| format!("work-{n:02}")).collect();
        let routed = store
            .route_new_books(&notice, &works, chrono::Duration::days(1), LIMITS)
            .await
            .unwrap()
            .unwrap();
        let kept = notification_works::Entity::find()
            .filter(notification_works::Column::NotificationId.eq(&routed.notification_id))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(kept, 64, "{name}");
        let mut asked = works[60..].to_vec();
        asked.push("work-new".into());
        let day = chrono::Duration::days(1);
        for (kind, patron, quiet, expected) in [
            ("library_new_books", None, day, 4),
            ("library_new_books", None, -day, 0),
            ("library_new_books", Some(1), day, 0),
            ("new_books", None, day, 0),
        ] {
            let announced = store
                .announced_works(kind, patron, &asked, quiet)
                .await
                .unwrap();
            assert_eq!(announced.len(), expected, "{name}: {kind} {patron:?}");
            assert!(!announced.contains("work-new"), "{name}");
        }

        let place = async || {
            notify_destinations::Entity::find_by_id(&ops)
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .last_place
        };
        assert_eq!(place().await, None, "{name}");
        let placed = SentMessage {
            place: Some("discord:channel:7".into()),
            ..accepted()
        };
        assert_eq!(
            store
                .record_notify_sent(&routed.deliveries[0].id, &placed, None)
                .await
                .unwrap(),
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}"
        );
        assert_eq!(
            place().await.as_deref(),
            Some("discord:channel:7"),
            "{name}"
        );
        let log = all_deliveries(&store, None).await;
        assert_eq!(log[0].place.as_deref(), Some("discord:channel:7"), "{name}");

        // A later message whose notifier says nothing leaves the place.
        let next = store.route_notification(&plain, LIMITS).await.unwrap();
        store
            .record_notify_sent(&next.deliveries[0].id, &accepted(), None)
            .await
            .unwrap();
        assert_eq!(
            place().await.as_deref(),
            Some("discord:channel:7"),
            "{name}"
        );
    }
}

/// Newer sends to patrons do not push a channel's off a page that asks for
/// channels only.
#[tokio::test]
async fn the_delivery_log_pages_one_kind_of_destination_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ops = channel(&store, "discord-1", "Ops").await;
        let reader = member(&store, "Reader").await;
        let own = personal(&store, reader, "discord-1").await;
        store
            .set_notify_routes(
                "library_new_books",
                &[Route {
                    destination_id: ops.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        store
            .set_patron_offers(
                "new_books",
                &[PatronOffer {
                    plugin_instance_id: "discord-1".into(),
                    default_on: true,
                    min_role: UserRole::Member,
                }],
            )
            .await
            .unwrap();
        let shared = operational("library_new_books", NotificationSeverity::Info);
        store.route_notification(&shared, LIMITS).await.unwrap();
        for _ in 0..2 {
            store
                .route_notification(&for_patron("new_books", reader), LIMITS)
                .await
                .unwrap();
        }
        for (kind, destination, more) in [
            (DestinationKind::Channel, &ops, false),
            (DestinationKind::Personal, &own, true),
        ] {
            let page = store
                .notify_deliveries(None, Some(kind), None, 1)
                .await
                .unwrap();
            assert_eq!(page.items.len(), 1, "{name}: {kind:?}");
            assert_eq!(&page.items[0].destination_id, destination, "{name}");
            assert_eq!(page.more, more, "{name}: {kind:?}");
        }
    }
}
