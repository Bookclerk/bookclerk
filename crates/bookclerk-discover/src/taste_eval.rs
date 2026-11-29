//! A reproducible evaluation of the taste profile on a real model's
//! vectors.
//!
//! The fixture (`taste_eval_run7.tsv`) holds 441 books with a genre line
//! and the 192 books of the reference corpus as the default model reads
//! them, reduced from 384 to 128 dimensions and to one byte a dimension
//! (pairwise cosines correlate 0.995 with the model's own), and the two
//! tastes of the measuring run they were exported from. It holds titles,
//! authors and genre lines, and no descriptions.
//!
//! The harness builds many tastes from those books (one interest, two,
//! a large one beside a small one, three, a tiny taste, a taste with no
//! leaning, light library books beside heavy wishes), ranks the other
//! books for each with several methods and reports, for the ten best:
//!
//! - recall and NDCG, a book counting as relevant when its genre line
//!   names one of the taste's interests;
//! - how many of the taste's interests are represented, and how often the
//!   small interest is;
//! - how much the ten change when one seed work is left out;
//! - how much a book's score moves when half of the other candidates are
//!   taken away;
//! - how often a book of another kind reads as similar, and a book of the
//!   taste's kind does;
//! - the time to build a profile and to score a book, and the profile's
//!   stored size.
//!
//! The methods are the one centroid of all seed works, the calibration
//! used before the shared profile (an axis's own works with themselves
//! in it, against the upper quartile of the candidates on offer), and the
//! profile ([`crate::taste_profile`]). No model is called: the harness
//! reads vectors only.
//!
//! `cargo test -p bookclerk-discover taste_eval -- --nocapture` prints the
//! report. See `docs/internals/taste-evaluation.md`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::time::Instant;

use bookclerk_library::VectorSpace;

use crate::embed::cosine;
use crate::taste_axes::{axis_centroid, cluster, AxisBook, AxisScale, AxisSeed};
use crate::taste_profile::{profile_of, varied_order, Evidence, Reference, SemanticProfile};

/// The exported vectors and tastes.
const FIXTURE: &str = include_str!("taste_eval_run7.tsv");

/// How many of the best books of a ranking are judged.
const TOP: usize = 10;

/// The aggregate fit above which a ranking counts a book as similar
/// (`docs/internals/discovery.md`, *Scoring similarity*).
const SIMILAR: f32 = 0.25;

/// Books whose fit to the exported tastes is printed, where the fixture
/// has them.
const PROBES: [&str; 10] = [
    "Project Hail Mary",
    "The Nightingale",
    "The Four Winds",
    "The Hero of Ages",
    "The Fellowship of the Ring",
    "Caliban's War",
    "The Thursday Murder Club",
    "Band of Brothers",
    "Educated",
    "Atomic Habits",
];

/// The kinds of book a taste's interests are drawn from, each with the
/// words of a genre line that name it.
const KINDS: [(&str, &[&str]); 7] = [
    ("fantasy", &["fantasy"]),
    (
        "science fiction",
        &["science fiction", "sci-fi", "space opera"],
    ),
    (
        "mystery",
        &["myster", "thriller", "suspense", "crime", "detective"],
    ),
    ("historical fiction", &["historical fiction"]),
    ("war", &["world war", "military", "wwii"]),
    ("memoir", &["biograph", "memoir"]),
    ("romance", &["romance"]),
];

/// The kinds a genre line names.
///
/// A store's umbrella category that names two kinds at once ("Science
/// Fiction & Fantasy") names neither: the labels under it say which.
fn kinds_of(genres: &str) -> Vec<&'static str> {
    let line = genres
        .to_lowercase()
        .replace("science fiction & fantasy", " ")
        .replace("sci-fi & fantasy", " ")
        .replace("science fiction and fantasy", " ");
    KINDS
        .iter()
        .filter(|(_, words)| words.iter().any(|word| line.contains(word)))
        .map(|(kind, _)| *kind)
        .collect()
}

/// One book of the fixture.
struct Item {
    /// The work id, or the hash of a candidate's text.
    id: String,
    /// Display title.
    title: String,
    /// Its genre line.
    genres: String,
    /// The kinds its genre line names.
    kinds: Vec<&'static str>,
    /// Its vector.
    vector: Vec<f32>,
}

