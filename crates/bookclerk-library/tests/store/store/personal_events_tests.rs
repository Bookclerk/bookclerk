//! The events each writer of a patron's reading publishes, under every
//! database profile.

use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _, QueryOrder as _};

use super::personal_merge::PersonalPull;
use super::store_personal::PulledFields;
use crate::entities::domain_events;
use crate::models::{ReadingShelf, UserRole};
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    ChangeOrigin, EditionProgressEdit, FieldEdit, LibraryStore, NewPlaybackSession, PlaybackMs,
    PlaybackSync, PlayerKind, ProgressEvent, Review, UserStateEdit,
};

/// Every event about a patron's reading that an outright write publishes.
const READING_EVENTS: [&str; 8] = [
    crate::PROGRESS_STARTED,
    crate::PROGRESS_UPDATED,
    crate::PROGRESS_FINISHED,
    crate::READING_STATUS_CHANGED,
    crate::RATING_SAVED,
    crate::RATING_REMOVED,
    crate::REVIEW_SAVED,
    crate::REVIEW_REMOVED,
];

/// A library with one book and the patron who reads it.
struct Reader {
    /// The library.
    store: LibraryStore,
    /// The patron.
    user: i64,
    /// The book's edition.
    edition: String,
    /// The book's work.
    work: String,
    /// The events already read by [`Self::events`].
    seen: std::collections::HashSet<String>,
}

