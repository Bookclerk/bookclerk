//! What a person put up next and where they listened, under every database
//! profile.

use crate::models::UserRole;
use crate::store::LibraryStore;
use crate::store_support::{changed_topics, live_revisions, LiveTopic};
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    NewBook, NewPlaybackSession, PlaybackMs, PlaybackSync, PlayedCopy, PlayerKind, MAX_QUEUED_WORKS,
};

/// Saves a title sold as `asin` and answers its edition and work.
async fn title(store: &LibraryStore, asin: &str) -> (String, String) {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    let holding = store.upsert_book(&book).await.unwrap().holding_id;
    let edition = store.edition_of_holding(&holding).await.unwrap().unwrap();
    let work = store.work_of_holding(&holding).await.unwrap().unwrap();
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

#[tokio::test]
async fn a_queue_is_replaced_whole_and_kept_per_person_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (riley, sam) = (member(&store, "Riley").await, member(&store, "Sam").await);
        let (_, one) = title(&store, "B0QUEUE001").await;
        let (_, two) = title(&store, "B0QUEUE002").await;
        assert!(
            store.playback_queue(riley).await.unwrap().is_empty(),
            "{name}"
        );

        let before = live_revisions(&store).await.unwrap();
        let unknown = "no-such-work".to_string();
        store
            .set_playback_queue(riley, &[two.clone(), unknown, one.clone()])
            .await
            .unwrap();
        assert_eq!(
            changed_topics(&before, &live_revisions(&store).await.unwrap()),
            vec![LiveTopic::Playback],
            "{name}: the other pages are told"
        );
        assert_eq!(
            store.playback_queue(riley).await.unwrap(),
            [two.clone(), one.clone()],
            "{name}: in order, without the unknown book"
        );
        assert!(
            store.playback_queue(sam).await.unwrap().is_empty(),
            "{name}: each their own"
        );

        // Moved, then shortened.
        store
            .set_playback_queue(riley, &[one.clone(), two.clone()])
            .await
            .unwrap();
        assert_eq!(
            store.playback_queue(riley).await.unwrap(),
            [one.clone(), two.clone()],
            "{name}"
        );
        store
            .set_playback_queue(riley, std::slice::from_ref(&two))
            .await
            .unwrap();
        assert_eq!(
            store.playback_queue(riley).await.unwrap(),
            std::slice::from_ref(&two),
            "{name}"
        );

        // A deleted person leaves no queue behind; the others keep theirs.
        store
            .set_playback_queue(sam, std::slice::from_ref(&one))
            .await
            .unwrap();
        store.delete_user(riley).await.unwrap();
        assert!(
            store.playback_queue(riley).await.unwrap().is_empty(),
            "{name}"
        );
        assert_eq!(store.playback_queue(sam).await.unwrap(), [one], "{name}");
    }
}

#[tokio::test]
async fn a_queue_holds_no_more_than_its_limit() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let user = member(&store, "Riley").await;
    let mut works = Vec::new();
    for index in 0..=MAX_QUEUED_WORKS {
        works.push(title(&store, &format!("B0LONG{index:04}")).await.1);
    }
    store.set_playback_queue(user, &works).await.unwrap();
    assert_eq!(
        store.playback_queue(user).await.unwrap(),
        works[..MAX_QUEUED_WORKS]
    );
}

#[tokio::test]
async fn the_history_holds_what_was_heard_the_latest_first_under_every_profile() {
    let ms = |ms| PlaybackMs::new(ms).expect("in range");
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (riley, sam) = (member(&store, "Riley").await, member(&store, "Sam").await);
        let (edition, _) = title(&store, "B0HISTORY1").await;
        let (other, _) = title(&store, "B0HISTORY2").await;
        let mut heard = Vec::new();
        for (user, edition, position, listened) in [
            (riley, &edition, 60_000, 60_000),
            // Loaded, but never played.
            (riley, &edition, 60_000, 0),
            (riley, &edition, 90_000, 30_000),
            (riley, &other, 10_000, 10_000),
            (sam, &edition, 20_000, 20_000),
        ] {
            let session = store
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
                    client_name: "Web (Firefox)",
                    language: None,
                    default_language: None,
                    start: Some(ms(0)),
                })
                .await
                .unwrap();
            store
                .sync_playback_session(
                    &session,
                    None,
                    &PlaybackSync {
                        position: ms(position),
                        listened: ms(listened),
                        duration: None,
                        close: true,
                    },
                )
                .await
                .unwrap()
                .unwrap();
            heard.push(session.id);
        }
        let found = |limit| {
            let (store, edition) = (&store, &edition);
            async move {
                store
                    .listening_history(riley, edition, limit)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|session| (session.id, session.position.get()))
                    .collect::<Vec<_>>()
            }
        };
        let latest = (heard[2].clone(), 90_000);
        assert_eq!(
            found(10).await,
            [latest.clone(), (heard[0].clone(), 60_000)],
            "{name}"
        );
        assert_eq!(found(1).await, [latest], "{name}: at most what was asked");
    }
}