/// One seed of an exported taste.
struct ExportedSeed {
    /// The work.
    work_id: String,
    /// How much it counted.
    weight: f64,
    /// The axis the measured head had it on.
    axis: String,
}

/// The fixture, read.
struct Fixture {
    /// The books, library works and store candidates alike.
    items: Vec<Item>,
    /// The reference corpus in the fixture's space.
    reference: Reference,
    /// The exported tastes, by subject.
    tastes: BTreeMap<String, Vec<ExportedSeed>>,
}

/// A vector from the hex of one signed byte a dimension.
fn vector_of(hex: &str) -> Vec<f32> {
    hex::decode(hex)
        .expect("fixture vectors are hex")
        .into_iter()
        .map(|byte| f32::from(i8::from_le_bytes([byte])))
        .collect()
}

/// Reads the fixture.
fn fixture() -> Fixture {
    let mut items = Vec::new();
    let mut reference = Vec::new();
    let mut tastes: BTreeMap<String, Vec<ExportedSeed>> = BTreeMap::new();
    // Another export in the same format can be evaluated without a
    // rebuild of the fixture: the full 384 dimensions, another model.
    let other = std::env::var("BOOKCLERK_TASTE_EVAL_FIXTURE")
        .ok()
        .map(|path| std::fs::read_to_string(path).expect("the fixture named by the environment"));
    for line in other.as_deref().unwrap_or(FIXTURE).lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 6, "{line}");
        match fields[0] {
            "work" | "candidate" => items.push(Item {
                id: fields[1].to_string(),
                title: fields[2].to_string(),
                genres: fields[4].to_string(),
                kinds: kinds_of(fields[4]),
                vector: vector_of(fields[5]),
            }),
            "reference" => reference.push(vector_of(fields[5])),
            "seed" => tastes
                .entry(fields[1].to_string())
                .or_default()
                .push(ExportedSeed {
                    work_id: fields[2].to_string(),
                    weight: fields[5].parse().expect("a seed's weight"),
                    axis: fields[4].to_string(),
                }),
            other => panic!("unknown fixture row {other}"),
        }
    }
    Fixture {
        items,
        reference: Reference {
            id: "run7".to_string(),
            vectors: reference,
        },
        tastes,
    }
}

/// The space of the fixture's vectors.
fn space() -> VectorSpace {
    VectorSpace {
        model: "@embedder/bekko-a8m".into(),
        revision: "run7-128".into(),
        packs: String::new(),
    }
}

/// A small generator of the same numbers on every run and machine.
struct Dice(u64);

impl Dice {
    /// The next number.
    fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// `count` of `from`, in the order drawn; fewer when `from` is short.
    fn draw(&mut self, from: &[usize], count: usize) -> Vec<usize> {
        let mut left = from.to_vec();
        let mut drawn = Vec::new();
        while drawn.len() < count && !left.is_empty() {
            let at = usize::try_from(self.roll() % u64::try_from(left.len()).unwrap()).unwrap();
            drawn.push(left.swap_remove(at));
        }
        drawn
    }
}

/// One taste to evaluate.
struct Case {
    /// The family of cases it belongs to.
    family: &'static str,
    /// Its seed works: positions in the fixture's items, with weights.
    seeds: Vec<(usize, f64)>,
    /// The kinds it is interested in.
    interests: Vec<&'static str>,
    /// The interest with few seeds beside a large one, if any.
    minority: Option<&'static str>,
}