impl Reader {
    /// A library where Riley's linked Audible account holds `asin`.
    async fn new(profile: Profile, asin: &str) -> Self {
        let store = memory(profile).await.into_store();
        let user = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        store
            .upsert_account("audible", "riley-acct", "us", None, true, "audible")
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user, Some("Riley"))
            .await
            .unwrap()
            .id;
        store
            .link_account(identity, "audible", "riley-acct", "audible")
            .await
            .unwrap();
        let mut book = crate::NewBook::minimal(asin, "riley-acct", "us", format!("Title {asin}"));
        book.length_minutes = Some(600);
        let record = store.upsert_book(&book).await.unwrap();
        let work = store
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        let edition = store
            .edition_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        Self {
            store,
            user,
            edition,
            work,
            seen: std::collections::HashSet::new(),
        }
    }

    /// Checks that `reading_status_changed` was published since the last
    /// call, for a move to *reading* the patron made, exactly when `moved`.
    async fn expect_shelf_move(&mut self, moved: bool, name: &str) {
        let shelves: Vec<_> = self
            .events()
            .await
            .into_iter()
            .filter(|(event_type, _)| event_type == crate::READING_STATUS_CHANGED)
            .map(|(_, payload)| (payload["status"].clone(), payload["origin"].clone()))
            .collect();
        let expected = moved.then(|| ("reading".into(), "patron".into()));
        assert_eq!(shelves, Vec::from_iter(expected), "{name}");
    }

    /// The reading events published since the last call, sorted by type:
    /// each one's type and payload.
    async fn events(&mut self) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<_> = domain_events::Entity::find()
            .filter(domain_events::Column::EventType.is_in(READING_EVENTS))
            .order_by_asc(domain_events::Column::OccurredAt)
            .all(self.store.db())
            .await
            .unwrap()
            .into_iter()
            .filter(|event| self.seen.insert(event.id.clone()))
            .map(|event| {
                let payload: serde_json::Value = serde_json::from_str(&event.payload).unwrap();
                assert_eq!(event.schema_version, 1);
                assert_eq!(
                    event.ordering_key,
                    format!("{}:{}", self.user, self.work),
                    "one patron's changes to one work stay in order"
                );
                assert_eq!(payload["userId"], self.user);
                assert_eq!(payload["workId"], self.work.as_str());
                (event.event_type, payload)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The types of [`Self::events`], each checked to say `origin` made
    /// the change.
    async fn types_from(&mut self, origin: ChangeOrigin<'_>) -> Vec<String> {
        let plugin = match origin {
            ChangeOrigin::Store(key) | ChangeOrigin::Plugin(key) => serde_json::json!(key),
            ChangeOrigin::Patron
            | ChangeOrigin::Library
            | ChangeOrigin::Import
            | ChangeOrigin::Host => serde_json::Value::Null,
        };
        self.events()
            .await
            .into_iter()
            .map(|(event_type, payload)| {
                assert_eq!(payload["origin"], origin.as_str(), "{event_type}");
                assert_eq!(payload["originPlugin"], plugin, "{event_type}");
                event_type
            })
            .collect()
    }
}

/// A place on the timeline.
fn ms(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// The review the tests write; no event may carry its words.
fn review() -> Review {
    Review {
        title: Some("Secret headline".into()),
        text: "Secret words.".into(),
    }
}

/// Each thing a patron changes is its own event, and saving the same thing
/// again is none.
#[tokio::test]
async fn a_patrons_edits_publish_what_changed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let mut reader = Reader::new(profile, "B0EVENT001").await;
        let (store, user, work) = (reader.store.clone(), reader.user, reader.work.clone());
        let edit = |edit: UserStateEdit| {
            let (store, work) = (store.clone(), work.clone());
            async move {
                store
                    .edit_user_title_state(user, &work, &edit)
                    .await
                    .unwrap();
            }
        };
        let rate = UserStateEdit {
            rating_overall: FieldEdit::Set(4.5),
            ..UserStateEdit::default()
        };
        edit(rate.clone()).await;
        let events = reader.events().await;
        let [(event_type, payload)] = events.as_slice() else {
            panic!("{name}: one event, got {events:?}");
        };
        assert_eq!(event_type, crate::RATING_SAVED, "{name}");
        assert_eq!(payload["overall"], 4.5, "{name}");
        assert_eq!(payload["origin"], "patron", "{name}");
        edit(rate).await;
        assert!(reader.events().await.is_empty(), "{name}: nothing changed");

        edit(UserStateEdit {
            rating_overall: FieldEdit::Clear,
            ..UserStateEdit::default()
        })
        .await;
        assert_eq!(
            reader.types_from(ChangeOrigin::Patron).await,
            [crate::RATING_REMOVED],
            "{name}"
        );

        store
            .write_user_review(user, &work, Some(&review()), Some(false))
            .await
            .unwrap();
        let events = reader.events().await;
        assert_eq!(events.len(), 1, "{name}: {events:?}");
        assert_eq!(events[0].0, crate::REVIEW_SAVED, "{name}");
        assert!(
            !events[0].1.to_string().contains("Secret"),
            "{name}: a review's words stay out of its event"
        );
        store
            .write_user_review(user, &work, None, None)
            .await
            .unwrap();
        assert_eq!(
            reader.types_from(ChangeOrigin::Patron).await,
            [crate::REVIEW_REMOVED],
            "{name}"
        );
        assert_eq!(
            store
                .edit_title_state_and_review(
                    user,
                    &work,
                    &UserStateEdit {
                        rating_story: FieldEdit::Set(3.0),
                        ..UserStateEdit::default()
                    },
                    Some((Some(&review()), None)),
                )
                .await
                .unwrap()
                .and_then(|state| state.rating_story),
            Some(3.0),
            "{name}"
        );
        assert_eq!(
            reader.types_from(ChangeOrigin::Patron).await,
            [crate::RATING_SAVED, crate::REVIEW_SAVED],
            "{name}: one save, two facts"
        );
    }
}

/// A sync that reads a store's side says which store the change came from,
/// so a consumer that writes to that store can leave it alone.
#[tokio::test]
async fn what_a_store_sync_reads_names_the_store_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let mut reader = Reader::new(profile, "B0EVENT002").await;
        let titles = reader
            .store
            .personal_sync_titles("audible", "riley-acct", reader.user, None)
            .await
            .unwrap();
        let written = reader
            .store
            .apply_personal_pull(
                reader.user,
                ChangeOrigin::Store("audible"),
                &titles[0],
                &PersonalPull {
                    review: Some(Some(review())),
                    status: Some(Some(ReadingShelf::Reading)),
                    ..PersonalPull::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            written,
            PulledFields {
                review: true,
                status: true,
                ..PulledFields::default()
            },
            "{name}"
        );
        assert_eq!(
            reader.types_from(ChangeOrigin::Store("audible")).await,
            [crate::READING_STATUS_CHANGED, crate::REVIEW_SAVED],
            "{name}"
        );
    }
}

