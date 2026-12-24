//! Tests of the places on a timeline: which chapter, how many heard, and
//! what is safe to talk about.

use super::*;

/// Three chapters of one minute each.
fn chapters() -> Vec<ChapterSpan> {
    (0..3)
        .map(|n| ChapterSpan {
            title: format!("Chapter {n}"),
            start_ms: n * 60_000,
            end_ms: (n + 1) * 60_000,
            depth: 0,
        })
        .collect()
}

/// `ms` as a position.
fn at(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// A listed patron at `place`.
fn listed(place: PlaceJson) -> PatronPlaceJson {
    PatronPlaceJson {
        patron: QueueWisher::default(),
        place,
    }
}

#[test]
fn a_chapter_counts_as_heard_at_its_end_and_a_moment_before() {
    let chapters = chapters();
    let heard = |ms| {
        let place = place_at(&chapters, at(ms));
        (place.chapter, place.chapters_heard)
    };
    assert_eq!(heard(0), (Some(1), Some(0)));
    assert_eq!(heard(57_999), (Some(1), Some(0)));
    assert_eq!(heard(58_000), (Some(1), Some(1)));
    assert_eq!(heard(60_000), (Some(2), Some(1)));
    assert_eq!(heard(200_000), (Some(3), Some(3)));
}

#[test]
fn the_last_chapter_of_a_timeline_of_unknown_length_is_not_heard() {
    let mut chapters = chapters();
    chapters[2].end_ms = chapters[2].start_ms;
    let place = place_at(&chapters, at(500_000));
    assert_eq!((place.chapter, place.chapters_heard), (Some(3), Some(2)));
    assert_eq!(place_at_end(&chapters, None).chapters_heard, Some(3));
}

#[test]
fn a_timeline_without_chapters_has_positions_only() {
    let place = place_at(&[], at(5_000));
    assert_eq!(
        (place.chapter, place.chapters_heard, place.position_ms),
        (None, None, Some(5_000))
    );
    let end = place_at_end(&[], Some(at(9_000)));
    assert_eq!((end.chapters_heard, end.position_ms), (None, Some(9_000)));
    assert_eq!(safe_chapters(0, Some(&place), &[listed(end)]), None);
}

#[test]
fn finished_is_the_end_of_the_timeline() {
    let chapters = chapters();
    let end = place_at_end(&chapters, None);
    assert!(end.finished && end.comparable);
    assert_eq!(end.chapters_heard, Some(3));
    assert_eq!(end.position_ms, Some(180_000));
}

#[test]
fn safe_chapters_are_the_fewest_anyone_with_a_place_has_heard() {
    let chapters = chapters();
    let you = place_at(&chapters, at(130_000));
    let behind = place_at(&chapters, at(70_000));
    let done = place_at_end(&chapters, None);
    assert_eq!(
        safe_chapters(3, Some(&you), &[listed(done), listed(behind)]),
        Some(1)
    );
    assert_eq!(safe_chapters(3, Some(&you), &[listed(done)]), Some(2));
    // Somebody with no place says nothing about what is safe.
    assert_eq!(
        safe_chapters(3, Some(&you), &[listed(done), listed(NOWHERE)]),
        Some(2)
    );
    assert_eq!(safe_chapters(3, Some(&you), &[listed(NOWHERE)]), None);
    assert_eq!(safe_chapters(3, Some(&you), &[]), None);
    // A caller who has not started has heard nothing.
    assert_eq!(safe_chapters(3, None, &[listed(done)]), Some(0));
}

#[test]
fn places_sort_finished_then_furthest_then_none() {
    let chapters = chapters();
    let mut places = [
        NOWHERE,
        place_at(&chapters, at(10_000)),
        place_at_end(&chapters, None),
        place_at(&chapters, at(70_000)),
    ];
    places.sort_by(furthest_first);
    assert!(places[0].finished);
    assert_eq!(places[1].position_ms, Some(70_000));
    assert_eq!(places[2].position_ms, Some(10_000));
    assert!(!places[3].comparable);
}
