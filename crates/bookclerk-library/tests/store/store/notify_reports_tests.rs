//! What a send came to recipient by recipient, and what a service reports
//! about a message later, under every database profile.

use bookclerk_plugin_abi::notifications::{SentMessage, SentResult, WholeState};
use bookclerk_plugin_abi::{
    NotificationAlertAction, NotificationAudience, NotificationSeverity, NotifyDeliveryReport,
    NotifyRecipientResult, NotifyReportKind, NotifySendState,
};
use chrono::{DateTime, Duration, Utc};

use super::notifications::{NotifyCursor, NotifyQueueLimits};
use super::LibraryStore;
use crate::models::UserRole;
use crate::notifications::{
    AccountMailKind, DeliveryRecord, DeliveryState, DestinationKind, FailedAttempt, FailureEffect,
    NewDestination, NewNotification, PatronOffer, Remaining, ReportEffect, Route, SentEffect,
};
use crate::test_support::{sqlite::memory, Profile};

/// Room for every job these tests enqueue.
const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
    max_pending: 1_000,
    max_attempts: 3,
};

/// Instance every message here is sent through.
const INSTANCE: &str = "mailer-1";

/// A store with one destination and the notifications routed to it.
struct Fixture {
    /// The store under test.
    store: LibraryStore,
    /// Destination every delivery goes to.
    destination: String,
    /// Patron behind it, for a personal one.
    patron: Option<i64>,
}

impl Fixture {
    /// A library channel that takes `scan_failed`.
    async fn channel(profile: Profile) -> Self {
        Self::channel_in(memory(profile).await.into_store()).await
    }

    /// [`Self::channel`] in a library the test keeps hold of.
    async fn channel_in(store: LibraryStore) -> Self {
        let destination = destination(&store, DestinationKind::Channel, None).await;
        store
            .set_notify_routes(
                "scan_failed",
                &[Route {
                    destination_id: destination.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
        Self {
            store,
            destination,
            patron: None,
        }
    }

    /// A patron's own address, offered `new_book`.
    async fn personal(profile: Profile) -> Self {
        let store = memory(profile).await.into_store();
        let patron = store
            .create_user(UserRole::Member, Some("Ada"), None)
            .await
            .unwrap()
            .id;
        let destination = destination(&store, DestinationKind::Personal, Some(patron)).await;
        store
            .set_patron_offers(
                "new_book",
                &[PatronOffer {
                    plugin_instance_id: INSTANCE.into(),
                    default_on: true,
                    min_role: UserRole::Member,
                }],
            )
            .await
            .unwrap();
        Self {
            store,
            destination,
            patron: Some(patron),
        }
    }

    /// Raises a notification; answers its delivery to the destination.
    async fn deliver(&self) -> String {
        let note = NewNotification {
            notification_type: if self.patron.is_some() {
                "new_book"
            } else {
                "scan_failed"
            }
            .into(),
            audience: if self.patron.is_some() {
                NotificationAudience::Patron
            } else {
                NotificationAudience::Operational
            },
            severity: NotificationSeverity::Warning,
            title: "Title".into(),
            text: "Text".into(),
            link_path: None,
            fields: Vec::new(),
            group_key: None,
            alert_action: NotificationAlertAction::None,
            alert_key: None,
            source: "host".into(),
            patron: self.patron,
        };
        let routed = self.store.route_notification(&note, LIMITS).await.unwrap();
        for delivery in routed.deliveries {
            let work = self
                .store
                .notify_send_work(&delivery.id)
                .await
                .unwrap()
                .unwrap();
            if work.destination.is_some_and(|d| d.id == self.destination) {
                return delivery.id;
            }
        }
        panic!("the destination was not routed to");
    }

    /// The delivery-log row of `delivery`.
    async fn record(&self, delivery: &str) -> DeliveryRecord {
        self.store
            .notify_deliveries(Some(&self.destination), None, None, 50)
            .await
            .unwrap()
            .items
            .into_iter()
            .find(|row| row.id == delivery)
            .unwrap()
    }

    /// Records `sent` for `delivery`.
    async fn sent(&self, delivery: &str, sent: &SentMessage) -> Option<SentEffect> {
        self.store
            .record_notify_sent(delivery, sent, None)
            .await
            .unwrap()
    }

    /// Applies `report` as `instance`, now.
    async fn report(&self, instance: &str, report: &NotifyDeliveryReport) -> ReportEffect {
        self.store
            .record_notify_report(instance, report, Utc::now())
            .await
            .unwrap()
    }

    /// Whether the destination is paused.
    async fn paused(&self) -> bool {
        self.store
            .notify_destination(&self.destination)
            .await
            .unwrap()
            .unwrap()
            .paused_at
            .is_some()
    }
}

/// A destination on [`INSTANCE`].
async fn destination(store: &LibraryStore, kind: DestinationKind, user: Option<i64>) -> String {
    store
        .create_notify_destination(&NewDestination {
            plugin_instance_id: INSTANCE.into(),
            kind,
            user_id: user,
            label: "Mail".into(),
            address_json: if user.is_some() {
                r#"{"address":"a@example.com"}"#.into()
            } else {
                String::new()
            },
        })
        .await
        .unwrap()
        .id
}

/// A whole-message answer carrying the message's ids.
fn whole(state: WholeState, provider: &str) -> SentMessage {
    SentMessage {
        provider_id: Some(provider.into()),
        message_id: Some(format!("<{provider}@example.com>")),
        ..SentMessage::whole(state)
    }
}

/// A per-recipient answer, one `(key, state)` each.
fn split(results: &[(&str, NotifySendState)]) -> SentMessage {
    SentMessage {
        provider_id: Some("split-1".into()),
        message_id: None,
        place: None,
        result: SentResult::Recipients(
            results
                .iter()
                .map(|(key, state)| NotifyRecipientResult {
                    recipient: (*key).into(),
                    label: format!("{key}***@example.com"),
                    state: *state,
                    code: (*state == NotifySendState::Rejected).then(|| "550 5.1.1".into()),
                })
                .collect(),
        ),
    }
}

/// A report `event` that `kind` befell `message`.
fn report(event: &str, message: &str, kind: NotifyReportKind) -> NotifyDeliveryReport {
    NotifyDeliveryReport {
        event_id: event.into(),
        message: message.into(),
        kind,
        ..NotifyDeliveryReport::default()
    }
}

/// The report the log keeps for `row`.
fn said(row: &DeliveryRecord) -> Option<NotifyReportKind> {
    row.report.as_ref().map(|report| report.kind)
}

#[tokio::test]
async fn only_the_recipients_put_off_are_tried_again_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        assert_eq!(
            fx.sent(
                &id,
                &split(&[
                    ("a", NotifySendState::Accepted),
                    ("b", NotifySendState::Rejected),
                    ("c", NotifySendState::Deferred),
                ])
            )
            .await,
            Some(SentEffect::Retry { attempts: 1 }),
            "{name}"
        );
        let work = fx.store.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(
            work.remaining,
            Remaining::Only(vec!["c".to_string()]),
            "{name}"
        );
        assert_eq!(
            fx.sent(&id, &split(&[("c", NotifySendState::Accepted)]))
                .await,
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}"
        );
        let row = fx.record(&id).await;
        let states: Vec<_> = row
            .recipients
            .iter()
            .map(|r| (r.recipient.as_str(), r.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Rejected),
                ("c", NotifySendState::Accepted),
            ],
            "{name}"
        );
        assert_eq!(
            row.reason.as_deref(),
            Some("1 of 3 recipients refused the message (550 5.1.1)"),
            "{name}"
        );

