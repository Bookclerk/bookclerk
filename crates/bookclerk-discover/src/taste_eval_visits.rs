//! Measures how much a work its reader only visited should count in their
//! taste ([`crate::taste_axes::visit_seed_weight`]).
//!
//! A visit says little: the library chose what to show, and one look is
//! often curiosity. Every taste of the harness is therefore measured with
//! visits that agree with it and with visits that don't, at several
//! weights. What agrees should not hurt; what doesn't may be a new interest
//! or a passing look, so it should get a place or so in the ten best and no
//! more. The test prints the table
//! in `docs/internals/taste-evaluation.md` and holds the shipped weight to
//! it.

use std::collections::HashSet;
use std::fmt::Write as _;

use super::{cases, fixture, float, kinds_in, Case, Dice, Fixture, Method, Scorer, TOP};
use crate::taste_axes::{visit_seed_weight, WISH_SEED_WEIGHT};

/// A way to weigh visited works.
#[derive(Clone, Copy)]
enum Weighing {
    /// They count nothing, as when the reader does not allow it.
    None,
    /// Each counts this much, however many there are.
    Flat(f64),
    /// Each counts the first, or an even part of the second once that is
    /// less.
    Capped(f64, f64),
    /// As shipped.
    Shipped,
}

impl Weighing {
    /// Every way measured, in report order.
    const ALL: [Self; 8] = [
        Self::None,
        Self::Shipped,
        Self::Capped(0.1, 1.0),
        Self::Capped(0.25, 0.5),
        Self::Flat(0.25),
        Self::Flat(0.5),
        Self::Flat(1.0),
        Self::Flat(WISH_SEED_WEIGHT),
    ];

    /// What the report calls it.
    fn name(self) -> String {
        match self {
            Self::None => "not counted".into(),
            Self::Flat(weight) => format!("{weight} each"),
            Self::Capped(weight, mass) => format!("{weight} each, {mass} together"),
            Self::Shipped => "0.25 each, 1 together (shipped)".into(),
        }
    }

    /// What each of `count` visits counts.
    fn each(self, count: usize) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Flat(weight) => weight,
            Self::Capped(weight, mass) => weight.min(mass / float(count)),
            Self::Shipped => visit_seed_weight(count),
        }
    }
}

/// What the ten best held.
#[derive(Clone, Copy, Default)]
struct Held {
    /// The share that is of the taste's own kinds.
    own: f64,
    /// The share that is of the visited kind and not of the taste's.
    visited: f64,
}

/// The ten best for `case` with `visits` counted as `weighing` does. The
/// visited works are never ranked, so every way ranks the same books.
fn held(fixture: &Fixture, case: &Case, visits: &[usize], kind: &str, weighing: Weighing) -> Held {
    let mut seeds = case.seeds.clone();
    let each = weighing.each(visits.len());
    if each > 0.0 {
        seeds.extend(visits.iter().map(|book| (*book, each)));
    }
    let known: HashSet<usize> = case
        .seeds
        .iter()
        .map(|(book, _)| *book)
        .chain(visits.iter().copied())
        .collect();
    let pool: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !known.contains(book))
        .collect();
    let ranked = Scorer::build(Method::Profile, fixture, &seeds, &pool).ranked(fixture, &pool);
    let mut held = Held::default();
    for (book, _) in ranked.iter().take(TOP) {
        let kinds = &fixture.items[*book].kinds;
        if kinds.iter().any(|kind| case.interests.contains(kind)) {
            held.own += 1.0 / float(TOP);
        } else if kinds.contains(&kind) {
            held.visited += 1.0 / float(TOP);
        }
    }
    held
}

#[test]
fn visits_nudge_a_taste_and_do_not_steer_it() {
    let fixture = fixture();
    let kinds: Vec<(&str, Vec<usize>)> = kinds_in(&fixture)
        .into_iter()
        .map(|kind| {
            let books = (0..fixture.items.len())
                .filter(|book| fixture.items[*book].kinds == [kind])
                .collect::<Vec<_>>();
            (kind, books)
        })
        .filter(|(_, books)| books.len() >= 16)
        .collect();
    let mut report = String::from(
        "| Visits | Weight | Agreeing visits: own kinds in ten | Other visits: own kinds in ten | \
         Other visits: visited kind in ten |\n| --- | --- | --- | --- | --- |\n",
    );
    // One, a few, and as many as are ever counted.
    for count in [1_usize, 4, 12] {
        let mut measured = Vec::new();
        for weighing in Weighing::ALL {
            // The same draws for every way.
            let mut dice = Dice(0x5851_f42d_4c95_7f2d);
            let (mut agreeing, mut other, mut led) = (0.0, 0.0, 0.0);
            let mut tastes = 0_usize;
            for (at, case) in cases(&fixture).into_iter().enumerate() {
                let free = |books: &[usize]| -> Vec<usize> {
                    books
                        .iter()
                        .copied()
                        .filter(|book| case.seeds.iter().all(|(seed, _)| seed != book))
                        .collect()
                };
                let foreign: Vec<_> = kinds
                    .iter()
                    .filter(|(kind, _)| !case.interests.contains(kind))
                    .collect();
                let own = kinds.iter().find(|(kind, _)| *kind == case.interests[0]);
                // A taste of every kind has nothing foreign to it.
                let (Some((own, own_books)), false) = (own, foreign.is_empty()) else {
                    continue;
                };
                let (kind, books) = foreign[at % foreign.len()];
                let agree = dice.draw(&free(own_books), count);
                let differ = dice.draw(&free(books), count);
                agreeing += held(&fixture, &case, &agree, own, weighing).own;
                let away = held(&fixture, &case, &differ, kind, weighing);
                other += away.own;
                led += away.visited;
                tastes += 1;
            }
            let share = |sum: f64| sum / float(tastes);
            let row = (share(agreeing), share(other), share(led));
            writeln!(
                report,
                "| {count} | {} | {:.3} | {:.3} | {:.3} |",
                weighing.name(),
                row.0,
                row.1,
                row.2
            )
            .unwrap();
            measured.push(row);
        }
        println!("{count} visits measured");
        let (without, shipped, as_wish) = (measured[0], measured[1], measured[7]);
        assert!(
            shipped.0 >= without.0 - 0.02,
            "agreeing visits hurt\n{report}"
        );
        // A kind of book known only from visits gets about one place in
        // ten, and far fewer than wishes would give it.
        assert!(shipped.2 <= 0.15, "visits steer\n{report}");
        assert!(shipped.1 >= without.1 - 0.15, "visits steer\n{report}");
        assert!(shipped.2 <= as_wish.2, "visits count as wishes\n{report}");
    }
    println!("{report}");
}
