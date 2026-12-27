//! What the library holds and how patrons use it, as the stats count it,
//! under every database profile.

use chrono::{DateTime, TimeDelta, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use crate::entities::{expressions, series, series_entries};
use crate::models::UserRole;
use crate::store::{LibraryStore, UserBookFields};
use crate::test_support::{sqlite::memory, Profile};
use crate::{
    FieldEdit, NewBook, NewPlaybackSession, PlaybackMs, PlaybackSession, PlaybackSync, PlayedCopy,
    PlayerKind, Review, UserStateEdit, WorkFacet, WorkScope,
};

/// Saves a title by `author` on the shared account and answers its edition
/// and work, with the page index brought up to date.
async fn title(
    store: &LibraryStore,
    asin: &str,
    author: &str,
    change: impl FnOnce(&mut NewBook),
) -> (String, String) {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut book = NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    book.authors = Some(author.into());
    change(&mut book);
    let record = store.upsert_book(&book).await.unwrap();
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
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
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

/// The first moment of `day`.
fn on(day: &str) -> DateTime<Utc> {
    format!("{day}T00:00:00Z").parse().unwrap()
}

/// The library without the books of `author`.
async fn without(store: &LibraryStore, work: &str) -> WorkScope {
    let authors = store
        .facet_values_of_works(&[work.to_owned()], WorkFacet::Author)
        .await
        .unwrap();
    WorkScope {
        exclude: vec![(WorkFacet::Author, authors[0].key.clone())],
        ..WorkScope::default()
    }
}

/// Opens a session of `user` on `edition` and reports `minutes` into it.
async fn play(store: &LibraryStore, user: i64, edition: &str, minutes: u64) -> PlaybackSession {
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
            client_name: "web",
            language: None,
            default_language: None,
            start: None,
        })
        .await
        .unwrap();
    report(store, &session, minutes, false).await;
    session
}

/// Reports `minutes` into `session`, and closes it when `close`.
async fn report(store: &LibraryStore, session: &PlaybackSession, minutes: u64, close: bool) {
    store
        .sync_playback_session(
            session,
            None,
            &PlaybackSync {
                position: PlaybackMs::new(minutes * 60_000).unwrap(),
                listened: PlaybackMs::new(minutes * 60_000).unwrap(),
                duration: None,
                close,
            },
        )
        .await
        .unwrap()
        .unwrap();
}

