use std::collections::{BTreeMap, BTreeSet};

use bookclerk_resolve as resolve;

use super::*;
use crate::store::entity_pages::{EntityRef, SeriesEntryRow, SeriesPlace};
use crate::store::recording_tracks::{RecordingKind, RecordingTrack, WorkRecording};
use crate::test_support::{sqlite::memory, Profile};
use crate::{series_tracks, sort_entries, NewBook, SeriesBooks, SeriesCount};

/// One book of a series under test: its title, its place, whether it is
/// held, and when it comes out.
struct Row(
    &'static str,
    Option<&'static str>,
    bool,
    Option<&'static str>,
);

/// The Empyrean with `rows`, all narrated in English.
fn empyrean(rows: &[Row]) -> SeriesBooks {
    let mut recordings = BTreeMap::new();
    let entries: Vec<SeriesEntryRow> = rows
        .iter()
        .enumerate()
        .map(|(n, Row(title, place, held, out))| {
            let work_id = format!("w{n}");
            recordings.insert(
                work_id.clone(),
                vec![WorkRecording {
                    expression_id: format!("x{n}"),
                    track: Some(RecordingTrack {
                        kind: RecordingKind::Narration,
                        abridged: false,
                        language: Some("en".into()),
                    }),
                    held: *held,
                    listing_ids: vec![format!("l{n}")],
                    titles: vec![(*title).into()],
                    published_at: out.map(str::to_string),
                    evidence: BTreeSet::new(),
                    kind: Some(bookclerk_resolve::ExpressionKind::Narration),
                    media: BTreeSet::from([bookclerk_resolve::MediaKind::Audio]),
                }],
            );
            SeriesEntryRow {
                work_id,
                places: BTreeMap::from([(
                    "en".to_string(),
                    SeriesPlace {
                        position: place.map(str::to_string),
                        sort_position: place.and_then(|place| place.parse().ok()),
                    },
                )]),
            }
        })
        .collect();
    SeriesBooks {
        series: EntityRef {
            id: "s".into(),
            name: "The Empyrean".into(),
        },
        tracks: series_tracks(&entries, &recordings),
        entries,
        authors: BTreeMap::new(),
    }
}

/// `(held, books)` of `rows` on 26 December 2026.
fn counted(rows: &[Row]) -> (usize, usize) {
    let series = empyrean(rows);
    let count = series.count(&series.tracks[0], None, "2026-12-26");
    (count.held, count.books)
}