        // Everyone refusing is the failure of the destination.
        let refused = fx.deliver().await;
        assert_eq!(
            fx.sent(&refused, &split(&[("a", NotifySendState::Rejected)]))
                .await,
            Some(SentEffect::Failed(FailureEffect::Counted)),
            "{name}"
        );
        assert_eq!(
            fx.record(&refused).await.state,
            DeliveryState::Failed,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_report_that_settles_the_last_recipient_leaves_nobody_to_send_to_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        assert_eq!(
            fx.sent(
                &id,
                &split(&[
                    ("a", NotifySendState::Accepted),
                    ("b", NotifySendState::Ambiguous),
                ])
            )
            .await,
            Some(SentEffect::Retry { attempts: 1 }),
            "{name}"
        );
        let mut told = report("e-1", "split-1", NotifyReportKind::Delivered);
        told.recipient = Some("b".into());
        assert_eq!(
            fx.report(INSTANCE, &told).await,
            ReportEffect::Recorded,
            "{name}"
        );
        let work = fx.store.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.remaining, Remaining::Nobody, "{name}");
        assert_eq!(
            fx.store.finish_notify_delivery(&id, None).await.unwrap(),
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}"
        );
        assert_eq!(fx.record(&id).await.attempts, 1, "{name}");
        // Nothing is left to finish.
        assert_eq!(
            fx.store.finish_notify_delivery(&id, None).await.unwrap(),
            None,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_report_about_the_whole_message_settles_who_got_no_answer_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Ambiguous),
                ("c", NotifySendState::Deferred),
            ]),
        )
        .await;
        let told = report("e-1", "split-1", NotifyReportKind::Delivered);
        assert_eq!(
            fx.report(INSTANCE, &told).await,
            ReportEffect::Recorded,
            "{name}"
        );
        // The service had the message, so `b` is not sent it again; `c`,
        // which it put off, still is.
        let work = fx.store.notify_send_work(&id).await.unwrap().unwrap();
        assert_eq!(work.remaining, Remaining::Only(vec!["c".into()]), "{name}");
        assert_eq!(fx.record(&id).await.state, DeliveryState::Pending, "{name}");
    }
}

