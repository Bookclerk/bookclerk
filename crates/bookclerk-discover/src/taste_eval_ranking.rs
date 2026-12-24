//! Measures ways to let how much of a taste an interest carries (the share
//! the taste radar draws) into the order of a Discover row, beside the
//! order an install uses.
//!
//! The tastes are uneven, as a library is: six kinds holding from 40% down
//! to 4% of the works. A row is judged by whether its books are of the
//! taste's kinds, by whether the kinds the taste holds most of come first,
//! by how near the row's mix is to the taste's, and by how many of the
//! kinds it shows.
//!
//! The measuring run is ignored; it reads the exports the grouping run
//! does ([`super::folder`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::super::{float, space, Dice, Fixture, SIMILAR};
use super::{build, by_kind, folder, parse_fixture, relabeled, Built, Grouping, Read, Seed};
use crate::taste_profile::{varied_order_near, RowInterest};

/// Places judged: the row a page shows first.
const ROW: usize = 20;

/// The share of a taste's works each of its kinds holds, largest first.
const SHARES: [f64; 6] = [0.40, 0.25, 0.15, 0.10, 0.06, 0.04];

/// A way to order a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Order {
    /// Best fit times pull.
    Fit,
    /// As [`Order::Fit`], one interest at most half of the row while
    /// others fit nearly as well: the rule before this one
    /// ([`half_each`]).
    Half,
    /// The fit times pull, times from 0.85 (no share) to 1.
    Nudge,
    /// The fit times pull times the share.
    Times,
    /// As [`Order::Fit`], the row shared out by weight
    /// ([`varied_order_near`]) from this percentage of the best fit left.
    Shared(u8),
    /// As [`Order::Shared`] from 75%, judged by the fit times pull.
    AfterPull,
    /// As [`Order::Shared`] from 75%, by the square root of the weight.
    Root,
}

impl Order {
    /// Every order, as reported.
    const ALL: [Self; 9] = [
        Self::Fit,
        Self::Half,
        Self::Nudge,
        Self::Times,
        Self::Shared(85),
        Self::Shared(75),
        Self::Shared(65),
        Self::AfterPull,
        Self::Root,
    ];

    /// What the report calls it.
    fn name(self) -> String {
        match self {
            Self::Fit => "fit and pull".into(),
            Self::Half => "one interest at most half".into(),
            Self::Nudge => "score times 0.85 to 1 by share".into(),
            Self::Times => "score times the share".into(),
            Self::Shared(near) => format!("shared by weight, from {near}% of the fit"),
            Self::AfterPull => "shared by weight, from 75% after the pull".into(),
            Self::Root => "shared by root weight, from 75%".into(),
        }
    }
}

/// The order rows had before they were shared by weight: one interest
/// takes at most half of `row` while a book of another scores at least 85%
/// of the one that waits.
fn half_each(ranked: &[(f32, Option<RowInterest>)], row: usize) -> Vec<usize> {
    let axis = |at: usize| ranked[at].1.map(|interest| interest.axis);
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    let mut order = Vec::new();
    for at in 0..ranked.len() {
        if order.len() >= row {
            break;
        }
        if let Some(own) = axis(at) {
            let count = taken.entry(own).or_default();
            let waits = |other: usize| {
                ranked[other].0 > 0.85 * ranked[at].0 && axis(other).is_some_and(|o| o != own)
            };
            if *count >= row.div_ceil(2) && (at + 1..ranked.len()).any(waits) {
                continue;
            }
            *count += 1;
        }
        order.push(at);
    }
    order
}

/// The first [`ROW`] books of `pool` in `order`.
fn row(fixture: &Fixture, pool: &[usize], built: &Built, order: Order) -> Vec<usize> {
    let shares = built.profile.axis_shares();
    let axes = &built.profile.axes;
    let mut scored: Vec<(usize, f32, f32, Option<RowInterest>)> = pool
        .iter()
        .map(|book| {
            let Ok(fit) = built.profile.fit(&space(), &fixture.items[*book].vector) else {
                return (*book, 0.0, -1.0, None);
            };
            let best = fit
                .axes
                .iter()
                .enumerate()
                .map(|(at, placed)| {
                    let factor = match order {
                        Order::Nudge => 0.85 + 0.15 * shares[at],
                        Order::Times => shares[at],
                        Order::Fit
                        | Order::Half
                        | Order::Shared(_)
                        | Order::AfterPull
                        | Order::Root => 1.0,
                    };
                    (at, placed.fit * axes[at].pull() * factor)
                })
                .filter(|(_, score)| *score > SIMILAR)
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
            let interest = best.map(|(at, _)| {
                let interest = axes[at].row_interest(at);
                match order {
                    Order::AfterPull => RowInterest {
                        pull: 1.0,
                        ..interest
                    },
                    Order::Root => RowInterest {
                        weight: interest.weight.sqrt(),
                        ..interest
                    },
                    Order::Fit | Order::Half | Order::Nudge | Order::Times | Order::Shared(_) => {
                        interest
                    }
                }
            });
            let score = best.map_or(0.0, |(_, score)| score);
            (*book, score, fit.nearest().unwrap_or(-1.0), interest)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(b.2.total_cmp(&a.2))
            .then(a.0.cmp(&b.0))
    });
    let ranked: Vec<(f32, Option<RowInterest>)> = scored.iter().map(|s| (s.1, s.3)).collect();
    let places: Vec<usize> = match order {
        Order::Fit | Order::Nudge | Order::Times => (0..ranked.len()).collect(),
        Order::Half => half_each(&ranked, ROW),
        Order::Shared(near) => {
            varied_order_near(&ranked, ROW, f32::from(near) / 100.0, 0, |_| true)
        }
        Order::AfterPull | Order::Root => varied_order_near(&ranked, ROW, 0.75, 0, |_| true),
    };
    places
        .into_iter()
        .take(ROW)
        .map(|at| scored[at].0)
        .collect()
}

