//! Progress, play sessions and bookmarks, under every database profile.

use super::*;
use crate::models::UserRole;
use crate::store_support::{changed_topics, live_revisions};
use crate::test_support::{sqlite::memory, Profile};

/// Records `asins` on the store account `account`; answers the work id of
/// each.
async fn hold(store: &LibraryStore, _user: i64, account: &str, asins: &[String]) -> Vec<String> {
    store
        .upsert_account("audible", account, "us", None, true, "audible")
        .await
        .unwrap();
    let mut works = Vec::new();
    for asin in asins {
        let book = crate::NewBook::minimal(asin, account, "us", format!("Title {asin}"));
        let record = store.upsert_book(&book).await.unwrap();
        works.push(
            store
                .work_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    works
}

/// How many times evidence of taste has changed.
async fn evidence(store: &LibraryStore) -> i64 {
    store
        .taste_input_fence(&crate::DiscoverSubject::Operator)
        .await
        .unwrap()
        .evidence
}

/// A place in an edition whose copy has no choice of languages.
fn plain(position: PlaybackMs) -> BookmarkPlace<'static> {
    BookmarkPlace {
        position,
        language: None,
    }
}

/// A timeline length of `ms` milliseconds.
fn ms(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// A library where a new member holds one title; answers the member, the
/// title's edition and its work.
async fn listener(store: &LibraryStore, asin: &str) -> (i64, String, String) {
    let user = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    let work = hold(store, user, "riley-acct", &[asin.to_string()])
        .await
        .remove(0);
    let record = store.held_title(asin, "riley-acct").await.unwrap().unwrap();
    let edition = store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .expect("a held title has an edition");
    (user, edition, work)
}

/// A session of `user` on `edition`, opened from the web player.
async fn open(store: &LibraryStore, user: i64, edition: &str) -> PlaybackSession {
    store
        .open_playback_session(NewPlaybackSession {
            user_id: user,
            edition_id: edition,
            serving_node_id: "node-1",
            played: crate::PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: PlayerKind::Web,
            client_name: "  Firefox on Linux  ",
            language: None,
            default_language: None,
            start: None,
        })
        .await
        .unwrap()
}

#[test]
fn a_timeline_length_is_bounded() {
    assert_eq!(PlaybackMs::new(0), Some(PlaybackMs::ZERO));
    assert_eq!(ms(MAX_PLAYBACK_MS).get(), MAX_PLAYBACK_MS);
    assert_eq!(PlaybackMs::new(MAX_PLAYBACK_MS + 1), None);
    assert_eq!(PlaybackMs::from_stored(-5), PlaybackMs::ZERO);
    assert_eq!(PlaybackMs::from_stored(i64::MAX).get(), MAX_PLAYBACK_MS);
    assert_eq!(ms(1500).stored(), 1500);
}

#[test]
fn the_end_is_the_last_percent_or_the_last_half_minute() {
    let ten_hours = ms(36_000_000);
    assert!(!reaches_end(ms(35_000_000), ten_hours));
    assert!(reaches_end(ms(35_640_000), ten_hours), "99 percent");
    let half_hour = ms(1_800_000);
    assert!(!reaches_end(ms(1_769_999), half_hour));
    assert!(reaches_end(ms(1_770_000), half_hour), "30 s from the end");
    let clip = ms(40_000);
    assert!(
        !reaches_end(ms(20_000), clip),
        "no 30 s rule under a minute"
    );
    assert!(reaches_end(ms(39_600), clip));
    assert!(!reaches_end(ms(0), PlaybackMs::ZERO), "unknown runtime");
}

#[test]
fn player_kinds_round_trip_and_unknown_reads_as_app() {
    for kind in PlayerKind::ALL {
        assert_eq!(PlayerKind::parse(kind.as_str()), kind);
    }
    assert_eq!(PlayerKind::parse("watch"), PlayerKind::App);
}

#[test]
fn text_is_cut_on_a_character_boundary() {
    assert_eq!(truncated("abc", 8), "abc");
    assert_eq!(truncated("héllo", 2), "h");
    assert_eq!(truncated("héllo", 3), "hé");
}

/// A session starts at the stored position, syncs move the progress,
/// reaching the end finishes the edition and its work once, a closed
/// session takes no more reports, and playing a finished edition again
/// starts it over.
#[tokio::test]
async fn a_session_moves_progress_and_finishes_the_work_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0001").await;
        assert!(store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .is_none());

        let before = live_revisions(&store).await.unwrap();
        let session = open(&store, user, &edition).await;
        let opened = live_revisions(&store).await.unwrap();
        assert_eq!(
            changed_topics(&before, &opened),
            vec![LiveTopic::Playback],
            "{name}"
        );
        assert_eq!(session.start_position, PlaybackMs::ZERO, "{name}");
        assert_eq!(session.client_name, "Firefox on Linux", "{name}");
        assert_eq!(session.client_kind, PlayerKind::Web, "{name}");
        assert!(session.closed_at.is_none(), "{name}");

        let hour = ms(3_600_000);
        let heard = evidence(&store).await;
        let change = store
            .sync_playback_session(
                &session,
                Some(&work),
                &PlaybackSync {
                    position: ms(60_000),
                    listened: ms(15_000),
                    duration: Some(hour),
                    close: false,
                },
            )
            .await
            .unwrap()
            .expect("an open session syncs");
        assert!(!change.became_finished, "{name}");
        assert_eq!(change.progress.position, ms(60_000), "{name}");
        assert_eq!(change.progress.duration, Some(hour), "{name}");
        assert_eq!(
            changed_topics(&opened, &live_revisions(&store).await.unwrap()),
            vec![],
            "{name}: a position sync does not move the topic"
        );
        assert_eq!(
            evidence(&store).await,
            heard,
            "{name}: nor is it evidence of taste"
        );
        let stored = store.playback_session(&session.id).await.unwrap().unwrap();
        assert_eq!(stored.listened, ms(15_000), "{name}");
        assert_eq!(stored.position, ms(60_000), "{name}");

        // The end: the runtime is the one stored by the sync before.
        let change = store
            .sync_playback_session(
                &stored,
                Some(&work),
                &PlaybackSync {
                    position: ms(3_590_000),
                    listened: ms(10_000),
                    duration: None,
                    close: true,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(change.became_finished, "{name}");
        assert!(change.progress.is_finished, "{name}");
        assert!(change.progress.finished_at.is_some(), "{name}");
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert!(state.is_finished, "{name}: the work is finished too");
        assert_eq!(
            evidence(&store).await,
            heard + 1,
            "{name}: a finish is evidence of taste"
        );
        let closed = store.playback_session(&session.id).await.unwrap().unwrap();
        assert!(closed.closed_at.is_some(), "{name}");
        assert_eq!(closed.listened, ms(25_000), "{name}");

        // Closed: neither the read-before copy nor a stale open copy syncs.
        for stale in [&closed, &stored] {
            assert!(
                store
                    .sync_playback_session(
                        stale,
                        Some(&work),
                        &PlaybackSync {
                            position: ms(5),
                            listened: PlaybackMs::ZERO,
                            duration: None,
                            close: false,
                        },
                    )
                    .await
                    .unwrap()
                    .is_none(),
                "{name}"
            );
        }
        assert_eq!(
            store
                .edition_progress(user, &edition)
                .await
                .unwrap()
                .unwrap()
                .position,
            ms(3_590_000),
            "{name}: a refused sync moved nothing"
        );

        let again = open(&store, user, &edition).await;
        assert_eq!(again.start_position, PlaybackMs::ZERO, "{name}");
        let restarted = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert!(!restarted.is_finished, "{name}");
        assert!(
            store
                .user_title_state(user, &work)
                .await
                .unwrap()
                .unwrap()
                .is_finished,
            "{name}: the work stays finished"
        );
    }
}

/// Reports that overlap (each read the session before the other wrote)
/// both count their listened time, and one that lost the race with the
/// session's close finishes nothing, the work included.
#[tokio::test]
async fn overlapping_reports_add_up_and_a_late_one_finishes_nothing_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0005").await;
        let read_once = open(&store, user, &edition).await;
        let hour = ms(3_600_000);
        let report = |position: u64, listened: u64, close: bool| PlaybackSync {
            position: ms(position),
            listened: ms(listened),
            duration: Some(hour),
            close,
        };

        for position in [10_000, 20_000] {
            store
                .sync_playback_session(&read_once, Some(&work), &report(position, 1000, false))
                .await
                .unwrap()
                .expect("an open session syncs");
        }
        let stored = store
            .playback_session(&read_once.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.listened, ms(2000), "{name}: both reports count");

        // The total never passes the longest timeline.
        store
            .sync_playback_session(
                &read_once,
                Some(&work),
                &report(30_000, MAX_PLAYBACK_MS, false),
            )
            .await
            .unwrap()
            .unwrap();
        let stored = store
            .playback_session(&read_once.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.listened, ms(MAX_PLAYBACK_MS), "{name}");

        // A close lands; then a report that read the session while it was
        // open says the listener reached the end.
        store
            .sync_playback_session(&read_once, Some(&work), &report(40_000, 0, true))
            .await
            .unwrap()
            .unwrap();
        store.delete_edition_progress(user, &edition).await.unwrap();
        assert!(
            store
                .sync_playback_session(&read_once, Some(&work), &report(3_599_000, 0, false))
                .await
                .unwrap()
                .is_none(),
            "{name}: the session had closed"
        );
        assert!(
            store
                .edition_progress(user, &edition)
                .await
                .unwrap()
                .is_none(),
            "{name}: a late report does not start progress again"
        );
        assert!(
            !store
                .user_title_state(user, &work)
                .await
                .unwrap()
                .is_some_and(|state| state.is_finished),
            "{name}: a late report does not finish the work"
        );
    }
}