#[tokio::test]
async fn a_whole_message_report_settles_only_whom_its_attempt_was_for_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        // The second attempt's id: its own, or the first one's again.
        for (second, settles) in [("split-2", true), ("split-1", false)] {
            let fx = Fixture::channel(profile).await;
            let id = fx.deliver().await;
            fx.sent(
                &id,
                &split(&[
                    ("a", NotifySendState::Accepted),
                    ("b", NotifySendState::Deferred),
                ]),
            )
            .await;
            let again = SentMessage {
                provider_id: Some(second.into()),
                ..split(&[("b", NotifySendState::Ambiguous)])
            };
            fx.sent(&id, &again).await;
            let waiting = || async {
                let work = fx.store.notify_send_work(&id).await.unwrap().unwrap();
                work.remaining == Remaining::Only(vec!["b".into()])
            };

            // One id for both attempts doesn't say whom a report is about.
            let kept = if settles {
                ReportEffect::Recorded
            } else {
                ReportEffect::Ignored
            };

            // The first attempt was not for `b`.
            let told = report("e-1", "split-1", NotifyReportKind::Delayed);
            assert_eq!(fx.report(INSTANCE, &told).await, kept, "{name}");
            assert!(waiting().await, "{name} {second}");
            let told = report("e-2", second, NotifyReportKind::Delivered);
            assert_eq!(fx.report(INSTANCE, &told).await, kept, "{name}");
            assert_eq!(waiting().await, !settles, "{name} {second}");

            // Each report is shown with whom it was about, never as the
            // whole message's.
            let row = fx.record(&id).await;
            assert_eq!(said(&row), None, "{name} {second}");
            let reports: Vec<_> = row
                .recipients
                .iter()
                .map(|recipient| recipient.report.as_ref().map(|report| report.kind))
                .collect();
            let expected = if settles {
                [
                    Some(NotifyReportKind::Delayed),
                    Some(NotifyReportKind::Delivered),
                ]
            } else {
                [None, None]
            };
            assert_eq!(reports, expected, "{name} {second}");
        }
    }
}

#[tokio::test]
async fn a_report_on_one_partial_attempt_keeps_the_rest_waiting_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        // The first attempt told no recipients apart; the second did.
        fx.sent(&id, &whole(WholeState::Ambiguous, "w-1")).await;
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Deferred),
            ]),
        )
        .await;
        fx.report(
            INSTANCE,
            &report("e-1", "split-1", NotifyReportKind::Delivered),
        )
        .await;
        assert_eq!(fx.record(&id).await.state, DeliveryState::Pending, "{name}");
        // The first attempt was for everyone, so nobody is left.
        fx.report(INSTANCE, &report("e-2", "w-1", NotifyReportKind::Delivered))
            .await;
        fx.report(INSTANCE, &report("e-3", "w-1", NotifyReportKind::Bounced))
            .await;
        assert_eq!(
            fx.record(&id).await.state,
            DeliveryState::Accepted,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_report_that_lands_while_a_send_is_recorded_is_kept_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let library = memory(profile).await;
        let fx = Fixture::channel_in(library.store().clone()).await;
        let id = fx.deliver().await;
        let silent = split(&[
            ("a", NotifySendState::Ambiguous),
            ("b", NotifySendState::Ambiguous),
        ]);
        fx.sent(&id, &silent).await;
        let mut told = report("e-1", "split-1", NotifyReportKind::Delivered);
        told.recipient = Some("b".into());

        // The second attempt's record has read how everyone stands and is
        // about to write when the report lands.
        library.aim_faults_at(Some("UPDATE notify_delivery_recipients SET label"));
        library.yield_next_requests(1);
        let before = library.batch_sizes().len();
        let mut second = std::pin::pin!(fx.sent(&id, &silent));
        while library.batch_sizes().len() == before {
            assert!(futures::poll!(second.as_mut()).is_pending(), "{name}");
            tokio::task::yield_now().await;
        }
        assert_eq!(
            fx.report(INSTANCE, &told).await,
            ReportEffect::Recorded,
            "{name}"
        );
        second.await;

        let record = fx.record(&id).await;
        let b = record.recipients.iter().find(|r| r.recipient == "b");
        assert_eq!(b.unwrap().state, NotifySendState::Accepted, "{name}");
        assert_eq!(record.state, DeliveryState::Accepted, "{name}");
        assert_eq!(record.reason, None, "{name}");
    }
}