/// A listening session publishes when it starts, when it ends and when it
/// reaches the end, and nothing for the position reports in between.
#[tokio::test]
async fn a_session_reports_its_start_its_end_and_the_finish_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let mut reader = Reader::new(profile, "B0EVENT003").await;
        let (store, user, work) = (reader.store.clone(), reader.user, reader.work.clone());
        let hour = ms(3_600_000);
        let open = || {
            store.open_playback_session(NewPlaybackSession {
                user_id: user,
                edition_id: &reader.edition,
                serving_node_id: "node-1",
                played: crate::PlayedCopy {
                    destination: "local",
                    key: None,
                },
                files_digest: "digest",
                client_kind: PlayerKind::Web,
                client_name: "Firefox",
                language: None,
                default_language: None,
                start: None,
            })
        };
        let report = |position: u64, close: bool| PlaybackSync {
            position: ms(position),
            listened: ms(1_000),
            duration: Some(hour),
            close,
        };
        let first = open().await.unwrap();
        let second = open().await.unwrap();

        let change = store
            .sync_playback_session(&first, Some(&work), &report(60_000, false))
            .await
            .unwrap()
            .unwrap();
        store
            .publish_progress_event(
                ProgressEvent::Started,
                &change.progress,
                Some(&work),
                Some(&first.id),
                ChangeOrigin::Patron,
            )
            .await;
        let events = reader.events().await;
        assert_eq!(events.len(), 1, "{name}: {events:?}");
        assert_eq!(events[0].0, crate::PROGRESS_STARTED, "{name}");

        store
            .sync_playback_session(&first, Some(&work), &report(900_000, true))
            .await
            .unwrap()
            .unwrap();
        let events = reader.events().await;
        let [(event_type, payload)] = events.as_slice() else {
            panic!("{name}: one event, got {events:?}");
        };
        assert_eq!(event_type, crate::PROGRESS_UPDATED, "{name}");
        assert_eq!(payload["sessionId"], first.id.as_str(), "{name}");
        assert_eq!(payload["editionId"], reader.edition.as_str(), "{name}");
        assert_eq!(payload["mediaKind"], "audio", "{name}");
        assert_eq!(payload["positionMs"], 900_000, "{name}");
        assert_eq!(payload["durationMs"], 3_600_000, "{name}");
        assert_eq!(payload["fraction"], 0.25, "{name}");

        let change = store
            .sync_playback_session(&second, Some(&work), &report(3_599_000, false))
            .await
            .unwrap()
            .unwrap();
        assert!(change.became_finished, "{name}");
        let events = reader.events().await;
        let finished = events
            .iter()
            .find(|(event_type, _)| event_type == crate::PROGRESS_FINISHED)
            .unwrap_or_else(|| panic!("{name}: a finish, got {events:?}"));
        assert_eq!(finished.1["fraction"], 1.0, "{name}");
        let moved = events
            .iter()
            .find(|(event_type, _)| event_type == crate::READING_STATUS_CHANGED)
            .unwrap_or_else(|| panic!("{name}: a finished book is read, got {events:?}"));
        assert_eq!(moved.1["status"], "read", "{name}");
        assert_eq!(events.len(), 2, "{name}: {events:?}");

        // Set outright, back to the start.
        store
            .set_edition_progress(
                user,
                &reader.edition,
                Some(&work),
                &EditionProgressEdit {
                    position: Some(ms(0)),
                    duration: None,
                    finished: Some(false),
                },
            )
            .await
            .unwrap();
        let events = reader.events().await;
        let updated: Vec<_> = events
            .iter()
            .filter(|(event_type, _)| event_type == crate::PROGRESS_UPDATED)
            .collect();
        assert_eq!(updated.len(), 1, "{name}: {events:?}");
        assert_eq!(updated[0].1["sessionId"], serde_json::Value::Null, "{name}");
    }
}