/// The finished rule the batches write in SQL agrees with
/// [`reaches_end`] on every edge of it, for progress set outright with the
/// runtime only on the row, under every profile.
#[tokio::test]
async fn the_finished_rule_in_sql_matches_reaches_end_under_every_profile() {
    let cases: &[(u64, u64)] = &[
        (0, 0),
        (5, 0),
        (39_599, 40_000),
        (39_600, 40_000),
        (20_000, 40_000),
        (60_000, 60_000),
        (30_000, 60_001),
        (30_001, 60_001),
        (1_769_999, 1_800_000),
        (1_770_000, 1_800_000),
        (35_639_999, 36_000_000),
        (35_640_000, 36_000_000),
        (MAX_PLAYBACK_MS, MAX_PLAYBACK_MS),
        (MAX_PLAYBACK_MS - 30_000, MAX_PLAYBACK_MS),
    ];
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, _work) = listener(&store, "B0PLAY0009").await;
        for &(position, duration) in cases {
            store.delete_edition_progress(user, &edition).await.unwrap();
            // The runtime goes in first, so the finishing edit decides
            // from the row's runtime alone.
            let runtime = store
                .set_edition_progress(
                    user,
                    &edition,
                    None,
                    &EditionProgressEdit {
                        position: Some(PlaybackMs::ZERO),
                        duration: Some(ms(duration)),
                        finished: None,
                    },
                )
                .await
                .unwrap();
            assert!(!runtime.became_finished, "{name}: {duration} at 0");
            let change = store
                .set_edition_progress(
                    user,
                    &edition,
                    None,
                    &EditionProgressEdit {
                        position: Some(ms(position)),
                        duration: None,
                        finished: None,
                    },
                )
                .await
                .unwrap();
            let expected = reaches_end(ms(position), ms(duration));
            assert_eq!(
                change.became_finished, expected,
                "{name}: {position} of {duration}"
            );
            assert_eq!(change.progress.is_finished, expected, "{name}");
            assert_eq!(change.progress.finished_at.is_some(), expected, "{name}");
        }
    }
}

