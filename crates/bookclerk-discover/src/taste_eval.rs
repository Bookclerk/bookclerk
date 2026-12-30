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
//! in it, against the upper quartile of the candidates on offer), the
//! profile as an install builds it, its scales measured from the seed
//! works alone ([`crate::taste_profile`]), and the same profile measured
//! against a background instead: the corpus of invented books installs
//! once embedded, real books of every kind, and real books of the
//! taste's own kinds. No model is called: the harness reads vectors
//! only.
//!
//! A second test measures how much of a ranking follows the names of the
//! seeds' authors rather than kinds of book, on extra tastes shaped by
//! authors, and compares text formats when an export of several is named
//! (`BOOKCLERK_TASTE_EVAL_VARIANTS`).
//!
//! A third test measures harder tastes ([`harder_cases`]): within one
//! kind, wishes only, a large household and low-rated works, with a
//! conventional recall of the 100 best.
//!
//! A fourth test measures search by meaning on the same model's vectors
//! ([`SEARCH_FIXTURE`]): 40 judged queries (genre labels, paraphrases,
//! known books described without their titles, and paraphrases in six
//! other languages) ranked by cosine and, as a baseline, by shared words.
//!
//! A fifth test measures how much a visited work should count
//! ([`visits`]).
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

#[path = "taste_eval_grouping.rs"]
mod grouping;
#[path = "taste_eval_visits.rs"]
mod visits;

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
    /// Its authors, each reduced to lowercase letters and digits so that
    /// "J.R.R. Tolkien" and "J. R. R. Tolkien" are one author
    /// ([`author_key`]).
    authors: Vec<String>,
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