#[tokio::test]
async fn a_report_about_an_earlier_attempt_finds_its_message_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Deferred),
            ]),
        )
        .await;
        let again = SentMessage {
            provider_id: Some("split-2".into()),
            ..split(&[("b", NotifySendState::Accepted)])
        };
        fx.sent(&id, &again).await;
        let mut told = report("e-1", "split-1", NotifyReportKind::Bounced);
        told.recipient = Some("a".into());
        assert_eq!(
            fx.report(INSTANCE, &told).await,
            ReportEffect::Recorded,
            "{name}"
        );
        let row = fx.record(&id).await;
        assert_eq!(row.provider_id.as_deref(), Some("split-2"), "{name}");
        assert_eq!(
            row.recipients[0].report.as_ref().map(|report| report.kind),
            Some(NotifyReportKind::Bounced),
            "{name}"
        );

        // Account mail too, when the last attempt got no id at all.
        let user = fx
            .store
            .create_user(UserRole::Member, Some("Kim"), None)
            .await
            .unwrap()
            .id;
        let mail = fx
            .store
            .queue_account_mail(
                AccountMailKind::Test,
                user,
                "kim@example.com",
                INSTANCE,
                LIMITS,
            )
            .await
            .unwrap();
        for sent in [
            whole(WholeState::Ambiguous, "a-1"),
            SentMessage::whole(WholeState::Accepted),
        ] {
            fx.store
                .record_account_mail_sent(&mail, &sent, None)
                .await
                .unwrap();
        }
        assert_eq!(
            fx.report(INSTANCE, &report("e-2", "a-1", NotifyReportKind::Bounced))
                .await,
            ReportEffect::Recorded,
            "{name}"
        );

        // A new link gives the next attempt a message id of its own; the
        // earlier one is still this message's, in both kinds of log.
        let linked = fx
            .store
            .queue_account_mail(
                AccountMailKind::Test,
                user,
                "kim@example.com",
                INSTANCE,
                LIMITS,
            )
            .await
            .unwrap();
        for sent in [
            whole(WholeState::Ambiguous, "l-1"),
            whole(WholeState::Accepted, "l-2"),
        ] {
            fx.store
                .record_account_mail_sent(&linked, &sent, None)
                .await
                .unwrap();
        }
        let id = fx.deliver().await;
        for sent in [
            whole(WholeState::Ambiguous, "d-1"),
            whole(WholeState::Accepted, "d-2"),
        ] {
            fx.sent(&id, &sent).await;
        }
        for (n, message) in ["l-1", "l-2", "d-1", "d-2"].into_iter().enumerate() {
            assert_eq!(
                fx.report(
                    INSTANCE,
                    &report(
                        &format!("m-{n}"),
                        &format!("<{message}@example.com>"),
                        if n % 2 == 0 {
                            NotifyReportKind::Delivered
                        } else {
                            NotifyReportKind::Bounced
                        },
                    ),
                )
                .await,
                ReportEffect::Recorded,
                "{name}: {message}"
            );
        }
    }
}

