//! The furthest place heard, and who may see whose, under every database
//! profile.

use crate::models::{UserRole, UserStatus};
use crate::store::LibraryStore;
use crate::store_support::{changed_topics, live_revisions, LiveTopic};
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    CopyTimelineCut, EditionProgressEdit, FurthestHeard, NewBook, NewPlaybackSession,
    OfflineListening, PatronShare, PlaybackMs, PlaybackSession, PlaybackSync, PlayedCopy,
    PlayerKind, PositionCopy, Telling, UserBookFields,
};

/// `ms` milliseconds on a timeline.
fn ms(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// Saves a title sold as `asin` and answers its edition and work.
async fn title(store: &LibraryStore, asin: &str) -> (String, String) {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let record = store
        .upsert_book(&NewBook::minimal(asin, "acct", "us", "A Title"))
        .await
        .unwrap();
    let edition = store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let work = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    (edition, work)
}

/// A new member called `name`.
async fn member(store: &LibraryStore, name: &str) -> i64 {
    store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id
}

/// Opens a session of `user` on `edition`, in `language` when given.
async fn open(
    store: &LibraryStore,
    user: i64,
    edition: &str,
    language: Option<&str>,
    start: Option<u64>,
) -> PlaybackSession {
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
            client_name: "Firefox",
            language,
            default_language: None,
            start: start.map(ms),
        })
        .await
        .unwrap()
}

/// The furthest place `user` has heard in `language` of the edition, zero
/// when none.
async fn furthest(store: &LibraryStore, user: i64, edition: &str, language: Option<&str>) -> u64 {
    store
        .furthest_heard(user, edition)
        .await
        .unwrap()
        .into_iter()
        .find(|heard| heard.language.as_deref() == language)
        .map_or(0, |heard| heard.position.get())
}

/// Reports `position` with `listened` new milliseconds and answers the
/// furthest place heard in the session's language after it.
async fn report(
    store: &LibraryStore,
    session: &PlaybackSession,
    position: u64,
    listened: u64,
) -> u64 {
    let now = store.playback_session(&session.id).await.unwrap().unwrap();
    store
        .sync_playback_session(
            &now,
            None,
            &PlaybackSync {
                position: ms(position),
                listened: ms(listened),
                duration: Some(ms(36_000_000)),
                close: false,
            },
        )
        .await
        .unwrap()
        .unwrap();
    furthest(
        store,
        session.user_id,
        &session.edition_id,
        session.language.as_deref(),
    )
    .await
}

#[tokio::test]
async fn the_furthest_place_rises_with_listening_and_never_falls_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = member(&store, "Riley").await;
        let (edition, _) = title(&store, "B0FURTHER1").await;
        let session = open(&store, user, &edition, None, None).await;
        assert_eq!(report(&store, &session, 15_000, 15_000).await, 15_000);
        assert_eq!(report(&store, &session, 30_000, 15_000).await, 30_000);
        // At three times the speed.
        assert_eq!(report(&store, &session, 75_000, 15_000).await, 75_000);
        // Back again: it stays, and what is heard anew adds nothing.
        assert_eq!(report(&store, &session, 10_000, 1_000).await, 75_000);
        assert_eq!(report(&store, &session, 40_000, 15_000).await, 75_000);
        assert_eq!(report(&store, &session, 80_000, 15_000).await, 80_000);
        // A jump ahead counts once a minute has been heard from there.
        assert_eq!(
            report(&store, &session, 5_000_000, 1_000).await,
            80_000,
            "{name}"
        );
        assert_eq!(report(&store, &session, 5_030_000, 30_000).await, 80_000);
        assert_eq!(
            report(&store, &session, 5_060_000, 30_000).await,
            5_060_000,
            "{name}"
        );
        // A look at the end without listening is not hearing the book.
        assert_eq!(
            report(&store, &session, 20_000_000, 0).await,
            5_060_000,
            "{name}"
        );
        let stored = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.position, ms(20_000_000), "{name}");
        assert_eq!(
            furthest(&store, user, &edition, None).await,
            5_060_000,
            "{name}"
        );
        // Forgetting the place forgets how far they were.
        store.delete_edition_progress(user, &edition).await.unwrap();
        assert_eq!(furthest(&store, user, &edition, None).await, 0, "{name}");
    }
}