/// An author as the harness compares authors: lowercase letters and
/// digits only, so spacing and initials' dots do not split one author.
fn author_key(author: &str) -> String {
    author
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Reads the fixture.
fn fixture() -> Fixture {
    // Another export in the same format can be evaluated without a
    // rebuild of the fixture: the full 384 dimensions, another model.
    let other = std::env::var("BOOKCLERK_TASTE_EVAL_FIXTURE")
        .ok()
        .map(|path| std::fs::read_to_string(path).expect("the fixture named by the environment"));
    parse_fixture(other.as_deref().unwrap_or(FIXTURE).lines(), "run7")
}

/// Reads fixture rows: books, reference corpus and seeds, six fields a
/// row.
///
/// # Arguments
///
/// * `lines` - The rows.
/// * `reference_id` - What the reference corpus of these rows is called.
fn parse_fixture<'a>(lines: impl Iterator<Item = &'a str>, reference_id: &str) -> Fixture {
    let mut items = Vec::new();
    let mut reference = Vec::new();
    let mut tastes: BTreeMap<String, Vec<ExportedSeed>> = BTreeMap::new();
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 6, "{line}");
        match fields[0] {
            "work" | "candidate" => items.push(Item {
                id: fields[1].to_string(),
                title: fields[2].to_string(),
                authors: fields[3]
                    .split(',')
                    .map(author_key)
                    .filter(|author| !author.is_empty())
                    .collect(),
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
            id: reference_id.to_string(),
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

/// The kinds the fixture's books are of: those of [`KINDS`] in its
/// order, then any other kind (a measuring fixture's own, such as
/// sub-genres) in the order its books first name it.
fn kinds_in(fixture: &Fixture) -> Vec<&'static str> {
    let mut kinds: Vec<&'static str> = KINDS
        .iter()
        .map(|(kind, _)| *kind)
        .filter(|kind| fixture.items.iter().any(|item| item.kinds.contains(kind)))
        .collect();
    for item in &fixture.items {
        for kind in &item.kinds {
            if !kinds.contains(kind) {
                kinds.push(kind);
            }
        }
    }
    kinds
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
    let kinds: Vec<(&'static str, Vec<usize>)> = kinds_in(fixture)
        .into_iter()
        .map(|kind| (kind, of_kind(kind)))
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
    /// The shared profile as an install builds it, its scales measured
    /// from the seed works alone, a book scored by its best axis: what a
    /// ranking uses.
    Profile,
    /// The shared profile, a book's fits added up at 1, 0.5 and 0.25.
    ProfileShares,
    /// The shared profile, the best axis and 0.15 of the second.
    ProfileBonus,
    /// The shared profile as shipped, the row then shared out between
    /// the interests by their weight ([`varied_order`]).
    ProfileVaried,
    /// The profile's axes, a book scored by its plain cosine to its
    /// nearest axis times the axis's pull: an order, with no point on it
    /// that means "similar".
    RawAxes,
    /// The profile measured against the corpus of 192 invented books
    /// that installs embedded before scales came from the seed works.
    InventedCorpus,
    /// The profile measured against real books in place of the corpus:
    /// [`BACKGROUND`] of the fixture's books that are no seed, at most
    /// [`BACKGROUND_PER_AUTHOR`] by one author, picked by a hash of
    /// their ids.
    RealBooks,
    /// As [`Method::RealBooks`], the books all of the seed works' own
    /// kinds: the library of a household with one taste.
    RealBooksOfTheTaste,
}

impl Method {
    /// Every method, in report order.
    const ALL: [Self; 10] = [
        Self::Centroid,
        Self::Previous,
        Self::Profile,
        Self::ProfileShares,
        Self::ProfileBonus,
        Self::ProfileVaried,
        Self::RawAxes,
        Self::InventedCorpus,
        Self::RealBooks,
        Self::RealBooksOfTheTaste,
    ];

    /// What the report calls it.
    fn name(self) -> &'static str {
        match self {
            Self::Centroid => "one centroid",
            Self::Previous => "previous axes",
            Self::Profile => "profile",
            Self::ProfileShares => "profile, fits added (1, 0.5, 0.25)",
            Self::ProfileBonus => "profile, best + 0.15 of second",
            Self::ProfileVaried => "profile, row shared by interest",
            Self::RawAxes => "profile, plain cosine to the nearest axis",
            Self::InventedCorpus => "background of the invented corpus",
            Self::RealBooks => "background of real books, every kind",
            Self::RealBooksOfTheTaste => "background of real books, the taste's kinds",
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
    /// The plain cosine to an axis times its pull, the largest of them.
    Raw,
}

/// How many real books stand in for the reference corpus: as many as the
/// corpus has.
const BACKGROUND: usize = 192;

/// The most books by one author among them.
const BACKGROUND_PER_AUTHOR: usize = 2;

/// A number from a book's id that is the same on every run: FNV-1a.
fn id_hash(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Real books to measure a profile against in place of the corpus.
///
/// # Arguments
///
/// * `seeds` - The taste's seed works, which are never among them.
/// * `of_the_taste` - Whether only books that share a kind with a seed
///   work are taken.
fn background(fixture: &Fixture, seeds: &[(usize, f64)], of_the_taste: bool) -> Reference {
    let seeded: HashSet<usize> = seeds.iter().map(|(book, _)| *book).collect();
    let kinds: BTreeSet<&str> = seeds
        .iter()
        .flat_map(|(book, _)| fixture.items[*book].kinds.iter().copied())
        .collect();
    let mut books: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !seeded.contains(book))
        .filter(|book| {
            !of_the_taste
                || fixture.items[*book]
                    .kinds
                    .iter()
                    .any(|kind| kinds.contains(kind))
        })
        .collect();
    books.sort_by_key(|book| (id_hash(&fixture.items[*book].id), *book));
    let mut by_author: BTreeMap<&str, usize> = BTreeMap::new();
    let mut vectors = Vec::new();
    for book in books {
        let author = fixture.items[book]
            .authors
            .first()
            .map_or("", String::as_str);
        let taken = by_author.entry(author).or_default();
        if !author.is_empty() && *taken >= BACKGROUND_PER_AUTHOR {
            continue;
        }
        *taken += 1;
        vectors.push(fixture.items[book].vector.clone());
        if vectors.len() == BACKGROUND {
            break;
        }
    }
    Reference {
        id: if of_the_taste {
            "books-of-the-taste"
        } else {
            "books"
        }
        .to_string(),
        vectors,
    }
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
                age: 0,
                first_age: 0,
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
            | Method::ProfileVaried
            | Method::RawAxes
            | Method::InventedCorpus
            | Method::RealBooks
            | Method::RealBooksOfTheTaste => {
                let rule = match method {
                    Method::ProfileShares => Rule::Shares,
                    Method::ProfileBonus => Rule::Bonus,
                    Method::ProfileVaried => Rule::Varied,
                    Method::RawAxes => Rule::Raw,
                    Method::Centroid
                    | Method::Previous
                    | Method::Profile
                    | Method::InventedCorpus
                    | Method::RealBooks
                    | Method::RealBooksOfTheTaste => Rule::Best,
                };
                let real_books = match method {
                    Method::RealBooks => Some(background(fixture, seeds, false)),
                    Method::RealBooksOfTheTaste => Some(background(fixture, seeds, true)),
                    Method::Centroid
                    | Method::Previous
                    | Method::Profile
                    | Method::ProfileShares
                    | Method::ProfileBonus
                    | Method::ProfileVaried
                    | Method::RawAxes
                    | Method::InventedCorpus => None,
                };
                let reference = match method {
                    Method::InventedCorpus => Some(&fixture.reference),
                    Method::RealBooks | Method::RealBooksOfTheTaste => real_books.as_ref(),
                    Method::Centroid
                    | Method::Previous
                    | Method::Profile
                    | Method::ProfileShares
                    | Method::ProfileBonus
                    | Method::ProfileVaried
                    | Method::RawAxes => None,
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
                        reference,
                        wanted,
                        None,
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
                        Rule::Raw => fit
                            .axes
                            .iter()
                            .zip(&profile.axes)
                            .map(|(placed, axis)| placed.closeness * axis.pull())
                            .fold(-1.0, f32::max),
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
        let axes: Vec<_> = ranked
            .iter()
            .map(|(book, score)| {
                let axis = profile
                    .fit(&space(), &fixture.items[*book].vector)
                    .ok()
                    .filter(|_| *score > SIMILAR)
                    .and_then(|fit| fit.best_axis())
                    .map(|at| profile.axes[at].row_interest(at));
                (*score, axis)
            })
            .collect();
        varied_order(&axes, TOP, 0, |_| true)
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
    /// Whether the taste was given an axis at all: without one a ranking
    /// falls back to the one centroid. Always 1 for a method with no
    /// profile.
    placed: f64,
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
        placed: match &scorer {
            Scorer::Profile(profile, ..) if profile.axes.is_empty() => 0.0,
            Scorer::Profile(..) | Scorer::Centroid(_) | Scorer::Previous(_) => 1.0,
        },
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
        placed: sum(|m| m.placed),
    }
}

/// One row of the report.
fn row(report: &mut String, label: &str, method: Method, cases: usize, m: &Measures) {
    let similar = if matches!(method, Method::Centroid | Method::RawAxes) {
        // A plain cosine has no threshold that means "similar".
        "n/a | n/a".to_string()
    } else {
        format!("{:.2} | {:.2}", m.true_similar, m.false_similar)
    };
    writeln!(
        report,
        "| {label} | {cases} | {} | {:.3} | {:.3} | {:.2} | {} | {:.2} | {:.3} | {similar} | {:.2} |",
        method.name(),
        m.recall,
        m.ndcg,
        m.interests,
        m.minority
            .map_or_else(|| "n/a".to_string(), |share| format!("{share:.2}")),
        m.stability,
        m.pool_shift,
        m.placed,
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
        "| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind | Given an axis |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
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
    // A scale from the seed works alone is a strict one: fewer books of
    // the taste's own kinds read as similar than against a background,
    // and hardly any of another kind do. Fine interests whose siblings do
    // not set each other's floor: 0.55 read as similar, against 0.53 for
    // the six axes they replaced, for 0.05 of another kind against 0.03.
    assert!(profile.true_similar > 0.53, "{}", profile.true_similar);
    // Nothing is lost in the order by measuring without a background,
    // and less of another kind reads as similar.
    let invented = all(Method::InventedCorpus);
    assert!(
        profile.ndcg > invented.ndcg - 0.01,
        "{} {}",
        profile.ndcg,
        invented.ndcg
    );
    assert!(profile.false_similar <= invented.false_similar);
    assert!(profile.minority >= invented.minority);
    // A background of real books follows what the books happen to be:
    // drawn from the taste's own kinds, as a library of one taste is,
    // it drops axes and orders worse than the one centroid.
    let of_the_taste = all(Method::RealBooksOfTheTaste);
    assert!(of_the_taste.placed < 0.9, "{}", of_the_taste.placed);
    assert!(
        of_the_taste.ndcg < profile.ndcg - 0.02,
        "{}",
        of_the_taste.ndcg
    );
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
        assert!(!profile.has_background());
        // A stored profile reads back as it was written.
        assert_eq!(
            SemanticProfile::decode(&profile.encode().unwrap()).as_ref(),
            Some(&*profile)
        );
    }
    println!("{report}");
}

// Content and entity affinity (taste design, Phase 4 Part A).
//
// A book's text names its authors and series, and the ranking scores a
// liked author again on its own. These measures show how much of a
// taste's ranking follows names rather than kinds of book, so that text
// formats without names can be compared with today's on the same books.
// They read the fixture's author column; the fixture has no series, so an
// author's run of books stands in for a long series.

/// Points the ranking added per unit of a liked author's weight, summed
/// over a book's liked authors, before the points were capped. Kept to
/// show the change; the ranking now uses
/// [`crate::recommend::liked_person_points`].
const UNCAPPED_AUTHOR_POINTS: f64 = 0.9;

/// Points the ranking adds per unit of semantic score above
/// [`SIMILAR`] (`docs/internals/discovery.md`, *Scoring similarity*).
const SIMILARITY_POINTS: f64 = 6.0;

/// The share of an axis's weight one author must hold for the axis to
/// count as made of that author.
const AUTHOR_PURE: f64 = 0.5;

/// What one method did for one case, about names.
#[derive(Default, Clone, Copy)]
struct EntityMeasures {
    /// NDCG of the ten best, as in [`Measures::ndcg`].
    ndcg: f64,
    /// Recall of the ten best when every book by an author of the seeds
    /// is taken out of the pool first: how well the taste finds its kinds
    /// among authors it has not read.
    new_author_recall: f64,
    /// The share of the ten best by an author of the seeds, semantic
    /// score alone.
    name_share: f64,
    /// The share of the profile's axes that one author holds more than
    /// half of; `None` for a method without axes.
    author_pure_axes: Option<f64>,
    /// The share of the ten best by an author of the seeds once the
    /// ranking's liked-author points are added to the semantic points.
    ranked_name_share: f64,
    /// The share of the ten best that stays when the liked-author points
    /// are added (books kept over ten, per case): low means names decide
    /// the row.
    ranked_kept: f64,
    /// [`EntityMeasures::ranked_name_share`] with the uncapped points the
    /// ranking used before ([`UNCAPPED_AUTHOR_POINTS`]).
    uncapped_name_share: f64,
    /// [`EntityMeasures::ranked_kept`] with the uncapped points the ranking
    /// used before.
    uncapped_kept: f64,
    /// The share of the ten best by an author of the seeds but of no kind
    /// the taste is interested in, semantic score alone: an author's
    /// other kinds of book reached by name.
    off_kind_share: f64,
    /// [`EntityMeasures::off_kind_share`] with today's liked-author points.
    ranked_off_kind: f64,
    /// [`EntityMeasures::off_kind_share`] with the uncapped points from
    /// before.
    uncapped_off_kind: f64,
    /// The share of the ten best of a kind the taste is interested in,
    /// with today's liked-author points: whether the points lift books
    /// the taste wants.
    ranked_relevant: f64,
    /// [`EntityMeasures::ranked_relevant`] with the uncapped points from
    /// before.
    uncapped_relevant: f64,
}

/// The ten best once liked-author points are added to the semantic points.
///
/// # Arguments
///
/// * `ranked` - books with their semantic scores, best first.
/// * `named` - the liked-author points for the weights of a book's seed
///   authors and the book's fit to the taste's axes (`None` for a method
///   without axes).
/// * `axes` - whether the scores are fits to a profile's axes.
fn ranked_with_names(
    fixture: &Fixture,
    ranked: &[(usize, f32)],
    authors: &BTreeMap<String, f64>,
    named: fn(&[f64], Option<f32>) -> f64,
    axes: bool,
) -> Vec<usize> {
    let mut with_names: Vec<(usize, f64)> = ranked
        .iter()
        .map(|(book, score)| {
            let semantic = if *score > SIMILAR {
                f64::from(*score) * SIMILARITY_POINTS
            } else {
                0.0
            };
            let weights: Vec<f64> = fixture.items[*book]
                .authors
                .iter()
                .filter_map(|author| authors.get(author).copied())
                .collect();
            (*book, semantic + named(&weights, axes.then_some(*score)))
        })
        .collect();
    // A stable sort keeps the semantic order among equal points.
    with_names.sort_by(|a, b| b.1.total_cmp(&a.1));
    with_names.iter().take(TOP).map(|(book, _)| *book).collect()
}

/// Today's liked-author points: the strongest author's weight, saturating,
/// times the share the book's fit earns
/// ([`crate::recommend::liked_person_share`]; full without axes).
fn capped_points(weights: &[f64], fit: Option<f32>) -> f64 {
    let strongest = weights.iter().copied().fold(0.0, f64::max);
    crate::recommend::liked_person_points(strongest, crate::recommend::AUTHOR_POINTS_MAX)
        * fit.map_or(1.0, crate::recommend::liked_person_share)
}

/// The points before the cap: every liked author's weight, linear.
fn uncapped_points(weights: &[f64], _fit: Option<f32>) -> f64 {
    weights
        .iter()
        .map(|weight| weight * UNCAPPED_AUTHOR_POINTS)
        .sum()
}

/// The authors of a case's seed works, with the weight each carries.
fn seed_authors(fixture: &Fixture, seeds: &[(usize, f64)]) -> BTreeMap<String, f64> {
    let mut authors: BTreeMap<String, f64> = BTreeMap::new();
    for (book, weight) in seeds {
        for author in &fixture.items[*book].authors {
            *authors.entry(author.clone()).or_default() += weight;
        }
    }
    authors
}

/// Whether a book is by one of `authors`.
fn by_any(item: &Item, authors: &BTreeMap<String, f64>) -> bool {
    item.authors
        .iter()
        .any(|author| authors.contains_key(author))
}

/// The share of `books` by one of `authors`.
fn name_share(fixture: &Fixture, books: &[usize], authors: &BTreeMap<String, f64>) -> f64 {
    let named = books
        .iter()
        .filter(|book| by_any(&fixture.items[**book], authors))
        .count();
    float(named) / float(books.len().max(1))
}

/// Evaluates one case with one method, about names.
fn measure_entities(fixture: &Fixture, case: &Case, method: Method) -> EntityMeasures {
    let seeded: HashSet<usize> = case.seeds.iter().map(|(book, _)| *book).collect();
    let pool: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !seeded.contains(book))
        .collect();
    let authors = seed_authors(fixture, &case.seeds);
    let relevant = |book: usize| {
        fixture.items[book]
            .kinds
            .iter()
            .any(|kind| case.interests.contains(kind))
    };
    let scorer = Scorer::build(method, fixture, &case.seeds, &pool);
    let ranked = scorer.ranked(fixture, &pool);
    let top: Vec<usize> = ranked.iter().take(TOP).map(|(book, _)| *book).collect();

    // Among authors the taste has not read.
    let unread: Vec<usize> = pool
        .iter()
        .copied()
        .filter(|book| !by_any(&fixture.items[*book], &authors))
        .collect();
    let unread_top: Vec<usize> = scorer
        .ranked(fixture, &unread)
        .into_iter()
        .take(TOP)
        .map(|(book, _)| book)
        .collect();
    let most = unread
        .iter()
        .filter(|book| relevant(**book))
        .count()
        .min(TOP);
    let hits = unread_top.iter().filter(|book| relevant(**book)).count();

    // The ranking's points: semantic score above the threshold, and the
    // liked-author points on top, today's and the uncapped ones before.
    let axes = matches!(&scorer, Scorer::Profile(profile, ..) if !profile.axes.is_empty());
    let ranked_top = ranked_with_names(fixture, &ranked, &authors, capped_points, axes);
    let uncapped_top = ranked_with_names(fixture, &ranked, &authors, uncapped_points, axes);
    let off_kind = |books: &[usize]| {
        let off = books
            .iter()
            .filter(|book| by_any(&fixture.items[**book], &authors) && !relevant(**book))
            .count();
        float(off) / float(books.len().max(1))
    };
    let relevant_share = |books: &[usize]| {
        float(books.iter().filter(|book| relevant(**book)).count()) / float(books.len().max(1))
    };
    let top_set: BTreeSet<usize> = top.iter().copied().collect();
    let kept = |books: &[usize]| {
        let set: BTreeSet<usize> = books.iter().copied().collect();
        float(top_set.intersection(&set).count()) / float(top_set.len().max(1))
    };

    let author_pure_axes = match &scorer {
        Scorer::Profile(profile, ..) if !profile.axes.is_empty() => {
            let by_id: BTreeMap<&str, usize> = fixture
                .items
                .iter()
                .enumerate()
                .map(|(at, item)| (item.id.as_str(), at))
                .collect();
            let pure = profile
                .axes
                .iter()
                .filter(|axis| {
                    let members: Vec<(usize, f64)> = axis
                        .members
                        .iter()
                        .filter_map(|member| {
                            by_id
                                .get(member.work_id.as_str())
                                .map(|at| (*at, member.weight))
                        })
                        .collect();
                    let total: f64 = members.iter().map(|(_, weight)| weight).sum();
                    let held = seed_authors(fixture, &members);
                    held.values().any(|weight| *weight > AUTHOR_PURE * total)
                })
                .count();
            Some(float(pure) / float(profile.axes.len()))
        }
        Scorer::Centroid(_) | Scorer::Previous(_) | Scorer::Profile(..) => None,
    };

    EntityMeasures {
        ndcg: measure(fixture, case, method).ndcg,
        new_author_recall: float(hits) / float(most.max(1)),
        name_share: name_share(fixture, &top, &authors),
        author_pure_axes,
        ranked_name_share: name_share(fixture, &ranked_top, &authors),
        ranked_kept: kept(&ranked_top),
        uncapped_name_share: name_share(fixture, &uncapped_top, &authors),
        uncapped_kept: kept(&uncapped_top),
        off_kind_share: off_kind(&top),
        ranked_off_kind: off_kind(&ranked_top),
        uncapped_off_kind: off_kind(&uncapped_top),
        ranked_relevant: relevant_share(&ranked_top),
        uncapped_relevant: relevant_share(&uncapped_top),
    }
}

/// Tastes shaped by names: one author's run, one author across two
/// kinds, and an eclectic taste with no author twice.
fn entity_cases(fixture: &Fixture) -> Vec<Case> {
    // Single-kind books by author, then by kind.
    let mut by_author: BTreeMap<&str, BTreeMap<&'static str, Vec<usize>>> = BTreeMap::new();
    for (at, item) in fixture.items.iter().enumerate() {
        let [kind] = item.kinds.as_slice() else {
            continue;
        };
        for author in &item.authors {
            by_author
                .entry(author.as_str())
                .or_default()
                .entry(kind)
                .or_default()
                .push(at);
        }
    }
    let of_kind_not_by = |kind: &str, author: &str| -> Vec<usize> {
        fixture
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kinds == [kind])
            .filter(|(_, item)| !item.authors.iter().any(|a| a == author))
            .map(|(at, _)| at)
            .collect()
    };
    let mut dice = Dice(0x51_7cc1_b727_220a);
    let mut cases = Vec::new();
    for (author, kinds) in &by_author {
        for (kind, books) in kinds {
            // Six books of one author and two of the kind by others.
            if books.len() >= 6 {
                cases.push(Case {
                    family: "one author's run (6 + 2 others)",
                    seeds: dice
                        .draw(books, 6)
                        .into_iter()
                        .chain(dice.draw(&of_kind_not_by(kind, author), 2))
                        .map(|book| (book, 1.0))
                        .collect(),
                    interests: vec![kind],
                    minority: None,
                });
            }
        }
        // An author with two or more books in each of two kinds.
        let shared: Vec<(&&'static str, &Vec<usize>)> =
            kinds.iter().filter(|(_, books)| books.len() >= 2).collect();
        if let [(first, first_books), (second, second_books), ..] = shared.as_slice() {
            cases.push(Case {
                family: "one author, two kinds (2 + 2, and 3 + 3 by others)",
                seeds: dice
                    .draw(first_books, 2)
                    .into_iter()
                    .chain(dice.draw(second_books, 2))
                    .chain(dice.draw(&of_kind_not_by(first, author), 3))
                    .chain(dice.draw(&of_kind_not_by(second, author), 3))
                    .map(|book| (book, 1.0))
                    .collect(),
                interests: vec![first, second],
                minority: None,
            });
        }
    }
    // Three kinds, four books each, never the same author twice.
    let kinds: Vec<&'static str> = KINDS.iter().map(|(kind, _)| *kind).collect();
    for draw in 0..3_usize {
        let chosen: Vec<&'static str> = (0..3)
            .map(|at| kinds[(draw * 2 + at) % kinds.len()])
            .collect();
        let mut used: HashSet<&str> = HashSet::new();
        let mut seeds = Vec::new();
        for kind in &chosen {
            let books: Vec<usize> = fixture
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.kinds == [*kind])
                .map(|(at, _)| at)
                .collect();
            let mut taken = 0;
            for book in dice.draw(&books, books.len()) {
                let item = &fixture.items[book];
                if taken == 4 || item.authors.iter().any(|a| used.contains(a.as_str())) {
                    continue;
                }
                used.extend(item.authors.iter().map(String::as_str));
                seeds.push((book, 1.0));
                taken += 1;
            }
        }
        cases.push(Case {
            family: "eclectic, no author twice (4 + 4 + 4)",
            seeds,
            interests: chosen,
            minority: None,
        });
    }
    cases
}

/// Books of the fixture whose genre line names `kind`, by author.
fn books_by_author_of_kind<'a>(
    fixture: &'a Fixture,
    kind: &str,
    only: bool,
) -> BTreeMap<&'a str, Vec<usize>> {
    let mut by_author: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (at, item) in fixture.items.iter().enumerate() {
        let fits = if only {
            item.kinds == [kind]
        } else {
            item.kinds.contains(&kind)
        };
        if fits {
            for author in &item.authors {
                by_author.entry(author.as_str()).or_default().push(at);
            }
        }
    }
    by_author
}

/// Held-out tastes about names: no setting of the profile or the ranking
/// was chosen on them.
///
/// Two families: a long run of one author (the fixture has no series, so
/// an author's run of one kind stands in for a large series), and one
/// author's books of one kind when the same author also wrote another
/// kind, which the taste should not be led to by the name.
fn held_out_name_cases(fixture: &Fixture) -> Vec<Case> {
    let kinds: Vec<&'static str> = KINDS.iter().map(|(kind, _)| *kind).collect();
    let not_by = |kind: &str, author: &str| -> Vec<usize> {
        fixture
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kinds == [kind])
            .filter(|(_, item)| !item.authors.iter().any(|a| a == author))
            .map(|(at, _)| at)
            .collect()
    };
    let mut dice = Dice(0x4e1d_0c7a_93b5_e211);
    let mut cases = Vec::new();
    for kind in &kinds {
        // Ten books of a long run and two of the kind by others, three
        // draws each.
        for (author, books) in books_by_author_of_kind(fixture, kind, false) {
            if books.len() >= 12 {
                for _ in 0..3 {
                    cases.push(Case {
                        family: "an author's long run (10 + 2 others)",
                        seeds: dice
                            .draw(&books, 10)
                            .into_iter()
                            .chain(dice.draw(&not_by(kind, author), 2))
                            .map(|book| (book, 1.0))
                            .collect(),
                        interests: vec![kind],
                        minority: None,
                    });
                }
            }
        }
        // An author's books of this kind, three by others, when the
        // author also wrote books of another kind only.
        let here = books_by_author_of_kind(fixture, kind, true);
        for (author, books) in &here {
            let elsewhere = kinds.iter().any(|other| {
                other != kind && books_by_author_of_kind(fixture, other, true).contains_key(author)
            });
            if books.len() >= 2 && elsewhere {
                cases.push(Case {
                    family: "one author's kind, not their other kinds (2 to 3 + 3 others)",
                    seeds: dice
                        .draw(books, books.len().min(3))
                        .into_iter()
                        .chain(dice.draw(&not_by(kind, author), 3))
                        .map(|book| (book, 1.0))
                        .collect(),
                    interests: vec![kind],
                    minority: None,
                });
            }
        }
    }
    cases
}