#[test]
fn copies_box_sets_and_books_to_come_are_no_books_of_their_own() {
    let first = Row("Fourth Wing", Some("1"), true, Some("2023-05-02"));
    assert_eq!(counted(&[first]), (1, 1));
    // Two stores' copies of one book, one of them held.
    assert_eq!(
        counted(&[
            Row("Fourth Wing", Some("1"), true, None),
            Row("Fourth Wing: The Empyrean, Book 1", Some("1"), false, None),
            Row("Iron Flame", Some("2"), false, None),
        ]),
        (1, 2)
    );
    // Another book at the same place is another book.
    assert_eq!(
        counted(&[
            Row("Fourth Wing", Some("1"), true, None),
            Row("The Companion", Some("1"), false, None),
        ]),
        (1, 2)
    );
    // A title that fits two books is a copy of one, in whatever order.
    let bare = || Row("Star Wars", Some("1"), false, None);
    let first = || Row("Star Wars: Alliances", Some("1"), true, None);
    let second = || Row("Star Wars: Treason", Some("1"), false, None);
    assert_eq!(counted(&[bare(), first(), second()]), (1, 2));
    assert_eq!(counted(&[first(), second(), bare()]), (1, 2));
    // Held, it is the one held already, whichever comes first; it is one of
    // the two when the library has neither otherwise.
    let bare = || Row("Star Wars", Some("1"), true, None);
    for held in [false, true] {
        let first = || Row("Star Wars: Alliances", Some("1"), false, None);
        let second = || Row("Star Wars: Treason", Some("1"), held, None);
        assert_eq!(counted(&[first(), second(), bare()]), (1, 2));
        assert_eq!(counted(&[second(), bare(), first()]), (1, 2));
    }
    // An announced book counts once it is held.
    let announced = |held| {
        counted(&[
            Row("Fourth Wing", Some("1"), true, None),
            Row("Untitled", Some("4"), held, Some("2027-06-01T00:00:00Z")),
        ])
    };
    assert_eq!(announced(false), (1, 1));
    assert_eq!(announced(true), (2, 2));
    // A held box set holds the books it names, and is none itself.
    assert_eq!(
        counted(&[
            Row("Fourth Wing", Some("1"), false, None),
            Row("Iron Flame", Some("2"), false, None),
            Row("Onyx Storm", Some("3"), false, None),
            Row("The Empyrean Box Set", Some("1-2"), true, None),
        ]),
        (2, 3)
    );
    // One that lists its books holds no other between them.
    assert_eq!(
        counted(&[
            Row("Fourth Wing", Some("1"), false, None),
            Row("Iron Flame", Some("2"), false, None),
            Row("Onyx Storm", Some("3"), false, None),
            Row("The Empyrean Box Set", Some("1 & 3"), true, None),
        ]),
        (2, 3)
    );
    // Nor does a run hold a story between two of its books.
    assert_eq!(
        counted(&[
            Row("Fourth Wing", Some("1"), false, None),
            Row("A Tale Between", Some("1.5"), false, None),
            Row("Iron Flame", Some("2"), false, None),
            Row("The Empyrean Box Set", Some("1-2"), true, None),
        ]),
        (2, 3)
    );
    // Of two books at one place it holds one: the one held already, if any,
    // and no more for a second set.
    for (first, second) in [(false, false), (true, false), (false, true)] {
        let mut rows = vec![
            Row("Journey", Some("1"), first, None),
            Row("The Companion", Some("1"), second, None),
            Row("Iron Flame", Some("2"), false, None),
            Row("The Empyrean Box Set", Some("1-2"), true, None),
        ];
        assert_eq!(counted(&rows), (2, 3));
        rows.push(Row("The Empyrean Box Set, Again", Some("1-2"), true, None));
        assert_eq!(counted(&rows), (2, 3));
    }
    // One holds its books also when no store sells them on their own; two
    // sets of one book hold it once.
    let sets = [
        Row("Onyx Storm", Some("3"), false, None),
        Row("Book Four", Some("4"), false, None),
        Row("The Empyrean Box Set", Some("1-3"), true, None),
        Row("The Empyrean Box Set, Again", Some("1-2"), true, None),
    ];
    assert_eq!(counted(&sets), (3, 4));
    assert_eq!(counted(&sets[1..]), (3, 4));
    // Sold only as box sets, the sets are what there is to have.
    assert_eq!(
        counted(&[
            Row("The Empyrean Box Set", Some("1-2"), true, None),
            Row("The Empyrean Box Set 2", Some("3-4"), false, None),
        ]),
        (1, 2)
    );
    // Two stores' copies of a set are one, and a set inside a held one is
    // nothing more to have; a longer one is.
    let copy = |place, held| Row("The Empyrean: Books", Some(place), held, None);
    assert_eq!(
        counted(&[
            Row("The Empyrean Box Set", Some("1-3"), true, None),
            copy("1-3", false),
            copy("1-2", false),
        ]),
        (1, 1)
    );
    assert_eq!(counted(&[copy("1-3", true), copy("1-5", false)]), (1, 2));
    // Without places the title tells them apart.
    let unplaced = |title, held| Row(title, None, held, None);
    assert_eq!(
        counted(&[
            unplaced("The Empyrean Box Set", true),
            unplaced("The Empyrean Box Set", false),
            unplaced("The Second Box Set", false),
        ]),
        (1, 2)
    );
    // A set that is not out yet is none of them.
    assert_eq!(
        counted(&[
            Row("The Empyrean Box Set", Some("1-2"), true, None),
            Row(
                "The Empyrean Box Set 2",
                Some("3-4"),
                false,
                Some("2027-06-01")
            ),
        ]),
        (1, 1)
    );
    // Books without a number are each their own.
    assert_eq!(
        counted(&[
            Row("Violet", None, true, None),
            Row("Xaden", None, false, None),
        ]),
        (1, 2)
    );
}