#[tokio::test]
async fn an_attempt_that_ends_after_a_report_settled_its_message_is_still_known_under_every_profile(
) {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        fx.sent(&id, &whole(WholeState::Ambiguous, "s-1")).await;
        // The second copy is on its way when the first turns out delivered.
        fx.report(INSTANCE, &report("e-1", "s-1", NotifyReportKind::Delivered))
            .await;
        let settled = fx.record(&id).await;
        assert_ne!(settled.state, DeliveryState::Pending, "{name}");
        assert_eq!(
            fx.sent(&id, &whole(WholeState::Accepted, "s-2")).await,
            None,
            "{name}"
        );
        assert_eq!(fx.record(&id).await.state, settled.state, "{name}");
        for (event, message) in [("e-2", "s-2"), ("e-3", "<s-2@example.com>")] {
            assert_ne!(
                fx.report(INSTANCE, &report(event, message, NotifyReportKind::Bounced))
                    .await,
                ReportEffect::Unmatched,
                "{name}: {message}"
            );
        }
        assert_eq!(
            said(&fx.record(&id).await),
            Some(NotifyReportKind::Bounced),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_report_about_a_voided_link_keeps_the_new_one_coming_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let user = fx
            .store
            .create_user(UserRole::Member, Some("Kim"), None)
            .await
            .unwrap()
            .id;
        // A link is voided by the next attempt; a plain notice is not.
        for (kind, settles) in [
            (AccountMailKind::PasswordReset, false),
            (AccountMailKind::PasswordChanged, true),
        ] {
            let tag = kind.as_str();
            let mail = fx
                .store
                .queue_account_mail(kind, user, "kim@example.com", INSTANCE, LIMITS)
                .await
                .unwrap();
            let state = || async {
                fx.store
                    .account_mail(&mail)
                    .await
                    .unwrap()
                    .map(|mail| mail.state)
            };
            let first = format!("{tag}-1");
            fx.store
                .record_account_mail_sent(&mail, &whole(WholeState::Ambiguous, &first), None)
                .await
                .unwrap();
            assert_eq!(
                fx.report(INSTANCE, &report(tag, &first, NotifyReportKind::Delivered),)
                    .await,
                if settles {
                    ReportEffect::Recorded
                } else {
                    ReportEffect::Ignored
                },
                "{name} {tag}"
            );
            let expected = if settles {
                DeliveryState::Accepted
            } else {
                DeliveryState::Pending
            };
            assert_eq!(state().await, Some(expected), "{name} {tag}");
            if settles {
                continue;
            }
            // Out of attempts, only a report on the last one settles it.
            let last = format!("{tag}-2");
            fx.store
                .record_account_mail_sent(&mail, &whole(WholeState::Ambiguous, &last), None)
                .await
                .unwrap();
            assert_eq!(state().await, Some(DeliveryState::Ambiguous), "{name}");
            // That an earlier copy arrived says nothing of the last link.
            assert_eq!(
                fx.report(
                    INSTANCE,
                    &report("old", &first, NotifyReportKind::Delivered)
                )
                .await,
                ReportEffect::Ignored,
                "{name}"
            );
            let row = fx.store.account_mail(&mail).await.unwrap().unwrap();
            assert_eq!(row.report, None, "{name}");
            fx.report(INSTANCE, &report("late", &first, NotifyReportKind::Bounced))
                .await;
            assert_eq!(state().await, Some(DeliveryState::Ambiguous), "{name}");
            // It says the address is bad all the same.
            let problem = fx
                .store
                .account_address_problem(user, "kim@example.com")
                .await
                .unwrap();
            assert_eq!(
                problem.map(|report| report.kind),
                Some(NotifyReportKind::Bounced),
                "{name}"
            );
            fx.report(
                INSTANCE,
                &report("last", &last, NotifyReportKind::Complaint),
            )
            .await;
            assert_eq!(state().await, Some(DeliveryState::Accepted), "{name}");

            // The last link's own delivery is kept.
            let mail = fx
                .store
                .queue_account_mail(kind, user, "kim@example.com", INSTANCE, LIMITS)
                .await
                .unwrap();
            fx.store
                .record_account_mail_sent(&mail, &whole(WholeState::Accepted, "only"), None)
                .await
                .unwrap();
            fx.report(
                INSTANCE,
                &report("only", "only", NotifyReportKind::Delivered),
            )
            .await;
            let row = fx.store.account_mail(&mail).await.unwrap().unwrap();
            assert_eq!(
                row.report.map(|report| report.kind),
                Some(NotifyReportKind::Delivered),
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn reaching_one_recipient_starts_the_failure_count_over_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let failures = || async {
            fx.store
                .notify_destination(&fx.destination)
                .await
                .unwrap()
                .unwrap()
                .failure_count
        };
        let refused = fx.deliver().await;
        fx.store
            .record_notify_failed(&refused, "refused", FailedAttempt::New, None)
            .await
            .unwrap();
        assert_eq!(failures().await, 1, "{name}");

        // Nobody reached yet: the count stands.
        let id = fx.deliver().await;
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Deferred),
                ("b", NotifySendState::Deferred),
            ]),
        )
        .await;
        assert_eq!(failures().await, 1, "{name}");
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Deferred),
            ]),
        )
        .await;
        assert_eq!(failures().await, 0, "{name}");
        assert_eq!(
            fx.store
                .record_notify_failed(&id, "gave up", FailedAttempt::New, None)
                .await
                .unwrap(),
            Some(FailureEffect::Kept(DeliveryState::Accepted)),
            "{name}"
        );
        assert_eq!(failures().await, 0, "{name}");
    }
}

