//! Listening by quarter hour, the days it makes in a time zone, and what
//! patrons set for their stats, under every database profile.

use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};

use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    LibraryStore, NewPlaybackSession, PlaybackMs, PlaybackSession, PlaybackSync, PlayedCopy,
    PlayerKind,
};

/// A moment, from RFC 3339.
fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

/// A day, from `YYYY-MM-DD`.
fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// `minutes` of listening.
fn minutes(minutes: u64) -> PlaybackMs {
    PlaybackMs::new(minutes * 60_000).unwrap()
}

/// The zone called `name`.
fn zone(name: &str) -> StatsZone {
    StatsZone::parse(name).unwrap()
}

/// A new member who holds `asin`; answers them and the title's edition.
async fn listener(store: &LibraryStore, name: &str, asin: &str) -> (i64, String) {
    let user = store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id;
    (user, edition(store, asin).await)
}

/// The edition of a title on the shared store account.
async fn edition(store: &LibraryStore, asin: &str) -> String {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = crate::NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    let record = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// A session of `user` on `edition`.
async fn open(store: &LibraryStore, user: i64, edition: &str) -> PlaybackSession {
    store
        .open_playback_session(NewPlaybackSession {
            user_id: user,
            edition_id: edition,
            serving_node_id: "node-1",
            played: PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: PlayerKind::Web,
            client_name: "web",
            language: None,
            default_language: None,
            start: None,
        })
        .await
        .unwrap()
}

/// An outside session of `listened` that began at `from` and ended at `to`.
fn outside<'a>(
    user_id: i64,
    edition_id: &'a str,
    id: &'a str,
    from: &str,
    to: &str,
    listened: PlaybackMs,
) -> OutsideSession<'a> {
    OutsideSession {
        source: "app",
        id,
        user_id,
        edition_id,
        started_at: Some(at(from)),
        ended_at: at(to),
        listened,
    }
}

/// Every slot there is.
const ALL: std::ops::Range<i64> = 0..i64::MAX;

#[test]
fn a_slot_falls_on_the_day_and_hour_the_zones_clocks_show() {
    let slot = slot_of(at("2026-07-01T03:50:00Z"));
    assert_eq!(slot_start(slot), at("2026-07-01T03:45:00Z"));
    for (name, on, hour) in [
        ("UTC", "2026-07-01", 3),
        ("America/New_York", "2026-06-30", 23),
        ("Asia/Kathmandu", "2026-07-01", 9),
        ("Pacific/Auckland", "2026-07-01", 15),
        ("Pacific/Marquesas", "2026-06-30", 18),
    ] {
        assert_eq!(zone(name).day(slot), day(on), "{name}");
        assert_eq!(zone(name).hour(slot), hour, "{name}");
    }
}

#[test]
fn a_day_starts_at_its_first_moment_even_when_the_clocks_change() {
    for (name, on, start) in [
        ("UTC", "2026-03-29", "2026-03-29T00:00:00Z"),
        ("Europe/Paris", "2026-03-29", "2026-03-28T23:00:00Z"),
        ("Europe/Paris", "2026-03-30", "2026-03-29T22:00:00Z"),
        // Midnight does not happen there on the day the clocks go forward.
        ("Asia/Beirut", "2026-03-29", "2026-03-28T22:00:00Z"),
        ("Pacific/Kiritimati", "2026-01-01", "2025-12-31T10:00:00Z"),
    ] {
        let first = zone(name).day_start(day(on));
        assert_eq!(slot_start(first), at(start), "{name} {on}");
        assert_eq!(zone(name).day(first), day(on));
        assert!(zone(name).day(first - 1) < day(on));
    }
}

#[test]
fn only_known_zone_names_are_read() {
    assert_eq!(zone("Europe/Paris").name(), "Europe/Paris");
    for bad in [
        "",
        "Mars/Olympus",
        "../etc/passwd",
        "+02:00",
        &"A".repeat(500),
    ] {
        assert_eq!(StatsZone::parse(bad), None, "{bad}");
    }
}

#[test]
fn runs_count_days_in_a_row() {
    let days: BTreeSet<NaiveDate> = [
        "2026-02-26",
        "2026-02-27",
        "2026-02-28",
        "2026-03-01",
        "2026-03-05",
        "2026-03-06",
    ]
    .into_iter()
    .map(day)
    .collect();
    assert_eq!(
        longest_run(&days),
        Some(Run {
            from: day("2026-02-26"),
            days: 4
        })
    );
    let current = Some(Run {
        from: day("2026-03-05"),
        days: 2,
    });
    assert_eq!(current_run(&days, day("2026-03-06")), current);
    assert_eq!(
        current_run(&days, day("2026-03-07")),
        current,
        "today is not over"
    );
    assert_eq!(current_run(&days, day("2026-03-08")), None);
    assert_eq!(longest_run(&BTreeSet::new()), None);
    assert_eq!(current_run(&BTreeSet::new(), day("2026-03-08")), None);
}