#[tokio::test]
async fn skipping_on_bit_by_bit_is_not_hearing_the_book_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = member(&store, "Riley").await;
        let (edition, _) = title(&store, "B0FURTHER4").await;
        let session = open(&store, user, &edition, None, None).await;
        // Each report hears a second and skips fifty: the first goes on,
        // the second is one skip too many.
        assert_eq!(report(&store, &session, 50_000, 1_000).await, 50_000);
        for position in [100_000, 150_000, 200_000, 250_000, 300_000] {
            assert_eq!(
                report(&store, &session, position, 1_000).await,
                50_000,
                "{name} {position}"
            );
        }
    }
}

#[tokio::test]
async fn only_listening_that_could_lead_there_moves_the_furthest_place_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = member(&store, "Riley").await;
        let (edition, work) = title(&store, "B0FURTHER2").await;
        // Set by hand, then heard without a connection: for 59 seconds,
        // for a minute that cannot have led so far, and for one that can.
        for (position, listened, expected) in [
            (200_000, None, 0),
            (200_000, Some(59_999), 0),
            (30_000_000, Some(60_000), 0),
            (200_000, Some(60_000), 200_000),
            (30_000_000, Some(60_000), 200_000),
            (500_000, Some(60_000), 500_000),
            (100_000, Some(60_000), 500_000),
        ] {
            store
                .store_edition_progress(
                    user,
                    &edition,
                    Some(&work),
                    &EditionProgressEdit {
                        position: Some(ms(position)),
                        duration: Some(ms(36_000_000)),
                        finished: None,
                    },
                    PositionCopy::AsStored,
                    listened.map(|listened| OfflineListening {
                        at: chrono::Utc::now(),
                        listened: ms(listened),
                        origin: crate::ChangeOrigin::Patron,
                    }),
                )
                .await
                .unwrap();
            assert_eq!(
                furthest(&store, user, &edition, None).await,
                expected,
                "{name} {position} {listened:?}"
            );
        }
    }
}

/// A place heard without a connection is on the copy the position before it
/// was measured on, or on the stored copy when there was none, so it is the
/// same place on a copy trimmed differently.
#[tokio::test]
async fn a_place_heard_offline_keeps_its_copys_cut_under_every_profile() {
    let trimmed = CopyTimelineCut {
        lead_in_ms: 10_000,
        tail_ms: 5_000,
    };
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = memory(profile).await;
        let store = kit.store();
        let (edition, work) = title(store, "B0FURTHER5").await;
        super::super::store_personal::tests::store_copy(
            store,
            &edition,
            "d",
            "A/a.m4b",
            Some(trimmed),
        )
        .await;
        let on = PlayedCopy {
            destination: "d",
            key: None,
        };
        let edit = |position| EditionProgressEdit {
            position: Some(ms(position)),
            duration: None,
            finished: None,
        };
        // With no position yet, with one on the trimmed copy, with one on a
        // copy nobody can name, and heard on a copy nobody can name.
        for (before, copy, expected) in [
            (None, PositionCopy::AsStored, Some(trimmed)),
            (
                Some(PositionCopy::On(on)),
                PositionCopy::AsStored,
                Some(trimmed),
            ),
            (Some(PositionCopy::Unknown), PositionCopy::AsStored, None),
            (Some(PositionCopy::On(on)), PositionCopy::Unknown, None),
        ] {
            let user = member(store, "Riley").await;
            if let Some(before) = before {
                store
                    .store_edition_progress(user, &edition, None, &edit(90_000), before, None)
                    .await
                    .unwrap();
            }
            let heard = OfflineListening {
                at: chrono::Utc::now(),
                listened: ms(200_000),
                origin: crate::ChangeOrigin::Patron,
            };
            store
                .store_edition_progress(
                    user,
                    &edition,
                    Some(&work),
                    &edit(200_000),
                    copy,
                    Some(heard),
                )
                .await
                .unwrap();
            let places = store.furthest_heard(user, &edition).await.unwrap();
            assert_eq!(places.len(), 1, "{name}");
            assert_eq!(places[0].cut, expected, "{name} {before:?} {copy:?}");
            let whole = places[0].on_copy(Some(CopyTimelineCut::default()));
            let lead_in = expected.map_or(0, |cut| cut.lead_in_ms);
            assert_eq!(whole, ms(200_000 + lead_in), "{name} {before:?}");
        }
        // The row's own position given again keeps the row's cut.
        let user = member(store, "Quinn").await;
        let heard = OfflineListening {
            at: chrono::Utc::now(),
            listened: ms(200_000),
            origin: crate::ChangeOrigin::Patron,
        };
        for (copy, heard) in [
            (PositionCopy::On(on), None),
            (PositionCopy::Unknown, Some(heard)),
        ] {
            store
                .store_edition_progress(user, &edition, None, &edit(200_000), copy, heard)
                .await
                .unwrap();
        }
        let places = store.furthest_heard(user, &edition).await.unwrap();
        assert_eq!(places[0].cut, Some(trimmed), "{name}");
    }
}