/// The cases: every family for several draws of seeds.
fn cases(fixture: &Fixture) -> Vec<Case> {
    // Books whose genre line names exactly one kind seed a taste.
    let of_kind = |kind: &str| -> Vec<usize> {
        fixture
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kinds == [kind])
            .map(|(at, _)| at)
            .collect()
    };
    let kinds: Vec<(&'static str, Vec<usize>)> = KINDS
        .iter()
        .map(|(kind, _)| (*kind, of_kind(kind)))
        .filter(|(_, books)| books.len() >= 16)
        .collect();
    assert!(kinds.len() >= 4, "the fixture has books of four kinds");
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut cases = Vec::new();
    let weighted =
        |books: Vec<usize>, weight: f64| books.into_iter().map(move |book| (book, weight));
    for draw in 0..3_usize {
        for (at, (kind, books)) in kinds.iter().enumerate() {
            cases.push(Case {
                family: "one interest (8 works)",
                seeds: weighted(dice.draw(books, 8), 1.0).collect(),
                interests: vec![kind],
                minority: None,
            });
            cases.push(Case {
                family: "tiny (2 works)",
                seeds: weighted(dice.draw(books, 2), 1.0).collect(),
                interests: vec![kind],
                minority: None,
            });
            let (other, other_books) = &kinds[(at + 1 + draw) % kinds.len()];
            if other == kind {
                continue;
            }
            cases.push(Case {
                family: "two interests (6 + 6)",
                seeds: weighted(dice.draw(books, 6), 1.0)
                    .chain(weighted(dice.draw(other_books, 6), 1.0))
                    .collect(),
                interests: vec![kind, other],
                minority: None,
            });
            cases.push(Case {
                family: "large and small (10 + 2)",
                seeds: weighted(dice.draw(books, 10), 1.0)
                    .chain(weighted(dice.draw(other_books, 2), 1.0))
                    .collect(),
                interests: vec![kind, other],
                minority: Some(other),
            });
            cases.push(Case {
                family: "library books and wishes (10 light + 3 heavy)",
                seeds: weighted(dice.draw(books, 10), 0.5)
                    .chain(weighted(dice.draw(other_books, 3), 1.5))
                    .collect(),
                interests: vec![kind, other],
                minority: Some(other),
            });
            let (third, third_books) = &kinds[(at + 2 + draw) % kinds.len()];
            if third == kind || third == other {
                continue;
            }
            cases.push(Case {
                family: "three interests (5 + 5 + 5)",
                seeds: weighted(dice.draw(books, 5), 1.0)
                    .chain(weighted(dice.draw(other_books, 5), 1.0))
                    .chain(weighted(dice.draw(third_books, 5), 1.0))
                    .collect(),
                interests: vec![kind, other, third],
                minority: None,
            });
        }
        // One book of every kind: no leaning to find.
        cases.push(Case {
            family: "no leaning (1 work of each kind)",
            seeds: kinds
                .iter()
                .flat_map(|(_, books)| dice.draw(books, 1))
                .map(|book| (book, 1.0))
                .collect(),
            interests: kinds.iter().map(|(kind, _)| *kind).collect(),
            minority: None,
        });
    }
    cases
}

/// A way to score a book for a taste.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Method {
    /// The cosine to the one centroid of every seed work.
    Centroid,
    /// Axes measured as before the shared profile: an axis's own works
    /// with themselves in it, against the upper quartile of the
    /// candidates on offer.
    Previous,
    /// The shared profile, a book scored by its best axis: what a
    /// ranking uses.
    Profile,
    /// The shared profile, a book's fits added up at 1, 0.5 and 0.25.
    ProfileShares,
    /// The shared profile, the best axis and 0.15 of the second.
    ProfileBonus,
    /// The shared profile as shipped, the row then varied so one interest
    /// takes at most half of it ([`varied_order`]).
    ProfileVaried,
}

impl Method {
    /// Every method, in report order.
    const ALL: [Self; 6] = [
        Self::Centroid,
        Self::Previous,
        Self::Profile,
        Self::ProfileShares,
        Self::ProfileBonus,
        Self::ProfileVaried,
    ];

    /// What the report calls it.
    fn name(self) -> &'static str {
        match self {
            Self::Centroid => "one centroid",
            Self::Previous => "previous axes",
            Self::Profile => "profile",
            Self::ProfileShares => "profile, fits added (1, 0.5, 0.25)",
            Self::ProfileBonus => "profile, best + 0.15 of second",
            Self::ProfileVaried => "profile, row varied by interest",
        }
    }
}