/// What one row did, each from 0 to 1.
#[derive(Default, Clone, Copy)]
struct Judged {
    /// The share of its books that are of the taste's kinds.
    own: f64,
    /// Its order against the best one, a book worth its kind's share of
    /// the taste over the largest kind's.
    graded: f64,
    /// How much of the row's mix of kinds is the taste's mix.
    mix: f64,
    /// The share of the taste's kinds it shows.
    kinds: f64,
    /// Whether it shows either of the two smallest kinds.
    small: f64,
}

/// Judges `books` for a taste whose kinds hold `shares` of it.
fn judge(fixture: &Fixture, books: &[usize], shares: &BTreeMap<&str, f64>) -> Judged {
    let largest = shares.values().copied().fold(0.0, f64::max);
    let kind = |book: usize| {
        fixture.items[book]
            .kinds
            .iter()
            .filter_map(|kind| shares.get_key_value(kind))
            .max_by(|a, b| a.1.total_cmp(b.1))
    };
    let mut shown: BTreeMap<&str, f64> = BTreeMap::new();
    let mut gained = 0.0;
    let mut most = 0.0;
    for (place, book) in books.iter().enumerate() {
        let worth = 1.0 / (float(place) + 2.0).log2();
        most += worth;
        if let Some((kind, share)) = kind(*book) {
            *shown.entry(*kind).or_default() += 1.0 / float(books.len());
            gained += worth * share / largest;
        }
    }
    let mut small: Vec<(&&str, &f64)> = shares.iter().collect();
    small.sort_by(|a, b| a.1.total_cmp(b.1));
    Judged {
        own: shown.values().sum(),
        graded: gained / most,
        mix: shares
            .iter()
            .map(|(kind, share)| share.min(shown.get(kind).copied().unwrap_or(0.0)))
            .sum(),
        kinds: float(shown.len()) / float(shares.len()),
        small: f64::from(u8::from(
            small
                .iter()
                .take(2)
                .any(|(kind, _)| shown.contains_key(*kind)),
        )),
    }
}

/// Every order's rows ([`Order::ALL`]) for `draws` tastes of `size` works
/// drawn from `fixture`, and how many interests the tastes had in all. With
/// `wishes`, the two smallest kinds are wishes, three times as heavy a work
/// as the rest.
fn judged(fixture: &Fixture, size: usize, draws: usize, wishes: bool) -> (Vec<Vec<Judged>>, usize) {
    let kinds = by_kind(fixture);
    let mut judged: Vec<Vec<Judged>> = vec![Vec::new(); Order::ALL.len()];
    let mut interests = 0;
    for draw in 0..draws {
        let mut dice = Dice(0x0dd0_f00d ^ (u64::try_from(draw * 7919 + size).unwrap() << 7) | 1);
        let all: Vec<usize> = (0..kinds.len()).collect();
        let picked = dice.draw(&all, SHARES.len());
        let mut seeds: Vec<Seed> = Vec::new();
        let mut weights: BTreeMap<&str, f64> = BTreeMap::new();
        for (at, kind) in picked.iter().enumerate() {
            let (name, books) = &kinds[*kind];
            let start: f64 = SHARES[..at].iter().sum();
            let count = (0..size)
                .filter(|n| {
                    let point = (float(*n) + 0.5) / float(size);
                    point >= start && point < start + SHARES[at]
                })
                .count()
                .max(2);
            let weight = if wishes && at + 2 >= picked.len() {
                1.5
            } else {
                0.5
            };
            for book in dice.draw(books, count) {
                *weights.entry(*name).or_default() += weight;
                seeds.push(Seed {
                    book,
                    weight,
                    age: 0,
                    first_age: 0,
                });
            }
        }
        let total: f64 = weights.values().sum();
        for weight in weights.values_mut() {
            *weight /= total;
        }
        let built = build(fixture, &seeds, Grouping::Recency, None);
        interests += built.groups.len();
        let seeded: BTreeSet<usize> = seeds.iter().map(|seed| seed.book).collect();
        let pool: Vec<usize> = (0..fixture.items.len())
            .filter(|book| !seeded.contains(book) && !fixture.items[*book].kinds.is_empty())
            .collect();
        for (at, order) in Order::ALL.into_iter().enumerate() {
            let row = row(fixture, &pool, &built, order);
            judged[at].push(judge(fixture, &row, &weights));
        }
    }
    (judged, interests)
}