/// The fixtures to compare, each with what the report calls it: the
/// committed fixture, and every text format of a variants export when
/// `BOOKCLERK_TASTE_EVAL_VARIANTS` names one.
///
/// A variants export holds the rows of a fixture, each led by the name of
/// the text format its vectors were made from (seven fields a row). Every
/// format holds the same books and seeds.
fn variant_fixtures() -> Vec<(String, Fixture)> {
    let Some(path) = std::env::var("BOOKCLERK_TASTE_EVAL_VARIANTS").ok() else {
        return vec![("committed fixture (format 2)".to_string(), fixture())];
    };
    let text = std::fs::read_to_string(path).expect("the variants named by the environment");
    parse_variants(&text)
}

/// Reads a variants export (see [`variant_fixtures`]) into one fixture
/// per text format, every format's books in the first format's order.
///
/// # Panics
///
/// When a row has no variant, or a format lacks a book another has.
fn parse_variants(text: &str) -> Vec<(String, Fixture)> {
    let mut rows: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for line in text.lines() {
        let (variant, row) = line.split_once('\t').expect("a variant leads each row");
        rows.entry(variant).or_default().push(row);
    }
    let mut fixtures: Vec<(String, Fixture)> = rows
        .into_iter()
        .map(|(variant, lines)| {
            (
                variant.to_string(),
                parse_fixture(lines.into_iter(), variant),
            )
        })
        .collect();
    // Cases draw books by position, so every format must list its books
    // in one order: the first format's.
    let order: Vec<String> = fixtures
        .first()
        .map(|(_, first)| first.items.iter().map(|item| item.id.clone()).collect())
        .unwrap_or_default();
    for (variant, fixture) in &mut fixtures {
        let mut by_id: BTreeMap<String, Item> = std::mem::take(&mut fixture.items)
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect();
        fixture.items = order
            .iter()
            .map(|id| {
                by_id
                    .remove(id)
                    .unwrap_or_else(|| panic!("{variant} lacks book {id}"))
            })
            .collect();
        assert!(
            by_id.is_empty(),
            "{variant} has books the first format lacks"
        );
    }
    fixtures
}