/// A report that read its session before an overlapping report stored the
/// runtime still finishes the edition and its work from the runtime the
/// row holds when its batch runs, and finishing twice reports one
/// transition, under every profile.
#[tokio::test]
async fn a_report_finishes_from_the_runtime_another_report_stored_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0010").await;
        let read_once = open(&store, user, &edition).await;
        let hour = ms(3_600_000);
        // The first report knows the runtime; the second, sent before the
        // player learned it, does not.
        store
            .sync_playback_session(
                &read_once,
                Some(&work),
                &PlaybackSync {
                    position: ms(1_000),
                    listened: ms(1_000),
                    duration: Some(hour),
                    close: false,
                },
            )
            .await
            .unwrap()
            .unwrap();
        let before = live_revisions(&store).await.unwrap();
        let at_end = PlaybackSync {
            position: ms(3_590_000),
            listened: ms(1_000),
            duration: None,
            close: false,
        };
        let change = store
            .sync_playback_session(&read_once, Some(&work), &at_end)
            .await
            .unwrap()
            .expect("an open session syncs");
        assert!(change.became_finished, "{name}");
        assert!(change.progress.is_finished, "{name}");
        assert!(
            store
                .user_title_state(user, &work)
                .await
                .unwrap()
                .is_some_and(|state| state.is_finished),
            "{name}: the work is finished with the edition"
        );
        // Finishing the work also changes which Library pages list it.
        let finished = live_revisions(&store).await.unwrap();
        assert_eq!(
            changed_topics(&before, &finished),
            vec![LiveTopic::Library, LiveTopic::Playback],
            "{name}: finishing reloads open pages"
        );
        let again = store
            .sync_playback_session(&read_once, Some(&work), &at_end)
            .await
            .unwrap()
            .unwrap();
        assert!(!again.became_finished, "{name}: finished once");
        let quiet = live_revisions(&store).await.unwrap();
        assert!(
            !changed_topics(&finished, &quiet).contains(&LiveTopic::Library),
            "{name}: the repeated finish keeps the Library revision"
        );
        store
            .sync_playback_session(
                &read_once,
                Some(&work),
                &PlaybackSync {
                    position: ms(3_595_000),
                    listened: ms(1_000),
                    duration: Some(hour),
                    close: false,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(
            changed_topics(&quiet, &live_revisions(&store).await.unwrap()).is_empty(),
            "{name}: a plain report does not reload open pages"
        );
    }
}

/// Progress set outright creates the row, decides finished from the
/// position, takes an explicit flag either way, and is forgotten on
/// delete.
#[tokio::test]
async fn progress_is_set_and_forgotten_outright_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0002").await;
        let hour = ms(3_600_000);
        let set = store
            .set_edition_progress(
                user,
                &edition,
                Some(&work),
                &EditionProgressEdit {
                    position: Some(ms(120_000)),
                    duration: Some(hour),
                    finished: None,
                },
            )
            .await
            .unwrap();
        assert!(!set.became_finished, "{name}");
        assert_eq!(set.progress.position, ms(120_000), "{name}");
        let heard = evidence(&store).await;

        let marked = store
            .set_edition_progress(
                user,
                &edition,
                Some(&work),
                &EditionProgressEdit {
                    position: None,
                    duration: None,
                    finished: Some(true),
                },
            )
            .await
            .unwrap();
        assert!(marked.became_finished, "{name}");
        assert_eq!(
            evidence(&store).await,
            heard + 1,
            "{name}: a finish is evidence of taste"
        );
        assert_eq!(marked.progress.position, ms(120_000), "{name}: kept");
        assert_eq!(marked.progress.duration, Some(hour), "{name}: kept");
        assert!(
            store
                .user_title_state(user, &work)
                .await
                .unwrap()
                .unwrap()
                .is_finished
        );

        let cleared = store
            .set_edition_progress(
                user,
                &edition,
                Some(&work),
                &EditionProgressEdit {
                    position: Some(PlaybackMs::ZERO),
                    duration: None,
                    finished: Some(false),
                },
            )
            .await
            .unwrap();
        assert!(!cleared.progress.is_finished, "{name}");
        assert!(!cleared.became_finished, "{name}");

        let by_position = store
            .set_edition_progress(
                user,
                &edition,
                None,
                &EditionProgressEdit {
                    position: Some(ms(3_599_000)),
                    duration: None,
                    finished: None,
                },
            )
            .await
            .unwrap();
        assert!(by_position.became_finished, "{name}");

        assert!(store.delete_edition_progress(user, &edition).await.unwrap());
        assert!(!store.delete_edition_progress(user, &edition).await.unwrap());
        assert!(store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .is_none());
    }
}