#[tokio::test]
async fn a_report_that_answers_for_a_send_starts_the_failure_count_over_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let failures = || async {
            fx.store
                .notify_destination(&fx.destination)
                .await
                .unwrap()
                .unwrap()
                .failure_count
        };
        let refuse = || async {
            let refused = fx.deliver().await;
            fx.store
                .record_notify_failed(&refused, "refused", FailedAttempt::New, None)
                .await
                .unwrap();
        };
        let delivered = |event: &str, message: &str, recipient: Option<&str>| {
            let mut said = report(event, message, NotifyReportKind::Delivered);
            said.recipient = recipient.map(Into::into);
            said
        };

        // The whole message had no answer until the service reported it.
        refuse().await;
        let id = fx.deliver().await;
        fx.sent(&id, &whole(WholeState::Ambiguous, "m-1")).await;
        assert_eq!(failures().await, 1, "{name}");
        fx.report(INSTANCE, &delivered("e-1", "m-1", None)).await;
        assert_eq!(failures().await, 0, "{name}");

        // A second report about it answers for nothing new.
        refuse().await;
        fx.report(INSTANCE, &delivered("e-2", "m-1", None)).await;
        assert_eq!(failures().await, 1, "{name}");

        // One recipient had no answer, and the report names them.
        let id = fx.deliver().await;
        let mut sent = split(&[
            ("a", NotifySendState::Ambiguous),
            ("b", NotifySendState::Ambiguous),
        ]);
        sent.provider_id = Some("m-2".into());
        fx.sent(&id, &sent).await;
        assert_eq!(failures().await, 1, "{name}");
        fx.report(INSTANCE, &delivered("e-3", "m-2", Some("a")))
            .await;
        assert_eq!(failures().await, 0, "{name}");
    }
}

#[tokio::test]
async fn a_send_with_no_answer_goes_out_once_more_to_a_channel_only_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let channel = Fixture::channel(profile).await;
        let id = channel.deliver().await;
        let lost = whole(WholeState::Ambiguous, "m-1");
        assert_eq!(
            channel.sent(&id, &lost).await,
            Some(SentEffect::Retry { attempts: 1 }),
            "{name}"
        );
        assert_eq!(
            channel.sent(&id, &lost).await,
            Some(SentEffect::Ended(DeliveryState::Ambiguous)),
            "{name}"
        );

        // A patron never gets the same message twice.
        let personal = Fixture::personal(profile).await;
        let id = personal.deliver().await;
        assert_eq!(
            personal.sent(&id, &lost).await,
            Some(SentEffect::Ended(DeliveryState::Ambiguous)),
            "{name}"
        );
        // The service saying it bounced later settles that it was taken.
        assert_eq!(
            personal
                .report(INSTANCE, &report("e-1", "m-1", NotifyReportKind::Delayed))
                .await,
            ReportEffect::Recorded,
            "{name}"
        );
        let row = personal.record(&id).await;
        assert_eq!(row.state, DeliveryState::Accepted, "{name}");
        assert_eq!(said(&row), Some(NotifyReportKind::Delayed), "{name}");
    }
}

#[tokio::test]
async fn lost_answers_from_before_recipients_were_told_apart_still_count_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        // The first send went to one address; a second one is on the list by
        // the time of the retry, so its answer is by recipient.
        let id = fx.deliver().await;
        assert_eq!(
            fx.sent(&id, &whole(WholeState::Ambiguous, "w-1")).await,
            Some(SentEffect::Retry { attempts: 1 }),
            "{name}"
        );
        assert_eq!(
            fx.sent(
                &id,
                &split(&[
                    ("a", NotifySendState::Ambiguous),
                    ("b", NotifySendState::Accepted),
                ]),
            )
            .await,
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}: a third copy would go out"
        );

        // One put off instead is tried again, and then counts the same.
        let id = fx.deliver().await;
        fx.sent(&id, &whole(WholeState::Ambiguous, "w-2")).await;
        assert_eq!(
            fx.sent(&id, &split(&[("a", NotifySendState::Deferred)]))
                .await,
            Some(SentEffect::Retry { attempts: 2 }),
            "{name}"
        );
        assert_eq!(
            fx.sent(&id, &split(&[("a", NotifySendState::Ambiguous)]))
                .await,
            Some(SentEffect::Ended(DeliveryState::Ambiguous)),
            "{name}"
        );
    }
}