#[test]
fn a_sitting_is_quarter_hours_in_a_row() {
    let heard = |slot, listened_ms| SlotListening {
        user_id: 1,
        slot,
        listened_ms,
    };
    let sitting = longest_sitting(&[
        heard(1, 900_000),
        heard(2, 100_000),
        heard(4, 900_000),
        heard(5, 900_000),
        heard(9, 10),
    ])
    .unwrap();
    assert_eq!(
        (sitting.slot, sitting.last_slot, sitting.listened_ms),
        (4, 5, 1_800_000)
    );
    assert_eq!(longest_sitting(&[]), None);
}

/// Reports of a playing session add up in the quarter hours they were
/// heard in, never before the session opened, and a report on a closed
/// session adds nothing.
#[tokio::test]
async fn a_sessions_reports_land_in_slots_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS001").await;
        let session = open(&store, user, &edition).await;
        let report = |listened, close| PlaybackSync {
            position: minutes(1),
            listened: PlaybackMs::new(listened).unwrap(),
            duration: None,
            close,
        };
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        store
            .sync_playback_session(&session, None, &report(10, false))
            .await
            .unwrap()
            .unwrap();
        store
            .sync_playback_session(&session, None, &report(10, true))
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .sync_playback_session(&session, None, &report(10, false))
            .await
            .unwrap()
            .is_none());
        let heard = store.listening_slots(&[user], ALL).await.unwrap();
        let total: u64 = heard.iter().map(|h| h.listened_ms).sum();
        assert_eq!(total, 20, "{name}");

        // A player claims a day in a session that has run for a moment.
        let boast = open(&store, user, &edition).await;
        store
            .sync_playback_session(&boast, None, &report(86_400_000, false))
            .await
            .unwrap()
            .unwrap();
        let heard = store.listening_slots(&[user], ALL).await.unwrap();
        let total: u64 = heard.iter().map(|h| h.listened_ms).sum();
        assert!(total < 60_000, "{name}: {total}");
    }
}

/// A session a player held on to for hours is spread over them all, the
/// oldest hours in batches after the report's own.
#[tokio::test]
async fn a_long_report_fills_every_slot_it_covers_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS002").await;
        let mut session = open(&store, user, &edition).await;
        session.started_at -= TimeDelta::try_hours(30).unwrap();
        store
            .sync_playback_session(
                &session,
                None,
                &PlaybackSync {
                    position: minutes(1),
                    listened: minutes(5 * 60),
                    duration: None,
                    close: true,
                },
            )
            .await
            .unwrap()
            .unwrap();
        let heard = store.listening_slots(&[user], ALL).await.unwrap();
        let total: u64 = heard.iter().map(|h| h.listened_ms).sum();
        assert_eq!(total, minutes(5 * 60).get(), "{name}");
        assert!((20..=21).contains(&heard.len()), "{name}: {}", heard.len());
        assert!(heard.iter().all(|h| h.listened_ms <= 900_000), "{name}");
    }
}