#[test]
fn content_and_entity_affinity_is_measured() {
    let mut report = String::from(
        "| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Share of top 10 kept when author points are added | Seed authors in top 10, uncapped points (before) | Share kept, uncapped points (before) | Wanted kinds in top 10 with points (before) |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for (variant, fixture) in variant_fixtures() {
        let mut groups: BTreeMap<(&'static str, Method), Vec<EntityMeasures>> = BTreeMap::new();
        let all_cases: Vec<Case> = cases(&fixture)
            .into_iter()
            .chain(entity_cases(&fixture))
            .collect();
        let named_families: BTreeSet<&str> = entity_cases(&fixture)
            .iter()
            .map(|case| case.family)
            .collect();
        assert_eq!(named_families.len(), 3, "every family of names has a case");
        for case in &all_cases {
            for method in [Method::Centroid, Method::Profile] {
                let measures = measure_entities(&fixture, case, method);
                groups
                    .entry((case.family, method))
                    .or_default()
                    .push(measures);
                groups
                    .entry(("**All**", method))
                    .or_default()
                    .push(measures);
            }
        }
        for ((family, method), measures) in &groups {
            let count = float(measures.len());
            let mean =
                |of: fn(&EntityMeasures) -> f64| measures.iter().map(of).sum::<f64>() / count;
            let pure: Vec<f64> = measures.iter().filter_map(|m| m.author_pure_axes).collect();
            let pure = if pure.is_empty() {
                "n/a".to_string()
            } else {
                format!("{:.2}", pure.iter().sum::<f64>() / float(pure.len()))
            };
            writeln!(
                report,
                "| {variant} | {family} | {} | {} | {:.3} | {:.3} | {:.2} | {pure} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} ({:.2}) |",
                measures.len(),
                method.name(),
                mean(|m| m.ndcg),
                mean(|m| m.new_author_recall),
                mean(|m| m.name_share),
                mean(|m| m.ranked_name_share),
                mean(|m| m.ranked_kept),
                mean(|m| m.uncapped_name_share),
                mean(|m| m.uncapped_kept),
                mean(|m| m.ranked_relevant),
                mean(|m| m.uncapped_relevant),
            )
            .unwrap();
        }
        // Sanity: the measures are shares, and author points can only add
        // seed authors to the row.
        for measures in groups.values().flatten() {
            for share in [
                measures.new_author_recall,
                measures.name_share,
                measures.ranked_name_share,
                measures.ranked_kept,
                measures.uncapped_name_share,
                measures.uncapped_kept,
            ] {
                assert!((0.0..=1.0).contains(&share), "{share}");
            }
            assert!(measures.ranked_name_share + 1e-9 >= measures.name_share);
            assert!(measures.uncapped_name_share + 1e-9 >= measures.name_share);
        }
    }
    println!("{report}");
}

#[test]
fn held_out_name_tastes_are_measured() {
    let mut report = String::from(
        "| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 (semantic / with points / uncapped before) | Seed authors' other kinds in top 10 (semantic / with points / uncapped before) | Wanted kinds in top 10 (with points / uncapped before) |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for (variant, fixture) in variant_fixtures() {
        let cases = held_out_name_cases(&fixture);
        let families: BTreeSet<&str> = cases.iter().map(|case| case.family).collect();
        assert_eq!(families.len(), 2, "every held-out family has a case");
        let mut groups: BTreeMap<(&'static str, Method), Vec<EntityMeasures>> = BTreeMap::new();
        for case in &cases {
            for method in [Method::Centroid, Method::Profile] {
                groups
                    .entry((case.family, method))
                    .or_default()
                    .push(measure_entities(&fixture, case, method));
            }
        }
        for ((family, method), measures) in &groups {
            let count = float(measures.len());
            let mean =
                |of: fn(&EntityMeasures) -> f64| measures.iter().map(of).sum::<f64>() / count;
            writeln!(
                report,
                "| {variant} | {family} | {} | {} | {:.3} | {:.3} | {:.2} / {:.2} / {:.2} | {:.2} / {:.2} / {:.2} | {:.2} / {:.2} |",
                measures.len(),
                method.name(),
                mean(|m| m.ndcg),
                mean(|m| m.new_author_recall),
                mean(|m| m.name_share),
                mean(|m| m.ranked_name_share),
                mean(|m| m.uncapped_name_share),
                mean(|m| m.off_kind_share),
                mean(|m| m.ranked_off_kind),
                mean(|m| m.uncapped_off_kind),
                mean(|m| m.ranked_relevant),
                mean(|m| m.uncapped_relevant),
            )
            .unwrap();
        }
        for measures in groups.values().flatten() {
            for share in [
                measures.off_kind_share,
                measures.ranked_off_kind,
                measures.uncapped_off_kind,
                measures.ranked_relevant,
                measures.uncapped_relevant,
            ] {
                assert!((0.0..=1.0).contains(&share), "{share}");
            }
            // Another kind by a seed author is also a seed author's book.
            assert!(measures.off_kind_share <= measures.name_share + 1e-9);
            assert!(measures.ranked_off_kind <= measures.ranked_name_share + 1e-9);
        }
    }
    println!("{report}");
}

/// How deep the conventional recall of the harder tastes looks.
const DEEP: usize = 100;

/// A test of one book: whether it is of some sort.
type Sort = Box<dyn Fn(&Item) -> bool>;

/// A harder taste: one whose wanted books are not simply "books of the
/// seeds' kinds", or whose seeds are few, many or partly unwanted.
struct HarderCase {
    /// The family of cases it belongs to.
    family: &'static str,
    /// Its seed works: positions in the fixture's items, with weights.
    seeds: Vec<(usize, f64)>,
    /// Whether a book is one the taste wants.
    wanted: Sort,
    /// Books the family watches for beside the wanted ones (what they
    /// are is the family's own; see [`harder_cases`]), when it has any.
    beside: Option<Sort>,
}

/// What one method did for one harder taste.
#[derive(Default, Clone, Copy)]
struct HarderMeasures {
    /// Wanted books among the ten best, over the most there could be.
    top: f64,
    /// NDCG of the ten best.
    ndcg: f64,
    /// Conventional recall: the wanted books among the [`DEEP`] best,
    /// over all the wanted books on offer.
    deep_recall: f64,
    /// The share of the ten best that are the family's watched books.
    beside: Option<f64>,
}

/// The labels, narrower than a kind, that a "within a kind" taste is
/// drawn from: the kind each sits in and the start of a genre label
/// that names it.
const NARROW: [(&str, &str); 5] = [
    ("fantasy", "epic"),
    ("war", "world war ii"),
    ("mystery", "psychological"),
    ("science fiction", "space opera"),
    ("mystery", "cozy"),
];

/// Whether one of the labels of a genre line starts with `label`.
fn labelled(item: &Item, label: &str) -> bool {
    item.genres
        .split([';', ','])
        .any(|part| part.trim().to_lowercase().starts_with(label))
}

/// The harder tastes, the same on every run:
///
/// - **within a kind**: four books sharing a narrower label (epic
///   fantasy, cozy mysteries); the other books with the label are
///   wanted, and the books of the kind without it are watched;
/// - **wishes only**: three wished works of one kind and nothing else;
/// - **large household**: 34 works over four kinds, 12, 10, 8 and 4;
///   the smallest kind is watched;
/// - **low ratings**: eight liked works of one kind, with four works of
///   another kind the person rated low either dropped (as a taste is
///   loaded) or kept as plain held books; the low-rated kind is watched.
fn harder_cases(fixture: &Fixture) -> Vec<HarderCase> {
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
    let is_kind =
        |kind: &'static str| -> Sort { Box::new(move |item: &Item| item.kinds.contains(&kind)) };
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let mut cases = Vec::new();
    for draw in 0..3_usize {
        for (kind, label) in NARROW {
            let books: Vec<usize> = fixture
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| labelled(item, label))
                .map(|(at, _)| at)
                .collect();
            if books.len() < 8 {
                continue;
            }
            cases.push(HarderCase {
                family: "within a kind (4 works of one narrower label)",
                seeds: dice.draw(&books, 4).into_iter().map(|b| (b, 1.0)).collect(),
                wanted: Box::new(move |item: &Item| labelled(item, label)),
                beside: Some(Box::new(move |item: &Item| {
                    item.kinds.contains(&kind) && !labelled(item, label)
                })),
            });
        }
        for (at, (kind, books)) in kinds.iter().enumerate() {
            cases.push(HarderCase {
                family: "wishes only (3 works)",
                seeds: dice.draw(books, 3).into_iter().map(|b| (b, 1.5)).collect(),
                wanted: is_kind(kind),
                beside: None,
            });
            let (low, low_books) = &kinds[(at + 1 + draw) % kinds.len()];
            if low == kind {
                continue;
            }
            let liked: Vec<(usize, f64)> =
                dice.draw(books, 8).into_iter().map(|b| (b, 3.5)).collect();
            let disliked: Vec<(usize, f64)> = dice
                .draw(low_books, 4)
                .into_iter()
                .map(|b| (b, 0.5))
                .collect();
            cases.push(HarderCase {
                family: "low ratings dropped (8 liked)",
                seeds: liked.clone(),
                wanted: is_kind(kind),
                beside: Some(is_kind(low)),
            });
            cases.push(HarderCase {
                family: "low ratings kept as held books (8 liked + 4)",
                seeds: liked.into_iter().chain(disliked).collect(),
                wanted: is_kind(kind),
                beside: Some(is_kind(low)),
            });
        }
        if kinds.len() >= 4 {
            let order: Vec<usize> = (0..4).map(|at| (at + draw) % kinds.len()).collect();
            let sizes = [12, 10, 8, 4];
            let seeds: Vec<(usize, f64)> = order
                .iter()
                .zip(sizes)
                .flat_map(|(kind, size)| dice.draw(&kinds[*kind].1, size))
                .map(|book| (book, 1.0))
                .collect();
            let held: Vec<&'static str> = order.iter().map(|kind| kinds[*kind].0).collect();
            let smallest = held[3];
            cases.push(HarderCase {
                family: "large household (34 works of 4 kinds)",
                seeds,
                wanted: Box::new(move |item: &Item| {
                    item.kinds.iter().any(|kind| held.contains(kind))
                }),
                beside: Some(is_kind(smallest)),
            });
        }
    }
    cases
}

/// Evaluates one harder taste with one method.
fn measure_harder(fixture: &Fixture, case: &HarderCase, method: Method) -> HarderMeasures {
    let seeded: HashSet<usize> = case.seeds.iter().map(|(book, _)| *book).collect();
    let pool: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !seeded.contains(book))
        .collect();
    let wanted = |book: usize| (case.wanted)(&fixture.items[book]);
    let ranked = Scorer::build(method, fixture, &case.seeds, &pool).ranked(fixture, &pool);
    let top: Vec<usize> = ranked.iter().take(TOP).map(|(book, _)| *book).collect();
    let all = pool.iter().filter(|book| wanted(**book)).count();
    let most = all.min(TOP);
    let gain = |places: &mut dyn Iterator<Item = usize>| -> f64 {
        places.map(|place| 1.0 / (float(place) + 2.0).log2()).sum()
    };
    let dcg = gain(
        &mut top
            .iter()
            .enumerate()
            .filter(|(_, book)| wanted(**book))
            .map(|(place, _)| place),
    );
    let ideal = gain(&mut (0..most));
    let deep = ranked
        .iter()
        .take(DEEP)
        .filter(|(book, _)| wanted(*book))
        .count();
    HarderMeasures {
        top: float(top.iter().filter(|book| wanted(**book)).count()) / float(most.max(1)),
        ndcg: if ideal > 0.0 { dcg / ideal } else { 0.0 },
        deep_recall: float(deep) / float(all.max(1)),
        beside: case.beside.as_ref().map(|beside| {
            float(
                top.iter()
                    .filter(|book| beside(&fixture.items[**book]))
                    .count(),
            ) / float(TOP)
        }),
    }
}

