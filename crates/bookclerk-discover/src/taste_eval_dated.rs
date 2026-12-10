//! New interests measured with dated signals: each seed work has the
//! purchase, listen and wish dates a library records, and its ages come
//! from them the way a server works them out ([`seed_ages`]: the newest of
//! a work's signals for how much it counts, the oldest for when it first
//! showed up, ties sharing a place, undated works the oldest).
//!
//! The plain new-interest table hands out ages in the order works were
//! drawn, so every old work is older than every new one. Dated tastes
//! have what real ones have: old books listened to again, a day an
//! account was linked and its whole library bought at once, books with
//! no date, interests that start as wishes, books bought the same day,
//! and an interest that arrives slowly among listens of old books.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::{build, by_kind, float, kept, rank, ranked_cells, Built, Grouping, Scale, Seed};
use crate::precompute::seed_ages;
use crate::taste_axes::WISH_SEED_WEIGHT;
use crate::taste_eval::{Case, Dice, Fixture};

/// The day the dated tastes are measured on, at noon.
fn today() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap()
}

/// When a seed work was bought, last listened to and wished for, each in
/// days before [`today`]; `None` when the library holds no such date.
#[derive(Clone, Copy, Debug, Default)]
struct Signals {
    /// Days since it was bought.
    bought: Option<i64>,
    /// Days since it was last listened to.
    listened: Option<i64>,
    /// Days since the open wish for it was made.
    wished: Option<i64>,
}

/// One seed work of a dated taste.
#[derive(Clone, Copy, Debug)]
struct DatedSeed {
    /// Position in the fixture's items.
    book: usize,
    /// How much it counts.
    weight: f64,
    /// Its dated signals.
    signals: Signals,
}

/// `seeds` with ages from their dates, as a server ages a taste's seeds.
///
/// A purchase is stamped at noon of its day, so books bought the same
/// day tie; a listen or a wish is stamped a minute apart for each seed,
/// as such events rarely share a second.
fn aged_by_dates(fixture: &Fixture, seeds: &[DatedSeed]) -> Vec<Seed> {
    let now = today();
    let mut newest: HashMap<String, DateTime<Utc>> = HashMap::new();
    let mut first: HashMap<String, DateTime<Utc>> = HashMap::new();
    for (at, seed) in seeds.iter().enumerate() {
        let minute = Duration::minutes(i64::try_from(at).unwrap());
        let times = [
            seed.signals.bought.map(|days| now - Duration::days(days)),
            seed.signals
                .listened
                .map(|days| now - Duration::days(days) - minute),
            seed.signals
                .wished
                .map(|days| now - Duration::days(days) - minute),
        ];
        let id = &fixture.items[seed.book].id;
        if let Some(time) = times.into_iter().flatten().max() {
            let slot = newest.entry(id.clone()).or_insert(time);
            *slot = (*slot).max(time);
        }
        if let Some(time) = times.into_iter().flatten().min() {
            let slot = first.entry(id.clone()).or_insert(time);
            *slot = (*slot).min(time);
        }
    }
    let ages = seed_ages(&newest);
    let first_ages = seed_ages(&first);
    let undated = newest.len();
    seeds
        .iter()
        .map(|seed| Seed {
            book: seed.book,
            weight: seed.weight,
            age: ages
                .get(&fixture.items[seed.book].id)
                .copied()
                .unwrap_or(undated),
            first_age: first_ages
                .get(&fixture.items[seed.book].id)
                .copied()
                .unwrap_or(undated),
        })
        .collect()
}

/// A day between `from` and `to` days ago, both included.
fn day(dice: &mut Dice, from: i64, to: i64) -> i64 {
    let span = u64::try_from(to - from + 1).unwrap();
    from + i64::try_from(dice.roll() % span).unwrap()
}

/// How a dated taste's 40 old works and 3 newcomers got their dates.
#[derive(Clone, Copy, Debug)]
enum Story {
    /// Old works bought over three years, half listened to within two
    /// months of buying; the newcomers bought in the last two weeks.
    Spread,
    /// [`Story::Spread`], and 6 old works listened to again in the last
    /// month, some after the newcomers were bought.
    Relistened,
    /// [`Story::Spread`], but 30 old works bought the same day two years
    /// ago (an account linked, its library imported) and never listened
    /// to in Bookclerk.
    ImportDay,
    /// [`Story::Spread`], but 12 old works have no date at all (finished
    /// or rated, bought where no date is kept).
    Undated,
    /// [`Story::Spread`], but the newcomers are open wishes made in the
    /// last two weeks, not purchases.
    Wished,
    /// [`Story::Spread`], but the newcomers were all bought the same day.
    SameDay,
    /// The newcomers bought six months, three months and ten days ago,
    /// while 10 old works were listened to again over those six months.
    SlowArrival,
}