#[tokio::test]
async fn reports_apply_once_in_any_order_to_their_own_instance_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::personal(profile).await;
        let id = fx.deliver().await;
        fx.sent(&id, &whole(WholeState::Accepted, "m-1")).await;

        // Nothing says delivered before a report does.
        let row = fx.record(&id).await;
        assert_eq!(row.state, DeliveryState::Accepted, "{name}");
        assert_eq!(said(&row), None, "{name}");

        let bounced = report("e-1", "m-1", NotifyReportKind::Bounced);
        assert_eq!(
            fx.report("mailer-2", &bounced).await,
            ReportEffect::Unmatched,
            "{name}"
        );
        assert_eq!(
            fx.report(INSTANCE, &report("e-0", "m-9", NotifyReportKind::Bounced))
                .await,
            ReportEffect::Unmatched,
            "{name}"
        );
        assert!(!fx.paused().await, "{name}");

        let delivered = report("e-2", "m-1", NotifyReportKind::Delivered);
        assert_eq!(
            fx.report(INSTANCE, &delivered).await,
            ReportEffect::Recorded,
            "{name}"
        );
        assert_eq!(
            fx.report(INSTANCE, &delivered).await,
            ReportEffect::Ignored,
            "{name}"
        );
        // A delay told late changes nothing.
        assert_eq!(
            fx.report(INSTANCE, &report("e-3", "m-1", NotifyReportKind::Delayed))
                .await,
            ReportEffect::Ignored,
            "{name}"
        );
        assert_eq!(
            said(&fx.record(&id).await),
            Some(NotifyReportKind::Delivered),
            "{name}"
        );
        // Found by the notifier's own id too, and it pauses the address.
        let by_message = report("e-1", "<m-1@example.com>", NotifyReportKind::Bounced);
        assert_eq!(
            fx.report(INSTANCE, &by_message).await,
            ReportEffect::Recorded,
            "{name}"
        );
        assert_eq!(
            fx.report(INSTANCE, &report("e-4", "m-1", NotifyReportKind::Delivered))
                .await,
            ReportEffect::Ignored,
            "{name}"
        );
        assert_eq!(
            said(&fx.record(&id).await),
            Some(NotifyReportKind::Bounced),
            "{name}"
        );
        assert!(fx.paused().await, "{name}");
    }
}

#[tokio::test]
async fn an_address_resumed_after_the_message_stays_on_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::personal(profile).await;
        let id = fx.deliver().await;
        fx.sent(&id, &whole(WholeState::Accepted, "m-1")).await;
        fx.report(INSTANCE, &report("e-1", "m-1", NotifyReportKind::Bounced))
            .await;
        assert!(fx.paused().await, "{name}");
        fx.store
            .resume_notify_destination(&fx.destination)
            .await
            .unwrap();
        // The complaint is about mail from before the patron turned it on.
        assert_eq!(
            fx.report(INSTANCE, &report("e-2", "m-1", NotifyReportKind::Complaint))
                .await,
            ReportEffect::Recorded,
            "{name}"
        );
        assert!(!fx.paused().await, "{name}");
        let next = fx.deliver().await;
        fx.sent(&next, &whole(WholeState::Accepted, "m-2")).await;
        fx.report(INSTANCE, &report("e-3", "m-2", NotifyReportKind::Complaint))
            .await;
        assert!(fx.paused().await, "{name}");

        // One queued before they resumed but sent after counts as new.
        fx.store
            .resume_notify_destination(&fx.destination)
            .await
            .unwrap();
        let late = fx.deliver().await;
        fx.store
            .resume_notify_destination(&fx.destination)
            .await
            .unwrap();
        fx.sent(&late, &whole(WholeState::Accepted, "m-3")).await;
        fx.report(INSTANCE, &report("e-4", "m-3", NotifyReportKind::Bounced))
            .await;
        assert!(fx.paused().await, "{name}");
    }
}

#[tokio::test]
async fn a_test_message_reported_delivered_counts_as_tested_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let user = fx
            .store
            .create_user(UserRole::Member, Some("Kim"), None)
            .await
            .unwrap()
            .id;
        fx.store
            .set_account_mail_instance(Some(INSTANCE))
            .await
            .unwrap();
        for (kind, tested) in [
            (NotifyReportKind::Bounced, false),
            (NotifyReportKind::Delivered, true),
        ] {
            let mail = fx
                .store
                .queue_account_mail(
                    AccountMailKind::Test,
                    user,
                    "kim@example.com",
                    INSTANCE,
                    LIMITS,
                )
                .await
                .unwrap();
            let id = kind.wire_name();
            fx.store
                .record_account_mail_sent(&mail, &whole(WholeState::Ambiguous, id), None)
                .await
                .unwrap();
            fx.report(INSTANCE, &report(id, id, kind)).await;
            let settings = fx.store.account_mail_settings().await.unwrap().unwrap();
            assert_eq!(settings.tested_at.is_some(), tested, "{name} {id}");
        }
    }
}

