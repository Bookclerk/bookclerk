//! Reading an integration's listening sessions: what is written, what is
//! left alone, and when the whole history is read again, under every
//! database profile.

use chrono::{DateTime, Utc};

use crate::models::UserRole;
use crate::test_support::{sqlite::memory, Profile};
use crate::{LibraryStore, NewBook, OutsideSession, PlaybackMs};

/// The integration of these tests.
const PROVIDER: &str = "audiobookshelf";

/// Every slot there is.
const ALL: std::ops::Range<i64> = 0..i64::MAX;

/// The edition of a title on the shared store account.
async fn edition(store: &LibraryStore, asin: &str) -> String {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    let record = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap()
}

/// An hour that began at `from`, of which `minutes` were heard.
fn session<'a>(
    user_id: i64,
    edition_id: &'a str,
    id: &'a str,
    from: &str,
    minutes: u64,
) -> OutsideSession<'a> {
    let from: DateTime<Utc> = from.parse().unwrap();
    OutsideSession {
        source: PROVIDER,
        id,
        user_id,
        edition_id,
        started_at: Some(from),
        ended_at: from + chrono::TimeDelta::hours(1),
        listened: PlaybackMs::new(minutes * 60_000).unwrap(),
    }
}

/// A page read again writes only what is new or changed, and a session on
/// another edition or by another listener takes the old one's place.
#[tokio::test]
async fn a_page_read_again_writes_only_what_changed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        let (first, second) = (
            edition(&store, "B0HISTORY1").await,
            edition(&store, "B0HISTORY2").await,
        );
        let ids: Vec<String> = (0..20).map(|n| format!("s-{n}")).collect();
        let page: Vec<OutsideSession<'_>> = ids
            .iter()
            .map(|id| session(user, &first, id, "2026-03-01T10:00:00Z", 30))
            .collect();
        let heard = || async {
            store
                .listening_slots(&[user], ALL)
                .await
                .unwrap()
                .iter()
                .map(|slot| slot.listened_ms / 60_000)
                .sum::<u64>()
        };
        assert_eq!(store.record_history_sessions(&[]).await.unwrap(), 0);
        assert_eq!(
            store.record_history_sessions(&page).await.unwrap(),
            20,
            "{name}"
        );
        assert_eq!(heard().await, 600, "{name}");
        assert_eq!(
            store.record_history_sessions(&page).await.unwrap(),
            0,
            "{name}: nothing changed"
        );

        let mut changed = page.clone();
        changed[3] = session(user, &first, &ids[3], "2026-03-01T10:00:00Z", 45);
        changed[4] = session(user, &second, &ids[4], "2026-03-01T10:00:00Z", 30);
        changed[5] = session(user, &first, &ids[5], "2026-03-01T12:00:00Z", 30);
        changed[6] = session(user, &first, &ids[6], "2026-03-01T10:00:00Z", 0);
        assert_eq!(
            store.record_history_sessions(&changed).await.unwrap(),
            4,
            "{name}"
        );
        assert_eq!(heard().await, 585, "{name}: longer by 15, less one of 30");
        assert_eq!(
            store.record_history_sessions(&changed).await.unwrap(),
            0,
            "{name}"
        );
    }
}

/// The plugin's mark is kept between passes until somebody is linked,
/// which reads the whole history again.
#[tokio::test]
async fn the_mark_holds_until_someone_is_linked_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        store
            .upsert_portal_identity(PROVIDER, "abs-1", Some("Riley"))
            .await
            .unwrap();
        store
            .upsert_portal_identity("elsewhere", "abs-9", Some("Kim"))
            .await
            .unwrap();
        let people = store.listening_history_people(PROVIDER).await.unwrap();
        assert_eq!(
            people.patrons.keys().collect::<Vec<_>>(),
            ["abs-1"],
            "{name}"
        );

        let read = store
            .listening_history_read(PROVIDER, &people)
            .await
            .unwrap();
        assert_eq!(read.cursor, "", "{name}: from the beginning");
        let read = read.after("page-2".into());
        store
            .save_listening_history_read(PROVIDER, &read)
            .await
            .unwrap();
        let again = store
            .listening_history_read(PROVIDER, &people)
            .await
            .unwrap();
        assert_eq!(again, read, "{name}");
        let other = store
            .listening_history_read("elsewhere", &people)
            .await
            .unwrap();
        assert_eq!(other.cursor, "", "{name}: each keeps its own");

        store
            .upsert_portal_identity(PROVIDER, "abs-2", Some("Sam"))
            .await
            .unwrap();
        let more = store.listening_history_people(PROVIDER).await.unwrap();
        assert_ne!(more, people, "{name}");
        let read = store.listening_history_read(PROVIDER, &more).await.unwrap();
        assert_eq!(read.cursor, "", "{name}: Sam's sessions were passed over");
    }
}