/// Continue listening pages one person's unfinished editions, most
/// recently played first, and never shows another person's.
#[tokio::test]
async fn progress_pages_most_recent_first_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, first, _) = listener(&store, "B0PLAY0003").await;
        let asins: Vec<String> = (4..7).map(|n| format!("B0PLAY000{n}")).collect();
        hold(&store, user, "riley-acct", &asins).await;
        let mut editions = vec![first];
        for asin in &asins {
            let record = store.held_title(asin, "riley-acct").await.unwrap().unwrap();
            editions.push(
                store
                    .edition_of_holding(&record.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let other = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        for (index, edition) in editions.iter().enumerate() {
            let position = u64::try_from(index).unwrap() * 1000 + 1000;
            for person in [user, other] {
                store
                    .set_edition_progress(
                        person,
                        edition,
                        None,
                        &EditionProgressEdit {
                            position: Some(ms(position)),
                            duration: None,
                            // The second edition is finished for Riley.
                            finished: Some(index == 1 && person == user),
                        },
                    )
                    .await
                    .unwrap();
            }
            // Distinct stamps, so the order is the write order.
            tokio::time::sleep(std::time::Duration::from_millis(3)).await;
        }
        let (page, next) = store
            .list_edition_progress(user, false, None, 2)
            .await
            .unwrap();
        let ids: Vec<&str> = page.iter().map(|p| p.edition_id.as_str()).collect();
        assert_eq!(ids, [editions[3].as_str(), editions[2].as_str()], "{name}");
        let next = next.expect("a third unfinished edition remains");
        let (page, next) = store
            .list_edition_progress(user, false, Some(&next), 2)
            .await
            .unwrap();
        let ids: Vec<&str> = page.iter().map(|p| p.edition_id.as_str()).collect();
        assert_eq!(ids, [editions[0].as_str()], "{name}");
        assert!(next.is_none(), "{name}");
        let (all, next) = store
            .list_edition_progress(user, true, None, 10)
            .await
            .unwrap();
        assert_eq!(all.len(), 4, "{name}");
        assert!(next.is_none(), "{name}");
        assert!(all.iter().all(|p| p.user_id == user), "{name}");
    }
}

/// Bookmarks are a person's own: listed in timeline order, edited and
/// removed only by them, and capped per edition.
#[tokio::test]
async fn bookmarks_belong_to_their_person_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, _) = listener(&store, "B0PLAY0007").await;
        let other = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        let late = store
            .add_bookmark(user, &edition, plain(ms(90_000)), "  the storm  ")
            .await
            .unwrap()
            .unwrap();
        let early = store
            .add_bookmark(
                user,
                &edition,
                BookmarkPlace {
                    position: ms(5_000),
                    language: Some("es"),
                },
                "",
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(late.language, None, "{name}");
        assert_eq!(early.language.as_deref(), Some("es"), "{name}");
        assert_eq!(late.title, "the storm", "{name}");
        let listed = store.list_bookmarks(user, &edition).await.unwrap();
        let ids: Vec<&str> = listed.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, [early.id.as_str(), late.id.as_str()], "{name}");
        assert!(store
            .list_bookmarks(other, &edition)
            .await
            .unwrap()
            .is_empty());

        assert!(store
            .edit_bookmark(other, &late.id, None, Some("mine now"))
            .await
            .unwrap()
            .is_none());
        let edited = store
            .edit_bookmark(user, &late.id, Some(plain(ms(91_000))), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(edited.position, ms(91_000), "{name}");
        assert_eq!(edited.title, "the storm", "{name}: kept");
        let renamed = store
            .edit_bookmark(user, &late.id, None, Some(""))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(renamed.title, "", "{name}: an empty title clears it");
        assert_eq!(renamed.position, ms(91_000), "{name}");

        // A note alone keeps the place's language; a new place brings its
        // own.
        let noted = store
            .edit_bookmark(user, &early.id, None, Some("noted"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(noted.language.as_deref(), Some("es"), "{name}");
        let moved = store
            .edit_bookmark(user, &early.id, Some(plain(ms(6_000))), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (moved.position, moved.language),
            (ms(6_000), None),
            "{name}"
        );

        assert!(!store.delete_bookmark(other, &early.id).await.unwrap());
        assert!(store.delete_bookmark(user, &early.id).await.unwrap());
        assert!(store.bookmark(&early.id).await.unwrap().is_none());
    }
}

/// The cap holds: the bookmark past it is not stored.
#[tokio::test]
async fn an_edition_takes_a_bounded_number_of_bookmarks() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let (user, edition, _) = listener(&store, "B0PLAY0008").await;
    for index in 0..MAX_BOOKMARKS_PER_EDITION {
        assert!(store
            .add_bookmark(user, &edition, plain(ms(index)), "")
            .await
            .unwrap()
            .is_some());
    }
    assert!(store
        .add_bookmark(user, &edition, plain(ms(1)), "one too many")
        .await
        .unwrap()
        .is_none());
}

/// Deleting a person removes their listening state.
#[tokio::test]
async fn a_deleted_person_leaves_no_listening_state() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let (user, edition, _) = listener(&store, "B0PLAY0009").await;
    store
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    let mut session = open(&store, user, &edition).await;
    session.started_at -= chrono::TimeDelta::hours(1);
    store
        .sync_playback_session(
            &session,
            None,
            &PlaybackSync {
                position: ms(600_000),
                listened: ms(600_000),
                duration: None,
                close: false,
            },
        )
        .await
        .unwrap()
        .unwrap();
    store
        .change_listening_settings(
            user,
            &crate::ListeningSettingsEdit {
                notice_seen: true,
                ..crate::ListeningSettingsEdit::default()
            },
        )
        .await
        .unwrap();
    // What the deletion has to remove is there.
    let every_slot = 0..i64::MAX;
    assert!(!store
        .furthest_heard(user, &edition)
        .await
        .unwrap()
        .is_empty());
    assert!(!store
        .listening_slots(&[user], every_slot.clone())
        .await
        .unwrap()
        .is_empty());
    assert!(!store.listening_settings(&[user]).await.unwrap().is_empty());
    let bookmark = store
        .add_bookmark(user, &edition, plain(ms(1)), "")
        .await
        .unwrap()
        .unwrap();
    store.delete_user(user).await.unwrap();
    assert!(store
        .edition_progress(user, &edition)
        .await
        .unwrap()
        .is_none());
    assert!(store.playback_session(&session.id).await.unwrap().is_none());
    assert!(store.bookmark(&bookmark.id).await.unwrap().is_none());
    assert!(store
        .furthest_heard(user, &edition)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .listening_slots(&[user], every_slot)
        .await
        .unwrap()
        .is_empty());
    assert!(store.listening_settings(&[user]).await.unwrap().is_empty());
}