#[test]
fn harder_tastes_are_measured() {
    let fixture = fixture();
    let methods = [
        Method::Centroid,
        Method::Profile,
        Method::ProfileVaried,
        Method::InventedCorpus,
    ];
    let mut by_family: BTreeMap<(&'static str, Method), Vec<HarderMeasures>> = BTreeMap::new();
    for case in harder_cases(&fixture) {
        for method in methods {
            by_family
                .entry((case.family, method))
                .or_default()
                .push(measure_harder(&fixture, &case, method));
        }
    }
    let mean = |family: &'static str, method: Method| -> HarderMeasures {
        let all = &by_family[&(family, method)];
        let count = float(all.len().max(1));
        let watched: Vec<f64> = all.iter().filter_map(|m| m.beside).collect();
        HarderMeasures {
            top: all.iter().map(|m| m.top).sum::<f64>() / count,
            ndcg: all.iter().map(|m| m.ndcg).sum::<f64>() / count,
            deep_recall: all.iter().map(|m| m.deep_recall).sum::<f64>() / count,
            beside: (!watched.is_empty())
                .then(|| watched.iter().sum::<f64>() / float(watched.len())),
        }
    };
    let mut report = String::from(
        "| Taste | Cases | Method | Wanted in top 10 | NDCG@10 | Recall@100 | Watched books in top 10 |\n| --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for ((family, method), measures) in &by_family {
        let m = mean(family, *method);
        writeln!(
            report,
            "| {family} | {} | {} | {:.2} | {:.3} | {:.2} | {} |",
            measures.len(),
            method.name(),
            m.top,
            m.ndcg,
            m.deep_recall,
            m.beside
                .map_or_else(|| "n/a".to_string(), |share| format!("{share:.2}")),
        )
        .unwrap();
    }
    println!("{report}");

    // Guard rails: what this head measures, less a margin.
    let within = "within a kind (4 works of one narrower label)";
    let wishes = "wishes only (3 works)";
    let household = "large household (34 works of 4 kinds)";
    let dropped = "low ratings dropped (8 liked)";
    let kept = "low ratings kept as held books (8 liked + 4)";
    for family in [within, wishes, household, dropped, kept] {
        assert!(
            by_family.contains_key(&(family, Method::Profile)),
            "{family}"
        );
    }
    // Three wishes are enough to rank by.
    assert!(mean(wishes, Method::Profile).ndcg > 0.85);
    // A low-rated kind kept as held books shows on the row; dropped, as
    // a taste is loaded, it does not.
    let (without, with) = (
        mean(dropped, Method::Profile).beside.unwrap(),
        mean(kept, Method::Profile).beside.unwrap(),
    );
    assert!(without < 0.05, "{without}");
    assert!(with > without, "{with} {without}");
    // A large household's smallest kind still has a place on the row.
    let best = mean(household, Method::Profile);
    assert!(best.beside > Some(0.05), "{:?}", best.beside);
    assert!(best.ndcg > 0.9, "{}", best.ndcg);
}