/// A session kept elsewhere is counted once however often it is reported,
/// keeps the longer of an app's reports whatever order they arrive in, is
/// placed where it was heard, and never holds more time than it ran.
#[tokio::test]
async fn an_outside_session_replaces_itself_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS003").await;
        let first = outside(
            user,
            &edition,
            "s1",
            "2026-01-05T22:50:00Z",
            "2026-01-05T23:10:00Z",
            minutes(20),
        );
        assert!(store.record_outside_listening(&first).await.unwrap());
        let longer = OutsideSession {
            ended_at: at("2026-01-06T01:00:00Z"),
            listened: minutes(90),
            ..first.clone()
        };
        for _ in 0..2 {
            assert!(store.record_outside_listening(&longer).await.unwrap());
        }
        // The app's earlier upload arrives late, and so does one that only
        // knows its end.
        for late in [
            first.clone(),
            OutsideSession {
                started_at: None,
                ..first.clone()
            },
        ] {
            assert!(store.record_outside_listening(&late).await.unwrap());
        }
        let paris = zone("Europe/Paris");
        let days = store
            .listening_days(&[user], paris, ALL_RECENT)
            .await
            .unwrap();
        assert_eq!(
            days.iter()
                .map(|d| (d.day, d.listened_ms / 60_000))
                .collect::<Vec<_>>(),
            [(day("2026-01-05"), 10), (day("2026-01-06"), 80)],
            "{name}"
        );

        // It ran for ten minutes, whatever it says; and one that only
        // knows its end counts back from it.
        for session in [
            outside(
                user,
                &edition,
                "s1",
                "2026-01-05T10:00:00Z",
                "2026-01-05T10:10:00Z",
                minutes(600),
            ),
            OutsideSession {
                started_at: None,
                listened: minutes(10),
                ended_at: at("2026-01-05T10:10:00Z"),
                ..first.clone()
            },
        ] {
            // Its keeper's latest word counts, even when it is less.
            assert_eq!(store.record_outside_sessions(&[session]).await.unwrap(), 1);
            let heard = store.listening_slots(&[user], ALL).await.unwrap();
            assert_eq!(
                heard
                    .iter()
                    .map(|h| (h.slot, h.listened_ms))
                    .collect::<Vec<_>>(),
                [(slot_of(at("2026-01-05T10:00:00Z")), 600_000)],
                "{name}"
            );
        }

        for id in ["", &"x".repeat(MAX_OUTSIDE_SESSION_ID_BYTES)] {
            let nameless = OutsideSession {
                id,
                ..first.clone()
            };
            assert!(!store.record_outside_listening(&nameless).await.unwrap());
        }
    }
}

/// Slots from 2020 on, for reads that walk a zone's clock changes.
const ALL_RECENT: std::ops::Range<i64> = 1_753_152..2_100_000;

/// Days are the zone's own on both sides of a clock change, for several
/// people at once, and a book's time in a range is told from all of it.
#[tokio::test]
async fn days_and_books_add_up_per_person_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (riley, one) = listener(&store, "Riley", "B0STATS004").await;
        let (sam, two) = listener(&store, "Sam", "B0STATS005").await;
        // 45 minutes over New York's midnight on every day of the weeks
        // around both clock changes of 2026.
        let ids: Vec<String> = (0..280).map(|i| format!("n{i}")).collect();
        let sessions: Vec<OutsideSession<'_>> = ids
            .iter()
            .zip(0i64..)
            .map(|(id, i)| {
                let start = at("2026-02-10T04:30:00Z") + TimeDelta::try_days(i).unwrap();
                OutsideSession {
                    source: "audiobookshelf",
                    id,
                    user_id: riley,
                    edition_id: if i % 2 == 0 { &one } else { &two },
                    started_at: Some(start),
                    ended_at: start + TimeDelta::try_hours(1).unwrap(),
                    listened: minutes(45),
                }
            })
            .collect();
        assert_eq!(store.record_outside_sessions(&sessions).await.unwrap(), 280);
        store
            .record_outside_listening(&outside(
                sam,
                &two,
                "s",
                "2026-05-01T12:00:00Z",
                "2026-05-01T12:30:00Z",
                minutes(30),
            ))
            .await
            .unwrap();

        let new_york = zone("America/New_York");
        let mut expected = std::collections::BTreeMap::new();
        for heard in store.listening_slots(&[riley, sam], ALL).await.unwrap() {
            *expected
                .entry((heard.user_id, new_york.day(heard.slot)))
                .or_insert(0u64) += heard.listened_ms;
        }
        let days = store
            .listening_days(&[riley, sam], new_york, ALL_RECENT)
            .await
            .unwrap();
        assert_eq!(
            days.into_iter()
                .map(|d| ((d.user_id, d.day), d.listened_ms))
                .collect::<std::collections::BTreeMap<_, _>>(),
            expected,
            "{name}"
        );

        let from = slot_of(at("2026-05-01T00:00:00Z"));
        let books = store
            .listening_by_edition(&[riley, sam], from..i64::MAX)
            .await
            .unwrap();
        assert_eq!(books.len(), 3, "{name}");
        for book in books {
            let (total, first) = match (book.user_id == sam, book.edition_id == one) {
                (true, _) => (30, "2026-05-01T12:00:00Z"),
                (false, true) => (140 * 45, "2026-02-10T04:30:00Z"),
                (false, false) => (140 * 45, "2026-02-11T04:30:00Z"),
            };
            assert_eq!(book.total_ms, total * 60_000, "{name}");
            assert_eq!(book.first_slot, slot_of(at(first)), "{name}");
            assert_eq!(book.listened_ms == book.total_ms, book.user_id == sam);
        }
        assert!(store.listening_slots(&[], ALL).await.unwrap().is_empty());
    }
}