impl Story {
    /// Every story, in the report's order.
    const ALL: [Self; 7] = [
        Self::Spread,
        Self::Relistened,
        Self::ImportDay,
        Self::Undated,
        Self::Wished,
        Self::SameDay,
        Self::SlowArrival,
    ];

    /// The story's name in the report.
    fn name(self) -> &'static str {
        match self {
            Self::Spread => "Spread over 3 years",
            Self::Relistened => "6 old works listened to again",
            Self::ImportDay => "30 old works bought on one day",
            Self::Undated => "12 old works undated",
            Self::Wished => "Newcomers are wishes",
            Self::SameDay => "Newcomers bought the same day",
            Self::SlowArrival => "Newcomers over 6 months, 10 old relistens",
        }
    }

    /// The signals of the old works, in the order drawn.
    fn old(self, dice: &mut Dice, count: usize) -> Vec<Signals> {
        let mut signals: Vec<Signals> = (0..count)
            .map(|at| {
                let bought = day(dice, 60, 3 * 365);
                Signals {
                    bought: Some(bought),
                    listened: (at % 2 == 0).then(|| (bought - day(dice, 0, 60)).max(30)),
                    wished: None,
                }
            })
            .collect();
        let picked = |dice: &mut Dice, many: usize| -> Vec<usize> {
            let all: Vec<usize> = (0..count).collect();
            dice.draw(&all, many)
        };
        match self {
            Self::Spread | Self::Wished | Self::SameDay => {}
            Self::Relistened => {
                for at in picked(dice, 6) {
                    signals[at].listened = Some(day(dice, 0, 30));
                }
            }
            Self::ImportDay => {
                for at in picked(dice, 30) {
                    signals[at] = Signals {
                        bought: Some(730),
                        ..Signals::default()
                    };
                }
            }
            Self::Undated => {
                for at in picked(dice, 12) {
                    signals[at] = Signals::default();
                }
            }
            Self::SlowArrival => {
                for at in picked(dice, 10) {
                    signals[at].listened = Some(day(dice, 0, 180));
                }
            }
        }
        signals
    }

    /// The signals and weights of the 3 newcomers.
    fn newcomers(self, dice: &mut Dice) -> Vec<(Signals, f64)> {
        let shared = day(dice, 0, 14);
        (0..3_i64)
            .map(|at| {
                let bought = match self {
                    Self::SameDay => shared,
                    Self::SlowArrival => [180, 90, 10][usize::try_from(at).unwrap()],
                    _ => day(dice, 0, 14),
                };
                match self {
                    Self::Wished => (
                        Signals {
                            wished: Some(bought),
                            ..Signals::default()
                        },
                        WISH_SEED_WEIGHT,
                    ),
                    _ => (
                        Signals {
                            bought: Some(bought),
                            // One of the three listened to the day after.
                            listened: (at == 0).then(|| (bought - 1).max(0)),
                            wished: None,
                        },
                        3.0,
                    ),
                }
            })
            .collect()
    }
}

/// Whether a group of `built` holds at least 2 of `newcomers`, and they
/// are at least two thirds of it; the group's position when one does.
fn found(built: &Built, newcomers: &BTreeSet<String>) -> Option<usize> {
    built.groups.iter().position(|group| {
        let new = group.intersection(newcomers).count();
        new >= 2 && new * 3 >= group.len() * 2
    })
}

