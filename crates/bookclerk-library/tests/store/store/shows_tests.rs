//! Followed shows under every database profile: one row a show, its address
//! sealed, one follow a person, and episodes written only when they changed.

use bookclerk_library::{
    DiscoverSubject, EpisodeDownloads, FollowedShow, LibraryError, LibraryStore, NewShow,
    ShowEpisode, ShowFollowChoice, ShowProblem, ShowRead, MAX_FOLLOWED_SHOWS,
};
use chrono::{DateTime, Duration, SubsecRound as _, Utc};

use crate::test_support::Profile;

/// The store the tests' shows are at.
const PLUGIN: &str = "first-party:podcasts";

/// A members' address, which must never be stored as text.
const ADDRESS: &str = "https://feeds.example.org/show?key=s3cr3t";

/// A store over a fresh in-memory library under `profile`.
async fn store_under(profile: Profile) -> LibraryStore {
    // The key is the whole process's, so tests that run at once share one.
    static KEY: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        bookclerk_library::configure_master_key(dir.path()).unwrap();
    });
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// Follows nothing yet: just records the show `product` with an address.
async fn show(store: &LibraryStore, product: &str, now: DateTime<Utc>) -> FollowedShow {
    store
        .add_followed_show(
            &NewShow {
                plugin_key: PLUGIN,
                source: "podcasts",
                product_id: product,
                title: "Night Desk",
                site: "feeds.example.org",
                address: Some(ADDRESS),
            },
            now,
        )
        .await
        .unwrap()
}

/// Episode `n`, published `n` days after the epoch of these tests.
fn episode(n: i64) -> ShowEpisode {
    ShowEpisode {
        product_id: format!("ep-{n}"),
        title: format!("Episode {n}"),
        kind: "full",
        season: 0,
        number: u32::try_from(n).unwrap(),
        published_at: Some(DateTime::UNIX_EPOCH + Duration::days(20_000 + n)),
        duration_ms: 60_000,
        url: None,
        record: format!("{{\"title\":\"Episode {n}\"}}"),
    }
}

/// A show is recorded once, its address unseals to what was given, and
/// nothing in the row gives it away.
#[tokio::test]
async fn a_show_is_one_row_with_a_sealed_address() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let now = Utc::now();
        let first = show(&store, "show-1", now).await;
        let again = show(&store, "show-1", now).await;
        assert_eq!(first, again, "{profile:?}");
        assert_eq!(first.site, "feeds.example.org");
        assert!(!format!("{first:?}").contains("s3cr3t"));
        let address = store.show_address(&first).await.unwrap().unwrap();
        assert_eq!(address.as_str(), ADDRESS);

        store
            .move_show(&first, "https://new.example.net/feed", "new.example.net")
            .await
            .unwrap();
        let moved = store.followed_show(&first.id).await.unwrap().unwrap();
        assert_eq!(moved.site, "new.example.net");
        let address = store.show_address(&moved).await.unwrap().unwrap();
        assert_eq!(address.as_str(), "https://new.example.net/feed");
    }
}