/// A taste ready to score books with one method.
enum Scorer {
    /// The seed works' centroid.
    Centroid(Vec<f32>),
    /// The axes with the scales the previous method gave them.
    Previous(Vec<AxisScale>),
    /// The profile, how a book's fits on its axes make one score, and the
    /// seed works' centroid, which scores for a profile with no axis as it
    /// does in a ranking.
    Profile(Box<SemanticProfile>, Rule, Vec<f32>),
}

/// How a book's fits on a profile's axes make one score.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Rule {
    /// The best axis: what a ranking uses.
    Best,
    /// The best axis in full, the second at half, the third at a quarter.
    Shares,
    /// The best axis and 0.15 of the second.
    Bonus,
    /// The best axis, and the row varied by interest afterwards.
    Varied,
}

impl Scorer {
    /// Builds the scorer of `method` for `seeds`.
    ///
    /// # Arguments
    ///
    /// * `pool` - The candidates on offer, which only the previous
    ///   method measures against.
    fn build(method: Method, fixture: &Fixture, seeds: &[(usize, f64)], pool: &[usize]) -> Self {
        let axis_seeds: Vec<AxisSeed> = seeds
            .iter()
            .map(|(book, weight)| AxisSeed {
                work_id: fixture.items[*book].id.clone(),
                weight: *weight,
                vector: fixture.items[*book].vector.clone(),
            })
            .collect();
        match method {
            Method::Centroid => {
                let members: Vec<(f64, &[f32])> = axis_seeds
                    .iter()
                    .map(|seed| (seed.weight, seed.vector.as_slice()))
                    .collect();
                Self::Centroid(axis_centroid(&members).unwrap_or_default())
            }
            Method::Previous => {
                let groups = cluster(&axis_seeds);
                let mean_weight = |group: &Vec<usize>| {
                    group.iter().map(|m| axis_seeds[*m].weight).sum::<f64>()
                        / f64::from(u32::try_from(group.len().max(1)).unwrap())
                };
                let heaviest = groups.iter().map(mean_weight).fold(0.0_f64, f64::max);
                Self::Previous(
                    groups
                        .iter()
                        .filter_map(|group| {
                            let members: Vec<(f64, &[f32])> = group
                                .iter()
                                .map(|m| (axis_seeds[*m].weight, axis_seeds[*m].vector.as_slice()))
                                .collect();
                            let centroid = axis_centroid(&members)?;
                            let weight: f64 = members.iter().map(|(weight, _)| weight).sum();
                            let near: f64 = members
                                .iter()
                                .map(|(weight, vector)| {
                                    weight * f64::from(cosine(&centroid, vector))
                                })
                                .sum::<f64>()
                                / weight;
                            let mut offered: Vec<f32> = pool
                                .iter()
                                .map(|book| cosine(&centroid, &fixture.items[*book].vector))
                                .collect();
                            offered.sort_by(f32::total_cmp);
                            let far = offered.get(offered.len() * 3 / 4).copied()?;
                            // A mean of cosines is within -1..=1.
                            #[allow(clippy::cast_possible_truncation)]
                            let near = near as f32;
                            #[allow(clippy::cast_possible_truncation)]
                            let strength = (mean_weight(group) / heaviest).sqrt() as f32;
                            Some(AxisScale {
                                centroid,
                                near,
                                far: far.min(near - 0.02),
                                strength,
                            })
                        })
                        .collect(),
                )
            }
            Method::Profile
            | Method::ProfileShares
            | Method::ProfileBonus
            | Method::ProfileVaried => {
                let rule = match method {
                    Method::ProfileShares => Rule::Shares,
                    Method::ProfileBonus => Rule::Bonus,
                    Method::ProfileVaried => Rule::Varied,
                    Method::Centroid | Method::Previous | Method::Profile => Rule::Best,
                };
                let books: Vec<AxisBook> = seeds
                    .iter()
                    .map(|(book, weight)| AxisBook {
                        title: fixture.items[*book].title.clone(),
                        genres: Some(fixture.items[*book].genres.clone()),
                        weight: *weight,
                        ..AxisBook::default()
                    })
                    .collect();
                let wanted = axis_seeds.len();
                let members: Vec<(f64, &[f32])> = axis_seeds
                    .iter()
                    .map(|seed| (seed.weight, seed.vector.as_slice()))
                    .collect();
                let centroid = axis_centroid(&members).unwrap_or_default();
                Self::Profile(
                    Box::new(profile_of(
                        &space(),
                        axis_seeds,
                        books,
                        &|_| vec![Evidence::Held],
                        Some(&fixture.reference),
                        wanted,
                    )),
                    rule,
                    centroid,
                )
            }
        }
    }