/// The books of a later measuring run with the judged search queries
/// (`testdata/search_queries.tsv`) as the default model reads them:
/// library works and store candidates as stored, and each query embedded
/// the way a search embeds one. Reduced to the 128 strongest directions
/// of the export and to one byte a dimension.
const SEARCH_FIXTURE: &str = include_str!("testdata/search_eval_run11.tsv");

/// What a search query is judged by.
enum Judged {
    /// Books of this kind are what it asks for.
    Kind(String),
    /// The one book with this title is.
    Title(String),
}

/// One judged search query.
struct SearchQuery {
    /// What a person typed.
    text: String,
    /// Its family: a label, a paraphrase, a known item described
    /// without its title, or a paraphrase in another language.
    family: String,
    /// What it is judged by.
    judged: Judged,
    /// Its vector.
    vector: Vec<f32>,
}

/// The search fixture, read: its books and its queries. Another export
/// in the same format (the full dimensions, another model) is read when
/// `BOOKCLERK_SEARCH_EVAL_FIXTURE` names one.
fn search_fixture() -> (Vec<Item>, Vec<SearchQuery>) {
    let other = std::env::var("BOOKCLERK_SEARCH_EVAL_FIXTURE")
        .ok()
        .map(|path| std::fs::read_to_string(path).expect("the fixture named by the environment"));
    let mut books = Vec::new();
    let mut queries = Vec::new();
    for line in other.as_deref().unwrap_or(SEARCH_FIXTURE).lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 6, "{line}");
        match fields[0] {
            "work" | "candidate" => books.push(Item {
                id: fields[1].to_string(),
                title: fields[2].to_string(),
                authors: fields[3]
                    .split(',')
                    .map(author_key)
                    .filter(|author| !author.is_empty())
                    .collect(),
                genres: fields[4].to_string(),
                kinds: kinds_of(fields[4]),
                vector: vector_of(fields[5]),
            }),
            "query" => queries.push(SearchQuery {
                text: fields[2].to_string(),
                family: fields[3].to_string(),
                judged: if fields[3] == "known item" {
                    Judged::Title(fields[4].to_string())
                } else {
                    Judged::Kind(fields[4].to_string())
                },
                vector: vector_of(fields[5]),
            }),
            other => panic!("unknown search fixture row {other}"),
        }
    }
    (books, queries)
}