/// Under a database plugin whose reply holds one row of these tables and
/// not two, the progress list and an edition's bookmarks are still read
/// whole and in order: each is read in pages that shrink to what the
/// plugin allows.
#[tokio::test]
async fn lists_read_whole_when_a_reply_holds_one_row() {
    let _lock = crate::master_key::master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, caps) = crate::test_support::sqlite::capped_store(dir.path()).await;
    let (user, first, _) = listener(&store, "B0PLAY0020").await;
    let asins: Vec<String> = (1..4).map(|n| format!("B0PLAY002{n}")).collect();
    hold(&store, user, "riley-acct", &asins).await;
    let mut editions = vec![first];
    for asin in &asins {
        let record = store.held_title(asin, "riley-acct").await.unwrap().unwrap();
        editions.push(
            store
                .edition_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    for edition in &editions {
        store
            .set_edition_progress(
                user,
                edition,
                None,
                &EditionProgressEdit {
                    position: Some(ms(1000)),
                    duration: None,
                    finished: Some(false),
                },
            )
            .await
            .unwrap();
        // Distinct stamps, so the order is the write order.
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    for position in [30_000, 10_000, 20_000] {
        store
            .add_bookmark(user, &editions[0], plain(ms(position)), "")
            .await
            .unwrap()
            .unwrap();
    }
    // One row of either table carries about 100 bytes of text (ids and
    // stamps); 150 admits one row and refuses two.
    caps.reply.store(150, std::sync::atomic::Ordering::SeqCst);

    let newest_first: Vec<&str> = editions.iter().rev().map(String::as_str).collect();
    let (page, next) = store
        .list_edition_progress(user, false, None, 3)
        .await
        .unwrap();
    let ids: Vec<&str> = page.iter().map(|p| p.edition_id.as_str()).collect();
    assert_eq!(ids, newest_first[..3]);
    let next = next.expect("a fourth edition remains");
    let (page, next) = store
        .list_edition_progress(user, false, Some(&next), 3)
        .await
        .unwrap();
    let ids: Vec<&str> = page.iter().map(|p| p.edition_id.as_str()).collect();
    assert_eq!(ids, newest_first[3..]);
    assert!(next.is_none());

    let places: Vec<u64> = store
        .list_bookmarks(user, &editions[0])
        .await
        .unwrap()
        .iter()
        .map(|b| b.position.get())
        .collect();
    assert_eq!(places, [10_000, 20_000, 30_000]);
}

/// Finishing a recording puts the work on the read shelf, as finishing it
/// in the editor does, whether or not it had a shelf before.
#[tokio::test]
async fn finishing_puts_the_work_on_the_read_shelf_under_every_profile() {
    use crate::models::ReadingShelf;
    use crate::{FieldEdit, UserStateEdit};
    for profile in Profile::ALL {
        let name = profile.name();
        for (asin, shelf) in [
            ("B0PLAY0101", None),
            ("B0PLAY0102", Some(ReadingShelf::Reading)),
        ] {
            let store = memory(profile).await.into_store();
            let (user, edition, work) = listener(&store, asin).await;
            if let Some(shelf) = shelf {
                store
                    .edit_user_title_state(
                        user,
                        &work,
                        &UserStateEdit {
                            reading_status: FieldEdit::Set(shelf),
                            ..UserStateEdit::default()
                        },
                    )
                    .await
                    .unwrap();
            }
            let session = open(&store, user, &edition).await;
            let change = store
                .sync_playback_session(
                    &session,
                    Some(&work),
                    &PlaybackSync {
                        position: ms(3_590_000),
                        listened: ms(10_000),
                        duration: Some(ms(3_600_000)),
                        close: true,
                    },
                )
                .await
                .unwrap()
                .unwrap();
            assert!(change.became_finished, "{name} {asin}");
            let state = store.user_title_state(user, &work).await.unwrap().unwrap();
            assert!(state.is_finished, "{name} {asin}");
            assert_eq!(
                state.reading_status,
                Some(ReadingShelf::Read),
                "{name} {asin}"
            );
        }
    }
}

/// The day of now on this machine, as a listening day is stored.
fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// A minute of listening in one session puts the work on the reading shelf
/// with its start day, and finishing puts it on read with its finish day.
/// A shelf picked while listening, one on read and typed days stay.
#[tokio::test]
async fn listening_moves_the_work_through_the_shelves_under_every_profile() {
    use crate::models::ReadingShelf;
    use crate::{FieldEdit, UserStateEdit};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0201").await;
        let report = |position: u64, listened: u64| PlaybackSync {
            position: ms(position),
            listened: ms(listened),
            duration: Some(ms(3_600_000)),
            close: false,
        };
        let shelve = |shelf: ReadingShelf| UserStateEdit {
            is_finished: Some(shelf == ReadingShelf::Read),
            reading_status: FieldEdit::Set(shelf),
            ..UserStateEdit::default()
        };
        let sync = async |session: &PlaybackSession, sync: PlaybackSync| {
            let session = store.playback_session(&session.id).await.unwrap().unwrap();
            store
                .sync_playback_session(&session, Some(&work), &sync)
                .await
                .unwrap()
                .unwrap()
        };
        let state = async || store.user_title_state(user, &work).await.unwrap();

        // Looking at a book moves nothing.
        let session = open(&store, user, &edition).await;
        sync(&session, report(50_000, 50_000)).await;
        assert!(state().await.is_none(), "{name}");
        // Wished for, then listened to past the minute.
        store
            .edit_user_title_state(user, &work, &shelve(ReadingShelf::WantToRead))
            .await
            .unwrap();
        sync(&session, report(61_000, 11_000)).await;
        let reading = state().await.unwrap();
        assert_eq!(
            reading.reading_status,
            Some(ReadingShelf::Reading),
            "{name}"
        );
        assert_eq!(reading.started_on, Some(today()), "{name}");
        assert_eq!(reading.finished_on, None, "{name}");
        // A shelf picked while the session plays on stays.
        store
            .edit_user_title_state(user, &work, &shelve(ReadingShelf::DidNotFinish))
            .await
            .unwrap();
        sync(&session, report(200_000, 139_000)).await;
        assert_eq!(
            state().await.unwrap().reading_status,
            Some(ReadingShelf::DidNotFinish),
            "{name}"
        );
        // The next session takes it up again, and finishes it.
        let session = open(&store, user, &edition).await;
        let change = sync(&session, report(3_595_000, 90_000)).await;
        assert!(change.became_finished, "{name}");
        let read = state().await.unwrap();
        assert!(read.is_finished, "{name}");
        assert_eq!(read.reading_status, Some(ReadingShelf::Read), "{name}");
        assert_eq!(read.started_on, Some(today()), "{name}");
        assert_eq!(read.finished_on, Some(today()), "{name}");
        // Playing it again leaves it on read, with the days it has.
        store
            .edit_user_title_state(
                user,
                &work,
                &UserStateEdit {
                    started_on: FieldEdit::Set("2026-01-02".into()),
                    finished_on: FieldEdit::Set("2026-01-09".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let session = open(&store, user, &edition).await;
        sync(&session, report(120_000, 120_000)).await;
        sync(&session, report(3_595_000, 120_000)).await;
        let again = state().await.unwrap();
        assert_eq!(again.reading_status, Some(ReadingShelf::Read), "{name}");
        assert_eq!(again.started_on.as_deref(), Some("2026-01-02"), "{name}");
        assert_eq!(again.finished_on.as_deref(), Some("2026-01-09"), "{name}");
    }
}

/// Two reports built from the same read of the session, each short of the
/// minute, still move the shelf once their time adds up to it.
#[tokio::test]
async fn overlapping_reports_move_the_shelf_under_every_profile() {
    use crate::models::ReadingShelf;
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0211").await;
        let session = open(&store, user, &edition).await;
        let report = |listened: u64| PlaybackSync {
            position: ms(listened),
            listened: ms(listened),
            duration: Some(ms(3_600_000)),
            close: false,
        };
        store
            .sync_playback_session(&session, Some(&work), &report(40_000))
            .await
            .unwrap()
            .unwrap();
        let read = store.playback_session(&session.id).await.unwrap().unwrap();
        for _ in 0..2 {
            store
                .sync_playback_session(&read, Some(&work), &report(15_000))
                .await
                .unwrap()
                .unwrap();
        }
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert_eq!(state.reading_status, Some(ReadingShelf::Reading), "{name}");
        assert_eq!(state.started_on, Some(today()), "{name}");
    }
}

/// A shelf the person picked after listening offline stays when the app
/// uploads the session; listening after the pick moves it.
#[tokio::test]
async fn offline_listening_keeps_a_newer_shelf_under_every_profile() {
    use crate::models::ReadingShelf;
    use crate::{FieldEdit, UserStateEdit};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, _, work) = listener(&store, "B0PLAY0321").await;
        for shelf in [ReadingShelf::DidNotFinish, ReadingShelf::WantToRead] {
            let before = chrono::Utc::now() - chrono::Duration::hours(1);
            let edit = UserStateEdit {
                reading_status: FieldEdit::Set(shelf),
                ..UserStateEdit::default()
            };
            store
                .edit_user_title_state(user, &work, &edit)
                .await
                .unwrap();
            store
                .record_offline_listening(user, &work, heard(ms(90_000), before))
                .await
                .unwrap();
            let state = store.user_title_state(user, &work).await.unwrap().unwrap();
            assert_eq!(state.reading_status, Some(shelf), "{name}");
            assert_eq!(state.started_on, None, "{name}");
        }
        store
            .record_offline_listening(user, &work, heard(ms(90_000), chrono::Utc::now()))
            .await
            .unwrap();
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert_eq!(state.reading_status, Some(ReadingShelf::Reading), "{name}");
    }
}

/// `listened` heard in a session that ended `at`, which the library did not
/// see.
fn heard(listened: PlaybackMs, at: chrono::DateTime<chrono::Utc>) -> crate::OfflineListening {
    crate::OfflineListening {
        at,
        listened,
        origin: crate::ChangeOrigin::Patron,
    }
}

/// A place an app reports afterwards moves the shelf in the same write, on
/// the day it was played.
#[tokio::test]
async fn an_offline_place_moves_the_shelf_with_it_under_every_profile() {
    use crate::models::ReadingShelf;
    let part_way = EditionProgressEdit {
        position: Some(ms(600_000)),
        duration: Some(ms(3_600_000)),
        finished: None,
    };
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0331").await;
        let played = chrono::Utc::now() - chrono::Duration::days(3);
        for (listened, shelf) in [(59_999, None), (60_000, Some(ReadingShelf::Reading))] {
            let change = store
                .store_edition_progress(
                    user,
                    &edition,
                    Some(&work),
                    &part_way,
                    crate::PositionCopy::AsStored,
                    Some(heard(ms(listened), played)),
                )
                .await
                .unwrap();
            assert!(!change.became_finished, "{name}");
            assert_eq!(change.progress.position, ms(600_000), "{name}");
            let state = store.user_title_state(user, &work).await.unwrap();
            assert_eq!(state.and_then(|s| s.reading_status), shelf, "{name}");
        }
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        let day = played.with_timezone(&chrono::Local).format("%Y-%m-%d");
        assert_eq!(state.started_on, Some(day.to_string()), "{name}");
    }
}