    /// The score of a book and what orders books that score the same: the
    /// cosine to the nearest axis.
    fn score(&self, vector: &[f32]) -> (f32, f32) {
        match self {
            Self::Centroid(centroid) => (cosine(centroid, vector), 0.0),
            Self::Previous(axes) => {
                let placed: Vec<(f32, f32)> = axes
                    .iter()
                    .filter_map(|axis| {
                        let closeness = axis.closeness(vector)?;
                        Some((axis.fit(closeness) * axis.strength, closeness))
                    })
                    .collect();
                let mut parts: Vec<f32> =
                    placed.iter().map(|(fit, _)| fit.clamp(0.0, 1.0)).collect();
                parts.sort_by(|a, b| b.total_cmp(a));
                let part = |at: usize| parts.get(at).copied().unwrap_or(0.0);
                (
                    part(0) + 0.5 * part(1) + 0.25 * part(2),
                    placed.iter().map(|(_, c)| *c).fold(-1.0, f32::max),
                )
            }
            Self::Profile(profile, _, centroid) if profile.axes.is_empty() => {
                (cosine(centroid, vector), 0.0)
            }
            Self::Profile(profile, rule, _) => match profile.fit(&space(), vector) {
                Ok(fit) => {
                    let mut parts: Vec<f32> = fit
                        .axes
                        .iter()
                        .zip(&profile.axes)
                        .map(|(placed, axis)| placed.fit * axis.pull())
                        .collect();
                    parts.sort_by(|a, b| b.total_cmp(a));
                    let part = |at: usize| parts.get(at).copied().unwrap_or(0.0);
                    let score = match rule {
                        Rule::Best | Rule::Varied => fit.aggregate,
                        Rule::Shares => part(0) + 0.5 * part(1) + 0.25 * part(2),
                        Rule::Bonus => part(0) + 0.15 * part(1),
                    };
                    (
                        score,
                        fit.axes
                            .iter()
                            .map(|axis| axis.closeness)
                            .fold(-1.0, f32::max),
                    )
                }
                Err(_) => (0.0, -1.0),
            },
        }
    }

    /// `pool` ordered best first.
    fn ranked(&self, fixture: &Fixture, pool: &[usize]) -> Vec<(usize, f32)> {
        let mut scored: Vec<(usize, (f32, f32))> = pool
            .iter()
            .map(|book| (*book, self.score(&fixture.items[*book].vector)))
            .collect();
        scored.sort_by(|a, b| {
            b.1 .0
                .total_cmp(&a.1 .0)
                .then(b.1 .1.total_cmp(&a.1 .1))
                .then_with(|| fixture.items[a.0].id.cmp(&fixture.items[b.0].id))
        });
        let ranked: Vec<(usize, f32)> = scored
            .into_iter()
            .map(|(book, (score, _))| (book, score))
            .collect();
        let Self::Profile(profile, Rule::Varied, _) = self else {
            return ranked;
        };
        let axes: Vec<(f32, Option<usize>)> = ranked
            .iter()
            .map(|(book, score)| {
                let axis = profile
                    .fit(&space(), &fixture.items[*book].vector)
                    .ok()
                    .and_then(|fit| fit.best_axis());
                (*score, axis)
            })
            .collect();
        varied_order(&axes, TOP, SIMILAR)
            .into_iter()
            .map(|at| ranked[at])
            .collect()
    }
}

