//! What the stats pages add up, without a library: spans of days, a
//! patron's history, the shelves and the patrons' boards.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_library::{
    slot_of, EditionListening, FinishedWork, GoalKind, ListeningGoal, PatronRating, ShelfWork,
    SlotListening, StatsPeriod, StatsZone, WorkFacetValue,
};
use chrono::{DateTime, NaiveDate, Utc};

use super::me::{months, History};
use super::readers::loved;
use super::shelves::Shelf;
use super::taste::heard_a_minute;
use super::{broad_genres, most_heard, Span};

/// A day, from `YYYY-MM-DD`.
fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// A moment, from RFC 3339.
fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

/// `minutes` heard by patron 1 in the quarter hour of `at`.
fn heard(text: &str, minutes: u64) -> SlotListening {
    SlotListening {
        user_id: 1,
        slot: slot_of(at(text)),
        listened_ms: minutes * 60_000,
    }
}

/// A book patron 1 finished on `on`.
fn finished(work: &str, on: Option<&str>) -> FinishedWork {
    FinishedWork {
        user_id: 1,
        work_id: work.to_string(),
        day: on.map(day),
        at: None,
    }
}

#[test]
fn a_period_is_compared_with_as_many_days_before_it() {
    let today = day("2026-12-23");
    let of = |period| {
        let span = Span::of(period, today);
        let before = span.before(period).map(|before| (before.from, before.to));
        (span.from, before)
    };
    assert_eq!(
        of(StatsPeriod::Week),
        (
            Some(day("2026-12-17")),
            Some((Some(day("2026-12-10")), day("2026-12-16")))
        )
    );
    assert_eq!(
        of(StatsPeriod::Month),
        (
            Some(day("2026-11-24")),
            Some((Some(day("2026-10-25")), day("2026-11-23")))
        )
    );
    assert_eq!(
        of(StatsPeriod::Year),
        (
            Some(day("2026-01-01")),
            Some((Some(day("2025-01-01")), day("2025-12-23")))
        )
    );
    assert_eq!(of(StatsPeriod::All), (None, None));
    // February 29 is compared up to February 28.
    let leap = Span::of(StatsPeriod::Year, day("2028-02-29"));
    assert_eq!(
        leap.before(StatsPeriod::Year).map(|before| before.to),
        Some(day("2027-02-28"))
    );
}

#[test]
fn a_span_covers_whole_days_of_the_zone() {
    let paris = StatsZone::parse("Europe/Paris").unwrap();
    let slots = Span::of(StatsPeriod::Week, day("2026-12-23")).slots(paris);
    assert_eq!(slots.start, slot_of(at("2026-12-16T23:00:00Z")));
    assert_eq!(slots.end, slot_of(at("2026-12-23T23:00:00Z")));
    assert_eq!(
        Span::of(StatsPeriod::All, day("2026-12-23"))
            .slots(paris)
            .start,
        0
    );
}

#[test]
fn a_history_adds_up_by_day_month_hour_and_weekday() {
    let paris = StatsZone::parse("Europe/Paris").unwrap();
    let history = History::new(
        paris,
        at("2026-12-23T12:00:00Z"),
        vec![
            heard("2025-12-01T10:00:00Z", 10),
            heard("2026-10-05T10:00:00Z", 15),
            // Half past midnight on the 22nd in Paris.
            heard("2026-12-21T23:30:00Z", 15),
            heard("2026-12-22T08:00:00Z", 5),
        ],
        vec![
            finished("this-year", Some("2026-12-22")),
            finished("before", Some("2025-12-02")),
            finished("someday", None),
        ],
    );
    let week = Span::of(StatsPeriod::Week, history.today);
    let all = Span::of(StatsPeriod::All, history.today);
    assert_eq!(history.listened(week), 20 * 60_000);
    assert_eq!(history.listened(all), 45 * 60_000);
    assert_eq!(history.listened_days(week).len(), 1);
    let hours = history.hours(week);
    assert_eq!((hours[0], hours[9]), (15 * 60_000, 5 * 60_000));
    // December 22, 2026 is a Tuesday.
    assert_eq!(history.weekdays(week)[1], 20 * 60_000);
    // Every month between is there, with nothing heard in most.
    let by_month = history.months();
    assert_eq!(by_month.len(), 13);
    // The first day is more than 53 weeks back.
    assert_eq!(history.calendar().len(), 2);
    // A finish without a day counts in the whole history only.
    assert_eq!(history.finished_in(week), 1);
    assert_eq!(history.finished_in(all), 3);
    let goal = |kind| history.goal(ListeningGoal { kind, target: 12 }).done();
    assert_eq!(goal(GoalKind::Books), 1);
    assert_eq!(goal(GoalKind::Hours), 0);
    let year = history.finished_this_year();
    assert_eq!(year.len(), 1);
    assert_eq!(year[0].work_id, "this-year");
}