/// A work joined from two copies is the book its fuller title names,
/// whichever recording comes first.
#[test]
fn every_title_of_a_work_tells_what_book_it_is() {
    for own in [["Journey", "Journey: Dawn"], ["Journey: Dawn", "Journey"]] {
        let mut series = empyrean(&[
            Row("Journey", Some("1"), true, None),
            Row("Journey: Dusk", Some("1"), false, None),
            Row("Journey (Dawn)", Some("1"), false, None),
        ]);
        let track = &mut series.tracks[0];
        track.works.get_mut("w0").unwrap().titles = own.map(String::from).to_vec();
        let track = track.clone();
        let count = series.count(&track, None, "2026-12-26");
        assert_eq!(count, SeriesCount { held: 1, books: 2 });
        assert_eq!(series.lacking(&track, None, "2026-12-26"), [["w1"]]);
    }
    // One listing of it is of a box set too.
    let series = empyrean(&[
        Row("Journey", Some("1"), true, None),
        Row("Journey", Some("1"), false, None),
    ]);
    let mut track = series.tracks[0].clone();
    let titles = &mut track.works.get_mut("w0").unwrap().titles;
    titles.push("Journey (Books 1-3)".into());
    let count = series.count(&track, None, "2026-12-26");
    assert_eq!(count, SeriesCount { held: 1, books: 1 });
}

/// Two books of one title at one place are one only when an author is.
#[test]
fn books_of_one_title_by_two_authors_are_two() {
    let mut series = empyrean(&[
        Row("Collected Poems", Some("1"), true, None),
        Row("Collected Poems", Some("1"), false, None),
    ]);
    let count = |series: &SeriesBooks| series.count(&series.tracks[0], None, "2026-12-26");
    let by = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(count(&series), SeriesCount { held: 1, books: 1 });
    series.authors = BTreeMap::from([
        ("w0".to_string(), by(&["ann lee"])),
        ("w1".to_string(), by(&["jo fox"])),
    ]);
    assert_eq!(count(&series), SeriesCount { held: 1, books: 2 });
    series
        .authors
        .insert("w1".to_string(), by(&["ann lee", "jo fox"]));
    assert_eq!(count(&series), SeriesCount { held: 1, books: 1 });
}

/// What is missing is one book for all its copies, and none that a held box
/// set contains.
#[test]
fn the_books_lacking_are_those_not_counted_as_held() {
    let lacking = |rows: &[Row]| {
        let series = empyrean(rows);
        let track = &series.tracks[0];
        let count = series.count(track, None, "2026-12-26");
        let lacking = series.lacking(track, None, "2026-12-26");
        assert_eq!(lacking.len(), count.books - count.held);
        lacking
    };
    let set = |held| Row("The Empyrean Box Set", Some("1-2"), held, None);
    let books = |held| {
        [
            Row("Fourth Wing", Some("1"), false, None),
            Row("Iron Flame", Some("2"), false, None),
            Row("Onyx Storm", Some("3"), false, None),
            Row("Onyx Storm: The Empyrean, Book 3", Some("3"), false, None),
            Row("Untitled", Some("4"), false, Some("2027-06-01")),
            set(held),
        ]
    };
    assert_eq!(lacking(&books(true)), [["w3", "w2"]]);
    assert_eq!(lacking(&books(false)).len(), 3);
    assert!(lacking(&[set(true)]).is_empty());
    assert_eq!(lacking(&[set(false)]), [["w0"]]);
    assert_eq!(lacking(&[set(false), set(false)]), [["w0", "w1"]]);
    assert!(lacking(&[set(true), set(false)]).is_empty());
}

