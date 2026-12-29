//! Store personal-state sync storage under every database profile.

use super::super::personal_merge::ReadingDates;
use super::*;
use crate::models::{ReadingShelf, UserRole};
use crate::test_support::{sqlite, Profile, ProfileStore};

/// A library where Riley's identity is linked to the Audible account
/// `riley-acct`, which holds `asin` (ten hours long); answers the kit,
/// Riley's user id and the title's work.
async fn library(profile: Profile, asin: &str) -> (ProfileStore, i64, String) {
    let kit = sqlite::memory(profile).await;
    let store = kit.store();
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
    (kit, user, work)
}

/// The sync target follows the switch and the linked patron, under every database profile.
#[tokio::test]
async fn the_sync_target_follows_the_switch_and_the_linked_patron_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0SYNC0001").await;
        let store = kit.store();
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}")),
            PersonalSyncTarget::Ready {
                user_id: user,
                sync_token: None
            },
            "{name}"
        );
        store
            .finish_personal_sync(
                "audible",
                "riley-acct",
                &PersonalSyncRun {
                    sync_token: Some("tok-1".into()),
                    pulled: true,
                    pushed: false,
                    error: Some("é".repeat(600)),
                },
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let status = store
            .personal_sync_status("audible", "riley-acct")
            .await
            .unwrap();
        assert!(status.enabled && status.pulled_at.is_some(), "{name}");
        assert!(status.pushed_at.is_none(), "{name}");
        assert!(
            status
                .last_error
                .as_deref()
                .is_some_and(|e| e.len() <= 1024),
            "{name}: the error is cut on a character boundary"
        );
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap(),
            PersonalSyncTarget::Ready {
                user_id: user,
                sync_token: Some("tok-1".into())
            },
            "{name}"
        );
        assert!(store
            .set_personal_sync_enabled("audible", "riley-acct", false)
            .await
            .unwrap());
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap(),
            PersonalSyncTarget::Disabled,
            "{name}"
        );
        assert!(
            !store
                .set_personal_sync_enabled("audible", "nobody", true)
                .await
                .unwrap(),
            "{name}: an unknown account has no switch"
        );
        store
            .upsert_account("audible", "unlinked", "us", None, true, "audible")
            .await
            .unwrap();
        assert_eq!(
            store
                .personal_sync_target("audible", "unlinked")
                .await
                .unwrap(),
            PersonalSyncTarget::NoPatron,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// Pulls land in the patrons state and baselines read back, under every database profile.
#[tokio::test]
async fn pulls_land_in_the_patrons_state_and_baselines_read_back_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0002").await;
        let store = kit.store();
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let [title] = titles.as_slice() else {
            panic!("{name}: one held title, got {titles:?}");
        };
        assert_eq!(title.product_id, "B0SYNC0002", "{name}");
        assert_eq!(title.work_id, work, "{name}");
        assert_eq!(title.local.runtime_ms, Some(36_000_000), "{name}");
        assert!(title.baseline.is_none(), "{name}");

        let review = Review {
            title: Some("Good".into()),
            text: "Really good.".into(),
        };
        let pull = PersonalPull {
            position: Some(600_000),
            finished: Some(true),
            ratings: Some(Some(Ratings {
                overall: Some(4),
                performance: None,
                story: Some(5),
            })),
            review: Some(Some(review.clone())),
            status: Some(Some(ReadingShelf::Read)),
            dates: Some(Some(ReadingDates {
                started_on: Some("2026-01-02".into()),
                finished_on: Some("2026-02-03".into()),
            })),
            ..PersonalPull::default()
        };
        let written = store
            .apply_personal_pull(user, crate::ChangeOrigin::Store("audible"), title, &pull)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(
            written,
            PulledFields {
                position: true,
                finished: true,
                ratings: true,
                review: true,
                status: true,
                dates: true,
            },
            "{name}"
        );
        let baseline = PersonalBaseline {
            position: Some(super::super::personal_merge::Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        store
            .record_personal_baselines(
                "audible",
                "riley-acct",
                &[(title.product_id.clone(), baseline.clone())],
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));

        let again = store
            .personal_sync_titles("audible", "riley-acct", user, Some(&work))
            .await
            .unwrap();
        let [title] = again.as_slice() else {
            panic!("{name}: one title of the work");
        };
        assert_eq!(title.local.position.value, Some(600_000), "{name}");
        assert_eq!(title.local.finished.value, Some(true), "{name}");
        assert_eq!(
            title.local.ratings.value,
            Some(Ratings {
                overall: Some(4),
                performance: None,
                story: Some(5),
            }),
            "{name}"
        );
        assert_eq!(title.local.review.value, Some(review), "{name}");
        assert_eq!(title.local.status.value, Some(ReadingShelf::Read), "{name}");
        assert_eq!(
            title
                .local
                .dates
                .value
                .as_ref()
                .and_then(|d| d.finished_on.as_deref()),
            Some("2026-02-03"),
            "{name}"
        );
        assert!(title.local.status.changed_at_ms > 0, "{name}");
        assert!(
            !title.local.post_review,
            "{name}: a pulled review is not posted"
        );
        assert_eq!(title.baseline.as_ref(), Some(&baseline), "{name}");
        assert!(
            store
                .personal_sync_titles("audible", "riley-acct", user, Some("no-such-work"))
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
        assert_eq!(
            store.personal_sync_accounts_for(user, &work).await.unwrap(),
            vec![("audible".to_owned(), "riley-acct".to_owned())],
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A review keeps the posting choice and blank text removes it, under every database profile.
#[tokio::test]
async fn a_review_keeps_the_posting_choice_and_blank_text_removes_it_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0003").await;
        let store = kit.store();
        let mine = Review {
            title: Some("  Headline  ".into()),
            text: format!("  {}  ", "x".repeat(MAX_USER_REVIEW_BYTES + 10)),
        };
        store
            .write_user_review(user, &work, Some(&mine), Some(true))
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let saved = store.user_review(user, &work).await.unwrap().unwrap();
        assert_eq!(saved.review.title.as_deref(), Some("Headline"), "{name}");
        assert_eq!(saved.review.text.len(), MAX_USER_REVIEW_BYTES, "{name}");
        assert!(saved.post_to_store, "{name}");

        let edited = Review {
            title: None,
            text: "Shorter.".into(),
        };
        store
            .write_user_review(user, &work, Some(&edited), None)
            .await
            .unwrap();
        let saved = store.user_review(user, &work).await.unwrap().unwrap();
        assert_eq!(saved.review, edited, "{name}");
        assert!(saved.post_to_store, "{name}: None keeps the choice");

        let blank = Review {
            title: Some("t".into()),
            text: "   ".into(),
        };
        store
            .write_user_review(user, &work, Some(&blank), None)
            .await
            .unwrap();
        assert!(
            store.user_review(user, &work).await.unwrap().is_none(),
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A write of one title-state field (tags here) leaves the ratings' and
/// the finished flag's change times alone, so the store sync never dates
/// an older rating by a later unrelated edit, under every database
/// profile.
#[tokio::test]
async fn a_tag_edit_does_not_date_the_ratings_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0010").await;
        let store = kit.store();
        let changed = || async {
            let titles = store
                .personal_sync_titles("audible", "riley-acct", user, None)
                .await
                .unwrap();
            let local = &titles[0].local;
            (local.ratings.changed_at_ms, local.finished.changed_at_ms)
        };
        store
            .edit_user_title_state(
                user,
                &work,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(3.0),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let (rated_at, finished_at) = changed().await;
        assert!(rated_at > 0, "{name}");
        assert_eq!(
            finished_at, 0,
            "{name}: the finished flag was never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        store
            .edit_user_title_state(
                user,
                &work,
                &UserStateEdit {
                    tags: FieldEdit::Set("reread".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let (after_tags, _) = changed().await;
        assert_eq!(
            after_tags, rated_at,
            "{name}: the tag edit moved the ratings"
        );
    }
}

/// A store position short of the end reopens an edition completed here,
/// so the next play session starts at the pulled position, under every
/// database profile.
#[tokio::test]
async fn a_pulled_resume_reopens_a_completed_edition_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0009").await;
        let store = kit.store();
        let edition = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap()[0]
            .edition_id
            .clone();
        store
            .set_edition_progress(
                user,
                &edition,
                Some(&work),
                &EditionProgressEdit {
                    position: PlaybackMs::new(1_000),
                    duration: None,
                    finished: Some(true),
                },
            )
            .await
            .unwrap();
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        let pull = PersonalPull {
            position: Some(600_000),
            ..PersonalPull::default()
        };
        let written = store
            .apply_personal_pull(
                user,
                crate::ChangeOrigin::Store("audible"),
                &titles[0],
                &pull,
            )
            .await
            .unwrap();
        assert!(written.position, "{name}");
        let progress = store
            .edition_progress(user, &edition)
            .await
            .unwrap()
            .expect("progress");
        assert_eq!(progress.position.get(), 600_000, "{name}");
        assert!(!progress.is_finished, "{name}: the edition is reopened");
    }
}

/// A pull never overwrites a change made while the store was read, under every database profile.
#[tokio::test]
async fn a_pull_never_overwrites_a_change_made_while_the_store_was_read_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0004").await;
        let store = kit.store();
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        let [stale] = titles.as_slice() else {
            panic!("{name}: one held title");
        };
        // The patron acts while the store is being read.
        store
            .set_edition_progress(
                user,
                &stale.edition_id,
                Some(&work),
                &EditionProgressEdit {
                    position: PlaybackMs::new(120_000),
                    duration: None,
                    finished: None,
                },
            )
            .await
            .unwrap();
        store
            .edit_user_title_state(
                user,
                &work,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(2.0),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let mine = Review {
            title: None,
            text: "Mine.".into(),
        };
        store
            .write_user_review(user, &work, Some(&mine), Some(true))
            .await
            .unwrap();

        let pull = PersonalPull {
            position: Some(900_000),
            finished: None,
            ratings: Some(Some(Ratings {
                overall: Some(5),
                performance: None,
                story: None,
            })),
            review: Some(Some(Review {
                title: None,
                text: "The store's.".into(),
            })),
            ..PersonalPull::default()
        };
        let written = store
            .apply_personal_pull(user, crate::ChangeOrigin::Store("audible"), stale, &pull)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(written, PulledFields::default(), "{name}: nothing written");
        let now = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        let [now] = now.as_slice() else {
            panic!("{name}: one held title");
        };
        assert_eq!(now.local.position.value, Some(120_000), "{name}");
        assert_eq!(
            now.local.ratings.value.as_ref().and_then(|r| r.overall),
            Some(4),
            "{name}: two stars are four half stars"
        );
        assert_eq!(now.local.review.value, Some(mine), "{name}");

        // Read again, the same pull writes.
        let written = store
            .apply_personal_pull(user, crate::ChangeOrigin::Store("audible"), now, &pull)
            .await
            .unwrap();
        assert!(
            written.position && written.ratings && written.review,
            "{name}: {written:?}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// Many baselines fit the databases batch limits, under every database profile.
#[tokio::test]
async fn many_baselines_fit_the_databases_batch_limits_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0005").await;
        let store = kit.store();
        let agreed = |ms: u64| PersonalBaseline {
            position: Some(super::super::personal_merge::Agreed { value: Some(ms) }),
            ..PersonalBaseline::default()
        };
        let mut baselines: Vec<(String, PersonalBaseline)> = (0..150u64)
            .map(|i| (format!("B0MANY{i:04}"), agreed(i)))
            .collect();
        baselines.push(("B0SYNC0005".to_owned(), agreed(42)));
        store
            .record_personal_baselines("audible", "riley-acct", &baselines)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, Some(&work))
            .await
            .unwrap();
        let [title] = titles.as_slice() else {
            panic!("{name}: one held title");
        };
        assert_eq!(title.baseline, Some(agreed(42)), "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// Pulled fields keep the store's change times, so a pull does not date
/// them newer than another account's later store change, under every
/// database profile.
#[tokio::test]
async fn pulled_fields_keep_the_stores_change_times_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0SYNC0006").await;
        let store = kit.store();
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        let [title] = titles.as_slice() else {
            panic!("{name}: one held title");
        };
        // An hour ago, well before this write.
        let at = |minutes: u64| {
            u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() - minutes * 60_000
        };
        let times = PulledTimes {
            position: at(60),
            finished: at(50),
            ratings: at(40),
            review: at(30),
            status: at(20),
            dates: at(10),
        };
        let pull = PersonalPull {
            position: Some(600_000),
            finished: Some(true),
            ratings: Some(Some(Ratings {
                overall: Some(4),
                performance: None,
                story: None,
            })),
            review: Some(Some(Review {
                title: None,
                text: "From the store.".into(),
            })),
            status: Some(Some(ReadingShelf::Reading)),
            dates: Some(None),
            changed_at: times,
        };
        let written = store
            .apply_personal_pull(user, crate::ChangeOrigin::Store("audible"), title, &pull)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert!(
            written.position && written.finished && written.ratings && written.review,
            "{name}: {written:?}"
        );
        let after = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        let [after] = after.as_slice() else {
            panic!("{name}: one held title");
        };
        assert_eq!(after.local.position.changed_at_ms, times.position, "{name}");
        assert_eq!(after.local.finished.changed_at_ms, times.finished, "{name}");
        assert_eq!(after.local.ratings.changed_at_ms, times.ratings, "{name}");
        assert_eq!(after.local.review.changed_at_ms, times.review, "{name}");
        assert_eq!(after.local.status.changed_at_ms, times.status, "{name}");
        assert_eq!(after.local.dates.changed_at_ms, times.dates, "{name}");

        // Listening on moves the position and dates it now; a report at
        // the same place keeps the date.
        let session = store
            .open_playback_session(super::super::playback::NewPlaybackSession {
                user_id: user,
                edition_id: &after.edition_id,
                serving_node_id: "node-1",
                played: crate::PlayedCopy {
                    destination: "local",
                    key: None,
                },
                files_digest: "digest",
                client_kind: crate::PlayerKind::Web,
                client_name: "Web",
                language: None,
                default_language: None,
                start: None,
            })
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let report = |position: u64| super::super::playback::PlaybackSync {
            position: PlaybackMs::new(position).unwrap(),
            listened: PlaybackMs::new(1_000).unwrap(),
            duration: None,
            close: false,
        };
        let opened = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert_eq!(
            opened[0].local.position.changed_at_ms, times.position,
            "{name}: opening goes on from the pulled position"
        );
        store
            .sync_playback_session(&session, None, &report(600_000))
            .await
            .unwrap();
        let same = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert_eq!(
            same[0].local.position.changed_at_ms, times.position,
            "{name}"
        );
        store
            .sync_playback_session(&session, None, &report(660_000))
            .await
            .unwrap();
        let moved = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert_eq!(moved[0].local.position.value, Some(660_000), "{name}");
        assert!(
            moved[0].local.position.changed_at_ms > times.position + 55 * 60_000,
            "{name}"
        );

        // The patron's own edit is dated now again.
        store
            .write_user_review(
                user,
                &after.work_id,
                Some(&Review {
                    title: None,
                    text: "Mine now.".into(),
                }),
                None,
            )
            .await
            .unwrap();
        let mine = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert!(
            mine[0].local.review.changed_at_ms > times.review + 25 * 60_000,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A store matched by identifiers sees every work the patron has state
/// for or holds, keyed by work, with the work's identifiers; and a
/// patron's edit reaches an account that syncs for them though it holds
/// nothing, under every database profile.
#[tokio::test]
async fn patron_titles_cover_state_and_holdings_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, held) = library(profile, "B0SYNC0010").await;
        let store = kit.store();
        // A work Riley only rated, held by an account not linked to them.
        store
            .upsert_account("audible", "other-acct", "us", None, true, "audible")
            .await
            .unwrap();
        let other = crate::NewBook::minimal("B0SYNC0011", "other-acct", "us", "Other".to_owned());
        let record = store.upsert_book(&other).await.unwrap();
        let rated = store
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        store
            .edit_user_title_state(
                user,
                &rated,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(3.5),
                    reading_status: FieldEdit::Set(ReadingShelf::DidNotFinish),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let titles = store
            .personal_sync_patron_titles("hardcover", "hc-acct", user, None)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let mut works: Vec<&str> = titles.iter().map(|t| t.work_id.as_str()).collect();
        works.sort_unstable();
        let mut expected = vec![held.as_str(), rated.as_str()];
        expected.sort_unstable();
        assert_eq!(works, expected, "{name}");
        for title in &titles {
            assert_eq!(title.product_id, title.work_id, "{name}");
            assert!(
                title
                    .identifiers
                    .iter()
                    .any(|i| i.scheme == bookclerk_plugin_abi::IdentifierScheme::Asin),
                "{name}: {title:?}"
            );
        }
        let rated_title = titles.iter().find(|t| t.work_id == rated).unwrap();
        assert_eq!(
            rated_title.local.status.value,
            Some(ReadingShelf::DidNotFinish),
            "{name}"
        );
        assert_eq!(
            rated_title
                .local
                .ratings
                .value
                .as_ref()
                .and_then(|r| r.overall),
            Some(7),
            "{name}: three and a half stars"
        );
        let one = store
            .personal_sync_patron_titles("hardcover", "hc-acct", user, Some(&rated))
            .await
            .unwrap();
        assert_eq!(one.len(), 1, "{name}");

        // Riley links a reading tracker; once it syncs for them, an edit
        // of the rated work reaches it.
        store
            .upsert_account("hardcover", "hc-acct", "", None, true, "hardcover")
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user, Some("Riley"))
            .await
            .unwrap()
            .id;
        store
            .link_account(identity, "hardcover", "hc-acct", "hardcover")
            .await
            .unwrap();
        // A linked account is found before any sync has named its patron.
        assert_eq!(
            store
                .personal_sync_accounts_for(user, &rated)
                .await
                .unwrap(),
            vec![
                ("audible".to_owned(), "riley-acct".to_owned()),
                ("hardcover".to_owned(), "hc-acct".to_owned())
            ],
            "{name}: before the first sync"
        );
        store
            .personal_sync_target("hardcover", "hc-acct")
            .await
            .unwrap();
        assert_eq!(
            store
                .personal_sync_accounts_for(user, &rated)
                .await
                .unwrap(),
            vec![
                ("audible".to_owned(), "riley-acct".to_owned()),
                ("hardcover".to_owned(), "hc-acct".to_owned())
            ],
            "{name}"
        );
    }
}

/// The first copy stored on `destination`, as a player there plays it.
fn on(destination: &str) -> crate::PlayedCopy<'_> {
    crate::PlayedCopy {
        destination,
        key: None,
    }
}

/// Records `edition`'s copy on `destination` at `key`, written with `cut`,
/// the way an acquire does.
pub(crate) async fn store_copy(
    store: &LibraryStore,
    edition: &str,
    destination: &str,
    key: &str,
    cut: Option<CopyTimelineCut>,
) {
    write_copy_file(store, edition, destination, key, cut).await;
    store
        .set_copy_stored(edition, destination, &crate::CopyLabel::default(), key)
        .await
        .unwrap();
}

/// Records the primary audio of `edition` on `destination` as written with
/// `cut`, without recording the copy as stored.
async fn write_copy_file(
    store: &LibraryStore,
    edition: &str,
    destination: &str,
    key: &str,
    cut: Option<CopyTimelineCut>,
) {
    let owner = crate::FileOwner::Edition(edition.to_owned());
    let writer = crate::AcquireWriter::for_run();
    store
        .record_run_edition_file(
            destination,
            key,
            &owner,
            crate::FileRole::Audio,
            None,
            None,
            None,
            &writer,
        )
        .await
        .unwrap();
    assert!(store
        .set_written_file_origin(destination, key, &owner, &writer, &cut.into())
        .await
        .unwrap());
}

/// A cut of `lead_in_ms` at the start and `tail_ms` at the end.
fn cut_of(lead_in_ms: u64, tail_ms: u64) -> CopyTimelineCut {
    CopyTimelineCut {
        lead_in_ms,
        tail_ms,
    }
}

/// The one title Riley's sync sees.
async fn only_title(store: &LibraryStore, user: i64, name: &str) -> PersonalTitle {
    let titles = store
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap_or_else(|err| panic!("{name}: {err}"));
    let [title] = titles.as_slice() else {
        panic!("{name}: one held title, got {titles:?}");
    };
    title.clone()
}

/// A stored copy's cut reaches the sync's view of the title: the store's
/// runtime less both cuts, with the cut beside it; a later acquire replaces
/// it, and an edition with no copy has none, under every database profile.
#[tokio::test]
async fn a_recorded_cut_shapes_the_copys_timeline_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _work) = library(profile, "B0SYNC0CUT").await;
        let store = kit.store();
        let before = only_title(store, user, name).await;
        assert_eq!(before.local.cut, None, "{name}");
        assert_eq!(before.local.runtime_ms, Some(36_000_000), "{name}");

        let cut = cut_of(2_000, 3_000);
        // A run that stopped after the bytes landed left the cut with them,
        // so recording the copy later still finds it.
        write_copy_file(store, &before.edition_id, "local", "A/a.m4b", Some(cut)).await;
        assert_eq!(
            store
                .copy_cut(&before.edition_id, "local", None)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        store
            .set_copy_stored(
                &before.edition_id,
                "local",
                &crate::CopyLabel::default(),
                "A/a.m4b",
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .copy_cut(&before.edition_id, "local", None)
                .await
                .unwrap(),
            Some(cut),
            "{name}"
        );
        let after = only_title(store, user, name).await;
        assert_eq!(after.local.cut, Some(cut), "{name}");
        assert_eq!(after.local.runtime_ms, Some(35_995_000), "{name}");

        // A later acquire without trimming records zeros over it.
        let none = CopyTimelineCut::default();
        store_copy(store, &before.edition_id, "local", "A/a.m4b", Some(none)).await;
        let again = only_title(store, user, name).await;
        assert_eq!(again.local.cut, Some(none), "{name}");
        assert_eq!(again.local.runtime_ms, Some(36_000_000), "{name}");

        // One that cannot say forgets the cut of the audio it replaced.
        store_copy(store, &before.edition_id, "local", "A/a.m4b", None).await;
        assert_eq!(
            store
                .copy_cut(&before.edition_id, "local", None)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// When the destination's own copy is found at a key cut differently, a
/// position measured on it moves with it, and one set on a copy nobody can
/// name has no known cut, under every database profile.
#[tokio::test]
async fn a_position_follows_a_copy_whose_file_moved_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _work) = library(profile, "B0SYNC0MOV").await;
        let store = kit.store();
        let edition = only_title(store, user, name).await.edition_id;
        let (trimmed, whole) = (cut_of(4_000, 5_000), cut_of(0, 0));
        store_copy(store, &edition, "d", "A/a.m4b", Some(trimmed)).await;
        let edit = |ms| crate::EditionProgressEdit {
            position: PlaybackMs::new(ms),
            duration: None,
            finished: None,
        };
        store
            .set_edition_progress_on(user, &edition, None, &edit(600_000), on("d"))
            .await
            .unwrap();
        write_copy_file(store, &edition, "d", "B/a.m4b", Some(whole)).await;
        let now = chrono::Utc::now();
        let there = crate::SeenObject {
            key: "B/a.m4b".into(),
            size: 1,
            signature: Some("s".into()),
            modified_at_ms: Some(1),
        };
        store
            .record_seen_objects("d", 1, &[there], now)
            .await
            .unwrap();
        store
            .lose_copies(
                "d",
                &["A/a.m4b".into()],
                bookclerk_config::MissingFileAction::Restore,
                now,
            )
            .await
            .unwrap();
        assert_eq!(
            store.copy_cut(&edition, "d", None).await.unwrap(),
            Some(whole),
            "{name}"
        );
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.position.value, Some(604_000), "{name}");
        assert_eq!(title.local.cut, Some(whole), "{name}");

        // A position on a copy nobody can name has no known cut, unless it
        // is the one already there.
        let on_unknown = |ms| {
            let (edition, edit) = (edition.clone(), edit(ms));
            async move {
                store
                    .set_edition_progress_on_unknown_copy(user, &edition, None, &edit)
                    .await
                    .unwrap();
                only_title(store, user, name).await.local.cut
            }
        };
        assert_eq!(on_unknown(604_000).await, Some(whole), "{name}");
        assert_eq!(on_unknown(700_000).await, None, "{name}");
    }
}

/// Destinations that hold differently trimmed audio each keep their own
/// cut, a listener's position moves to the copy a player opens, and the
/// sync reads the position by the copy it was measured on, under every
/// database profile.
#[tokio::test]
async fn positions_follow_the_cut_of_the_copy_played_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _work) = library(profile, "B0SYNC0TWO").await;
        let store = kit.store();
        let edition = only_title(store, user, name).await.edition_id;
        let (trimmed, whole) = (cut_of(4_000, 5_000), cut_of(0, 0));
        store_copy(store, &edition, "a", "A/a.m4b", Some(trimmed)).await;
        store_copy(store, &edition, "b", "A/b.m4b", Some(whole)).await;
        let open = |destination: &'static str| {
            let edition = edition.clone();
            async move {
                store
                    .open_playback_session(super::super::playback::NewPlaybackSession {
                        user_id: user,
                        edition_id: &edition,
                        serving_node_id: "node-1",
                        played: crate::PlayedCopy {
                            destination,
                            key: None,
                        },
                        files_digest: "digest",
                        client_kind: crate::PlayerKind::Web,
                        client_name: "Web",
                        language: None,
                        default_language: None,
                        start: None,
                    })
                    .await
                    .unwrap_or_else(|err| panic!("{name}: {err}"))
            }
        };
        let report = |position: u64| super::super::playback::PlaybackSync {
            position: PlaybackMs::new(position).unwrap(),
            listened: PlaybackMs::new(1_000).unwrap(),
            duration: Some(PlaybackMs::new(35_991_000).unwrap()),
            close: false,
        };
        let position = || async {
            let row = store
                .edition_progress(user, &edition)
                .await
                .unwrap()
                .unwrap();
            (row.position.get(), row.duration.map(|ms| ms.get()))
        };

        // Played on the trimmed copy, then opened on the whole one.
        let session = open("a").await;
        assert_eq!(session.cut, Some(trimmed), "{name}");
        store
            .sync_playback_session(&session, None, &report(600_000))
            .await
            .unwrap();
        assert_eq!(position().await, (600_000, Some(35_991_000)), "{name}");
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.cut, Some(trimmed), "{name}");
        let session = open("b").await;
        assert_eq!(session.cut, Some(whole), "{name}");
        assert_eq!(position().await, (604_000, None), "{name}");
        store
            .sync_playback_session(&session, None, &report(700_000))
            .await
            .unwrap();
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.cut, Some(whole), "{name}: the played copy's");
        assert_eq!(title.local.position.value, Some(700_000), "{name}");

        // Recording the other destination's copy again, with its own cut or
        // a new one, says nothing of the copy the listener is on.
        store_copy(store, &edition, "a", "A/a.m4b", Some(trimmed)).await;
        assert_eq!(position().await, (700_000, Some(35_991_000)), "{name}");
        store_copy(store, &edition, "a", "A/a.m4b", Some(cut_of(5_000, 0))).await;
        assert_eq!(position().await, (700_000, Some(35_991_000)), "{name}");
        // Reading the position as that copy times it stores nothing.
        let there = store
            .edition_progress_on(user, &edition, on("a"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(there.position.get(), 695_000, "{name}");
        assert_eq!(there.duration, None, "{name}");
        assert_eq!(position().await, (700_000, Some(35_991_000)), "{name}");
        // A finished flag or a runtime alone is measured on no copy.
        store
            .set_edition_progress(
                user,
                &edition,
                None,
                &crate::EditionProgressEdit {
                    position: None,
                    duration: None,
                    finished: Some(false),
                },
            )
            .await
            .unwrap();
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.cut, Some(whole), "{name}");

        // A place chosen with no session is on the copy it was read from.
        let edit = |ms: u64| crate::EditionProgressEdit {
            position: PlaybackMs::new(ms),
            duration: None,
            finished: None,
        };
        store
            .set_edition_progress_on(user, &edition, None, &edit(650_000), on("a"))
            .await
            .unwrap();
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.cut, Some(cut_of(5_000, 0)), "{name}");
        open("b").await;
        assert_eq!(position().await.0, 655_000, "{name}");
        store
            .set_edition_progress_on(user, &edition, None, &edit(700_000), on("b"))
            .await
            .unwrap();
        open("b").await;
        assert_eq!(position().await.0, 700_000, "{name}");

        // While another destination holds audio cut alike, the position may
        // be on that one, and stays.
        store_copy(store, &edition, "c", "A/c.m4b", Some(whole)).await;
        store_copy(store, &edition, "c", "A/c.m4b", Some(cut_of(6_000, 0))).await;
        assert_eq!(position().await.0, 700_000, "{name}");

        // A re-acquire with another cut moves the position and drops the
        // runtime of the audio it replaced, once.
        let shorter = cut_of(10_000, 0);
        store_copy(store, &edition, "b", "A/b.m4b", Some(shorter)).await;
        assert_eq!(position().await, (690_000, None), "{name}");
        store_copy(store, &edition, "b", "A/b.m4b", Some(shorter)).await;
        assert_eq!(position().await, (690_000, None), "{name}");
        // The open session still plays the old audio and says so.
        store
            .sync_playback_session(&session, None, &report(701_000))
            .await
            .unwrap();
        let title = only_title(store, user, name).await;
        assert_eq!(title.local.cut, Some(whole), "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A position written for another copy, by an edit or by a report without
/// a runtime, neither keeps the replaced copy's runtime nor finishes the
/// edition by it, under every database profile.
#[tokio::test]
async fn another_copys_runtime_never_finishes_the_edition_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0RUN").await;
        let store = kit.store();
        let edition = only_title(store, user, name).await.edition_id;
        let (trimmed, whole) = (cut_of(60_000, 60_000), cut_of(0, 0));
        store_copy(store, &edition, "a", "A/a.m4b", Some(trimmed)).await;
        store_copy(store, &edition, "b", "A/b.m4b", Some(whole)).await;
        store_copy(store, &edition, "c", "A/c.m4b", None).await;
        let set = |destination: &'static str, position: u64, duration: Option<u64>| {
            let edit = crate::EditionProgressEdit {
                position: PlaybackMs::new(position),
                duration: duration.and_then(PlaybackMs::new),
                finished: None,
            };
            let (edition, work) = (edition.clone(), work.clone());
            async move {
                let change = store
                    .set_edition_progress_on(user, &edition, Some(&work), &edit, on(destination))
                    .await
                    .unwrap_or_else(|err| panic!("{name}: {err}"));
                assert!(!change.became_finished, "{name}: {destination}");
                assert!(!change.progress.is_finished, "{name}: {destination}");
                change.progress.duration.map(PlaybackMs::get)
            }
        };

        // The trimmed copy ends at 3 480 000, the whole one at 3 600 000.
        let short = Some(3_480_000);
        assert_eq!(set("a", 600_000, short).await, short, "{name}");
        assert_eq!(set("a", 700_000, None).await, short, "{name}: same copy");
        assert_eq!(set("b", 3_470_000, None).await, None, "{name}");
        let long = Some(3_600_000);
        assert_eq!(set("b", 3_470_000, long).await, long, "{name}: its own");

        // A copy whose cut is unknown is no known copy's either, and keeps
        // a runtime reported for it.
        assert_eq!(set("a", 600_000, short).await, short, "{name}");
        assert_eq!(set("c", 3_470_000, None).await, None, "{name}");
        assert_eq!(set("c", 600_000, long).await, long, "{name}");
        assert_eq!(set("c", 700_000, None).await, long, "{name}");

        // A session still playing the whole copy, reporting after the place
        // moved to the trimmed one.
        let session = store
            .open_playback_session(super::super::playback::NewPlaybackSession {
                user_id: user,
                edition_id: &edition,
                serving_node_id: "node-1",
                played: crate::PlayedCopy {
                    destination: "b",
                    key: None,
                },
                files_digest: "digest",
                client_kind: crate::PlayerKind::Web,
                client_name: "Web",
                language: None,
                default_language: None,
                start: None,
            })
            .await
            .unwrap();
        assert_eq!(session.cut, Some(whole), "{name}");
        assert_eq!(set("a", 600_000, short).await, short, "{name}");
        let change = store
            .sync_playback_session(
                &session,
                Some(&work),
                &super::super::playback::PlaybackSync {
                    position: PlaybackMs::new(3_470_000).unwrap(),
                    listened: PlaybackMs::new(1_000).unwrap(),
                    duration: None,
                    close: false,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(!change.became_finished, "{name}");
        assert_eq!(change.progress.position.get(), 3_470_000, "{name}");
        assert_eq!(change.progress.duration, None, "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A position in the outro a new copy cuts lands on that copy's end, and
/// one measured on a copy whose cut is unknown takes no other copy's cut,
/// under every database profile.
#[tokio::test]
async fn moved_positions_stay_inside_the_copy_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _work) = library(profile, "B0SYNC0END").await;
        let store = kit.store();
        let edition = only_title(store, user, name).await.edition_id;
        let set = |position: Option<u64>, duration: Option<u64>| {
            let edit = crate::EditionProgressEdit {
                position: position.and_then(PlaybackMs::new),
                duration: duration.and_then(PlaybackMs::new),
                finished: Some(false),
            };
            let edition = edition.clone();
            async move {
                store
                    .set_edition_progress(user, &edition, None, &edit)
                    .await
                    .unwrap();
            }
        };
        let position = || async {
            let row = store.edition_progress(user, &edition).await.unwrap();
            row.unwrap().position.get()
        };
        let whole = cut_of(0, 0);
        store_copy(store, &edition, "a", "A/a.m4b", Some(whole)).await;
        // The first position takes the stored copy's cut.
        set(Some(99_000), Some(100_000)).await;
        assert_eq!(
            only_title(store, user, name).await.local.cut,
            Some(whole),
            "{name}"
        );
        let trimmed = cut_of(2_000, 5_000);
        store_copy(store, &edition, "a", "A/a.m4b", Some(trimmed)).await;
        assert_eq!(position().await, 93_000, "{name}: the trimmed copy's end");
        // Back on the whole copy, and inside an intro that is then cut.
        set(Some(1_000), Some(93_000)).await;
        store_copy(store, &edition, "a", "A/a.m4b", Some(whole)).await;
        assert_eq!(position().await, 3_000, "{name}");
        store_copy(store, &edition, "a", "A/a.m4b", Some(cut_of(4_000, 0))).await;
        assert_eq!(position().await, 0, "{name}");

        // Listened to on a copy whose cut is unknown, beside one whose cut
        // is known: the position is not measured on the known one.
        store_copy(store, &edition, "z", "A/z.m4b", None).await;
        let session = store
            .open_playback_session(super::super::playback::NewPlaybackSession {
                user_id: user,
                edition_id: &edition,
                serving_node_id: "node-1",
                played: crate::PlayedCopy {
                    destination: "z",
                    key: None,
                },
                files_digest: "digest",
                client_kind: crate::PlayerKind::Web,
                client_name: "Web",
                language: None,
                default_language: None,
                start: None,
            })
            .await
            .unwrap();
        assert_eq!(session.cut, None, "{name}");
        let sync = super::super::playback::PlaybackSync {
            position: PlaybackMs::new(50_000).unwrap(),
            listened: PlaybackMs::new(1_000).unwrap(),
            duration: None,
            close: false,
        };
        store
            .sync_playback_session(&session, None, &sync)
            .await
            .unwrap();
        assert_eq!(
            only_title(store, user, name).await.local.cut,
            None,
            "{name}"
        );
        set(Some(51_000), None).await;
        assert_eq!(
            only_title(store, user, name).await.local.cut,
            None,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// A want-to-read title with `ids`, by one author.
fn wanted(
    store_ref: &str,
    title: &str,
    ids: &[(bookclerk_plugin_abi::IdentifierScheme, &str)],
) -> bookclerk_plugin_abi::WantedTitle {
    bookclerk_plugin_abi::WantedTitle {
        store_ref: store_ref.into(),
        title: title.into(),
        authors: vec!["Jess Marlow".into(), "Alex Reed".into()],
        identifiers: ids
            .iter()
            .map(|(scheme, value)| bookclerk_plugin_abi::Identifier {
                scheme: *scheme,
                value: (*value).into(),
                marketplace: None,
            })
            .collect(),
        cover_url: Some("https://covers.example.com/1.jpg".into()),
        ..bookclerk_plugin_abi::WantedTitle::default()
    }
}

/// A want-to-read title the library lacks becomes one wish of the linked
/// patron with its store lookups queued; one the library holds, or the
/// patron already wishes for, makes none.
#[tokio::test]
async fn a_wanted_title_becomes_one_wish_under_every_profile() {
    use bookclerk_library::WantedTitleOutcome as Outcome;
    use bookclerk_plugin_abi::IdentifierScheme as Scheme;
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, held) = library(profile, "B0SYNCW001").await;
        let store = kit.store();
        let wish = |title: bookclerk_plugin_abi::WantedTitle| async move {
            store
                .wish_for_wanted_title(user, &title, "shelf/main")
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"))
        };

        let by_asin = wanted("1", "Another Spelling", &[(Scheme::Asin, "b0syncw001")]);
        assert_eq!(wish(by_asin).await, Outcome::Held, "{name}");
        // Another carrier's identifier names the held work too.
        let mut by_print = wanted("2", "Another Spelling", &[]);
        by_print.other_identifiers = wanted("", "", &[(Scheme::Asin, "B0SYNCW001")]).identifiers;
        assert_eq!(wish(by_print).await, Outcome::Held, "{name}");

        let new = wanted(
            "3",
            "A New Book",
            &[
                (Scheme::HardcoverBook, "4711"),
                (Scheme::Isbn, "9780306406157"),
                (Scheme::Asin, "B0SYNCW002"),
            ],
        );
        let Outcome::Wished(uuid) = wish(new.clone()).await else {
            panic!("{name}: no wish was made");
        };
        let already = Outcome::AlreadyWished(uuid.clone());
        assert_eq!(wish(new).await, already, "{name}");
        // The store's work id names the wished work under any title, and
        // the title and authors name it without an identifier.
        let renamed = wanted("4", "Renamed", &[(Scheme::HardcoverBook, "4711")]);
        assert_eq!(wish(renamed).await, already, "{name}");
        let unnamed = wanted("5", "A New Book", &[]);
        assert_eq!(wish(unnamed).await, already, "{name}");

        let identity = store
            .first_portal_identity_for_user(user)
            .await
            .unwrap()
            .unwrap();
        let wishes = store.list_wishlist(Some(identity.id)).await.unwrap();
        assert_eq!(wishes.len(), 1, "{name}");
        assert_eq!(wishes[0].uuid, uuid, "{name}");
        assert_eq!(wishes[0].title, "A New Book", "{name}");
        assert_eq!(
            wishes[0].cover_url.as_deref(),
            Some("https://covers.example.com/1.jpg"),
            "{name}"
        );
        assert_ne!(wishes[0].work_id, held, "{name}");
        let intake = store.catalog_intake_page(10).await.unwrap();
        assert_eq!(intake.len(), 1, "{name}");
        assert_eq!(intake[0].subject, wishes[0].uuid, "{name}");
        let body: serde_json::Value = serde_json::from_str(&intake[0].payload).unwrap();
        assert_eq!(body["body"]["asin"], "B0SYNCW002", "{name}");
        assert_eq!(body["body"]["authors"], "Jess Marlow, Alex Reed", "{name}");
    }
}

/// Want-to-read entries are kept per account, page past a
/// backend's row cap, are forgotten by reference, and start over for a new
/// patron.
#[tokio::test]
async fn wanted_entries_follow_the_account_and_its_patron_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0SYNCW011").await;
        let store = kit.store();
        store
            .personal_sync_target("audible", "riley-acct")
            .await
            .unwrap();
        for store_ref in ["10", "11", "12", "11"] {
            store
                .record_wanted_link("audible", "riley-acct", store_ref, None, true)
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"));
        }
        // An account that is gone records nothing.
        store
            .record_wanted_link("audible", "no-such-account", "10", None, true)
            .await
            .unwrap();
        let seen = |account: &'static str| async move {
            store
                .wanted_links("audible", account, user)
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"))
                .into_keys()
                .collect::<Vec<_>>()
        };
        assert_eq!(seen("riley-acct").await, ["10", "11", "12"], "{name}");
        assert!(seen("no-such-account").await.is_empty(), "{name}");
        store
            .forget_wanted_titles("audible", "riley-acct", &["10".into(), "12".into()])
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(seen("riley-acct").await, ["11"], "{name}");

        let other = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        let from = store
            .first_portal_identity_for_user(user)
            .await
            .unwrap()
            .unwrap();
        store
            .unlink_account(from.id, "audible", "riley-acct")
            .await
            .unwrap();
        let to = store
            .ensure_local_portal_identity(other, Some("Sam"))
            .await
            .unwrap();
        store
            .link_account(to.id, "audible", "riley-acct", "audible")
            .await
            .unwrap();
        store
            .personal_sync_target("audible", "riley-acct")
            .await
            .unwrap();
        assert!(seen("riley-acct").await.is_empty(), "{name}");
    }
}