/// A show is due only while somebody follows it, and readings move it.
#[tokio::test]
async fn only_followed_shows_come_due() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let now = Utc::now();
        let one = show(&store, "show-1", now).await;
        let me = DiscoverSubject::User(1);
        assert!(store.due_shows(PLUGIN, now, 10).await.unwrap().is_empty());
        assert!(store.stores_with_due_shows(now).await.unwrap().is_empty());

        store
            .set_show_follow(&me, None, &one.id, ShowFollowChoice::default())
            .await
            .unwrap();
        assert_eq!(store.due_shows(PLUGIN, now, 10).await.unwrap().len(), 1);
        assert!(store.due_shows("other", now, 10).await.unwrap().is_empty());
        assert!(store
            .stores_with_due_shows(now)
            .await
            .unwrap()
            .contains(PLUGIN));

        let later = now.trunc_subsecs(6) + Duration::hours(3);
        store
            .fail_show_read(&one.id, ShowProblem::NotFound, later)
            .await
            .unwrap();
        store
            .fail_show_read(&one.id, ShowProblem::SignIn, later)
            .await
            .unwrap();
        let failed = store.followed_show(&one.id).await.unwrap().unwrap();
        assert_eq!(
            (failed.failures, failed.problem),
            (2, Some(ShowProblem::SignIn))
        );
        assert_eq!(failed.next_check_at, later);
        assert!(store.due_shows(PLUGIN, now, 10).await.unwrap().is_empty());

        store
            .finish_show_read(
                &one.id,
                &ShowRead {
                    title: Some("Night Desk, renamed"),
                    website: Some("https://example.org/night-desk"),
                    token: "t1",
                    next_check_at: now,
                    ended: true,
                },
            )
            .await
            .unwrap();
        let read = store.followed_show(&one.id).await.unwrap().unwrap();
        assert_eq!((read.failures, read.problem, read.ended), (0, None, true));
        assert_eq!(read.title, "Night Desk, renamed");
        assert_eq!(read.token, "t1");
        assert!(read.checked_at.is_some());

        store
            .defer_show(&one.id, now + Duration::hours(1))
            .await
            .unwrap();
        assert!(store.due_shows(PLUGIN, now, 10).await.unwrap().is_empty());
        store.defer_show(&one.id, now).await.unwrap();
        assert!(store.remove_show_follow(&me, &one.id).await.unwrap());
        assert!(!store.remove_show_follow(&me, &one.id).await.unwrap());
        assert!(store.due_shows(PLUGIN, now, 10).await.unwrap().is_empty());
        assert!(store.followed_show(&one.id).await.unwrap().is_some());
    }
}

/// A follow keeps what a change leaves out, and each person has their own.
#[tokio::test]
async fn a_follow_is_each_persons_own() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let one = show(&store, "show-1", Utc::now()).await;
        let (ana, ben) = (DiscoverSubject::User(1), DiscoverSubject::Portal(7));
        let (follow, before) = store
            .set_show_follow(&ana, Some(1), &one.id, ShowFollowChoice::default())
            .await
            .unwrap();
        assert_eq!(before, None);
        assert_eq!(
            (follow.notify, follow.downloads),
            (true, EpisodeDownloads::New)
        );
        let quiet = ShowFollowChoice {
            notify: Some(false),
            downloads: None,
        };
        store
            .set_show_follow(&ana, None, &one.id, quiet)
            .await
            .unwrap();
        let picks = ShowFollowChoice {
            notify: None,
            downloads: Some(EpisodeDownloads::None),
        };
        let (follow, before) = store
            .set_show_follow(&ana, None, &one.id, picks)
            .await
            .unwrap();
        assert_eq!(before.map(|f| f.downloads), Some(EpisodeDownloads::New));
        assert_eq!(
            (follow.notify, follow.downloads, follow.identity_id),
            (false, EpisodeDownloads::None, Some(1))
        );
        store
            .set_show_follow(&ben, Some(7), &one.id, ShowFollowChoice::default())
            .await
            .unwrap();
        assert_eq!(store.show_followers(&one.id).await.unwrap().len(), 2);
        let mine = store.shows_followed_by(&ana).await.unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].1.downloads, EpisodeDownloads::None);
    }
}

/// One person cannot follow without end.
#[tokio::test]
async fn follows_are_capped() {
    let store = store_under(Profile::Minimum).await;
    let me = DiscoverSubject::User(1);
    let now = Utc::now();
    let last = show(&store, "last", now).await;
    let first = show(&store, "show-0", now).await;
    store
        .set_show_follow(&me, None, &first.id, ShowFollowChoice::default())
        .await
        .unwrap();
    for n in 1..MAX_FOLLOWED_SHOWS {
        let one = store
            .add_followed_show(
                &NewShow {
                    plugin_key: PLUGIN,
                    source: "podcasts",
                    product_id: &format!("show-{n}"),
                    title: "Another",
                    site: "",
                    address: None,
                },
                now,
            )
            .await
            .unwrap();
        store
            .set_show_follow(&me, None, &one.id, ShowFollowChoice::default())
            .await
            .unwrap();
    }
    let refused = store
        .set_show_follow(&me, None, &last.id, ShowFollowChoice::default())
        .await;
    assert!(matches!(refused, Err(LibraryError::Invalid(_))));
    // One already followed can still be changed.
    store
        .set_show_follow(&me, None, &first.id, ShowFollowChoice::default())
        .await
        .unwrap();
}