/// A steady dated taste of 40 old works in three kinds gains 3 newcomers
/// of a fourth kind (or, for false alarms, of its own kinds), for each
/// [`Story`] of how the dates fall.
pub(super) fn dated_new_interest_table(
    report: &mut String,
    fixture: &Fixture,
    groupings: &[Grouping],
    scale: &Scale,
) {
    writeln!(
        report,
        "\n### New interests with dated signals (40 old works in three kinds, then 3 newcomers)\n"
    )
    .unwrap();
    writeln!(
        report,
        "| Dates | Grouping | Tastes | New kind found | Badge on it | Old groups kept | Found when the 3 are of old kinds | Badge on another group |"
    )
    .unwrap();
    writeln!(report, "| --- | --- | --- | --- | --- | --- | --- | --- |").unwrap();
    let kinds = by_kind(fixture);
    if kinds.len() < 4 {
        return;
    }
    for story in Story::ALL {
        for grouping in groupings {
            let mut tastes = 0;
            let mut detected = 0;
            let mut badged = 0;
            let mut false_alarms = 0;
            let mut false_badges = 0;
            let mut continued = 0;
            let mut total = 0;
            for at in 0..kinds.len().min(scale.kinds) {
                for draw in 0..3_u64 {
                    let mut dice = Dice(
                        ((0xda7e_u64 << 16) ^ (u64::try_from(at).unwrap() << 4) ^ (draw << 1)) | 1,
                    );
                    let books: Vec<usize> = (0..3)
                        .flat_map(|i| {
                            let books = &kinds[(at + i) % kinds.len()].1;
                            dice.draw(books, if i == 0 { 14 } else { 13 })
                        })
                        .collect();
                    let old: Vec<DatedSeed> = books
                        .iter()
                        .zip(story.old(&mut dice, books.len()))
                        .map(|(book, signals)| DatedSeed {
                            book: *book,
                            weight: 3.0,
                            signals,
                        })
                        .collect();
                    let taken: BTreeSet<usize> = books.iter().copied().collect();
                    let fourth: Vec<usize> = kinds[(at + 3) % kinds.len()]
                        .1
                        .iter()
                        .copied()
                        .filter(|book| !taken.contains(book))
                        .collect();
                    let own: Vec<usize> = (0..3)
                        .flat_map(|i| kinds[(at + i) % kinds.len()].1.iter().copied())
                        .filter(|book| !taken.contains(book))
                        .collect();
                    if fourth.len() < 3 || own.len() < 3 {
                        continue;
                    }
                    let before = build(fixture, &aged_by_dates(fixture, &old), *grouping, None);
                    let arrivals = story.newcomers(&mut dice);
                    for (books, is_new) in
                        [(dice.draw(&fourth, 3), true), (dice.draw(&own, 3), false)]
                    {
                        let mut seeds = old.clone();
                        seeds.extend(books.iter().zip(&arrivals).map(
                            |(book, (signals, weight))| DatedSeed {
                                book: *book,
                                weight: *weight,
                                signals: *signals,
                            },
                        ));
                        let after = build(
                            fixture,
                            &aged_by_dates(fixture, &seeds),
                            *grouping,
                            Some(&before),
                        );
                        let ids: BTreeSet<String> = books
                            .iter()
                            .map(|book| fixture.items[*book].id.clone())
                            .collect();
                        let group = found(&after, &ids);
                        // A badge on a group that is not the newcomers'
                        // marks old works as new, whichever the trial.
                        false_badges += usize::from(
                            after
                                .profile
                                .axes
                                .iter()
                                .enumerate()
                                .any(|(at, axis)| axis.new && Some(at) != group),
                        );
                        if is_new {
                            detected += usize::from(group.is_some());
                            badged +=
                                usize::from(group.is_some_and(|at| after.profile.axes[at].new));
                            let (c, t) = kept(&before, &after);
                            continued += c;
                            total += t;
                        } else {
                            false_alarms += usize::from(group.is_some());
                        }
                    }
                    tastes += 1;
                }
            }
            let share = |count: usize| float(count) / float(tastes.max(1));
            writeln!(
                report,
                "| {} | {} | {tastes} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} |",
                story.name(),
                grouping.name(),
                share(detected),
                share(badged),
                float(continued) / float(total.max(1)),
                share(false_alarms),
                float(false_badges) / float(2 * tastes.max(1)),
            )
            .unwrap();
        }
    }
}