#[test]
fn a_history_with_nothing_in_it_has_no_months() {
    let history = History::new(StatsZone::UTC, Utc::now(), Vec::new(), Vec::new());
    assert!(history.months().is_empty() && history.calendar().is_empty());
    assert_eq!(months(day("2026-11-30"), day("2026-12-01")).len(), 2);
}

#[test]
fn names_rank_by_time_and_count_each_book_once() {
    let value = |work: &str, name: &str| WorkFacetValue {
        work_id: work.to_string(),
        key: name.to_lowercase(),
        value: name.to_string(),
    };
    let heard: BTreeMap<String, u64> = [("a", 10), ("b", 20), ("c", 0)]
        .into_iter()
        .map(|(work, ms)| (work.to_string(), ms))
        .collect();
    let names = most_heard(
        &heard,
        &[
            value("a", "Ann"),
            value("a", "Bo"),
            value("b", "Bo"),
            value("c", "Cy"),
        ],
    );
    let shown: Vec<(&str, u64, usize)> = names
        .iter()
        .map(|name| (name.name.as_str(), name.listened_ms, name.works))
        .collect();
    assert_eq!(shown, vec![("Bo", 30, 2), ("Ann", 10, 1)]);
}

#[test]
fn the_vocabulary_has_broad_genres() {
    let broad = broad_genres();
    assert!((5..60).contains(&broad.len()), "{}", broad.len());
}

/// A held work.
fn shelved(id: &str, added: &str, minutes: Option<u64>, year: Option<i32>) -> ShelfWork {
    ShelfWork {
        work_id: id.to_string(),
        added_at: added.to_string(),
        length_minutes: minutes,
        published_year: year,
    }
}