#[tokio::test]
async fn each_language_keeps_its_own_furthest_place_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = member(&store, "Riley").await;
        let (edition, work) = title(&store, "B0FURTHER3").await;
        let english = open(&store, user, &edition, Some("en"), None).await;
        report(&store, &english, 50_000, 50_000).await;
        assert_eq!(report(&store, &english, 100_000, 50_000).await, 100_000);
        let spanish = open(&store, user, &edition, Some("es"), Some(20_000)).await;
        assert_eq!(report(&store, &spanish, 50_000, 30_000).await, 0, "{name}");
        assert_eq!(
            report(&store, &spanish, 80_000, 30_000).await,
            80_000,
            "{name}"
        );
        assert_eq!(
            furthest(&store, user, &edition, Some("en")).await,
            100_000,
            "{name}"
        );
        assert_eq!(
            shown(&store, user, &work).await,
            vec![("Riley".to_string(), false, vec![100_000, 80_000])],
            "{name}"
        );
    }
}

#[test]
fn a_furthest_place_moves_to_a_copy_cut_differently() {
    let cut = |lead_in_ms| CopyTimelineCut {
        lead_in_ms,
        tail_ms: 0,
    };
    let heard = FurthestHeard {
        position: ms(100_000),
        language: None,
        cut: Some(cut(4_000)),
    };
    assert_eq!(heard.on_copy(Some(cut(0))), ms(104_000));
    assert_eq!(heard.on_copy(Some(cut(9_000))), ms(95_000));
    assert_eq!(heard.on_copy(None), ms(100_000));
}

/// The patrons in a work's answer to `reader`: name, finished, and the
/// furthest place in each edition.
async fn shown(store: &LibraryStore, reader: i64, work: &str) -> Vec<(String, bool, Vec<u64>)> {
    store
        .patron_places(reader, work)
        .await
        .unwrap()
        .patrons
        .into_iter()
        .map(|patron| {
            (
                patron.face.name.unwrap_or_default(),
                patron.finished,
                patron
                    .places
                    .iter()
                    .map(|place| place.furthest.position.get())
                    .collect(),
            )
        })
        .collect()
}