/// A way to order books for a search query.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum SearchMethod {
    /// By the cosine of the query's vector to each book's: what a search
    /// by meaning does.
    Meaning,
    /// By how many of the query's words a book's title, authors and
    /// genre line hold: what a search can do with no model.
    Words,
}

/// The words of `text` that could match: lowercase, three letters or
/// more.
fn search_words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3)
        .map(str::to_string)
        .collect()
}

/// What one method did for one query.
#[derive(Default, Clone, Copy)]
struct SearchMeasures {
    /// Wanted books among the ten best, over the most there could be.
    top: f64,
    /// NDCG of the ten best.
    ndcg: f64,
    /// One over the place of the first wanted book.
    reciprocal: f64,
    /// Whether the first result is a wanted book.
    first: f64,
}

/// Evaluates one query with one method; `None` when no book on offer is
/// what it asks for.
fn measure_search(
    books: &[Item],
    query: &SearchQuery,
    method: SearchMethod,
) -> Option<SearchMeasures> {
    let wanted = |book: &Item| match &query.judged {
        Judged::Kind(kind) => book.kinds.contains(&kind.as_str()),
        Judged::Title(title) => book.title.eq_ignore_ascii_case(title),
    };
    let all = books.iter().filter(|book| wanted(book)).count();
    if all == 0 {
        return None;
    }
    let words = search_words(&query.text);
    let score = |book: &Item| -> f32 {
        match method {
            SearchMethod::Meaning => cosine(&query.vector, &book.vector),
            SearchMethod::Words => {
                let held = search_words(&format!(
                    "{} {} {}",
                    book.title,
                    book.authors.join(" "),
                    book.genres
                ));
                u8::try_from(words.intersection(&held).count()).map_or(255.0, f32::from)
            }
        }
    };
    let mut ranked: Vec<(f32, &Item)> = books.iter().map(|book| (score(book), book)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let most = all.min(TOP);
    let gain = |places: &mut dyn Iterator<Item = usize>| -> f64 {
        places.map(|place| 1.0 / (float(place) + 2.0).log2()).sum()
    };
    let hits: Vec<usize> = ranked
        .iter()
        .take(TOP)
        .enumerate()
        .filter(|(_, (_, book))| wanted(book))
        .map(|(place, _)| place)
        .collect();
    let first = ranked.iter().position(|(_, book)| wanted(book));
    Some(SearchMeasures {
        top: float(hits.len()) / float(most),
        // An empty sum is -0.0; adding 0.0 prints it as 0.
        ndcg: gain(&mut hits.iter().copied()) / gain(&mut (0..most)) + 0.0,
        reciprocal: first.map_or(0.0, |place| 1.0 / (float(place) + 1.0)),
        first: f64::from(u8::from(first == Some(0))),
    })
}

#[test]
fn semantic_search_is_measured() {
    let (books, queries) = search_fixture();
    assert_eq!(queries.len(), 40);
    let mut by_family: BTreeMap<(String, SearchMethod), Vec<SearchMeasures>> = BTreeMap::new();
    let mut unjudged = 0_usize;
    for query in &queries {
        for method in [SearchMethod::Meaning, SearchMethod::Words] {
            match measure_search(&books, query, method) {
                Some(measures) => {
                    for family in [query.family.clone(), "**All**".to_string()] {
                        by_family
                            .entry((family, method))
                            .or_default()
                            .push(measures);
                    }
                }
                None => unjudged += 1,
            }
        }
    }
    let mean = |family: &str, method: SearchMethod| -> SearchMeasures {
        let all = &by_family[&(family.to_string(), method)];
        let count = float(all.len().max(1));
        SearchMeasures {
            top: all.iter().map(|m| m.top).sum::<f64>() / count,
            ndcg: all.iter().map(|m| m.ndcg).sum::<f64>() / count,
            reciprocal: all.iter().map(|m| m.reciprocal).sum::<f64>() / count,
            first: all.iter().map(|m| m.first).sum::<f64>() / count,
        }
    };
    let mut report = String::from(
        "| Queries | Judged | Method | Wanted in top 10 | NDCG@10 | Mean reciprocal rank | Wanted book first |\n| --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for ((family, method), measures) in &by_family {
        let m = mean(family, *method);
        writeln!(
            report,
            "| {family} | {} | {} | {:.2} | {:.3} | {:.2} | {:.2} |",
            measures.len(),
            match method {
                SearchMethod::Meaning => "by meaning",
                SearchMethod::Words => "by shared words",
            },
            m.top,
            m.ndcg,
            m.reciprocal,
            m.first,
        )
        .unwrap();
    }
    println!("{report}");
    println!(
        "{} books; {} queries have no book on offer",
        books.len(),
        unjudged / 2
    );

    // Guard rails: what this head measures, less a margin.
    let (meaning, words) = (
        mean("**All**", SearchMethod::Meaning),
        mean("**All**", SearchMethod::Words),
    );
    assert!(meaning.ndcg > 0.75, "{}", meaning.ndcg);
    // Meaning finds what shared words cannot.
    assert!(meaning.ndcg > words.ndcg + 0.2, "{}", words.ndcg);
    // A book described without its title is on the first row.
    let known = mean("known item", SearchMethod::Meaning);
    assert!(known.top > 0.7, "{}", known.top);
    // A query in another language still finds its kind of book.
    let other = mean("other language", SearchMethod::Meaning);
    assert!(other.top > 0.5, "{}", other.top);
}

/// The search fixture's books as the Library's search indexes them.
fn search_index(dir: &std::path::Path) -> bookclerk_search::WorkSearchIndex {
    let works: Vec<bookclerk_library::WorkSearchDoc> = SEARCH_FIXTURE
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|fields| fields[0] != "query")
        .map(|fields| bookclerk_library::WorkSearchDoc {
            work_id: fields[1].to_string(),
            title: fields[2].to_string(),
            authors: fields[3].split(',').map(|a| a.trim().to_string()).collect(),
            ..bookclerk_library::WorkSearchDoc::default()
        })
        .collect();
    let index = bookclerk_search::WorkSearchIndex::open(dir).unwrap();
    index.replace_with(&works).unwrap();
    index
}