/// Every held work is counted once, with its first year and its minutes,
/// and only inside the reader's scope.
#[tokio::test]
async fn the_shelf_counts_what_a_reader_may_see_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        assert!(store.shelf_works(None).await.unwrap().is_empty(), "{name}");
        let (_, long) = title(&store, "B0SHELF001", "Ann Author", |book| {
            book.length_minutes = Some(600);
            book.published_at = Some(on("2019-05-01"));
            book.narrators = Some("Nell Reader, Tom Voice".into());
        })
        .await;
        let (_, plain) = title(&store, "B0SHELF002", "Bob Writer", |_| {}).await;
        // More than one page of a small database's answers.
        for n in 3..12 {
            title(&store, &format!("B0SHELF{n:03}"), "Cy Scribe", |_| {}).await;
        }

        let shelf = store.shelf_works(None).await.unwrap();
        assert_eq!(shelf.len(), 11, "{name}");
        assert!(
            shelf
                .windows(2)
                .all(|pair| pair[0].work_id < pair[1].work_id),
            "{name}"
        );
        let of = |id: &str| shelf.iter().find(|work| work.work_id == id).unwrap();
        assert_eq!(of(&long).length_minutes, Some(600), "{name}");
        assert_eq!(of(&long).published_year, Some(2019), "{name}");
        assert_eq!(of(&plain).length_minutes, None, "{name}");
        assert_eq!(of(&plain).published_year, None, "{name}");
        assert!(
            DateTime::parse_from_rfc3339(&of(&plain).added_at).is_ok(),
            "{name}"
        );

        let scope = without(&store, &long).await;
        let shelf = store.shelf_works(Some(&scope)).await.unwrap();
        assert_eq!(shelf.len(), 10, "{name}");
        assert!(shelf.iter().all(|work| work.work_id != long), "{name}");

        let mut narrators: Vec<String> = store
            .facet_values_of_works(&[long.clone(), plain.clone()], WorkFacet::Narrator)
            .await
            .unwrap()
            .into_iter()
            .inspect(|value| assert_eq!(value.work_id, long, "{name}"))
            .map(|value| value.value)
            .collect();
        narrators.sort();
        assert_eq!(narrators, ["Nell Reader", "Tom Voice"], "{name}");
        assert!(
            store
                .facet_values_of_works(&[], WorkFacet::Author)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

/// A series is begun while it has entries the reader does not see held, the
/// nearly complete ones first.
#[tokio::test]
async fn begun_series_come_nearest_to_complete_first_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let mut hidden = String::new();
        // Three of a trilogy, one of them by the hidden author; one of
        // three of another; one complete pair.
        for (n, series, author) in [
            (1, "Near", "Ann Author"),
            (2, "Near", "Ann Author"),
            (3, "Near", "Hidden Hand"),
            (4, "Far", "Ann Author"),
            (5, "Far", "Hidden Hand"),
            (6, "Far", "Hidden Hand"),
            (7, "Whole", "Ann Author"),
            (8, "Whole", "Ann Author"),
        ] {
            let (_, work) = title(&store, &format!("B0SERIES{n:02}"), author, |book| {
                book.series = Some(series.into());
                book.series_asin = Some(format!("B0{}", series.to_uppercase()));
                book.series_index = Some(n.to_string());
            })
            .await;
            if author == "Hidden Hand" {
                hidden = work;
            }
        }
        assert!(
            store.series_begun(None).await.unwrap().is_empty(),
            "{name}: all of them are held"
        );
        let scope = without(&store, &hidden).await;
        let begun = store.series_begun(Some(&scope)).await.unwrap();
        let names: Vec<String> = {
            let books = store.series_books(&begun).await.unwrap();
            begun
                .iter()
                .filter_map(|id| books.iter().find(|book| book.series.id == *id))
                .map(|book| book.series.name.clone())
                .collect()
        };
        assert_eq!(names, ["Near", "Far"], "{name}");
        // One of the pair is held only as a dramatisation: neither kind of
        // recording need be whole, so its books are counted.
        let whole = series::Entity::find()
            .filter(series::Column::Name.eq("Whole"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let of_it = series_entries::Entity::find()
            .filter(series_entries::Column::SeriesId.eq(whole.id.as_str()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        expressions::Entity::update_many()
            .col_expr(expressions::Column::Kind, "dramatisation".into())
            .filter(expressions::Column::WorkId.eq(of_it.work_id))
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(
            store.series_begun(None).await.unwrap(),
            [whole.id],
            "{name}"
        );
    }
}

/// Only an open session whose player still reports is playing, one per
/// patron, and only for the patrons asked about.
#[tokio::test]
async fn playing_now_is_the_latest_open_session_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (first, _) = title(&store, "B0PLAYING1", "Ann Author", |_| {}).await;
        let (second, _) = title(&store, "B0PLAYING2", "Ann Author", |_| {}).await;
        let (riley, sam) = (member(&store, "Riley").await, member(&store, "Sam").await);
        let now = Utc::now();
        let (day, minute) = (now - TimeDelta::days(1), now - TimeDelta::minutes(5));
        play(&store, riley, &first, 3).await;
        play(&store, riley, &second, 7).await;
        let closed = play(&store, sam, &first, 5).await;

        let playing = store.playing_now(&[riley, sam], day, minute).await.unwrap();
        assert_eq!(playing.len(), 2, "{name}");
        let of = |user| playing.iter().find(|session| session.user_id == user);
        assert_eq!(of(riley).unwrap().edition_id, second, "{name}");
        assert_eq!(of(riley).unwrap().position.get(), 7 * 60_000, "{name}");
        assert_eq!(of(riley).unwrap().language, None, "{name}");

        report(&store, &closed, 6, true).await;
        let playing = store.playing_now(&[riley, sam], day, minute).await.unwrap();
        assert_eq!(playing.len(), 1, "{name}: a closed session is over");
        assert!(
            store
                .playing_now(&[sam], day, minute)
                .await
                .unwrap()
                .is_empty()
                && store
                    .playing_now(&[], day, minute)
                    .await
                    .unwrap()
                    .is_empty(),
            "{name}"
        );
        let later = Utc::now() + TimeDelta::minutes(1);
        assert!(
            store
                .playing_now(&[riley], day, later)
                .await
                .unwrap()
                .is_empty()
                && store
                    .playing_now(&[riley], later, minute)
                    .await
                    .unwrap()
                    .is_empty(),
            "{name}: a player that went quiet, and a session from before"
        );

        let places = store.places_since(&[riley, sam], day).await.unwrap();
        assert_eq!(places.len(), 3, "{name}");
        let places = store.places_since(&[sam], day).await.unwrap();
        assert_eq!(places.len(), 1, "{name}");
        assert_eq!(places[0].edition_id, first, "{name}");
        assert_eq!(places[0].furthest.get(), 6 * 60_000, "{name}");
        assert!(!places[0].is_finished, "{name}");
        assert!(
            store
                .places_since(&[riley], later)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

/// Only given ratings are answered, of the patrons asked about, each once
/// however often a patron is named.
#[tokio::test]
async fn ratings_are_the_ones_patrons_gave_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (_, first) = title(&store, "B0RATED001", "Ann Author", |_| {}).await;
        let (_, second) = title(&store, "B0RATED002", "Ann Author", |_| {}).await;
        let (riley, sam) = (member(&store, "Riley").await, member(&store, "Sam").await);
        let rate = |stars| UserBookFields {
            rating_overall: Some(stars),
            ..UserBookFields::default()
        };
        for (user, work, fields) in [
            (riley, &first, rate(4.5)),
            (sam, &first, rate(3.0)),
            (sam, &second, rate(0.0)),
            (
                riley,
                &second,
                UserBookFields {
                    is_finished: Some(true),
                    ..UserBookFields::default()
                },
            ),
        ] {
            store
                .set_user_title_state(user, work, &fields)
                .await
                .unwrap();
        }
        let mut ratings = store.ratings_by(&[riley, sam, riley]).await.unwrap();
        ratings.sort_by_key(|rating| rating.user_id);
        let shown: Vec<(i64, &str, f64)> = ratings
            .iter()
            .map(|rating| (rating.user_id, rating.work_id.as_str(), rating.rating))
            .collect();
        assert_eq!(
            shown,
            [(riley, first.as_str(), 4.5), (sam, first.as_str(), 3.0)],
            "{name}"
        );
        assert_eq!(store.ratings_by(&[sam]).await.unwrap().len(), 1, "{name}");
        assert!(store.ratings_by(&[]).await.unwrap().is_empty(), "{name}");
    }
}

/// Only written reviews are told, by the patrons asked about and from the
/// time asked for on.
#[tokio::test]
async fn written_reviews_are_told_and_stars_alone_are_not() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let (_, first) = title(&store, "B0REVIEW01", "Ann Author", |_| {}).await;
        let (_, second) = title(&store, "B0REVIEW02", "Bob Writer", |_| {}).await;
        let riley = member(&store, "Riley").await;
        let sam = member(&store, "Sam").await;
        let review = Review {
            title: None,
            text: "Kept me awake.".into(),
        };
        for user in [riley, sam] {
            store
                .write_user_review(user, &first, Some(&review), None)
                .await
                .unwrap();
        }
        store
            .edit_user_title_state(
                riley,
                &second,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(4.0),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();

        let since = Utc::now() - TimeDelta::hours(1);
        let told = store.reviews_since(&[riley], since).await.unwrap();
        assert_eq!(told.len(), 1, "{profile:?}: {told:?}");
        assert_eq!(told[0].user_id, riley, "{profile:?}");
        assert_eq!(told[0].work_id, first, "{profile:?}");
        assert!(told[0].written_at >= since, "{profile:?}");
        let both = store.reviews_since(&[riley, sam], since).await.unwrap();
        assert_eq!(both.len(), 2, "{profile:?}");
        let later = Utc::now() + TimeDelta::hours(1);
        let none = store.reviews_since(&[riley, sam], later).await.unwrap();
        assert_eq!(none, [], "{profile:?}");
        let nobody = store.reviews_since(&[], since).await.unwrap();
        assert_eq!(nobody, [], "{profile:?}");
    }
}