/// What one method did for one case.
#[derive(Default, Clone, Copy)]
struct Measures {
    /// Relevant books among the ten best, over the most there could be.
    recall: f64,
    /// NDCG of the ten best.
    ndcg: f64,
    /// The share of the taste's interests represented in the ten best.
    interests: f64,
    /// Whether the small interest is represented, when the case has one.
    minority: Option<f64>,
    /// How much of the ten best stays when one seed work is left out
    /// (the mean Jaccard overlap).
    stability: f64,
    /// The most a book's score moved when half of the other candidates
    /// were taken away.
    pool_shift: f64,
    /// The share of books of another kind that read as similar.
    false_similar: f64,
    /// The share of books of the taste's kinds that read as similar.
    true_similar: f64,
}

/// A number of books as a float.
fn float(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap())
}

/// Evaluates one case with one method.
fn measure(fixture: &Fixture, case: &Case, method: Method) -> Measures {
    let seeded: HashSet<usize> = case.seeds.iter().map(|(book, _)| *book).collect();
    let pool: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !seeded.contains(book))
        .collect();
    let relevant = |book: usize| {
        fixture.items[book]
            .kinds
            .iter()
            .any(|kind| case.interests.contains(kind))
    };
    let scorer = Scorer::build(method, fixture, &case.seeds, &pool);
    let ranked = scorer.ranked(fixture, &pool);
    let top: Vec<usize> = ranked.iter().take(TOP).map(|(book, _)| *book).collect();
    let most = pool.iter().filter(|book| relevant(**book)).count().min(TOP);
    let hits = top.iter().filter(|book| relevant(**book)).count();
    let gain = |places: &mut dyn Iterator<Item = usize>| -> f64 {
        places.map(|place| 1.0 / (float(place) + 2.0).log2()).sum()
    };
    let dcg = gain(
        &mut top
            .iter()
            .enumerate()
            .filter(|(_, book)| relevant(**book))
            .map(|(place, _)| place),
    );
    let ideal = gain(&mut (0..most));
    let represented = case
        .interests
        .iter()
        .filter(|kind| {
            top.iter()
                .any(|book| fixture.items[*book].kinds.contains(kind))
        })
        .count();
    let minority = case.minority.map(|kind| {
        f64::from(u8::from(
            top.iter()
                .any(|book| fixture.items[*book].kinds.contains(&kind)),
        ))
    });
    // Leave one seed out, for up to five of them.
    let top_set: BTreeSet<usize> = top.iter().copied().collect();
    let mut overlaps = Vec::new();
    for left_out in 0..case.seeds.len().min(5) {
        let seeds: Vec<(usize, f64)> = case
            .seeds
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != left_out)
            .map(|(_, seed)| *seed)
            .collect();
        if seeds.len() < 2 {
            continue;
        }
        let other: BTreeSet<usize> = Scorer::build(method, fixture, &seeds, &pool)
            .ranked(fixture, &pool)
            .into_iter()
            .take(TOP)
            .map(|(book, _)| book)
            .collect();
        let both = top_set.intersection(&other).count();
        let either = top_set.union(&other).count().max(1);
        overlaps.push(float(both) / float(either));
    }
    let stability = if overlaps.is_empty() {
        1.0
    } else {
        overlaps.iter().sum::<f64>() / float(overlaps.len())
    };
    // The same books scored with half of the other candidates gone.
    let half: Vec<usize> = pool.iter().copied().step_by(2).collect();
    let halved = Scorer::build(method, fixture, &case.seeds, &half);
    let pool_shift = half
        .iter()
        .take(40)
        .map(|book| {
            let vector = &fixture.items[*book].vector;
            f64::from((scorer.score(vector).0 - halved.score(vector).0).abs())
        })
        .fold(0.0_f64, f64::max);
    // Books that clearly are, and clearly are not, of the taste's kinds.
    let share_similar = |of_taste: bool| {
        let judged: Vec<&(usize, f32)> = ranked
            .iter()
            .filter(|(book, _)| !fixture.items[*book].kinds.is_empty())
            .filter(|(book, _)| relevant(*book) == of_taste)
            .collect();
        let similar = judged.iter().filter(|(_, score)| *score > SIMILAR).count();
        float(similar) / float(judged.len().max(1))
    };
    Measures {
        recall: float(hits) / float(most.max(1)),
        ndcg: if ideal > 0.0 { dcg / ideal } else { 0.0 },
        interests: float(represented) / float(case.interests.len().max(1)),
        minority,
        stability,
        pool_shift,
        false_similar: share_similar(false),
        true_similar: share_similar(true),
    }
}