/// The books that stand out for `vector`, as the daemon finds them.
fn meant(books: &[Item], vector: &[f32]) -> Vec<bookclerk_search::MeaningMatch> {
    let scores: Vec<f32> = books.iter().map(|b| cosine(vector, &b.vector)).collect();
    let mut count = 0.0_f32;
    for _ in &scores {
        count += 1.0;
    }
    let mean = scores.iter().sum::<f32>() / count;
    let deviation = (scores.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / count).sqrt();
    books
        .iter()
        .zip(&scores)
        .map(|(book, score)| bookclerk_search::MeaningMatch {
            work_id: book.id.clone(),
            standing: (score - mean) / deviation,
        })
        .filter(|found| found.standing >= 1.0)
        .collect()
}

#[test]
fn the_librarys_blended_search_is_measured() {
    let (books, queries) = search_fixture();
    let dir = tempfile::tempdir().unwrap();
    let index = search_index(dir.path());
    let blended = |text: &str, vector: &[f32]| -> Vec<String> {
        let words = index
            .ranking(&bookclerk_search::SearchText::parse(text))
            .unwrap();
        bookclerk_search::blend(&words, &meant(&books, vector))
            .into_iter()
            .map(|found| found.work_id)
            .collect()
    };
    let by_id: BTreeMap<&str, &Item> = books.iter().map(|b| (b.id.as_str(), b)).collect();
    let wanted = |query: &SearchQuery, book: &Item| match &query.judged {
        Judged::Kind(kind) => book.kinds.contains(&kind.as_str()),
        Judged::Title(title) => book.title.eq_ignore_ascii_case(title),
    };
    // Descriptions: how much of what the meaning finds the words cost.
    let (mut alone, mut both, mut judged) = (0.0, 0.0, 0.0);
    for query in &queries {
        let Some(meaning) = measure_search(&books, query, SearchMethod::Meaning) else {
            continue;
        };
        let most = books.iter().filter(|b| wanted(query, b)).count().min(TOP);
        let gain = |place: usize| 1.0 / (float(place) + 2.0).log2();
        let got: f64 = blended(&query.text, &query.vector)
            .iter()
            .take(TOP)
            .enumerate()
            .filter(|(_, id)| wanted(query, by_id[id.as_str()]))
            .map(|(place, _)| gain(place))
            .sum();
        alone += meaning.ndcg;
        both += got / (0..most).map(gain).sum::<f64>();
        judged += 1.0;
    }
    // Names: every title typed in full, with a vector that points at
    // something else entirely. The book has to come first all the same.
    let (mut first, mut typed) = (0.0, 0.0);
    for (place, book) in books.iter().enumerate() {
        let stray = &queries[place % queries.len()].vector;
        let order = blended(&book.title, stray);
        typed += 1.0;
        if order
            .first()
            .is_some_and(|id| by_id[id.as_str()].title.eq_ignore_ascii_case(&book.title))
        {
            first += 1.0;
        } else {
            println!(
                "{:?} was led by {:?}",
                book.title,
                order.first().map(|id| &by_id[id.as_str()].title)
            );
        }
    }
    println!(
        "descriptions, NDCG@10: by meaning {:.3}, blended {:.3} ({judged} queries)\n\
         titles typed in full with a stray meaning: first {:.3} ({typed} titles)",
        alone / judged,
        both / judged,
        first / typed
    );
    // The words may cost a description a little, not much.
    assert!(both / judged > alone / judged - 0.03, "{}", both / judged);
    // A name leads even when the meaning points somewhere else.
    assert!(first / typed > 0.99, "{}", first / typed);
}

#[test]
fn every_text_format_lists_its_books_in_one_order() {
    let books: Vec<&str> = FIXTURE
        .lines()
        .filter(|line| line.starts_with("work\t") || line.starts_with("candidate\t"))
        .take(3)
        .collect();
    let mut text = String::new();
    for book in &books {
        writeln!(text, "A0\t{book}").unwrap();
    }
    for book in books.iter().rev() {
        writeln!(text, "A1\t{book}").unwrap();
    }
    let fixtures = parse_variants(&text);
    let order = |at: usize| -> Vec<&str> {
        fixtures[at]
            .1
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect()
    };
    assert_eq!(fixtures.len(), 2);
    assert_eq!(order(0), order(1));
    assert_eq!(fixtures[1].1.reference.id, "A1");
}

#[test]
#[should_panic(expected = "lacks book")]
fn a_text_format_missing_a_book_is_refused() {
    let books: Vec<&str> = FIXTURE
        .lines()
        .filter(|line| line.starts_with("work\t"))
        .take(2)
        .collect();
    let text = format!("A0\t{}\nA0\t{}\nA1\t{}\n", books[0], books[1], books[0]);
    let _ = parse_variants(&text);
}

#[test]
fn authors_compare_without_spacing_or_dots() {
    assert_eq!(author_key("J.R.R. Tolkien"), author_key("J. R. R. Tolkien"));
    assert_eq!(author_key(" Agatha Christie "), "agathachristie");
}