/// Reports every order for tastes of `sizes` works ([`judged`]).
fn table(
    report: &mut String,
    title: &str,
    fixture: &Fixture,
    sizes: &[usize],
    draws: usize,
    wishes: bool,
) {
    writeln!(
        report,
        "\n### {title}{}\n\n| Works | Order | Own kinds | Largest first | Mix | Kinds shown | Small kinds shown | Interests |\n| --- | --- | --- | --- | --- | --- | --- | --- |",
        if wishes { ", small kinds wished for" } else { "" }
    )
    .unwrap();
    for size in sizes {
        let (measured, interests) = judged(fixture, *size, draws, wishes);
        for (order, all) in Order::ALL.into_iter().zip(&measured) {
            let mean = |of: fn(&Judged) -> f64| all.iter().map(of).sum::<f64>() / float(all.len());
            writeln!(
                report,
                "| {size} | {} | {:.3} | {:.3} | {:.3} | {:.2} | {:.2} | {:.1} |",
                order.name(),
                mean(|j| j.own),
                mean(|j| j.graded),
                mean(|j| j.mix),
                mean(|j| j.kinds),
                mean(|j| j.small),
                float(interests) / float(draws),
            )
            .unwrap();
        }
    }
}

/// Reports every order on the exports `open` (broad kinds) and `sub`
/// (sub-genres) read, for `draws` tastes of each of `sizes` works.
fn report(open: Option<Read<'_>>, sub: Option<Read<'_>>, sizes: &[usize], draws: usize) -> String {
    let mut report = String::new();
    let mut fixtures: Vec<(&str, Fixture)> = Vec::new();
    if let Some(read) = open {
        fixtures.push(("Broad kinds", parse_fixture(read("t2.tsv").lines(), "none")));
    }
    if let Some(read) = sub {
        let books = parse_fixture(read("sub.tsv").lines(), "none");
        fixtures.push(("Sub-genres", relabeled(books, &read("sub-kinds.tsv"))));
    }
    for (title, fixture) in &fixtures {
        for wishes in [false, true] {
            table(&mut report, title, fixture, sizes, draws, wishes);
        }
    }
    report
}

#[test]
#[ignore = "a measuring run: see the module documentation"]
fn row_orders() {
    let open = folder("BOOKCLERK_TASTE_GROUPING_DIR");
    let sub = folder("BOOKCLERK_TASTE_GROUPING_SUB_DIR");
    let report = report(
        open.as_ref().map(|read| read as Read<'_>),
        sub.as_ref().map(|read| read as Read<'_>),
        &[40, 120, 300],
        30,
    );
    println!("{report}");
    if let Ok(path) = std::env::var("BOOKCLERK_TASTE_GROUPING_REPORT") {
        std::fs::write(path, &report).expect("the report");
    }
}

/// The measuring run at a small scale, with the run 7 fixture standing in
/// for both exports, so the harness keeps working between runs.
#[test]
fn the_row_measurements_run_on_a_small_scale() {
    let export = super::super::FIXTURE
        .lines()
        .filter(|line| line.starts_with("work\t") || line.starts_with("candidate\t"))
        .collect::<Vec<_>>()
        .join("\n");
    let kinds = parse_fixture(export.lines(), "none")
        .items
        .iter()
        .filter_map(|item| Some(format!("{}\t{}", item.id, item.kinds.first()?)))
        .collect::<Vec<_>>()
        .join("\n");
    let read = |name: &str| match name {
        "sub-kinds.tsv" => kinds.clone(),
        _ => export.clone(),
    };
    let report = report(Some(&read), Some(&read), &[40], 1);
    for section in [
        "### Broad kinds\n",
        "### Sub-genres, small kinds wished for\n",
    ] {
        assert!(report.contains(section), "{section} is missing:\n{report}");
    }
    // Every order is measured in each of the four tables.
    for order in Order::ALL {
        let row = format!("| 40 | {} | ", order.name());
        assert_eq!(report.matches(&row).count(), 4, "{row}\n{report}");
    }
}

/// On the small fixture, sharing the row by weight must keep it nearer the
/// taste's mix than the order by score and the rule before it, and lose
/// none of the taste's own kinds.
#[test]
fn a_shared_row_holds_what_the_taste_holds() {
    let fixture = super::super::fixture();
    for wishes in [false, true] {
        let measured = judged(&fixture, 40, 12, wishes).0;
        let mean = |order: Order, of: fn(&Judged) -> f64| {
            let at = Order::ALL.iter().position(|o| *o == order).unwrap();
            measured[at].iter().map(of).sum::<f64>() / float(measured[at].len())
        };
        let shared = Order::Shared(75);
        for other in [Order::Fit, Order::Half] {
            let (mix, before) = (mean(shared, |j| j.mix), mean(other, |j| j.mix));
            assert!(mix > before + 0.05, "{mix} against {before} ({other:?})");
        }
        let (own, before) = (mean(shared, |j| j.own), mean(Order::Fit, |j| j.own));
        assert!(own > before - 0.03, "{own} against {before}");
    }
}