/// The mean of each measure over `all`.
fn mean(all: &[Measures]) -> Measures {
    let count = float(all.len().max(1));
    let sum = |of: fn(&Measures) -> f64| all.iter().map(of).sum::<f64>() / count;
    let minorities: Vec<f64> = all.iter().filter_map(|m| m.minority).collect();
    Measures {
        recall: sum(|m| m.recall),
        ndcg: sum(|m| m.ndcg),
        interests: sum(|m| m.interests),
        minority: (!minorities.is_empty())
            .then(|| minorities.iter().sum::<f64>() / float(minorities.len())),
        stability: sum(|m| m.stability),
        pool_shift: all.iter().map(|m| m.pool_shift).fold(0.0, f64::max),
        false_similar: sum(|m| m.false_similar),
        true_similar: sum(|m| m.true_similar),
    }
}

/// One row of the report.
fn row(report: &mut String, label: &str, method: Method, cases: usize, m: &Measures) {
    let similar = if method == Method::Centroid {
        // A plain cosine has no threshold that means "similar".
        "n/a | n/a".to_string()
    } else {
        format!("{:.2} | {:.2}", m.true_similar, m.false_similar)
    };
    writeln!(
        report,
        "| {label} | {cases} | {} | {:.3} | {:.3} | {:.2} | {} | {:.2} | {:.3} | {similar} |",
        method.name(),
        m.recall,
        m.ndcg,
        m.interests,
        m.minority
            .map_or_else(|| "n/a".to_string(), |share| format!("{share:.2}")),
        m.stability,
        m.pool_shift,
    )
    .unwrap();
}