#[tokio::test]
async fn only_active_patrons_who_started_and_show_their_place_are_seen_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (edition, work) = title(&store, "B0PLACES01").await;
        let (riley, sam, kim) = (
            member(&store, "Riley").await,
            member(&store, "Sam").await,
            member(&store, "Kim").await,
        );
        for (user, position) in [(riley, 90_000), (sam, 120_000), (kim, 59_000)] {
            let session = open(&store, user, &edition, None, None).await;
            report(&store, &session, position / 2, position / 2).await;
            report(&store, &session, position, position / 2).await;
        }
        let at = |name: &str, place: u64| (name.to_string(), false, vec![place]);
        // Kim has only looked in.
        assert_eq!(
            shown(&store, riley, &work).await,
            vec![at("Riley", 90_000), at("Sam", 120_000)],
            "{name}"
        );
        // Finished elsewhere: Kim is at the end.
        store
            .set_user_title_state(
                kim,
                &work,
                &UserBookFields {
                    is_finished: Some(true),
                    ..UserBookFields::default()
                },
            )
            .await
            .unwrap();
        let seen = shown(&store, riley, &work).await;
        assert_eq!(seen[2], ("Kim".to_string(), true, Vec::new()), "{name}");

        // Sam hides: nobody sees them, and they see nobody.
        let before = live_revisions(&store).await.unwrap();
        assert!(
            store.shares(sam, PatronShare::Places).await.unwrap(),
            "{name}: the start"
        );
        store
            .set_shares(sam, &[(PatronShare::Places, false)])
            .await
            .unwrap();
        assert_eq!(
            changed_topics(&before, &live_revisions(&store).await.unwrap()),
            vec![LiveTopic::Playback],
            "{name}"
        );
        assert!(
            !store.shares(sam, PatronShare::Places).await.unwrap(),
            "{name}"
        );
        let names = |seen: Vec<(String, bool, Vec<u64>)>| {
            seen.into_iter()
                .map(|(name, _, _)| name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(shown(&store, riley, &work).await),
            ["Riley", "Kim"],
            "{name}"
        );
        assert_eq!(shown(&store, sam, &work).await, vec![], "{name}");
        // Hiding their place leaves their listening shown.
        assert!(
            store.shares(sam, PatronShare::Stats).await.unwrap(),
            "{name}"
        );
        let heard = store
            .patrons_shown_to(sam, PatronShare::Stats, &[riley, sam])
            .await
            .unwrap();
        assert_eq!(heard.len(), 2, "{name}");
        // Asked for directly, too.
        let direct = store
            .patrons_shown_to(riley, PatronShare::Places, &[sam, kim, kim])
            .await
            .unwrap();
        assert_eq!(direct.len(), 1, "{name}");
        assert_eq!(direct[0].user_id, kim, "{name}");

        store
            .set_shares(sam, &[(PatronShare::Places, true)])
            .await
            .unwrap();
        store
            .set_user_status(kim, UserStatus::Disabled)
            .await
            .unwrap();
        assert_eq!(
            names(shown(&store, riley, &work).await),
            ["Riley", "Sam"],
            "{name}"
        );

        // A deleted patron leaves no choice behind.
        store
            .set_shares(sam, &[(PatronShare::Places, false)])
            .await
            .unwrap();
        store.delete_user(sam).await.unwrap();
        assert_eq!(names(shown(&store, riley, &work).await), ["Riley"]);
        // Nobody is stored for a user who does not exist.
        store
            .set_shares(sam, &[(PatronShare::Places, false)])
            .await
            .unwrap();
        assert!(
            store.shares(sam, PatronShare::Places).await.unwrap(),
            "{name}"
        );
    }
}

#[test]
fn chapters_line_up_only_between_whole_readings() {
    let telling = |expression: &str, kind: &str, abridgement: &str| Telling {
        expression_id: expression.into(),
        kind: kind.into(),
        abridgement: abridgement.into(),
    };
    let whole = telling("a", "narration", "unabridged");
    assert!(whole.tells_the_same_chapters(&telling("b", "narration", "unknown")));
    assert!(!whole.tells_the_same_chapters(&telling("b", "narration", "abridged")));
    assert!(!whole.tells_the_same_chapters(&telling("b", "dramatisation", "unabridged")));
    let cut = telling("c", "narration", "abridged");
    assert!(cut.tells_the_same_chapters(&cut));
    assert!(!cut.tells_the_same_chapters(&telling("d", "narration", "abridged")));
}