/// Listening an app reports afterwards that reached the end dates the
/// finish by when it was played, whether or not the work had a shelf; a
/// time ahead of the clock counts as now.
#[tokio::test]
async fn an_offline_finish_keeps_its_day_under_every_profile() {
    use crate::models::ReadingShelf;
    let day = |at: chrono::DateTime<chrono::Utc>| {
        at.with_timezone(&chrono::Local)
            .format("%Y-%m-%d")
            .to_string()
    };
    let end = EditionProgressEdit {
        position: Some(ms(3_600_000)),
        duration: Some(ms(3_600_000)),
        finished: None,
    };
    for profile in Profile::ALL {
        let name = profile.name();
        let played = chrono::Utc::now() - chrono::Duration::days(3);
        let ahead = chrono::Utc::now() + chrono::Duration::days(3);
        for (asin, at, listened, expected) in [
            ("B0PLAY0311", played, ms(90_000), day(played)),
            ("B0PLAY0312", played, ms(5_000), day(played)),
            ("B0PLAY0313", ahead, ms(90_000), today()),
        ] {
            let store = memory(profile).await.into_store();
            let (user, edition, work) = listener(&store, asin).await;
            let change = store
                .store_edition_progress(
                    user,
                    &edition,
                    Some(&work),
                    &end,
                    crate::PositionCopy::AsStored,
                    Some(heard(listened, at)),
                )
                .await
                .unwrap();
            assert!(change.became_finished, "{name} {asin}");
            let state = store.user_title_state(user, &work).await.unwrap().unwrap();
            assert_eq!(
                state.reading_status,
                Some(ReadingShelf::Read),
                "{name} {asin}"
            );
            assert_eq!(state.finished_on, Some(expected), "{name} {asin}");
        }
    }
}