#[tokio::test]
async fn a_report_about_one_recipient_leaves_the_channel_on_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let id = fx.deliver().await;
        fx.sent(
            &id,
            &split(&[
                ("a", NotifySendState::Accepted),
                ("b", NotifySendState::Accepted),
            ]),
        )
        .await;
        let bounce = NotifyDeliveryReport {
            recipient: Some("b".into()),
            code: Some("5.1.1".into()),
            ..report("e-1", "split-1", NotifyReportKind::Bounced)
        };
        assert_eq!(
            fx.report(INSTANCE, &bounce).await,
            ReportEffect::Recorded,
            "{name}"
        );
        let stranger = NotifyDeliveryReport {
            recipient: Some("z".into()),
            event_id: "e-2".into(),
            ..bounce
        };
        assert_eq!(
            fx.report(INSTANCE, &stranger).await,
            ReportEffect::Unmatched,
            "{name}"
        );
        let row = fx.record(&id).await;
        assert_eq!(said(&row), None, "{name}");
        assert_eq!(row.recipients[0].report, None, "{name}");
        let told = row.recipients[1].report.as_ref().unwrap();
        assert_eq!(told.kind, NotifyReportKind::Bounced, "{name}");
        assert_eq!(told.code.as_deref(), Some("5.1.1"), "{name}");
        assert!(!fx.paused().await, "{name}");
    }
}

#[tokio::test]
async fn a_report_time_is_kept_unless_it_is_missing_or_ahead_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let now = Utc::now();
        let earlier = now - Duration::hours(1);
        let ahead = now + Duration::days(400);
        for (event, occurred, kept) in [
            ("m-1", earlier.timestamp_millis(), earlier),
            ("m-2", ahead.timestamp_millis(), now),
            ("m-3", 0, now),
        ] {
            let id = fx.deliver().await;
            fx.sent(&id, &whole(WholeState::Accepted, event)).await;
            let told = NotifyDeliveryReport {
                occurred_at_ms: u64::try_from(occurred).unwrap(),
                ..report(event, event, NotifyReportKind::Delivered)
            };
            fx.store
                .record_notify_report(INSTANCE, &told, now)
                .await
                .unwrap();
            let at = fx.record(&id).await.report.unwrap().at;
            assert_eq!(
                DateTime::parse_from_rfc3339(&at)
                    .unwrap()
                    .timestamp_millis(),
                kept.timestamp_millis(),
                "{name} {event}"
            );
        }
    }
}

#[tokio::test]
async fn an_account_mail_bounce_shows_on_the_address_until_mail_arrives_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let fx = Fixture::channel(profile).await;
        let user = fx
            .store
            .create_user_with_profile(
                UserRole::Member,
                Some("Kim"),
                None,
                Some("kim@example.com"),
                None,
            )
            .await
            .unwrap()
            .id;
        let queue = || async {
            fx.store
                .queue_account_mail(
                    AccountMailKind::Test,
                    user,
                    "kim@example.com",
                    INSTANCE,
                    LIMITS,
                )
                .await
                .unwrap()
        };
        let problem = || async {
            fx.store
                .account_address_problem(user, "kim@example.com")
                .await
                .unwrap()
                .map(|report| report.kind)
        };
        let first = queue().await;
        fx.store
            .record_account_mail_sent(&first, &whole(WholeState::Accepted, "a-1"), None)
            .await
            .unwrap();
        assert_eq!(problem().await, None, "{name}");
        assert_eq!(
            fx.report(INSTANCE, &report("e-1", "a-1", NotifyReportKind::Bounced))
                .await,
            ReportEffect::Recorded,
            "{name}"
        );
        assert_eq!(problem().await, Some(NotifyReportKind::Bounced), "{name}");
        assert_eq!(
            fx.store
                .account_address_problem(user, "new@example.com")
                .await
                .unwrap(),
            None,
            "{name}"
        );

        let users = fx.store.list_users().await.unwrap();
        let problems = fx.store.account_address_problems(&users).await.unwrap();
        assert_eq!(problems.keys().collect::<Vec<_>>(), vec![&user], "{name}");

        // The next mail is still sent, and one that arrives clears it.
        let next = queue().await;
        assert_eq!(
            fx.store
                .record_account_mail_sent(&next, &whole(WholeState::Accepted, "a-2"), None)
                .await
                .unwrap(),
            Some(SentEffect::Ended(DeliveryState::Accepted)),
            "{name}"
        );
        assert_eq!(problem().await, None, "{name}");
        assert!(
            fx.store
                .account_address_problems(&users)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );

        // The log pages newest first and names who each message is for.
        let page = fx.store.account_mail_log(None, 1).await.unwrap();
        assert!(page.more, "{name}");
        assert_eq!(page.items[0].mail.id, next, "{name}");
        assert_eq!(page.items[0].user_name.as_deref(), Some("Kim"), "{name}");
        let cursor = NotifyCursor {
            created_at: page.items[0].mail.created_at.clone(),
            id: next,
        };
        let rest = fx.store.account_mail_log(Some(&cursor), 1).await.unwrap();
        assert!(!rest.more, "{name}");
        assert_eq!(rest.items[0].mail.id, first, "{name}");
        assert_eq!(
            rest.items[0].mail.report.as_ref().map(|report| report.kind),
            Some(NotifyReportKind::Bounced),
            "{name}"
        );
    }
}