/// Every case with every method: the measures by family, then overall.
fn evaluate(fixture: &Fixture) -> BTreeMap<(&'static str, Method), Vec<Measures>> {
    let mut by_family: BTreeMap<(&'static str, Method), Vec<Measures>> = BTreeMap::new();
    for case in cases(fixture) {
        for method in Method::ALL {
            by_family
                .entry((case.family, method))
                .or_default()
                .push(measure(fixture, &case, method));
        }
    }
    by_family
}

#[test]
fn the_profile_is_evaluated_on_real_vectors() {
    let fixture = fixture();
    assert_eq!(fixture.reference.vectors.len(), 192);
    let by_family = evaluate(&fixture);
    let mut report = String::from(
        "| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    let mut overall: BTreeMap<Method, Vec<Measures>> = BTreeMap::new();
    for ((family, method), measures) in &by_family {
        row(
            &mut report,
            family,
            *method,
            measures.len(),
            &mean(measures),
        );
        overall.entry(*method).or_default().extend(measures);
    }
    for (method, measures) in &overall {
        row(
            &mut report,
            "**All**",
            *method,
            measures.len(),
            &mean(measures),
        );
    }
    println!("{report}");

    let all = |method: Method| mean(&overall[&method]);
    let (centroid, previous, profile, shares) = (
        all(Method::Centroid),
        all(Method::Previous),
        all(Method::Profile),
        all(Method::ProfileShares),
    );
    // A book's fit does not depend on what else is on offer.
    assert!(
        profile.pool_shift.abs() < f64::EPSILON,
        "{}",
        profile.pool_shift
    );
    assert!(previous.pool_shift > 0.05, "{}", previous.pool_shift);
    // The guard rails: what this head measures, less a margin. A change
    // that lowers them is a change to look at, not noise.
    assert!(
        profile.ndcg > centroid.ndcg,
        "{} {}",
        profile.ndcg,
        centroid.ndcg
    );
    assert!(
        profile.ndcg > previous.ndcg - 0.01,
        "{} {}",
        profile.ndcg,
        previous.ndcg
    );
    assert!(profile.ndcg > 0.94, "{}", profile.ndcg);
    assert!(profile.false_similar < 0.10, "{}", profile.false_similar);
    assert!(profile.true_similar > previous.true_similar);
    // Scoring by the best axis is what shows a small interest.
    assert!(profile.minority > shares.minority && profile.minority > previous.minority);
    // Sharing the row shows more of a taste for little of the ranking.
    let varied = all(Method::ProfileVaried);
    assert!(varied.interests > profile.interests, "{}", varied.interests);
    assert!(varied.ndcg > profile.ndcg - 0.02, "{}", varied.ndcg);
    // The same taste gives the same profile, run after run.
    let case = &cases(&fixture)[0];
    let build = || match Scorer::build(Method::Profile, &fixture, &case.seeds, &[]) {
        Scorer::Profile(profile, ..) => profile.revision,
        _ => unreachable!("the profile method builds a profile"),
    };
    assert_eq!(build(), build());
}

#[test]
fn the_exported_tastes_are_profiled_and_costed() {
    let fixture = fixture();
    let by_id: BTreeMap<&str, usize> = fixture
        .items
        .iter()
        .enumerate()
        .map(|(at, item)| (item.id.as_str(), at))
        .collect();
    let mut report = String::new();
    for (subject, exported) in &fixture.tastes {
        let seeds: Vec<(usize, f64)> = exported
            .iter()
            .map(|seed| (by_id[seed.work_id.as_str()], seed.weight))
            .collect();
        let started = Instant::now();
        let Scorer::Profile(profile, ..) = Scorer::build(Method::Profile, &fixture, &seeds, &[])
        else {
            unreachable!("the profile method builds a profile");
        };
        let built = started.elapsed();
        let pool: Vec<usize> = (0..fixture.items.len()).collect();
        let started = Instant::now();
        for book in &pool {
            let _ = profile.fit(&space(), &fixture.items[*book].vector);
        }
        let scored = started.elapsed();
        let bytes = profile.encode().unwrap().len();
        writeln!(
            report,
            "\n{subject}: {} seed works, {} axes, {} unplaced; built in {:.1} ms, {:.1} µs a book, {bytes} bytes stored (384 dimensions: about {} bytes)",
            seeds.len(),
            profile.axes.len(),
            profile.unplaced.len(),
            built.as_secs_f64() * 1e3,
            scored.as_secs_f64() * 1e6 / float(pool.len()),
            bytes + profile.axes.len() * (384 - 128) * 8,
        )
        .unwrap();
        let before: BTreeSet<&str> = exported.iter().map(|seed| seed.axis.as_str()).collect();
        writeln!(report, "  axes at the measured head: {before:?}").unwrap();
        for axis in &profile.axes {
            let titles: Vec<&str> = axis
                .members
                .iter()
                .map(|member| fixture.items[by_id[member.work_id.as_str()]].title.as_str())
                .collect();
            writeln!(
                report,
                "  {} (near {:.2}, far {:.2}, strength {:.2}): {}",
                axis.name,
                axis.near,
                axis.far,
                axis.strength,
                titles.join("; ")
            )
            .unwrap();
        }
        let unplaced: Vec<&str> = profile
            .unplaced
            .iter()
            .map(|member| fixture.items[by_id[member.work_id.as_str()]].title.as_str())
            .collect();
        writeln!(report, "  unplaced: {}", unplaced.join("; ")).unwrap();
        // A few books a reader would place at once, on each axis.
        for title in PROBES {
            let Some(item) = fixture.items.iter().find(|item| item.title == *title) else {
                continue;
            };
            let fit = profile.fit_known(&space(), &item.vector, &item.id).unwrap();
            let fits: Vec<String> = fit
                .axes
                .iter()
                .map(|axis| format!("{:.2}", axis.fit))
                .collect();
            writeln!(report, "  {title}: {}", fits.join(" / ")).unwrap();
        }
        // Every seed work is on an axis or unplaced, once.
        let placed: usize = profile.axes.iter().map(|axis| axis.members.len()).sum();
        assert_eq!(placed + profile.unplaced.len(), seeds.len(), "{subject}");
        assert!(profile.is_calibrated());
        // A stored profile reads back as it was written.
        assert_eq!(
            SemanticProfile::decode(&profile.encode().unwrap()).as_ref(),
            Some(&*profile)
        );
    }
    println!("{report}");
}