/// Listening an app reports afterwards moves the shelf as a session does,
/// on the day it was played; marking a book finished outright gives it a
/// finish day only when it was being read.
#[tokio::test]
async fn offline_listening_and_mark_finished_move_the_shelf_under_every_profile() {
    use crate::models::ReadingShelf;
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let done = EditionProgressEdit {
            position: None,
            duration: None,
            finished: Some(true),
        };
        let (user, edition, work) = listener(&store, "B0PLAY0301").await;
        let played = chrono::Utc::now() - chrono::Duration::days(3);
        store
            .record_offline_listening(user, &work, heard(ms(59_999), played))
            .await
            .unwrap();
        assert!(
            store.user_title_state(user, &work).await.unwrap().is_none(),
            "{name}"
        );
        store
            .record_offline_listening(user, &work, heard(ms(60_000), played))
            .await
            .unwrap();
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert_eq!(state.reading_status, Some(ReadingShelf::Reading), "{name}");
        assert_eq!(
            state.started_on,
            Some(
                played
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d")
                    .to_string()
            ),
            "{name}"
        );
        store
            .set_edition_progress(user, &edition, Some(&work), &done)
            .await
            .unwrap();
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert_eq!(state.reading_status, Some(ReadingShelf::Read), "{name}");
        assert_eq!(state.finished_on, Some(today()), "{name}");

        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAY0302").await;
        store
            .set_edition_progress(user, &edition, Some(&work), &done)
            .await
            .unwrap();
        let state = store.user_title_state(user, &work).await.unwrap().unwrap();
        assert_eq!(state.reading_status, Some(ReadingShelf::Read), "{name}");
        assert_eq!(
            (state.started_on, state.finished_on),
            (None, None),
            "{name}"
        );
    }
}