/// Listening moves the shelf, and each move is published once: past a
/// minute of a session, and for listening reported after the fact.
#[tokio::test]
async fn listening_publishes_the_shelf_it_moves_to_under_every_profile() {
    for (profile, offline) in Profile::ALL
        .into_iter()
        .flat_map(|profile| [(profile, false), (profile, true)])
    {
        let name = format!("{} offline={offline}", profile.name());
        let mut reader = Reader::new(profile, "B0EVENT006").await;
        let (store, user, work) = (reader.store.clone(), reader.user, reader.work.clone());
        if offline {
            let heard = |listened| crate::OfflineListening {
                at: chrono::Utc::now(),
                listened: ms(listened),
                origin: crate::ChangeOrigin::Patron,
            };
            for (listened, moves) in [(1_000, false), (90_000, true), (90_000, false)] {
                store
                    .store_edition_progress(
                        user,
                        &reader.edition,
                        Some(&work),
                        &EditionProgressEdit {
                            position: Some(ms(120_000)),
                            duration: Some(ms(3_600_000)),
                            finished: None,
                        },
                        crate::PositionCopy::AsStored,
                        Some(heard(listened)),
                    )
                    .await
                    .unwrap();
                reader.expect_shelf_move(moves, &name).await;
            }
        } else {
            let session = store
                .open_playback_session(NewPlaybackSession {
                    user_id: user,
                    edition_id: &reader.edition,
                    serving_node_id: "node-1",
                    played: crate::PlayedCopy {
                        destination: "local",
                        key: None,
                    },
                    files_digest: "digest",
                    client_kind: PlayerKind::Web,
                    client_name: "Firefox",
                    language: None,
                    default_language: None,
                    start: None,
                })
                .await
                .unwrap();
            for (position, moves) in [(40_000, false), (80_000, true), (120_000, false)] {
                store
                    .sync_playback_session(
                        &session,
                        Some(&work),
                        &PlaybackSync {
                            position: ms(position),
                            listened: ms(40_000),
                            duration: Some(ms(3_600_000)),
                            close: false,
                        },
                    )
                    .await
                    .unwrap()
                    .unwrap();
                reader.expect_shelf_move(moves, &name).await;
            }
        }
    }
}

/// Listening whose place is not kept still publishes the shelf it moves to.
#[tokio::test]
async fn offline_listening_alone_publishes_the_shelf() {
    let mut reader = Reader::new(Profile::ALL[0], "B0EVENT007").await;
    let heard = crate::OfflineListening {
        at: chrono::Utc::now(),
        listened: ms(90_000),
        origin: crate::ChangeOrigin::Patron,
    };
    for moves in [true, false] {
        let moved = reader
            .store
            .record_offline_listening(reader.user, &reader.work, heard)
            .await
            .unwrap();
        assert_eq!(moved, moves);
        reader.expect_shelf_move(moves, "alone").await;
    }
}

/// What arrives from a linked library says so, and a record that arrives
/// twice is announced once.
#[tokio::test]
async fn a_linked_librarys_records_publish_what_they_changed() {
    let profile = Profile::FirstParty;
    let sender = Reader::new(profile, "B0EVENT004").await;
    let mut receiver = Reader::new(profile, "B0EVENT004").await;
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() + 1_000;
    sender
        .store
        .bind_person_link("library:lib-l", sender.user)
        .await
        .unwrap();
    receiver
        .store
        .bind_person_link("node:n1", receiver.user)
        .await
        .unwrap();
    sender
        .store
        .edit_user_title_state(
            sender.user,
            &sender.work,
            &UserStateEdit {
                rating_overall: FieldEdit::Set(4.0),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    sender
        .store
        .materialize_person_changes("lib-b", now)
        .await
        .unwrap();
    let records = sender
        .store
        .person_outbox_page("library:lib-l", 0)
        .await
        .unwrap()
        .records;
    assert!(!records.is_empty());
    for expected in [vec![crate::RATING_SAVED], vec![]] {
        receiver
            .store
            .receive_person_records("node:n1", receiver.user, &records)
            .await
            .unwrap();
        receiver
            .store
            .apply_pending_person_records(None)
            .await
            .unwrap();
        assert_eq!(receiver.types_from(ChangeOrigin::Library).await, expected);
    }
}