/// A patron's settings start empty, change one at a time, and go with the
/// patron.
#[tokio::test]
async fn settings_change_one_at_a_time_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS006").await;
        assert!(store.listening_settings(&[user]).await.unwrap().is_empty());
        let goal = ListeningGoal {
            kind: GoalKind::Books,
            target: 12,
        };
        let steps = [
            ListeningSettingsEdit {
                time_zone: Some(zone("Asia/Tokyo")),
                ..ListeningSettingsEdit::default()
            },
            ListeningSettingsEdit {
                goal: Some(Some(goal)),
                ..ListeningSettingsEdit::default()
            },
            ListeningSettingsEdit {
                notice_seen: true,
                ..ListeningSettingsEdit::default()
            },
        ];
        let mut stored = ListeningSettings::default();
        for step in &steps {
            stored = store.change_listening_settings(user, step).await.unwrap();
        }
        assert_eq!(
            stored,
            ListeningSettings {
                time_zone: Some(zone("Asia/Tokyo")),
                goal: Some(goal),
                notice_seen: true,
            },
            "{name}"
        );
        let none = ListeningSettingsEdit {
            goal: Some(None),
            ..ListeningSettingsEdit::default()
        };
        let cleared = store.change_listening_settings(user, &none).await.unwrap();
        assert_eq!(cleared.goal, None, "{name}");
        assert_eq!(cleared.time_zone, stored.time_zone, "{name}");

        store
            .record_outside_listening(&outside(
                user,
                &edition,
                "s",
                "2026-05-01T12:00:00Z",
                "2026-05-01T12:30:00Z",
                minutes(30),
            ))
            .await
            .unwrap();
        store.delete_user(user).await.unwrap();
        assert!(store.listening_settings(&[user]).await.unwrap().is_empty());
        assert!(store
            .listening_slots(&[user], ALL)
            .await
            .unwrap()
            .is_empty());
    }
}

/// A session whose clock never started counts back from its end, and one
/// with a NUL in its id is left out.
#[tokio::test]
async fn an_unset_start_is_no_start_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS010").await;
        let mut session = outside(
            user,
            &edition,
            "zero",
            "1970-01-01T00:00:00Z",
            "2026-03-01T10:40:00Z",
            minutes(40),
        );
        store
            .record_outside_sessions(std::slice::from_ref(&session))
            .await
            .unwrap();
        let days = store
            .listening_days(&[user], StatsZone::UTC, ALL)
            .await
            .unwrap();
        assert_eq!(
            days.iter()
                .map(|heard| (heard.day, heard.listened_ms))
                .collect::<Vec<_>>(),
            [(day("2026-03-01"), minutes(40).get())],
            "{name}"
        );
        session.id = "a\0b";
        assert_eq!(
            store.record_outside_sessions(&[session]).await.unwrap(),
            0,
            "{name}"
        );
    }
}

/// The longest session there can be, a day with the longest id, is replaced
/// in one batch within every profile's limits.
#[tokio::test]
async fn a_day_long_session_is_one_write_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition) = listener(&store, "Riley", "B0STATS011").await;
        let id = "x".repeat(MAX_OUTSIDE_SESSION_ID_BYTES - "app:".len());
        let session = OutsideSession {
            source: "app",
            id: &id,
            user_id: user,
            edition_id: &edition,
            started_at: Some(at("2026-03-01T10:07:00Z")),
            ended_at: at("2026-03-02T10:07:00Z"),
            listened: minutes(24 * 60),
        };
        for _ in 0..2 {
            assert!(store.record_outside_listening(&session).await.unwrap());
            let heard = store.listening_slots(&[user], ALL).await.unwrap();
            assert_eq!(heard.len(), 97, "{name}");
            let total: u64 = heard.iter().map(|h| h.listened_ms).sum();
            assert_eq!(total, minutes(24 * 60).get(), "{name}");
        }
    }
}

/// A finish the library saw is on the day its patron's clocks showed; a day
/// they chose is that day everywhere.
#[test]
fn a_finish_is_dated_where_the_patron_is() {
    let seen = FinishedWork {
        user_id: 1,
        work_id: "w".into(),
        day: Some(day("2027-01-01")),
        at: Some(at("2027-01-01T01:00:00Z")),
    };
    assert_eq!(
        seen.day_in(zone("America/Los_Angeles")),
        Some(day("2026-12-31"))
    );
    assert_eq!(seen.day_in(StatsZone::UTC), Some(day("2027-01-01")));
    let chosen = FinishedWork { at: None, ..seen };
    assert_eq!(
        chosen.day_in(zone("America/Los_Angeles")),
        Some(day("2027-01-01"))
    );
}