/// An entry of a want-to-read list follows its wish: through a cancel, a
/// new wish for the same work, a fold into another wish, and a wish whose
/// row is gone. A wish waits to be listed until an entry stands for it.
#[tokio::test]
async fn a_wanted_entry_follows_its_wish_under_every_profile() {
    use bookclerk_library::{LinkedWish, WantedTitleOutcome as Outcome};
    use bookclerk_plugin_abi::IdentifierScheme as Scheme;
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0SYNCW021").await;
        let store = kit.store();
        let wish = |store_ref: &'static str, title: &'static str, book: &'static str| async move {
            let title = wanted(store_ref, title, &[(Scheme::HardcoverBook, book)]);
            match store
                .wish_for_wanted_title(user, &title, "shelf/main")
                .await
            {
                Ok(Outcome::Wished(uuid)) => uuid,
                other => panic!("{name}: {other:?}"),
            }
        };
        let to_list = |work: Option<String>| async move {
            store
                .wishes_to_list("audible", "riley-acct", user, work.as_deref())
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"))
        };
        let link = |store_ref: &'static str| async move {
            store
                .wanted_links("audible", "riley-acct", user)
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"))
                .remove(store_ref)
                .unwrap_or_else(|| panic!("{name}: no entry"))
        };
        let cancel = |uuid: String| async move {
            store
                .update_title_request_status(
                    &uuid,
                    crate::RequestStatus::Cancelled,
                    None,
                    bookclerk_library::ChangeOrigin::Patron,
                )
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"));
        };

        let first = wish("1", "First Book", "4711").await;
        let second = wish("2", "Second Book", "4712").await;
        let waiting = to_list(None).await;
        assert_eq!(waiting.len(), 2, "{name}");
        assert_eq!(waiting[0].identifiers.len(), 1, "{name}");
        let work = waiting
            .iter()
            .find(|w| w.uuid == first)
            .unwrap()
            .work_id
            .clone();
        assert_eq!(to_list(Some(work.clone())).await.len(), 1, "{name}");
        for (store_ref, uuid) in [("1", &first), ("2", &second)] {
            store
                .record_wanted_link("audible", "riley-acct", store_ref, Some(uuid), true)
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}"));
        }
        assert!(to_list(None).await.is_empty(), "{name}");

        let before = store.open_wish_uuids(user).await.unwrap();
        assert_eq!(
            before,
            [first.clone(), second.clone()].into_iter().collect(),
            "{name}"
        );
        cancel(first.clone()).await;
        match link("1").await.wish {
            LinkedWish::Cancelled {
                uuid,
                work_id,
                at_ms,
            } => {
                assert_eq!((uuid, work_id), (first.clone(), work.clone()), "{name}");
                assert!(at_ms.is_some_and(|at| at > 0), "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }
        let again = wish("1", "First Book", "4711").await;
        assert_eq!(
            link("1").await.wish,
            LinkedWish::Open {
                uuid: again.clone()
            },
            "{name}"
        );

        // The second wish turns out to be the first one's work: its entry
        // stands for the wish that is left, not for a cancel.
        let folded = store
            .repoint_title_request(
                &second,
                &crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                },
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(folded, crate::Repointed::Folded(again.clone()), "{name}");
        assert_eq!(
            link("2").await.wish,
            LinkedWish::Open {
                uuid: again.clone()
            },
            "{name}"
        );

        // The wish was made again after the sync began, by a request that
        // started before it: its own time is older, and it stays.
        store
            .db()
            .execute_unprepared(&format!(
                "UPDATE title_requests SET created_at = '2000-01-01T00:00:00+00:00' \
                 WHERE uuid = '{again}'"
            ))
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert!(
            !store
                .unwish_wanted_title(user, &first, &before, "shelf/main")
                .await
                .unwrap(),
            "{name}"
        );
        assert_eq!(
            link("1").await.wish,
            LinkedWish::Open {
                uuid: again.clone()
            },
            "{name}"
        );
        let now = store.open_wish_uuids(user).await.unwrap();
        assert!(
            store
                .unwish_wanted_title(user, &again, &now, "shelf/main")
                .await
                .unwrap(),
            "{name}"
        );
        assert!(
            !store
                .unwish_wanted_title(user, &again, &now, "shelf/main")
                .await
                .unwrap(),
            "{name}"
        );
        assert!(
            !store
                .unwish_wanted_title(user, "no-such-wish", &now, "shelf/main")
                .await
                .unwrap(),
            "{name}"
        );
        store
            .record_wanted_link("audible", "riley-acct", "2", Some("no-such-wish"), false)
            .await
            .unwrap();
        let gone = link("2").await;
        assert_eq!(
            (gone.wish, gone.listed),
            (LinkedWish::None, false),
            "{name}"
        );
    }
}

/// A work's stored copies name the store, bitrate and branch of the audio
/// at their own key; a copy only owed is left out, and an unknown work is
/// none, under every database profile.
#[tokio::test]
async fn a_works_stored_copies_say_who_sent_them_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0COPIES01").await;
        let store = kit.store();
        let edition = only_title(store, user, name).await.edition_id;
        assert_eq!(
            store.stored_copies_of_work(&work).await.unwrap(),
            Some(Vec::new()),
            "{name}"
        );

        let owner = crate::FileOwner::Edition(edition.clone());
        let supplier = crate::CopySupplier {
            node_id: "den".into(),
            user_id: Some(user),
        };
        for (destination, supplier) in [("local", Some(&supplier)), ("s3", None)] {
            let key = format!("{destination}.m4b");
            let writer = crate::AcquireWriter::for_run();
            store
                .record_run_edition_file(
                    destination,
                    &key,
                    &owner,
                    crate::FileRole::Audio,
                    None,
                    None,
                    None,
                    &writer,
                )
                .await
                .unwrap();
            let origin = crate::FileOrigin {
                cut: None,
                supplier: supplier.cloned(),
            };
            assert!(store
                .set_written_file_origin(destination, &key, &owner, &writer, &origin)
                .await
                .unwrap());
            store
                .set_copy_stored(&edition, destination, &crate::CopyLabel::default(), &key)
                .await
                .unwrap();
        }
        store
            .set_copy_pending(
                &edition,
                "phone",
                &crate::CopyLabel::default(),
                "unreachable",
                chrono::Utc::now(),
            )
            .await
            .unwrap();

        let copies = store
            .stored_copies_of_work(&work)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{name}: the work is known"));
        let said: Vec<_> = copies
            .iter()
            .map(|stored| {
                (
                    stored.copy.destination.as_str(),
                    stored.written_at.is_some(),
                    stored.supplier.as_ref(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [("local", true, Some(&supplier)), ("s3", true, None)],
            "{name}"
        );
        assert_eq!(
            store.stored_copies_of_work("no-such-work").await.unwrap(),
            None,
            "{name}"
        );
    }
}

/// What a first sync pulls for many titles shares its reads and batches,
/// lands on each of them, and leaves alone a row its patron changed since,
/// under every database profile.
#[tokio::test]
async fn many_pulls_share_their_batches_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0MANY0000").await;
        let store = kit.store();
        for n in 1..40 {
            let mut book = crate::NewBook::minimal(
                format!("B0MANY{n:04}"),
                "riley-acct",
                "us",
                format!("Title {n}"),
            );
            book.length_minutes = Some(600);
            store.upsert_book(&book).await.unwrap();
        }
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert_eq!(titles.len(), 40, "{name}");
        // Riley finishes the first one after it was read.
        store
            .edit_user_title_state(
                user,
                &titles[0].work_id,
                &crate::UserStateEdit {
                    is_finished: Some(true),
                    ..crate::UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let pull = PersonalPull {
            position: Some(600_000),
            finished: Some(false),
            ratings: Some(Some(Ratings {
                overall: Some(4),
                performance: None,
                story: None,
            })),
            ..PersonalPull::default()
        };
        let pulls: Vec<_> = titles.iter().map(|title| (title, pull.clone())).collect();
        let reads = kit.read_tally();
        let writes = kit.batch_sizes().len();
        let written = store
            .apply_personal_pulls(user, crate::ChangeOrigin::Store("audible"), &pulls)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let reads = kit.read_tally().since(&reads).statements;
        let writes = kit.batch_sizes().len() - writes;
        assert!(reads <= 20, "{name}: 40 pulls cost {reads} reads");
        assert!(writes <= 40, "{name}: 40 pulls cost {writes} batches");
        assert_eq!(written.len(), 40, "{name}");
        assert!(
            written[0].position && !written[0].ratings,
            "{name}: Riley's own change stays"
        );
        assert!(
            written[1..].iter().all(|w| w.position && w.ratings),
            "{name}: {written:?}"
        );
        let after = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap();
        assert!(
            after
                .iter()
                .all(|title| title.local.position.value == Some(600_000)),
            "{name}"
        );
        let events = store.list_domain_events(500).await.unwrap();
        let told = events
            .iter()
            .filter(|event| event.event_type == crate::RATING_SAVED)
            .count();
        assert_eq!(told, 39, "{name}: one event for each rating");
        // Newest first: the ratings were published after the positions, and
        // readers see them in that order although they shared their batches.
        let order: Vec<_> = events
            .iter()
            .map(|event| event.event_type.as_str())
            .filter(|kind| [crate::RATING_SAVED, "progress_updated"].contains(kind))
            .collect();
        assert_eq!(order.len(), 79, "{name}: {order:?}");
        assert!(
            order[..39].iter().all(|kind| *kind == crate::RATING_SAVED),
            "{name}: {order:?}"
        );
    }
}