/// A translation split in two shifts the numbers after it: each language's
/// books are placed and counted by its own.
#[test]
fn each_language_numbers_the_series_its_own_way() {
    let mut series = empyrean(&[
        Row("Fourth Wing", Some("1"), false, None),
        Row("Iron Flame", Some("2"), false, None),
        Row("The Empyrean Box Set", Some("1-2"), true, None),
    ]);
    // In German the first two trade places and the second stands past the
    // box set's.
    for (entry, place) in series.entries.iter_mut().zip(["3", "1", "1-2"]) {
        entry.places.insert(
            "de".into(),
            SeriesPlace {
                position: Some(place.into()),
                sort_position: place.parse().ok(),
            },
        );
    }
    let english = series.tracks[0].clone();
    let mut german = english.clone();
    german.track.language = Some("de".into());
    let count = |track| series.count(track, None, "2026-12-26");
    assert_eq!(count(&english), SeriesCount { held: 2, books: 2 });
    // The German set's second book is one that is not sold on its own.
    assert_eq!(count(&german), SeriesCount { held: 2, books: 3 });
    let order = |language| {
        let mut entries = series.entries.clone();
        sort_entries(&mut entries, language);
        entries
            .into_iter()
            .take(2)
            .map(|entry| entry.work_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(Some("en")), ["w0", "w1"]);
    assert_eq!(order(Some("de")), ["w1", "w0"]);
}

#[test]
fn a_reader_is_told_of_the_books_they_may_see() {
    let series = empyrean(&[
        Row("Fourth Wing", Some("1"), true, None),
        Row("Iron Flame", Some("2"), true, None),
        Row("Onyx Storm", Some("3"), false, None),
    ]);
    let seen = BTreeSet::from(["w0".to_string(), "w2".to_string()]);
    assert_eq!(
        series.count(&series.tracks[0], Some(&seen), "2026-12-26"),
        SeriesCount { held: 1, books: 2 }
    );
}

/// *James* in English in no series, or in Spanish in the publisher's.
fn james(product: &str, language: &str, series: Option<&str>) -> resolve::Listing {
    resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some(language.into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: "James".into(),
        credits: vec![("Percival Everett".into(), resolve::CreditRole::Author, None)],
        series: series
            .map(|name| (name.to_string(), None))
            .into_iter()
            .collect(),
        ..resolve::ListingDraft::default()
    })
    .unwrap()
}

/// A series of translations is shown with the translation alone.
#[tokio::test]
async fn a_series_belongs_to_the_recordings_in_its_language() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store: LibraryStore = memory(profile).await.into_store();
        let es = store
            .record_catalog_listing(&james("B0JAMESES1", "es", Some("Novela")))
            .await
            .unwrap();
        store
            .record_catalog_listing(&james("B0JAMESEN1", "en", None))
            .await
            .unwrap();
        let work = store
            .work_of_edition(&es.listing.edition_id)
            .await
            .unwrap()
            .unwrap();
        let one = [work.clone()];
        let series = |languages: Option<&'static str>| {
            let (store, one) = (store.clone(), one.clone());
            async move {
                let languages = languages.map(|code| BTreeSet::from([code.to_string()]));
                store
                    .series_of_works(&one, languages.as_ref())
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|series| series.entity.name)
                    .collect::<Vec<_>>()
            }
        };
        // Nobody holds it: a reader of English is not told of the Spanish
        // edition's series, a reader of Spanish or of anything is.
        assert!(series(Some("en")).await.is_empty(), "{name}");
        assert_eq!(series(Some("es")).await, ["Novela"], "{name}");
        assert_eq!(series(Some("fr")).await, ["Novela"], "{name}");
        assert_eq!(series(None).await, ["Novela"], "{name}");
        let id = store.series_of_works(&one, None).await.unwrap()[0]
            .entity
            .id
            .clone();

        // The English recording is held: the library's book is in no series.
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B0JAMESEN1", "acct", "us", "James");
        book.authors = Some("Percival Everett".into());
        let held = store.upsert_book(&book).await.unwrap();
        assert_eq!(
            store.work_of_holding(&held.holding_id).await.unwrap(),
            Some(work.clone()),
            "{name}"
        );
        store.refresh_library_works(&one).await.unwrap();
        assert!(series(None).await.is_empty(), "{name}");
        assert!(store.series_begun(None).await.unwrap().is_empty(), "{name}");
        let row = &store.held_works_among(&one, None).await.unwrap()[0];
        assert_eq!(row.series, None, "{name}");

        // The series still lists the book, unheld, in Spanish alone.
        let books = store.series_books(&[id]).await.unwrap().remove(0);
        assert_eq!(books.entries.len(), 1, "{name}");
        assert_eq!(books.tracks.len(), 1, "{name}");
        assert_eq!(books.tracks[0].track.key(), "narration:full:es", "{name}");
        assert_eq!(books.tracks[0].held(), 0, "{name}");
    }
}