/// Episodes are added once, changed in place, and read newest first.
#[tokio::test]
async fn episodes_are_written_when_they_change() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let one = show(&store, "show-1", Utc::now()).await;
        let mut page: Vec<ShowEpisode> = (0..120).map(episode).collect();
        page[119].kind = "trailer";
        page[5].published_at = None;
        let added = store.save_show_episodes(&one.id, &page).await.unwrap();
        assert_eq!(added.len(), 120, "{profile:?}");
        let again = store.save_show_episodes(&one.id, &page).await.unwrap();
        assert_eq!(again, Vec::<String>::new(), "{profile:?}");

        page[7].record = "{\"title\":\"Episode 7, corrected\"}".into();
        page.push(episode(200));
        let added = store.save_show_episodes(&one.id, &page).await.unwrap();
        assert_eq!(added, ["ep-200"]);
        let ids = ["ep-7".to_string(), "ep-200".to_string(), "gone".to_string()];
        let read = store.show_episodes(&one.id, &ids).await.unwrap();
        assert_eq!(
            read.iter()
                .map(|e| e.product_id.as_str())
                .collect::<Vec<_>>(),
            ["ep-200", "ep-7"]
        );
        assert!(read[1].record.contains("corrected"));

        let newest = store.newest_show_episodes(&one.id, 3).await.unwrap();
        assert_eq!(
            newest
                .iter()
                .map(|e| e.product_id.as_str())
                .collect::<Vec<_>>(),
            ["ep-200", "ep-118", "ep-117"]
        );
        assert_eq!(
            store.newest_episode_at(&one.id).await.unwrap(),
            episode(200).published_at
        );
    }
}

/// An episode leads to its own store's show and that show's address.
#[tokio::test]
async fn an_episode_leads_to_its_show() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let one = show(&store, "show-1", Utc::now()).await;
        store
            .save_show_episodes(&one.id, &[episode(1)])
            .await
            .unwrap();
        let origin = store
            .origin_of_episode(PLUGIN, "ep-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(origin.show_product_id, "show-1");
        assert_eq!(origin.address.unwrap().as_str(), ADDRESS);
        assert!(store
            .origin_of_episode("another-store", "ep-1")
            .await
            .unwrap()
            .is_none());
        assert!(store
            .origin_of_episode(PLUGIN, "ep-2")
            .await
            .unwrap()
            .is_none());
    }
}

/// Only a listed episode of a show the library has, held and not downloaded,
/// is one still to fetch.
#[tokio::test]
async fn an_episode_is_to_fetch_until_it_is_downloaded() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        assert!(store.stores_with_shows().await.unwrap().is_empty());
        let one = show(&store, "show-1", Utc::now()).await;
        assert_eq!(
            store.stores_with_shows().await.unwrap(),
            [(PLUGIN.to_string(), "podcasts".to_string())].into()
        );
        store
            .scope(PLUGIN, "podcasts")
            .upsert_account("podcasts-library", "us", Some("Podcasts"), true)
            .await
            .unwrap();
        let held = store
            .scope(PLUGIN, "podcasts")
            .upsert_book(&bookclerk_library::NewBook {
                product_id: "ep-1".into(),
                plugin_key: PLUGIN.into(),
                source: "podcasts".into(),
                account_id: "podcasts-library".into(),
                asin: None,
                isbn: None,
                marketplace: "us".into(),
                title: "Episode 1".into(),
                authors: None,
                narrators: None,
                series: None,
                series_index: None,
                series_asin: None,
                purchased_at: None,
                publisher: None,
                length_minutes: None,
                is_abridged: false,
                content_kind: "episode".into(),
                categories: None,
                subtitle: None,
                published_at: None,
            })
            .await
            .unwrap();
        let waits = || store.has_show_episode_to_fetch(PLUGIN, "podcasts-library");
        assert!(!waits().await.unwrap(), "{profile:?}: no show lists it");
        store
            .save_show_episodes(&one.id, &[episode(1)])
            .await
            .unwrap();
        assert!(waits().await.unwrap(), "{profile:?}");
        assert!(!store
            .has_show_episode_to_fetch(PLUGIN, "another-account")
            .await
            .unwrap());
        store
            .set_holding_acquire_status(
                &held.holding_id,
                bookclerk_library::AcquireStatus::Acquired,
                Some("ep-1.mp3"),
                None,
            )
            .await
            .unwrap();
        assert!(!waits().await.unwrap(), "{profile:?}: downloaded");
    }
}