#[test]
fn the_shelves_add_up_by_month_decade_and_length() {
    let works = [
        shelved("a", "2026-12-20T10:00:00+00:00", Some(359), Some(1999)),
        shelved("b", "2026-11-24T10:00:00+00:00", Some(360), Some(1990)),
        shelved("c", "2026-11-23T10:00:00+00:00", Some(1_080), Some(2001)),
        shelved("d", "2020-01-01T10:00:00+00:00", None, None),
        shelved("e", "not a time", Some(719), None),
    ];
    let shelf = Shelf::of(&works, StatsZone::UTC, day("2026-12-23"));
    assert_eq!(shelf.added_lately, 2);
    assert_eq!(shelf.minutes, 359 + 360 + 1_080 + 719);
    let json = serde_json::json!({
        "added": shelf.added, "decades": shelf.decades, "lengths": shelf.lengths,
    });
    assert_eq!(json["added"].as_array().map(Vec::len), Some(12));
    assert_eq!(json["added"][11]["works"], 1);
    assert_eq!(json["added"][10]["works"], 2);
    assert_eq!(json["added"][0]["month"], "2026-01");
    assert_eq!(
        json["decades"],
        serde_json::json!([{"decade": 1990, "works": 2}, {"decade": 2000, "works": 1}])
    );
    let lengths: Vec<u64> = json["lengths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["works"].as_u64().unwrap())
        .collect();
    assert_eq!(lengths, vec![1, 2, 0, 1]);
    assert_eq!(shelf.longest, ["c", "e", "b", "a"]);
    assert_eq!(shelf.newest, ["a", "b", "c", "d"]);
}

#[test]
fn loved_books_are_held_and_rated_four_or_more_by_three() {
    let works = [
        shelved("a", "2026-12-20T10:00:00+00:00", None, None),
        shelved("b", "2026-12-20T10:00:00+00:00", None, None),
        shelved("c", "2026-12-20T10:00:00+00:00", None, None),
        shelved("few", "2026-12-20T10:00:00+00:00", None, None),
    ];
    let rated = |user_id, work: &str, rating| PatronRating {
        user_id,
        work_id: work.to_string(),
        rating,
    };
    let loved = loved(
        &works,
        &[
            rated(1, "a", 5.0),
            rated(2, "a", 4.0),
            rated(3, "a", 4.0),
            rated(1, "b", 5.0),
            rated(2, "b", 5.0),
            rated(3, "b", 5.0),
            rated(1, "c", 3.5),
            rated(2, "c", 3.5),
            rated(3, "c", 4.5),
            rated(1, "few", 5.0),
            rated(2, "few", 5.0),
            rated(1, "gone", 5.0),
            rated(2, "gone", 5.0),
            rated(3, "gone", 5.0),
        ],
    );
    let ids: Vec<&str> = loved.iter().map(|loved| loved.work_id.as_str()).collect();
    assert_eq!(ids, vec!["b", "a"]);
}

#[test]
fn the_fastest_finish_was_heard_here() {
    let history = History::new(
        StatsZone::UTC,
        at("2026-12-23T12:00:00Z"),
        Vec::new(),
        vec![
            finished("quick", Some("2026-12-02")),
            finished("slow", Some("2026-12-09")),
            finished("elsewhere", Some("2026-12-01")),
        ],
    );
    let edition = |edition: &str, hours: u64| EditionListening {
        user_id: 1,
        edition_id: edition.to_string(),
        first_slot: slot_of(at("2026-12-01T09:00:00Z")),
        last_slot: slot_of(at("2026-12-02T09:00:00Z")),
        listened_ms: 0,
        total_ms: hours * 3_600_000,
    };
    let work_of: BTreeMap<String, String> = [("e1", "quick"), ("e2", "slow"), ("e3", "elsewhere")]
        .into_iter()
        .map(|(edition, work)| (edition.to_string(), work.to_string()))
        .collect();
    let lengths: BTreeMap<String, u64> = ["quick", "slow", "elsewhere"]
        .into_iter()
        .map(|work| (work.to_string(), 600))
        .collect();
    let fastest = super::me::fastest(
        &history,
        // A minute of "elsewhere" is no finish the library saw.
        &[edition("e1", 5), edition("e2", 10), edition("e3", 0)],
        &work_of,
        &lengths,
    )
    .unwrap();
    assert_eq!((fastest.work_id.as_str(), fastest.days), ("quick", 2));
}

#[test]
fn a_minute_of_a_book_counts_over_all_its_editions() {
    let edition = |edition: &str, seconds: u64| EditionListening {
        user_id: 1,
        edition_id: edition.to_string(),
        first_slot: slot_of(at("2026-12-01T09:00:00Z")),
        last_slot: slot_of(at("2026-12-02T09:00:00Z")),
        listened_ms: 0,
        total_ms: seconds * 1000,
    };
    let works: BTreeMap<String, String> = [
        ("e1", "halves"),
        ("e2", "halves"),
        ("e3", "whole"),
        ("e4", "short"),
    ]
    .into_iter()
    .map(|(edition, work)| (edition.to_string(), work.to_string()))
    .collect();
    let heard = [
        edition("e1", 30),
        edition("e2", 30),
        edition("e3", 60),
        edition("e4", 59),
        edition("gone", 600),
    ];
    assert_eq!(
        heard_a_minute(&heard, &works),
        BTreeSet::from(["halves".to_string(), "whole".to_string()])
    );
}