/// Library-sized dated tastes: most works held (0.5) and bought over five
/// years, 30 finished in two kinds (3) and listened to over those years,
/// 5 wishes in a third (1.5) made in the last two months, so recency
/// weights can be checked against the ranking they must not hurt.
pub(super) fn dated_large_table(
    report: &mut String,
    fixture: &Fixture,
    groupings: &[Grouping],
    sizes: &[usize],
) {
    writeln!(
        report,
        "\n### Large dated tastes (held over 5 years, 30 finished in two kinds, 5 recent wishes in a third)\n"
    )
    .unwrap();
    writeln!(
        report,
        "| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Interests found | Badged |"
    )
    .unwrap();
    writeln!(
        report,
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    )
    .unwrap();
    let kinds = by_kind(fixture);
    if kinds.len() < 3 {
        return;
    }
    for size in sizes {
        if *size + 100 > fixture.items.len() {
            continue;
        }
        for grouping in groupings {
            let mut measured = Vec::new();
            let mut groups = 0.0;
            let mut badges = 0.0;
            for draw in 0..3_usize {
                let at = draw * 2 % kinds.len();
                let (a, a_books) = &kinds[at];
                let (b, b_books) = &kinds[(at + 1) % kinds.len()];
                let (c, c_books) = &kinds[(at + 2) % kinds.len()];
                let mut dice = Dice(
                    (0x0da7_ed00
                        ^ (u64::try_from(*size).unwrap() << 4)
                        ^ (u64::try_from(draw).unwrap() << 1))
                        | 1,
                );
                let mut seeds: Vec<DatedSeed> = dice
                    .draw(a_books, 15)
                    .into_iter()
                    .chain(dice.draw(b_books, 15))
                    .map(|book| {
                        let bought = day(&mut dice, 30, 5 * 365);
                        DatedSeed {
                            book,
                            weight: 3.0,
                            signals: Signals {
                                bought: Some(bought),
                                listened: Some((bought - day(&mut dice, 0, 90)).max(0)),
                                wished: None,
                            },
                        }
                    })
                    .collect();
                for book in dice.draw(c_books, 5) {
                    let wished = day(&mut dice, 0, 60);
                    seeds.push(DatedSeed {
                        book,
                        weight: WISH_SEED_WEIGHT,
                        signals: Signals {
                            wished: Some(wished),
                            ..Signals::default()
                        },
                    });
                }
                let taken: BTreeSet<usize> = seeds.iter().map(|seed| seed.book).collect();
                let rest: Vec<usize> = (0..fixture.items.len())
                    .filter(|book| !taken.contains(book))
                    .collect();
                for book in dice.draw(&rest, size - seeds.len()) {
                    let bought = day(&mut dice, 0, 5 * 365);
                    seeds.push(DatedSeed {
                        book,
                        weight: 0.5,
                        signals: Signals {
                            bought: Some(bought),
                            ..Signals::default()
                        },
                    });
                }
                let case = Case {
                    family: "large dated",
                    seeds: seeds.iter().map(|seed| (seed.book, seed.weight)).collect(),
                    interests: vec![a, b, c],
                    minority: Some(c),
                };
                let built = build(fixture, &aged_by_dates(fixture, &seeds), *grouping, None);
                groups += float(built.groups.len());
                badges += float(built.profile.axes.iter().filter(|axis| axis.new).count());
                measured.push(rank(fixture, &case, &built));
            }
            let n = float(measured.len());
            writeln!(
                report,
                "| {size} | {} | {} | {} | {:.1} | {:.1} |",
                grouping.name(),
                measured.len(),
                ranked_cells(&measured),
                groups / n,
                badges / n,
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ages follow the newest signal and first ages the oldest: a relisten makes an old book new, a
    /// shared purchase day ties, and undated books share the oldest place.
    #[test]
    fn ages_come_from_the_newest_dated_signal() {
        let fixture = crate::taste_eval::parse_fixture(crate::taste_eval::FIXTURE.lines(), "run7");
        let seed = |book: usize, bought: Option<i64>, listened: Option<i64>| DatedSeed {
            book,
            weight: 1.0,
            signals: Signals {
                bought,
                listened,
                wished: None,
            },
        };
        let seeds = [
            seed(0, Some(400), Some(2)),
            seed(1, Some(10), None),
            seed(2, Some(10), None),
            seed(3, None, None),
            seed(4, Some(900), None),
        ];
        let aged = aged_by_dates(&fixture, &seeds);
        let ages: Vec<usize> = aged.iter().map(|seed| seed.age).collect();
        assert_eq!(ages, vec![0, 1, 1, 4, 3]);
        // When each first showed up: the relistened book was bought long
        // ago.
        let first: Vec<usize> = aged.iter().map(|seed| seed.first_age).collect();
        assert_eq!(first, vec![2, 0, 0, 4, 3]);
    }
}