/// A session of `user` on `edition` in `language`, starting at `start`
/// instead of the stored position when given.
async fn open_in(
    store: &LibraryStore,
    user: i64,
    edition: &str,
    language: &str,
    start: Option<PlaybackMs>,
) -> PlaybackSession {
    store
        .open_playback_session(NewPlaybackSession {
            user_id: user,
            edition_id: edition,
            serving_node_id: "node-1",
            played: crate::PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: PlayerKind::Web,
            client_name: "Firefox",
            language: Some(language),
            default_language: None,
            start,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_position_keeps_the_language_it_was_measured_in_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAYLANG").await;
        let english = open_in(&store, user, &edition, "en", None).await;
        assert_eq!(english.language.as_deref(), Some("en"), "{name}");
        let report = |position| PlaybackSync {
            position: ms(position),
            listened: ms(1_000),
            duration: None,
            close: true,
        };
        let change = store
            .sync_playback_session(
                &english,
                Some(&work),
                &PlaybackSync {
                    duration: Some(ms(3_600_000)),
                    ..report(600_000)
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.language.as_deref(), Some("en"), "{name}");
        assert_eq!(change.progress.duration, Some(ms(3_600_000)), "{name}");

        // The newest open session on a kind of player names its language.
        assert_eq!(
            store
                .open_session_language(user, &edition, PlayerKind::Web)
                .await
                .unwrap(),
            None,
            "{name}: the English session closed"
        );

        // Opened in Spanish as if the position were Spanish (a report
        // landed after the caller read it): an English place is not a
        // Spanish one, so it starts at the beginning.
        let raced = open_in(&store, user, &edition, "es", None).await;
        assert_eq!(raced.start_position, ms(0), "{name}");
        assert_eq!(
            store
                .open_session_language(user, &edition, PlayerKind::Web)
                .await
                .unwrap(),
            Some(Some("es".to_string())),
            "{name}"
        );
        assert_eq!(
            store
                .open_session_language(user, &edition, PlayerKind::App)
                .await
                .unwrap(),
            None,
            "{name}"
        );

        // Spanish only looked at (opened paused, closed without listening)
        // does not take the English place over, even if it was moved.
        let peek = open_in(&store, user, &edition, "es", Some(ms(0))).await;
        store
            .sync_playback_session(
                &peek,
                Some(&work),
                &PlaybackSync {
                    listened: ms(0),
                    ..report(30_000)
                },
            )
            .await
            .unwrap()
            .unwrap();
        let kept = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.position, ms(600_000), "{name}");
        assert_eq!(kept.language.as_deref(), Some("en"), "{name}");

        // Spanish starts where the English place maps to; the stored
        // position stays English until Spanish reports.
        let spanish = open_in(&store, user, &edition, "es", Some(ms(540_000))).await;
        assert_eq!(spanish.start_position, ms(540_000), "{name}");
        assert_eq!(spanish.position, ms(540_000), "{name}");
        let stored = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.position, ms(600_000), "{name}");
        assert_eq!(stored.language.as_deref(), Some("en"), "{name}");
        let change = store
            .sync_playback_session(&spanish, Some(&work), &report(545_000))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.position, ms(545_000), "{name}");
        assert_eq!(change.progress.language.as_deref(), Some("es"), "{name}");
        // English's length is not Spanish's: a Spanish report near where
        // English ends, stating no length, finishes nothing.
        assert_eq!(change.progress.duration, None, "{name}");
        let spanish = open_in(&store, user, &edition, "es", None).await;
        let change = store
            .sync_playback_session(&spanish, Some(&work), &report(3_590_000))
            .await
            .unwrap()
            .unwrap();
        assert!(!change.progress.is_finished, "{name}");
        assert_eq!(change.progress.duration, None, "{name}");

        // A file with one stream plays no language and records none.
        let plain = open(&store, user, &edition).await;
        assert_eq!(plain.language, None, "{name}");
        assert_eq!(plain.start_position, ms(3_590_000), "{name}");
        let change = store
            .sync_playback_session(&plain, Some(&work), &report(3_591_000))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.language, None, "{name}");
    }
}

#[tokio::test]
async fn an_unlabelled_place_is_kept_from_a_language_only_looked_at_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAYUNLABEL").await;
        let report = |position, listened| PlaybackSync {
            position: ms(position),
            listened: ms(listened),
            duration: None,
            close: true,
        };
        // A place stored with no language, as before positions named one.
        let plain = open(&store, user, &edition).await;
        store
            .sync_playback_session(&plain, Some(&work), &report(600_000, 1_000))
            .await
            .unwrap()
            .unwrap();
        let open_over = |language, default_language, start| {
            store.open_playback_session(NewPlaybackSession {
                user_id: user,
                edition_id: &edition,
                serving_node_id: "node-1",
                played: crate::PlayedCopy {
                    destination: "local",
                    key: None,
                },
                files_digest: "digest",
                client_kind: PlayerKind::Web,
                client_name: "Firefox",
                language: Some(language),
                default_language,
                start,
            })
        };

        // The default stream names no language: Spanish only looked at
        // leaves the place as it was.
        let peek = open_over("es", None, Some(ms(0))).await.unwrap();
        store
            .sync_playback_session(&peek, Some(&work), &report(30_000, 0))
            .await
            .unwrap()
            .unwrap();
        let kept = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.position, ms(600_000), "{name}");
        assert_eq!(kept.language, None, "{name}");

        // The default stream is English: the open says the place is
        // English, and Spanish only looked at leaves it.
        let peek = open_over("es", Some("en"), Some(ms(540_000)))
            .await
            .unwrap();
        let labelled = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(labelled.position, ms(600_000), "{name}");
        assert_eq!(labelled.language.as_deref(), Some("en"), "{name}");
        store
            .sync_playback_session(&peek, Some(&work), &report(545_000, 0))
            .await
            .unwrap()
            .unwrap();
        let kept = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.position, ms(600_000), "{name}");
        assert_eq!(kept.language.as_deref(), Some("en"), "{name}");

        // English paused and moved without listening is still English.
        let english = open_over("en", Some("en"), None).await.unwrap();
        assert_eq!(english.start_position, ms(600_000), "{name}");
        let change = store
            .sync_playback_session(&english, Some(&work), &report(620_000, 0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.position, ms(620_000), "{name}");

        // Spanish heard takes it over.
        let spanish = open_over("es", Some("en"), Some(ms(560_000)))
            .await
            .unwrap();
        let change = store
            .sync_playback_session(&spanish, Some(&work), &report(565_000, 5_000))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.position, ms(565_000), "{name}");
        assert_eq!(change.progress.language.as_deref(), Some("es"), "{name}");
    }
}

#[tokio::test]
async fn a_place_at_the_start_goes_to_any_language_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (user, edition, work) = listener(&store, "B0PLAYZERO").await;
        let peek = open_in(&store, user, &edition, "es", None).await;
        let change = store
            .sync_playback_session(
                &peek,
                Some(&work),
                &PlaybackSync {
                    position: ms(30_000),
                    listened: ms(0),
                    duration: None,
                    close: true,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(change.progress.position, ms(30_000), "{name}");
        assert_eq!(change.progress.language.as_deref(), Some("es"), "{name}");
    }
}
