//! The axes of a taste: the few directions a person's books and wishes
//! point in, found by grouping them by meaning.
//!
//! One average of everything a person likes sits between their tastes and
//! is close to none of them: the mean of hard science fiction and cosy
//! mysteries is neither. So the seed works of a taste are split into
//! one to six groups whose vectors sit together ([`cluster`]), whatever
//! genre a store files them under. Each group is an axis: it points at the
//! weighted mean of its works ([`axis_centroid`]) and is named by what its
//! works have in common and the person's other works lack ([`name_axes`]):
//! a genre, a series, or a phrase their descriptions share.
//!
//! This module finds the groups and names them. What is stored of them,
//! with each axis's scale, is the taste's profile
//! ([`crate::taste_profile::SemanticProfile`]): a ranking scores
//! candidates against every axis of it, and the taste radar of a book
//! draws the same ones, so the chart explains the shelves. See
//! `docs/internals/discovery.md`, *Taste axes*.

use std::collections::HashMap;

use bookclerk_library::WorkRecord;

use crate::precompute::BROAD_GENRES;

/// Most axes a taste has. More wedges than this are too thin to read on a
/// radar or to touch on a phone.
pub const MAX_TASTE_AXES: usize = 6;

/// Fewest axes a taste has. A handful of books that all sit together are
/// one axis: a ranking still measures against it, with the axis's own
/// scale deciding what is close, though it takes [`RADAR_MIN_AXES`] to
/// draw a shape.
pub const MIN_TASTE_AXES: usize = 1;

/// Fewest axes that make a shape on a radar; a taste with fewer is shown
/// as a row for each axis.
pub const RADAR_MIN_AXES: usize = 3;

/// Fewest works on an axis. One book is a book, not a leaning.
pub const AXIS_MIN_WORKS: usize = 2;

/// Most seed works grouped, heaviest first. Bounds the grouping and the
/// stored cell for a library of many thousands of works.
pub const MAX_AXIS_SEEDS: usize = 400;

/// What an open wish weighs as a seed. More than a book that is only in
/// the library (0.5, less still when it is the household's), less than a
/// book the person finished (3) or rated four stars or more (2): a wish
/// says "I want this", a finish says "I read all of it".
pub const WISH_SEED_WEIGHT: f64 = 1.5;

/// The most a work counts that its reader only visited from a message or a
/// shelf: half of a book on the library's shelves. See
/// `docs/internals/taste-evaluation.md`, *Visits*, for how it was chosen.
pub const VISIT_SEED_WEIGHT: f64 = 0.25;

/// The most every visited work counts together: less than one wish.
pub const VISIT_SEED_MASS: f64 = 1.0;

/// How much each of `works` visited works counts: [`VISIT_SEED_WEIGHT`],
/// or an even part of [`VISIT_SEED_MASS`] once that is less.
#[must_use]
pub fn visit_seed_weight(works: usize) -> f64 {
    let count = u32::try_from(works.max(1)).unwrap_or(u32::MAX);
    VISIT_SEED_WEIGHT.min(VISIT_SEED_MASS / f64::from(count))
}

/// Rounds of reassignment after which the grouping stops even if works
/// still move.
const CLUSTER_ROUNDS: usize = 25;

/// The least a split of the seed works must hold together ([`cohesion`])
/// to be used: under it the works are one group.
const GROUPING_MIN_COHESION: f64 = 0.05;

/// Share of an axis's works (numerator, denominator) that must carry a
/// genre or series for it to name the axis.
const LABEL_MIN_SHARE: (usize, usize) = (1, 3);

/// Share of an axis's works (numerator, denominator) whose descriptions
/// must hold a phrase for it to name the axis.
const PHRASE_MIN_SHARE: (usize, usize) = (1, 2);

/// How much more distinctive a description phrase must be than a genre or
/// series to name the axis instead. Phrases are noisier than labels.
const PHRASE_HANDICAP: f64 = 0.15;

/// Least share of an axis's weight that the works able to carry a kind of
/// name (a genre or series, or a phrase) must make up for that kind to
/// name the axis: half.
const VOTERS_MIN_SHARE: (usize, usize) = (1, 2);

/// How far below the most distinctive name another may score and still be
/// as good: among such names the one with the most words wins.
const NAME_NEAR: f64 = 0.05;

/// The least a name's distinctiveness may be: its share among the axis's
/// works less its share among the person's other works.
pub(crate) const NAME_MIN_DISTINCT: f64 = 0.2;

/// The share of a genre's weight in an axis that a narrower genre under it
/// must carry to name the axis instead, as (numerator, denominator): a
/// store files every technothriller under "Thriller & Suspense" too, and
/// the narrower rung says more of what the axis's works share.
const NARROWER_NAME_SHARE: (usize, usize) = (2, 3);

/// Genre rungs that say only that a book is fiction, lowercase: a store's
/// catch-alls under "Literature & Fiction". They never name an axis, as
/// the labels in [`BROAD_GENRES`] do not.
pub(crate) const CATCH_ALL_GENRES: [&str; 2] = ["literary fiction", "genre fiction"];

/// Words a description phrase may not hold.
const STOPWORDS: [&str; 62] = [
    "a", "an", "the", "of", "and", "or", "in", "on", "to", "for", "with", "by", "from", "at", "is",
    "are", "was", "were", "be", "been", "this", "that", "these", "those", "it", "its", "his",
    "her", "their", "he", "she", "they", "as", "but", "not", "has", "have", "had", "will", "who",
    "whom", "which", "what", "when", "where", "into", "than", "then", "so", "if", "you", "your",
    "our", "we", "i", "him", "them", "about", "after", "before", "all", "s",
];

/// Words of praise and of where a book was reviewed. A description phrase
/// made only of these ("Best Books", "Library Journal", "Best Book of the
/// Year") says how a book was received and nothing of what it is about,
/// so it names no axis.
const RECEPTION_WORDS: [&str; 16] = [
    "best",
    "book",
    "books",
    "year",
    "library",
    "journal",
    "publishers",
    "weekly",
    "kirkus",
    "booklist",
    "review",
    "reviews",
    "starred",
    "audiofile",
    "magazine",
    "earphones",
];

/// Parts of a description phrase that say how a book sold or what it won
/// ("New York Times bestseller", "million copies sold", "National Book
/// Award"). A phrase that holds one, in lowercase, names no axis: many
/// unrelated books carry it, and it says nothing of what they are about.
const SALES_PARTS: [&str; 12] = [
    "bestsell",
    "best sell",
    "new york times",
    "copies",
    "sold",
    "award",
    "prize",
    "finalist",
    "winner",
    "winning",
    "book club",
    "longlist",
];

/// `vector` scaled to length 1; `None` when it has no direction.
pub(crate) fn unit(vector: &[f32]) -> Option<Vec<f32>> {
    let norm = vector
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    if norm <= 0.0 || !norm.is_finite() {
        return None;
    }
    // Each number divided by the length is within -1..=1, which f32 holds.
    #[allow(clippy::cast_possible_truncation)]
    Some(
        vector
            .iter()
            .map(|x| (f64::from(*x) / norm) as f32)
            .collect(),
    )
}

/// The dot product of two vectors of one length.
pub(crate) fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Where a group of works points: the weighted mean of their vectors,
/// each first scaled to length 1 so a long vector counts no more than a
/// short one. Not unit length itself.
///
/// # Arguments
///
/// * `members` - Each work's weight and vector. Vectors of another
///   length than the first, or of no length, are left out.
///
/// # Returns
///
/// `None` when no member has a direction and a weight.
#[must_use]
pub fn axis_centroid(members: &[(f64, &[f32])]) -> Option<Vec<f32>> {
    let mut sum: Option<Vec<f64>> = None;
    let mut total = 0.0_f64;
    for (weight, vector) in members {
        let Some(vector) = unit(vector) else {
            continue;
        };
        let weight = weight.max(0.0);
        match &mut sum {
            Some(acc) if acc.len() == vector.len() => {
                for (into, x) in acc.iter_mut().zip(&vector) {
                    *into += weight * f64::from(*x);
                }
                total += weight;
            }
            Some(_) => {}
            None => {
                sum = Some(vector.iter().map(|x| weight * f64::from(*x)).collect());
                total = weight;
            }
        }
    }
    let sum = sum.filter(|_| total > 0.0)?;
    // A mean of numbers within -1..=1.
    #[allow(clippy::cast_possible_truncation)]
    Some(sum.into_iter().map(|x| (x / total) as f32).collect())
}

/// The narrowest band between an axis's own works and the person's other
/// works that a fit is measured across. Two axes whose works are equally
/// close to a centroid would otherwise divide by nothing.
const AXIS_MIN_BAND: f32 = 0.02;

/// One axis as a book is measured against it.
///
/// A model's vectors all point roughly the same way, so a cosine of 0.8
/// says nothing by itself. An axis therefore carries its own scale: how
/// close its own works sit to where it points, and how close books that
/// do not fit it do. A book's fit is where it lands between the two.
/// The scale is measured once, when the taste's profile is built
/// (`taste_profile`), and stored with it.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisScale {
    /// Where the axis points ([`axis_centroid`]).
    pub centroid: Vec<f32>,
    /// The cosine at which a book fits the axis in full: how close the
    /// axis's own works sit to it.
    pub near: f32,
    /// The cosine at which a book does not fit the axis at all.
    pub far: f32,
    /// How much the axis counts in a ranking beside the taste's other
    /// axes, above 0 and at most 1: the square root of its works' mean
    /// weight over the heaviest axis's. An axis of books somebody wished
    /// for or finished pulls harder than one of books that are only in
    /// the library.
    pub strength: f32,
}

impl AxisScale {
    /// The cosine of `vector` to where the axis points; `None` when it is
    /// of another length.
    #[must_use]
    pub fn closeness(&self, vector: &[f32]) -> Option<f32> {
        (vector.len() == self.centroid.len()).then(|| crate::embed::cosine(&self.centroid, vector))
    }

    /// How well a book at cosine `closeness` to the axis fits it: 0 when it
    /// is no closer than a book that does not fit, 1 when it is as close
    /// as the axis's own.
    #[must_use]
    pub fn fit(&self, closeness: f32) -> f32 {
        let band = (self.near - self.far).max(AXIS_MIN_BAND);
        let fit = (closeness - self.far) / band;
        if fit.is_finite() {
            fit.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Where a book at cosine `closeness` sits on the axis's scale before
    /// [`Self::fit`] clamps it: 0 where a fit starts, 1 as close as the
    /// axis's own works, below 0 the further the book sits from the
    /// axis than books that do not fit it, and above 1 closer than its
    /// own. Drawn by the taste radar, so a book that fits one axis still
    /// shows which of the others it leans towards; nothing is ranked by
    /// it.
    ///
    /// # Returns
    ///
    /// The position, or 0 when it is not a finite number.
    #[must_use]
    pub fn position(&self, closeness: f32) -> f32 {
        let band = (self.near - self.far).max(AXIS_MIN_BAND);
        let position = (closeness - self.far) / band;
        if position.is_finite() {
            position
        } else {
            0.0
        }
    }
}

/// How well a book fits a whole taste, from its fit on each axis: its
/// best one.
///
/// A taste is several leanings, and a book that suits one of them well is
/// a good suggestion. Adding the fits of further axes was measured
/// against this on the evaluation's tastes (`taste_eval`): with the best
/// axis in full, the second at half and the third at a quarter, the ten
/// best books were as relevant (NDCG 0.970 against 0.971), but a taste's
/// small interest was among them in 58 of 100 tastes against 83, because
/// a book that half fits two parts of the large interest then passes a
/// book that fully fits the small one.
///
/// # Returns
///
/// 0 to 1.
#[must_use]
pub fn taste_fit(fits: impl IntoIterator<Item = f32>) -> f32 {
    fits.into_iter()
        .filter(|fit| fit.is_finite())
        .map(|fit| fit.clamp(0.0, 1.0))
        .fold(0.0, f32::max)
}

/// One seed work as it is grouped.
#[derive(Debug, Clone)]
pub struct AxisSeed {
    /// The work.
    pub work_id: String,
    /// How much the work counts in the taste.
    pub weight: f64,
    /// The work's vector, any length above zero.
    pub vector: Vec<f32>,
    /// How many seed works have a newer signal: 0 for the newest. New
    /// interests are looked for among the newest works
    /// ([`crate::taste_interests::interests`]); the merge step reads no
    /// age.
    pub age: usize,
    /// How many seed works first showed up after this one (were first
    /// bought, wished for or listened to later): 0 for the work that
    /// arrived last. New interests are looked for among the works that
    /// arrived last, so listening to an old book again makes it count
    /// more ([`age`](Self::age)) without making it new.
    pub first_age: usize,
}

/// The works' unit vectors with what they all share taken out: each less
/// their plain mean, scaled to length 1 again, and how far each sat from
/// that mean.
///
/// A model's vectors all point roughly the same way, and that shared part
/// drowns what tells one theme from another. Without it, works of a theme
/// sit together and themes sit apart.
///
/// # Returns
///
/// `None` when a work sits on the mean itself (all the works are one
/// point, or there is only one): there is then nothing to take out.
pub(crate) fn apart(points: &[(usize, Vec<f32>)], dims: usize) -> Option<Vec<(Vec<f32>, f64)>> {
    let mut mean = vec![0.0_f64; dims];
    for (_, vector) in points {
        for (into, x) in mean.iter_mut().zip(vector) {
            *into += f64::from(*x);
        }
    }
    let n = count(points.len());
    points
        .iter()
        .map(|(_, vector)| {
            // A difference of numbers within -1..=1.
            #[allow(clippy::cast_possible_truncation)]
            let rest: Vec<f32> = vector
                .iter()
                .zip(&mean)
                .map(|(x, m)| (f64::from(*x) - m / n) as f32)
                .collect();
            let off = rest
                .iter()
                .map(|x| f64::from(*x) * f64::from(*x))
                .sum::<f64>()
                .sqrt();
            (off > 1e-6)
                .then(|| unit(&rest))
                .flatten()
                .map(|v| (v, off))
        })
        .collect()
}

/// The works of each group of `assigned` (a group number per work), in
/// the order of the lowest work of each.
pub(crate) fn groups_of(assigned: &[usize]) -> Vec<Vec<usize>> {
    let mut numbers: Vec<usize> = Vec::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (at, number) in assigned.iter().enumerate() {
        match numbers.iter().position(|seen| seen == number) {
            Some(group) => groups[group].push(at),
            None => {
                numbers.push(*number);
                groups.push(vec![at]);
            }
        }
    }
    groups
}

/// Ways to split works into groups, by joining the two most alike groups
/// again and again (two groups are as alike as their works are on
/// average), from every work on its own down to two groups.
///
/// # Arguments
///
/// * `likeness` - How alike each two works are, a square table.
/// * `most` - The most groups a split may have.
///
/// # Returns
///
/// A group number per work for each split of two to `most` groups, the
/// split with the fewest groups first. Empty for fewer than two works.
pub(crate) fn splits(likeness: &[Vec<f64>], most: usize) -> Vec<Vec<usize>> {
    let n = likeness.len();
    // Each live group's works, and the summed likeness between groups.
    let mut members: Vec<Option<Vec<usize>>> = (0..n).map(|at| Some(vec![at])).collect();
    let mut between: Vec<Vec<f64>> = likeness.to_vec();
    let mut live = n;
    let mut found: Vec<Vec<usize>> = Vec::new();
    while live >= 2 {
        if live <= most {
            let mut assigned = vec![0_usize; n];
            for (group, works) in members.iter().enumerate() {
                for at in works.iter().flatten() {
                    assigned[*at] = group;
                }
            }
            found.push(assigned);
        }
        if live == 2 {
            break;
        }
        // The two most alike groups: the first such when several are.
        let mut closest: Option<(usize, usize, f64)> = None;
        for a in 0..n {
            let Some(of_a) = &members[a] else { continue };
            for b in (a + 1)..n {
                let Some(of_b) = &members[b] else { continue };
                let alike = between[a][b] / (count(of_a.len()) * count(of_b.len()));
                if closest.is_none_or(|(_, _, most_alike)| alike > most_alike) {
                    closest = Some((a, b, alike));
                }
            }
        }
        let Some((a, b, _)) = closest else { break };
        let moved = members[b].take().unwrap_or_default();
        if let Some(of_a) = &mut members[a] {
            of_a.extend(moved);
        }
        for other in 0..n {
            let add = between[b][other];
            between[a][other] += add;
            between[other][a] = between[a][other];
        }
        live -= 1;
    }
    found.reverse();
    found
}

/// Settles a split: each work moves to the group whose centre it is most
/// like, until none moves. A group left with fewer than
/// [`AXIS_MIN_WORKS`] works is dissolved into the others while another
/// group remains: its work is a book apart, not a leaning.
///
/// # Arguments
///
/// * `points` - The works' unit vectors.
/// * `assigned` - A group number per work, below `points.len()`.
///
/// # Returns
///
/// The settled group number per work.
pub(crate) fn settle(points: &[&[f32]], mut assigned: Vec<usize>) -> Vec<usize> {
    let dims = points.first().map_or(0, |point| point.len());
    for _ in 0..CLUSTER_ROUNDS {
        let mut sizes = vec![0_usize; points.len()];
        for group in &assigned {
            sizes[*group] += 1;
        }
        let live = sizes.iter().filter(|size| **size > 0).count();
        // The smallest group that is too small goes, when another stays.
        let dissolved = (0..sizes.len())
            .filter(|group| sizes[*group] > 0 && sizes[*group] < AXIS_MIN_WORKS)
            .min_by_key(|group| sizes[*group])
            .filter(|_| live > 1);
        let centres: Vec<Option<Vec<f32>>> = (0..sizes.len())
            .map(|group| {
                if sizes[group] == 0 || dissolved == Some(group) {
                    return None;
                }
                let mut sum = vec![0.0_f64; dims];
                for (at, point) in points.iter().enumerate() {
                    if assigned[at] == group {
                        for (into, x) in sum.iter_mut().zip(*point) {
                            *into += f64::from(*x);
                        }
                    }
                }
                // Narrowing sums of at most a few hundred numbers within
                // -1..=1.
                #[allow(clippy::cast_possible_truncation)]
                let mean: Vec<f32> = sum.into_iter().map(|x| x as f32).collect();
                unit(&mean)
            })
            .collect();
        let mut moved = false;
        for (at, point) in points.iter().enumerate() {
            let mut best: Option<(usize, f32)> = None;
            for (group, centre) in centres.iter().enumerate() {
                let Some(centre) = centre else { continue };
                let alike = dot(centre, point);
                if best.is_none_or(|(_, most)| alike > most) {
                    best = Some((group, alike));
                }
            }
            if let Some((group, _)) = best {
                if assigned[at] != group {
                    assigned[at] = group;
                    moved = true;
                }
            }
        }
        if !moved && dissolved.is_none() {
            break;
        }
    }
    assigned
}

/// How well a split holds together, from -1 to 1: for each work, how much
/// closer it sits to the works of its own group than to those of the
/// nearest other group (the silhouette), averaged over the works. 0 for
/// one group, and for a work alone in its group.
pub(crate) fn cohesion(likeness: &[Vec<f64>], groups: &[Vec<usize>]) -> f64 {
    if groups.len() < 2 {
        return 0.0;
    }
    let apart = |at: usize, others: &[usize]| {
        let far: f64 = others
            .iter()
            .filter(|other| **other != at)
            .map(|other| 1.0 - likeness[at][*other])
            .sum();
        let n = others.iter().filter(|other| **other != at).count();
        (n > 0).then(|| far / count(n))
    };
    let mut total = 0.0_f64;
    let mut works = 0_usize;
    for (number, group) in groups.iter().enumerate() {
        for at in group {
            works += 1;
            let Some(own) = apart(*at, group) else {
                continue;
            };
            let nearest = groups
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != number)
                .filter_map(|(_, other)| apart(*at, other))
                .fold(f64::INFINITY, f64::min);
            let widest = own.max(nearest);
            if nearest.is_finite() && widest > 0.0 {
                total += (nearest - own) / widest;
            }
        }
    }
    if works == 0 {
        0.0
    } else {
        total / count(works)
    }
}

/// The share of the best split's [`cohesion`] a split with more groups
/// must hold to be kept instead for a taste large enough to want them
/// ([`wanted_axes`]).
const AXIS_COHESION_SLACK: f64 = 0.8;

/// Seed works per axis a taste reads as: a library of a hundred books has
/// more leanings than one of twenty, so a split with up to that many
/// groups that holds almost as well is kept ([`wanted_axes`]).
const WORKS_PER_AXIS: usize = 15;

/// How many axes a taste of `works` grouped works reads as: one per
/// [`WORKS_PER_AXIS`] works, from two up to [`MAX_TASTE_AXES`].
pub(crate) fn wanted_axes(works: usize) -> usize {
    (works / WORKS_PER_AXIS).clamp(2, MAX_TASTE_AXES)
}

/// Splits the seed works of a taste into groups that sit together in the
/// embedding space.
///
/// The works are grouped by meaning alone: how much a work counts decides
/// which works are grouped when there are too many and where an axis
/// points afterwards ([`axis_centroid`]), never which group a work joins,
/// so a few heavy works do not pull unlike ones in with them. What the
/// works all share is taken out first (their plain mean), so themes sit
/// apart.
///
/// Nothing is left to chance, so the same taste gives the same groups,
/// and a taste whose vectors move a little keeps them:
///
/// 1. The two most alike groups are joined again and again, from every
///    work on its own (`splits`). That gives one way to split the works
///    into each number of groups from two to [`MAX_TASTE_AXES`] (fewer
///    when there are not [`AXIS_MIN_WORKS`] works for each).
/// 2. Each split is settled: works move to the group they are most like,
///    and a group left with one work is dissolved (`settle`).
/// 3. The split whose groups hold together best is kept (`cohesion`);
///    of two that hold as well, the one with fewer groups. A larger taste
///    then keeps a split with more groups instead, up to what a taste of
///    that many works reads as (`wanted_axes`: one per
///    `WORKS_PER_AXIS` works, two to [`MAX_TASTE_AXES`]), the most
///    groups that still hold at least `AXIS_COHESION_SLACK` as well as
///    the best. A small taste with one clear leaning is two groups, not
///    three made up to fill a chart, and a library of a hundred books
///    shows more than three leanings when its works split that way. Works
///    that do not split at all (under `GROUPING_MIN_COHESION`), or fewer
///    than four of them, are one group.
///
/// # Arguments
///
/// * `seeds` - The seed works. Only the [`MAX_AXIS_SEEDS`] heaviest are
///   grouped; a work without a direction, or whose vector differs in
///   length from the heaviest work's, is left out.
///
/// # Returns
///
/// The groups as positions in `seeds`, the group with the most weight
/// first and each group's heaviest work first. Empty when fewer than
/// [`AXIS_MIN_WORKS`] works have a vector.
#[must_use]
pub fn cluster(seeds: &[AxisSeed]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..seeds.len()).collect();
    order.sort_by(|a, b| {
        seeds[*b]
            .weight
            .total_cmp(&seeds[*a].weight)
            .then_with(|| seeds[*a].work_id.cmp(&seeds[*b].work_id))
    });
    order.truncate(MAX_AXIS_SEEDS);
    let dims = order.first().map_or(0, |first| seeds[*first].vector.len());
    // (position in `seeds`, unit vector), heaviest first.
    let points: Vec<(usize, Vec<f32>)> = order
        .into_iter()
        .filter(|position| seeds[*position].vector.len() == dims)
        .filter_map(|position| Some((position, unit(&seeds[position].vector)?)))
        .collect();
    if points.len() < MIN_TASTE_AXES * AXIS_MIN_WORKS {
        return Vec::new();
    }
    // Grouped without what the works all share, when they differ at all.
    let parted: Vec<Vec<f32>> = match apart(&points, dims) {
        Some(parted) => parted.into_iter().map(|(vector, _)| vector).collect(),
        None => points.iter().map(|(_, vector)| vector.clone()).collect(),
    };
    let vectors: Vec<&[f32]> = parted.iter().map(Vec::as_slice).collect();
    let likeness: Vec<Vec<f64>> = vectors
        .iter()
        .map(|a| vectors.iter().map(|b| f64::from(dot(a, b))).collect())
        .collect();
    let most = MAX_TASTE_AXES.min(vectors.len() / AXIS_MIN_WORKS);
    // Every settled split that holds together at all, fewest groups first.
    let mut held_splits: Vec<(f64, Vec<Vec<usize>>)> = Vec::new();
    for split in splits(&likeness, most) {
        let groups: Vec<Vec<usize>> = groups_of(&settle(&vectors, split))
            .into_iter()
            .filter(|group| group.len() >= AXIS_MIN_WORKS)
            .collect();
        let held = cohesion(&likeness, &groups);
        if groups.len() >= 2 && held > GROUPING_MIN_COHESION + 1e-6 {
            held_splits.push((held, groups));
        }
    }
    // The split that holds together best; of two that hold as well, the
    // one with fewer groups (they come first).
    let mut best: Option<usize> = None;
    for (at, (held, _)) in held_splits.iter().enumerate() {
        if best.is_none_or(|b| *held > held_splits[b].0 + 1e-6) {
            best = Some(at);
        }
    }
    // A larger taste reads as more leanings: a split with more groups, up
    // to what a taste this size reads as, is kept instead while it holds
    // nearly as well. Never fewer groups than the best split has.
    let wanted = wanted_axes(vectors.len());
    let chosen = best.map(|b| {
        let (best_held, best_groups) = (held_splits[b].0, held_splits[b].1.len());
        held_splits
            .iter()
            .enumerate()
            .filter(|(_, (held, groups))| {
                groups.len() > best_groups
                    && groups.len() <= wanted
                    && *held >= best_held * AXIS_COHESION_SLACK
            })
            .max_by(|(_, (held_a, a)), (_, (held_b, b))| {
                a.len().cmp(&b.len()).then_with(|| held_a.total_cmp(held_b))
            })
            .map_or(b, |(at, _)| at)
    });
    let kept: Vec<Vec<usize>> = match chosen {
        Some(at) => held_splits.swap_remove(at).1,
        None => vec![(0..vectors.len()).collect()],
    };
    let mut groups: Vec<(f64, Vec<usize>)> = kept
        .into_iter()
        .map(|group| {
            let members: Vec<usize> = group.into_iter().map(|at| points[at].0).collect();
            let weight = members.iter().map(|m| seeds[*m].weight.max(0.0)).sum();
            (weight, members)
        })
        .collect();
    // A stable sort: equal weights keep the order of their first works.
    groups.sort_by(|a, b| b.0.total_cmp(&a.0));
    groups.into_iter().map(|(_, members)| members).collect()
}

/// What is known of a work when axes are named.
#[derive(Debug, Clone, Default)]
pub struct AxisBook {
    /// Display title.
    pub title: String,
    /// Genres, categories or subjects, as one line of labels.
    pub genres: Option<String>,
    /// Names of the series the work belongs to.
    pub series: Vec<String>,
    /// Synopsis; may contain HTML.
    pub description: Option<String>,
    /// How much the work counts in the taste: a name is judged by the
    /// weight of the works that carry it, so a few light library books
    /// do not name an axis of wishes.
    pub weight: f64,
}

impl AxisBook {
    /// Whether anything is known of what the work is about: a genre, a
    /// series or a description. A work with none is embedded from its
    /// title and author alone.
    #[must_use]
    pub fn says_something(&self) -> bool {
        let filled = |text: &Option<String>| text.as_deref().is_some_and(|t| !t.trim().is_empty());
        filled(&self.genres)
            || filled(&self.description)
            || self.series.iter().any(|series| !series.trim().is_empty())
    }

    /// What naming reads of a library work that counts 1.
    #[must_use]
    pub fn of(work: &WorkRecord) -> Self {
        Self::of_wished(work, None, 1.0)
    }

    /// What naming reads of a library work that counts `weight`, with
    /// what an open wish for it knows wherever the work has none of its
    /// own: a work only a wish names carries no genres or description.
    #[must_use]
    pub fn of_wished(
        work: &WorkRecord,
        wish: Option<&crate::embed::WishText>,
        weight: f64,
    ) -> Self {
        let own = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
        Self {
            title: work.title.clone(),
            genres: own(&work.categories)
                .or_else(|| own(&work.subjects))
                .or_else(|| wish.and_then(|wish| own(&wish.genres))),
            series: if work.series.is_empty() {
                wish.and_then(|wish| own(&wish.series))
                    .into_iter()
                    .collect()
            } else {
                work.series.clone()
            },
            description: own(&work.description)
                .or_else(|| wish.and_then(|wish| own(&wish.description))),
            weight,
        }
    }
}

/// The words of a description as it is embedded: markup removed and as
/// many pieces as are embedded ([`crate::embed::description_chunks`]).
fn description_words(description: &str) -> Vec<String> {
    let text = crate::embed::description_chunks(&bookclerk_library::plain_description(description))
        .join(" ");
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
        .map(|word| word.trim_matches(['\'', '’']))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// `phrase` as an axis shows it: in title case, as genre labels are shown
/// beside it, so "science fiction" and "NEW YORK TIMES" read "Science
/// Fiction" and "New York Times". A phrase that already capitalizes a word
/// is kept as written, since its own capitals ("McCarthy", "iPhone") say
/// how it is spelled.
fn phrase_display(phrase: &str) -> String {
    let shouted =
        phrase.chars().any(char::is_alphabetic) && !phrase.chars().any(char::is_lowercase);
    let quiet = !phrase.chars().any(char::is_uppercase);
    if quiet {
        return phrase
            .split(' ')
            .map(|word| {
                let mut letters = word.chars();
                letters.next().map_or_else(String::new, |first| {
                    first.to_uppercase().collect::<String>() + letters.as_str()
                })
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    if !shouted {
        return phrase.to_string();
    }
    phrase
        .split(' ')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_string() + &letters.as_str().to_lowercase()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The phrases of two to four words in a description that hold no
/// stopword or number and are not only praise or a reviewer's name
/// ([`RECEPTION_WORDS`]) or of how a book sold ([`SALES_PARTS`]), each
/// once, as (phrase as shown, lowercase key).
///
/// A run of words with a stopword in it ("One Of The New") is a piece of
/// a sentence, not a name for anything.
pub(crate) fn description_phrases(description: &str) -> Vec<(String, String)> {
    let words = description_words(description);
    let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    let plain = |word: &str| STOPWORDS.contains(&word) || word.chars().all(char::is_numeric);
    // Words that are part of a sales claim: the words a part spans, so
    // "New York" inside "New York Times" goes with it and a "New York"
    // elsewhere does not.
    let mut sales = vec![false; lower.len()];
    for part in SALES_PARTS {
        let span = part.split(' ').count();
        for start in 0..lower.len().saturating_sub(span - 1) {
            if lower[start..start + span].join(" ").contains(part) {
                sales[start..start + span].fill(true);
            }
        }
    }
    let mut phrases: Vec<(String, String)> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for len in 2..=4 {
        for start in 0..words.len().saturating_sub(len - 1) {
            let end = start + len;
            if lower[start..end].iter().any(|word| plain(word)) {
                continue;
            }
            let reception = lower[start..end]
                .iter()
                .all(|word| RECEPTION_WORDS.contains(&word.as_str()));
            if reception {
                continue;
            }
            let key = lower[start..end].join(" ");
            if sales[start..end].iter().any(|sales| *sales) {
                continue;
            }
            if seen.insert(key.clone()) {
                phrases.push((phrase_display(&words[start..end].join(" ")), key));
            }
        }
    }
    phrases
}

/// One genre label a work carries, as a radar or a name reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenreRung {
    /// The label as shown, in title case.
    pub label: String,
    /// The label in lower case: what two works' labels are compared by.
    pub key: String,
    /// The keys of the rungs above it in any of the work's ladders,
    /// broadest first, without those that say only that it is a book.
    pub above: Vec<String>,
}

/// The genre labels of a work's genre line that say what it is about,
/// each once, with the rungs above each ([`GenreRung`]). Labels that say
/// only that it is a book or fiction ("Fiction", "Literary Fiction") are
/// left out.
///
/// # Arguments
///
/// * `genres` - The work's genres, categories or subjects as one line:
///   ladders split by `;`, rungs by `>`, or labels split by commas.
#[must_use]
pub fn genre_rungs(genres: &str) -> Vec<GenreRung> {
    axis_labels(genres)
        .into_iter()
        .map(|(label, key, above)| GenreRung {
            label,
            key,
            above: above.into_iter().filter(|key| names_genre(key)).collect(),
        })
        .collect()
}

/// A work's genre line as ladders of kept rungs, broadest first: each
/// rung (label as shown, lowercase key), without the empty ones and those
/// [`names_genre`] refuses. A line without `;` or `>` is one ladder of one
/// rung per comma-separated label.
fn genre_ladders(genres: &str) -> Vec<Vec<(String, String)>> {
    let ladders: Vec<Vec<&str>> = if genres.contains([';', '>']) {
        genres
            .split(';')
            .map(|ladder| ladder.split('>').map(str::trim).collect())
            .collect()
    } else {
        genres.split(',').map(|label| vec![label.trim()]).collect()
    };
    ladders
        .into_iter()
        .map(|ladder| {
            ladder
                .into_iter()
                .filter_map(|label| {
                    let key = label.to_lowercase();
                    (!key.is_empty() && names_genre(&key)).then(|| (phrase_display(label), key))
                })
                .collect::<Vec<_>>()
        })
        .filter(|ladder| !ladder.is_empty())
        .collect()
}

/// How deep `key` sits in each of a work's ladders that name it: the
/// number of rungs naming a genre above it there (0 at the top), one per
/// such ladder, in the order the line names them.
///
/// # Arguments
///
/// * `genres` - The work's genre line, as [`genre_rungs`] reads it.
/// * `key` - A lowercase genre key.
pub(crate) fn rung_depths(genres: &str, key: &str) -> Vec<usize> {
    genre_ladders(genres)
        .iter()
        .filter_map(|ladder| ladder.iter().position(|(_, rung)| rung == key))
        .collect()
}

/// A rung's place in its ladder, as genres are matched: the key of the
/// kept rung above it, " > ", then its own key; its key alone at the top.
/// "Adventure" under Science Fiction is not "Adventure" under Westerns.
fn genre_path(parent: Option<&str>, key: &str) -> String {
    match parent {
        Some(parent) => format!("{parent} > {key}"),
        None => key.to_string(),
    }
}

/// The narrowest of a work's genre labels: the last kept rung of each of
/// its ladders, each once, in the order the line names them, with
/// `above` the rungs over it in that ladder.
///
/// # Arguments
///
/// * `genres` - As [`genre_rungs`] takes it.
#[must_use]
pub fn narrowest_genres(genres: &str) -> Vec<GenreRung> {
    let mut rungs: Vec<GenreRung> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for mut ladder in genre_ladders(genres) {
        let Some((label, key)) = ladder.pop() else {
            continue;
        };
        let above: Vec<String> = ladder.into_iter().map(|(_, key)| key).collect();
        let rung = GenreRung { label, key, above };
        if seen.insert(rung.path()) {
            rungs.push(rung);
        }
    }
    rungs
}

impl GenreRung {
    /// Where the rung sits, as genres are matched: the rung above it, " >
    /// ", and its key ([`genre_paths`]).
    #[must_use]
    pub fn path(&self) -> String {
        genre_path(self.above.last().map(String::as_str), &self.key)
    }
}

/// Every rung of every ladder of a work's genre line as a path (the
/// rung above it, " > ", its key; its key alone at the top), each once,
/// without the rungs that say only that it is a book or fiction. What
/// a radar matches a book's [`narrowest_genres`] against.
///
/// # Arguments
///
/// * `genres` - As [`genre_rungs`] takes it.
#[must_use]
pub fn genre_paths(genres: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for ladder in genre_ladders(genres) {
        let mut parent: Option<&str> = None;
        for (_, key) in &ladder {
            let path = genre_path(parent, key);
            if seen.insert(path.clone()) {
                paths.push(path);
            }
            parent = Some(key);
        }
    }
    paths
}

/// Whether a lowercase genre key says what a book is about: not one of
/// [`BROAD_GENRES`] or [`CATCH_ALL_GENRES`].
pub(crate) fn names_genre(key: &str) -> bool {
    !BROAD_GENRES.contains(&key) && !CATCH_ALL_GENRES.contains(&key)
}

/// The genre labels of one work as an axis may be named, each once, as
/// (label as shown by [`phrase_display`], lowercase key, the lowercase
/// keys of the rungs above it), without the empty ones and those in
/// [`BROAD_GENRES`] or [`CATCH_ALL_GENRES`].
///
/// A line that lists its labels with `;` or `>` is split on those alone,
/// so a store category with a comma in it ("Mystery, Thriller &
/// Suspense") stays one label; any other line is split on commas. Each
/// `;` part is one ladder, its `>` rungs broadest first, so a rung's
/// ancestors are the rungs before it in any ladder that names it.
pub(crate) fn axis_labels(genres: &str) -> Vec<(String, String, Vec<String>)> {
    let ladders: Vec<Vec<&str>> = if genres.contains([';', '>']) {
        genres
            .split(';')
            .map(|ladder| ladder.split('>').map(str::trim).collect())
            .collect()
    } else {
        genres.split(',').map(|label| vec![label.trim()]).collect()
    };
    let mut labels: Vec<(String, String, Vec<String>)> = Vec::new();
    for ladder in ladders {
        let mut above: Vec<String> = Vec::new();
        for label in ladder {
            let key = label.to_lowercase();
            if key.is_empty() || !names_genre(&key) {
                if !key.is_empty() {
                    above.push(key);
                }
                continue;
            }
            let at = match labels.iter().position(|(_, seen, _)| *seen == key) {
                Some(at) => at,
                // A store that writes its labels in lower case ("science
                // fiction") is shown in the title case the others use.
                None => {
                    labels.push((phrase_display(label), key.clone(), Vec::new()));
                    labels.len() - 1
                }
            };
            // Each ancestor once and never the label itself, so a ladder
            // that repeats a rung ("Crime > Crime") counts a work once
            // under it and a genre is never its own narrower name.
            let ancestors = &mut labels[at].2;
            for parent in &above {
                if *parent != key && !ancestors.contains(parent) {
                    ancestors.push(parent.clone());
                }
            }
            above.push(key);
        }
    }
    labels
}

/// A name an axis could take.
struct Candidate {
    /// The name as first written.
    display: String,
    /// Whether it is a description phrase (not a genre or a series).
    phrase: bool,
    /// Works carrying it, by the group they are in.
    works: Vec<usize>,
    /// The weight of the works carrying it, by the group they are in.
    weights: Vec<f64>,
    /// The weight of the works carrying it in all.
    total: f64,
    /// For each genre rung above it in some work's ladder (by lowercase
    /// key), the weight by group of the works that carry it under that
    /// rung; empty for a series or a phrase.
    under: HashMap<String, Vec<f64>>,
    /// Its lowercase key.
    key: String,
}

/// Whether the weight `part` is at least the share `of` (numerator,
/// denominator) of the weight `whole`.
fn at_least(part: f64, whole: f64, of: (usize, usize)) -> bool {
    part * count(of.1) + 1e-9 >= whole * count(of.0)
}

/// `count` as a float; the counts here are of works, far below the
/// integers f64 holds exactly.
pub(crate) fn count(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// Names each group of a taste by what its works share and the person's
/// other works lack.
///
/// A name is a genre label, a series, or a phrase of two to four words
/// from the works' descriptions. Its distinctiveness is the share of the
/// group's works that carry it less the share of the other groups' works
/// that do, each work counted by its weight, so the works that make the
/// axis name it and not the light ones that sit with them, and only works
/// that carry a name of that kind at all counted, and those at least
/// half of the group's weight; the most distinctive names the group, a genre or series
/// winning over a phrase unless the phrase is clearly more distinctive
/// (`PHRASE_HANDICAP`), and among names about as distinctive as the best
/// the one with the most words, so a longer phrase wins over the shorter
/// one inside it. A genre that qualifies, and that the person's other
/// works carry at least as much as the group's do, gives way to a
/// narrower genre under it in a store's ladder that qualifies too and
/// carries at least `NARROWER_NAME_SHARE` of its weight in the group,
/// so an axis of technothrillers is "Technothrillers" and not the
/// "Thriller & Suspense" a store files every thriller under, while an
/// axis of most of the person's mysteries keeps "Mystery, Thriller &
/// Suspense". A group with nothing distinctive enough is named after its first
/// work, "Like *title*". No two groups share a name.
///
/// # Arguments
///
/// * `groups` - The groups, each a list of positions in `books`, the
///   work that best stands for the group first.
/// * `books` - What is known of each work.
///
/// # Returns
///
/// One name for each group, in the order of `groups`.
#[must_use]
pub fn name_axes(groups: &[Vec<usize>], books: &[AxisBook]) -> Vec<String> {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut by_key: HashMap<(bool, String), usize> = HashMap::new();
    for (group, members) in groups.iter().enumerate() {
        for member in members {
            let Some(book) = books.get(*member) else {
                continue;
            };
            let mut found: Vec<(bool, String, String, Vec<String>)> = Vec::new();
            for (label, key, above) in book.genres.as_deref().map(axis_labels).unwrap_or_default() {
                found.push((false, label, key, above));
            }
            for series in &book.series {
                let key = series.trim().to_lowercase();
                if !key.is_empty() && !found.iter().any(|(_, _, seen, _)| *seen == key) {
                    found.push((false, series.trim().to_string(), key, Vec::new()));
                }
            }
            for (phrase, key) in book
                .description
                .as_deref()
                .map(description_phrases)
                .unwrap_or_default()
            {
                found.push((true, phrase, key, Vec::new()));
            }
            for (phrase, display, key, above) in found {
                let at = *by_key.entry((phrase, key.clone())).or_insert_with(|| {
                    candidates.push(Candidate {
                        display,
                        phrase,
                        works: vec![0; groups.len()],
                        weights: vec![0.0; groups.len()],
                        total: 0.0,
                        under: HashMap::new(),
                        key,
                    });
                    candidates.len() - 1
                });
                for parent in above {
                    candidates[at]
                        .under
                        .entry(parent)
                        .or_insert_with(|| vec![0.0; groups.len()])[group] += book.weight.max(0.0);
                }
                candidates[at].works[group] += 1;
                candidates[at].weights[group] += book.weight.max(0.0);
                candidates[at].total += book.weight.max(0.0);
            }
        }
    }
    // The weight in each group of the works that can carry a name of a
    // kind at all: [works with a genre or a series, works with a
    // description]. A work the library knows nothing of has no say in
    // what the works beside it share.
    let voting: Vec<[f64; 2]> = groups
        .iter()
        .map(|members| {
            let mut weights = [0.0_f64; 2];
            for book in members.iter().filter_map(|member| books.get(*member)) {
                let weight = book.weight.max(0.0);
                let labelled = !book.series.iter().all(|series| series.trim().is_empty())
                    || book
                        .genres
                        .as_deref()
                        .is_some_and(|genres| !axis_labels(genres).is_empty());
                if labelled {
                    weights[0] += weight;
                }
                if book
                    .description
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
                {
                    weights[1] += weight;
                }
            }
            weights
        })
        .collect();
    let everyone: [f64; 2] = [0, 1].map(|kind| voting.iter().map(|weights| weights[kind]).sum());
    let mut taken: Vec<String> = Vec::new();
    let mut names = Vec::with_capacity(groups.len());
    for (group, members) in groups.iter().enumerate() {
        // (score, words, candidate) of every name that qualifies.
        let mut qualified: Vec<(f64, usize, &Candidate)> = Vec::new();
        let whole: f64 = members
            .iter()
            .filter_map(|member| books.get(*member))
            .map(|book| book.weight.max(0.0))
            .sum();
        for candidate in &candidates {
            let kind = usize::from(candidate.phrase);
            let own = voting[group][kind];
            // A few known works do not speak for an axis made mostly of
            // works nothing is known of.
            if !at_least(own, whole, VOTERS_MIN_SHARE) {
                continue;
            }
            let others = everyone[kind] - own;
            let inside = candidate.weights[group];
            let share = if candidate.phrase {
                PHRASE_MIN_SHARE
            } else {
                LABEL_MIN_SHARE
            };
            if candidate.works[group] < AXIS_MIN_WORKS
                || !at_least(inside, own, share)
                || taken.contains(&candidate.display.to_lowercase())
            {
                continue;
            }
            let outside = candidate.total - inside;
            let distinct = if own > 0.0 { inside / own } else { 0.0 }
                - if others > 0.0 { outside / others } else { 0.0 };
            if distinct < NAME_MIN_DISTINCT {
                continue;
            }
            let score = distinct
                - if candidate.phrase {
                    PHRASE_HANDICAP
                } else {
                    0.0
                };
            let words = candidate
                .display
                .split_whitespace()
                .filter(|word| word.chars().any(char::is_alphanumeric))
                .count();
            qualified.push((score, words, candidate));
        }
        // A genre gives way to a narrower one under it that most of its
        // weight in the axis also carries, under it: the rung every member
        // shares because a store files the narrower one under it says
        // less. Only the works that carry the narrower one beneath the
        // broader one count, not those that carry each apart.
        let narrowed: Vec<(f64, usize, &str)> = qualified
            .iter()
            .filter(|(_, _, broader)| {
                // Only a rung as common outside the axis as in it gives
                // way: one that mostly holds this axis's works already
                // says what they share ("Mystery, Thriller & Suspense"
                // for the mysteries, not the "Suspense" most also carry).
                let shared = broader.total - broader.weights[group] >= broader.weights[group];
                broader.phrase
                    || !shared
                    || !qualified.iter().any(|(_, _, narrower)| {
                        !narrower.phrase
                            && narrower.key != broader.key
                            && at_least(
                                narrower
                                    .under
                                    .get(&broader.key)
                                    .map_or(0.0, |weights| weights[group]),
                                broader.weights[group],
                                NARROWER_NAME_SHARE,
                            )
                    })
            })
            .map(|(score, words, candidate)| (*score, *words, candidate.display.as_str()))
            .collect();
        let qualified = narrowed;
        // Names about as distinctive as the best are as good as it: among
        // them the one that says most wins, so a light work beside the
        // axis's own does not decide between labels all of those share.
        let top = qualified
            .iter()
            .map(|(score, _, _)| *score)
            .fold(f64::NEG_INFINITY, f64::max);
        let best = qualified
            .into_iter()
            .filter(|(score, _, _)| *score >= top - NAME_NEAR)
            .max_by(|a, b| {
                a.1.cmp(&b.1)
                    .then(a.0.total_cmp(&b.0))
                    .then_with(|| b.2.cmp(a.2))
            });
        let name = match best {
            Some((_, _, display)) => display.to_string(),
            None => {
                let title = members
                    .first()
                    .and_then(|member| books.get(*member))
                    .map_or("", |book| book.title.trim());
                format!("Like {title}")
            }
        };
        taken.push(name.to_lowercase());
        names.push(name);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seed pointing along `vector`.
    fn seed(work_id: &str, weight: f64, vector: [f32; 3]) -> AxisSeed {
        AxisSeed {
            age: 0,
            first_age: 0,
            work_id: work_id.to_string(),
            weight,
            vector: vector.to_vec(),
        }
    }

    /// The work ids of each group, sorted within the group.
    fn ids(seeds: &[AxisSeed], groups: &[Vec<usize>]) -> Vec<Vec<String>> {
        groups
            .iter()
            .map(|group| {
                let mut ids: Vec<String> =
                    group.iter().map(|m| seeds[*m].work_id.clone()).collect();
                ids.sort();
                ids
            })
            .collect()
    }

    /// Nine works in three tight bunches along the three axes.
    fn three_bunches() -> Vec<AxisSeed> {
        vec![
            seed("x1", 3.0, [1.0, 0.05, 0.0]),
            seed("x2", 1.0, [1.0, 0.0, 0.05]),
            seed("x3", 1.0, [0.9, 0.1, 0.0]),
            seed("y1", 2.0, [0.0, 1.0, 0.05]),
            seed("y2", 2.0, [0.05, 1.0, 0.0]),
            seed("y3", 2.0, [0.0, 0.9, 0.1]),
            seed("z1", 0.5, [0.0, 0.05, 1.0]),
            seed("z2", 0.5, [0.05, 0.0, 1.0]),
            seed("z3", 0.5, [0.1, 0.0, 0.9]),
        ]
    }

    #[test]
    fn works_that_sit_together_make_a_group_heaviest_group_first() {
        let seeds = three_bunches();
        let groups = cluster(&seeds);
        assert_eq!(
            ids(&seeds, &groups),
            [["y1", "y2", "y3"], ["x1", "x2", "x3"], ["z1", "z2", "z3"]],
            "by weight: 6, then 5, then 1.5"
        );
        // The same taste in another order gives the same groups.
        let mut shuffled = seeds.clone();
        shuffled.reverse();
        assert_eq!(ids(&shuffled, &cluster(&shuffled)), ids(&seeds, &groups));
    }

    #[test]
    fn a_small_taste_has_fewer_axes_and_one_work_has_none() {
        let seeds = three_bunches();
        // Five works are two groups: the x's and two of the y's.
        assert_eq!(
            ids(&seeds, &cluster(&seeds[..5])),
            [vec!["x1", "x2", "x3"], vec!["y1", "y2"]]
        );
        // Two works that sit together are one axis.
        assert_eq!(ids(&seeds, &cluster(&seeds[..2])), [["x1", "x2"]]);
        assert!(cluster(&seeds[..1]).is_empty());
        assert!(cluster(&[]).is_empty());
    }

    #[test]
    fn a_stray_work_joins_a_group_and_does_not_cost_an_axis() {
        // Three bunches and a loner between two of them. A split that
        // leaves the loner a group of its own dissolves that group, and
        // the three bunches still come out.
        let mut seeds = three_bunches();
        seeds.push(seed("loner", 0.1, [-1.0, -1.0, 0.2]));
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 3, "{groups:?}");
        for bunch in ["x", "y", "z"] {
            assert!(
                groups
                    .iter()
                    .any(|group| (1..=3).all(|n| group.contains(&format!("{bunch}{n}")))),
                "{bunch}: {groups:?}"
            );
        }
        assert_eq!(groups.iter().flatten().count(), 10, "the loner joins one");

        // Two bunches and a loner: two axes, not none.
        let mut two: Vec<AxisSeed> = seeds[..6].to_vec();
        two.push(seed("z1", 0.5, [0.0, 0.0, 1.0]));
        let groups = ids(&two, &cluster(&two));
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(groups.iter().flatten().count(), 7);
    }

    #[test]
    fn works_without_a_direction_or_of_another_length_are_left_out() {
        let mut seeds = three_bunches();
        seeds.push(seed("zero", 9.0, [0.0, 0.0, 0.0]));
        seeds.push(AxisSeed {
            age: 0,
            first_age: 0,
            work_id: "short".into(),
            weight: 0.1,
            vector: vec![1.0, 0.0],
        });
        let groups = cluster(&seeds);
        assert_eq!(groups.len(), 3);
        assert!(ids(&seeds, &groups)
            .iter()
            .flatten()
            .all(|id| id != "zero" && id != "short"));
    }

    #[test]
    fn a_taste_with_one_leaning_is_two_groups_not_three() {
        // A tight bunch and works that share nothing with each other:
        // the split that holds together best sets the bunch against the
        // rest. Cutting the rest up to reach three groups holds worse.
        let seeds = vec![
            seed("x1", 2.0, [1.0, 0.05, 0.0]),
            seed("x2", 2.0, [1.0, 0.0, 0.05]),
            seed("x3", 2.0, [0.9, 0.1, 0.0]),
            seed("x4", 2.0, [1.0, 0.05, 0.05]),
            seed("a", 1.0, [-0.2, 1.0, 0.1]),
            seed("b", 1.0, [-0.2, 0.6, 0.8]),
            seed("c", 1.0, [-0.2, 0.1, 1.0]),
            seed("d", 1.0, [-0.2, 0.9, 0.5]),
        ];
        assert_eq!(
            ids(&seeds, &cluster(&seeds)),
            [vec!["x1", "x2", "x3", "x4"], vec!["a", "b", "c", "d"]]
        );
    }

    /// Seeds from the real model's vectors of the demo library and of two
    /// people's wishes (see the file's note): the works at `positions`,
    /// the first `light` of them library books and the rest wishes.
    fn real_seeds(positions: &[usize], light: usize) -> Vec<AxisSeed> {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("testdata/taste_axes_real_vectors.json")).unwrap();
        let works = file["works"].as_array().unwrap();
        positions
            .iter()
            .enumerate()
            .map(|(at, position)| AxisSeed {
                age: 0,
                first_age: 0,
                work_id: works[*position]["title"].as_str().unwrap().to_string(),
                weight: if at < light { 0.5 } else { WISH_SEED_WEIGHT },
                vector: serde_json::from_value(works[*position]["vector"].clone()).unwrap(),
            })
            .collect()
    }

    #[test]
    fn a_real_fuller_taste_splits_by_the_kinds_of_its_books() {
        // The demo member's 22 books and four wishes, each vector its
        // text's and its genre line's together (see the file's note; the
        // four branch books are left out).
        let file: serde_json::Value =
            serde_json::from_str(include_str!("testdata/taste_axes_real_kind_vectors.json"))
                .unwrap();
        let branch = ["Circe", "Educated", "Fourth Wing", "The Hobbit"];
        let wishes = ["Wind and Truth", "Iron Flame", "James", "The Women"];
        let seeds: Vec<AxisSeed> = file["works"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|work| {
                let title = work["title"].as_str().unwrap();
                (!branch.contains(&title)).then(|| AxisSeed {
                    age: 0,
                    first_age: 0,
                    work_id: title.to_string(),
                    weight: if wishes.contains(&title) {
                        WISH_SEED_WEIGHT
                    } else {
                        0.5
                    },
                    vector: serde_json::from_value(work["vector"].clone()).unwrap(),
                })
            })
            .collect();
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 5, "{groups:?}");
        let group_of = |title: &str| {
            groups
                .iter()
                .position(|group| group.iter().any(|member| member == title))
                .unwrap_or_else(|| panic!("{title} is in a group: {groups:?}"))
        };
        // A space novel sits with the space novels, not with the novels
        // two wishes are for.
        let space = group_of("Project Hail Mary");
        assert_eq!(group_of("The Martian"), space);
        assert_eq!(group_of("Children of Time"), space);
        assert_eq!(groups[space].len(), 3, "{groups:?}");
        let novels = group_of("James");
        assert_eq!(group_of("The Women"), novels);
        assert_eq!(group_of("All the Light We Cannot See"), novels);
        let mysteries = group_of("Gone Girl");
        for title in [
            "And Then There Were None",
            "The Girl with the Dragon Tattoo",
            "The Silent Patient",
        ] {
            assert_eq!(group_of(title), mysteries, "{title}");
        }
        assert_eq!(groups[mysteries].len(), 4, "{groups:?}");
        let facts = group_of("Sapiens");
        assert_eq!(group_of("Atomic Habits"), facts);
        assert_eq!(group_of("Born a Crime"), facts);
        assert_eq!(groups[facts].len(), 3, "{groups:?}");
        let fantasy = group_of("Wind and Truth");
        assert_eq!(group_of("Iron Flame"), fantasy);
        assert_eq!(group_of("The Way of Kings"), fantasy);
        let mut distinct = vec![space, novels, mysteries, facts, fantasy];
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 5, "{groups:?}");
    }

    #[test]
    fn a_real_small_taste_splits_into_its_one_leaning_and_the_rest() {
        // Ten library books and four wishes, as the model sees them. The
        // fantasy books and both fantasy wishes are one group; nothing
        // else in the taste holds together well enough to be cut up.
        let library = [1, 4, 5, 6, 7, 9, 10, 11, 12, 13];
        let mut positions = library.to_vec();
        positions.extend([14, 15, 16, 17]);
        let seeds = real_seeds(&positions, library.len());
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(
            groups[1],
            [
                "Iron Flame",
                "Mistborn 1: The Final Empire 1 of 3",
                "Mistborn 1: The Final Empire 2 of 3",
                "The Way of Kings",
                "Wind and Truth",
            ]
        );
        assert_eq!(groups[0].len(), 9);
        // The library alone splits the same way.
        let seeds = real_seeds(&library, library.len());
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(groups[1].len(), 3, "the Sanderson books: {groups:?}");
    }

    #[test]
    fn a_real_taste_of_three_wished_themes_keeps_each_theme_whole() {
        // The same library with twelve wishes: three space operas, three
        // mysteries and six histories of the Second World War.
        let library = [1, 4, 5, 6, 7, 9, 10, 11, 12, 13];
        let mut positions = library.to_vec();
        positions.extend(18..30);
        let seeds = real_seeds(&positions, library.len());
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 4, "{groups:?}");
        let group_of = |title: &str| {
            groups
                .iter()
                .position(|group| group.iter().any(|id| id == title))
                .unwrap()
        };
        let war = group_of("D-Day");
        assert_eq!(
            groups[war],
            [
                "Band of Brothers",
                "Citizen Soldiers",
                "D-Day",
                "The Rise and Fall of the Third Reich",
                "The Splendid and the Vile",
                "Unbroken",
            ],
            "the six histories and no passenger"
        );
        let space = group_of("Leviathan Wakes");
        for title in ["Hyperion", "Red Rising", "Dune", "Project Hail Mary"] {
            assert_eq!(group_of(title), space, "{title}");
        }
        let mysteries = group_of("The Thursday Murder Club");
        for title in [
            "Murder on the Orient Express",
            "The No. 1 Ladies' Detective Agency",
        ] {
            assert_eq!(group_of(title), mysteries, "{title}");
        }
        assert_eq!(
            group_of("The Way of Kings"),
            group_of("Mistborn 1: The Final Empire 1 of 3")
        );
        assert_eq!(
            [war, space, mysteries]
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
    }

    #[test]
    fn splits_join_the_most_alike_first_and_cohesion_scores_them() {
        // Works 0 and 1 are alike, 2 and 3 are alike, the pairs are not.
        let likeness = vec![
            vec![1.0, 0.9, 0.1, 0.0],
            vec![0.9, 1.0, 0.0, 0.1],
            vec![0.1, 0.0, 1.0, 0.8],
            vec![0.0, 0.1, 0.8, 1.0],
        ];
        let found = splits(&likeness, 3);
        assert_eq!(found.len(), 2, "two groups, then three");
        assert_eq!(groups_of(&found[0]), [vec![0, 1], vec![2, 3]]);
        assert_eq!(groups_of(&found[1]), [vec![0, 1], vec![2], vec![3]]);
        assert!(splits(&likeness[..1], 3).is_empty());
        // No split is offered above the most groups asked for.
        assert_eq!(splits(&likeness, 2).len(), 1);

        let pairs = cohesion(&likeness, &groups_of(&found[0]));
        let crossed = cohesion(&likeness, &[vec![0, 2], vec![1, 3]]);
        assert!(pairs > 0.8, "{pairs}");
        assert!(crossed < 0.0, "{crossed}");
        assert!(cohesion(&likeness, &[vec![0, 1, 2, 3]]).abs() < 1e-12);
        // A work alone in its group counts for nothing.
        let with_loner = cohesion(&likeness, &groups_of(&found[1]));
        assert!(with_loner > 0.0 && with_loner < pairs, "{with_loner}");
    }

    #[test]
    fn settling_moves_a_misplaced_work_and_dissolves_a_lone_one() {
        let x1 = [1.0_f32, 0.0];
        let x2 = [0.99_f32, 0.14];
        let y1 = [0.0_f32, 1.0];
        let y2 = [0.14_f32, 0.99];
        let stray = [0.6_f32, 0.8];
        let points: Vec<&[f32]> = vec![&x1, &x2, &y1, &y2, &stray];
        // x2 starts with the y's and moves back; the stray's own group
        // dissolves and it joins the y's, which it is more like.
        let settled = settle(&points, vec![0, 2, 2, 2, 4]);
        assert_eq!(groups_of(&settled), [vec![0, 1], vec![2, 3, 4]]);
        // One group of one work has nowhere to dissolve into.
        let alone: Vec<&[f32]> = vec![&x1];
        assert_eq!(settle(&alone, vec![0]), [0]);
    }

    #[test]
    fn a_centroid_is_the_weighted_mean_of_unit_vectors() {
        let a = [2.0_f32, 0.0];
        let b = [0.0_f32, 0.5];
        let none = [0.0_f32, 0.0];
        let other = [1.0_f32, 0.0, 0.0];
        let members: [(f64, &[f32]); 4] = [(3.0, &a), (1.0, &b), (5.0, &none), (5.0, &other)];
        let centroid = axis_centroid(&members).unwrap();
        assert_eq!(centroid, [0.75, 0.25], "length does not count, weight does");
        assert!(axis_centroid(&members[2..3]).is_none());
        assert!(axis_centroid(&[]).is_none());
    }

    #[test]
    fn themes_group_by_meaning_whatever_their_works_weigh() {
        // Every vector shares a large part, as a model's do: unlike works
        // still have a cosine near 0.9. Three wishes weigh six times what
        // the six library books do.
        let work = |id: &str, weight: f64, theme: usize, lean: f32| {
            let mut vector = vec![3.0, 0.0, 0.0, 0.0, lean];
            vector[theme] = 1.0;
            AxisSeed {
                age: 0,
                first_age: 0,
                work_id: id.into(),
                weight,
                vector,
            }
        };
        let seeds = vec![
            work("wish1", 1.5, 1, 0.1),
            work("wish2", 1.5, 1, -0.1),
            work("wish3", 1.5, 1, 0.0),
            work("held1", 0.25, 2, 0.1),
            work("held2", 0.25, 2, -0.1),
            work("held3", 0.25, 2, 0.0),
            work("held4", 0.25, 3, 0.1),
            work("held5", 0.25, 3, -0.1),
            work("held6", 0.25, 3, 0.0),
        ];
        let groups = ids(&seeds, &cluster(&seeds));
        assert_eq!(groups.len(), 3, "{groups:?}");
        let mut wishes = groups[0].clone();
        wishes.sort_unstable();
        assert_eq!(wishes, ["wish1", "wish2", "wish3"], "the heaviest first");
        for group in &groups[1..] {
            assert_eq!(group.len(), 3, "{groups:?}");
            let theme = &group[0][..4];
            assert!(group.iter().all(|id| id.starts_with(theme)));
        }
        // Works that are all one point are one group, not an error.
        let same: Vec<AxisSeed> = (0..4)
            .map(|at| work(&format!("s{at}"), 1.0, 1, 0.0))
            .collect();
        assert_eq!(cluster(&same).len(), 1);
    }

    #[test]
    fn the_heavy_works_of_an_axis_name_it_not_its_light_ones() {
        let weighed = |title: &str, genres: &str, series: &[&str], weight: f64| AxisBook {
            weight,
            ..book(title, genres, series, "")
        };
        let books = vec![
            weighed("Red Rising", "Science Fiction", &[], 1.5),
            weighed("Hyperion", "Science Fiction", &[], 1.5),
            weighed("Leviathan Wakes", "Science Fiction", &[], 1.5),
            weighed("The Final Empire", "Fantasy", &["Mistborn"], 0.25),
            weighed("The Final Empire (2)", "Fantasy", &["Mistborn"], 0.25),
            weighed("A Garden Year", "Gardening", &[], 1.0),
            weighed("Garden Beds", "Gardening", &[], 1.0),
        ];
        // By count, Mistborn (2 of 5, none outside) would beat nothing
        // else here but still qualify; by weight it is a tenth of the
        // axis, and the wishes' genre names it.
        let names = name_axes(&[vec![3, 0, 1, 2, 4], vec![5, 6]], &books);
        assert_eq!(names, ["Science Fiction", "Gardening"]);
    }

    #[test]
    fn among_names_as_good_the_one_that_says_most_wins() {
        let weighed = |title: &str, genres: &str, weight: f64| AxisBook {
            weight,
            ..book(title, genres, &[], "")
        };
        let books = vec![
            weighed("D-Day", "History; Military; World War II", 1.5),
            weighed("Citizen Soldiers", "History; Military; World War II", 1.5),
            weighed("Unbroken", "History; Military; World War II", 1.5),
            weighed("Band of Brothers", "History; Military; World War II", 1.5),
            // A light book beside them carries one of their labels.
            weighed("The Way of Kings", "Epic; Military", 0.25),
            weighed(
                "Orient Express",
                "Mystery, Thriller & Suspense; Classics",
                1.5,
            ),
            weighed(
                "Thursday Murder Club",
                "Mystery, Thriller & Suspense; Cozy",
                1.5,
            ),
            // Nothing is known of these two: they have no say.
            weighed("Iron Flame", "", 1.5),
            weighed("The Women", "", 1.5),
            weighed("Mistborn", "Fantasy", 0.5),
            weighed("Mistborn (2)", "Fantasy", 0.5),
        ];
        let names = name_axes(
            &[vec![0, 1, 2, 3, 4], vec![5, 6], vec![7, 8, 9, 10]],
            &books,
        );
        // The third group is mostly works nothing is known of: its two
        // light fantasies do not speak for it.
        assert_eq!(
            names,
            [
                "World War II",
                "Mystery, Thriller & Suspense",
                "Like Iron Flame"
            ]
        );
        // A line without `;` or `>` lists its labels with commas.
        let labels: Vec<String> = axis_labels("Fantasy, Epic, Fiction")
            .into_iter()
            .map(|(label, _, _)| label)
            .collect();
        assert_eq!(labels, ["Fantasy", "Epic"]);
    }

    #[test]
    fn genres_are_matched_by_their_place_in_a_ladder() {
        let line = "Science Fiction & Fantasy > Science Fiction > Adventure; \
                    Literature & Fiction > Westerns > Adventure; Fiction";
        let narrowest: Vec<String> = narrowest_genres(line).iter().map(GenreRung::path).collect();
        assert_eq!(
            narrowest,
            ["science fiction > adventure", "westerns > adventure"]
        );
        assert_eq!(
            genre_paths(line),
            [
                "science fiction & fantasy",
                "science fiction & fantasy > science fiction",
                "science fiction > adventure",
                "westerns",
                "westerns > adventure",
            ]
        );
        // A comma list is a ladder of one rung per label.
        assert_eq!(genre_paths("Fantasy, Epic, Fiction"), ["fantasy", "epic"]);
    }

    #[test]
    fn a_narrower_rung_most_of_an_axis_carries_names_it() {
        let ladder = |leaf: &str| {
            format!(
                "Mystery, Thriller & Suspense > Thriller & Suspense > {leaf}; \
                 Science Fiction & Fantasy > Science Fiction"
            )
        };
        let mut books: Vec<AxisBook> = (0..6)
            .map(|at| book(&format!("Techno {at}"), &ladder("Technothrillers"), &[], ""))
            .collect();
        books.push(book("Suspense 1", &ladder("Suspense"), &[], ""));
        books.push(book("Suspense 2", &ladder("Suspense"), &[], ""));
        // Science fiction mysteries of the other axis: science fiction
        // tells the two apart no more than the top rung does.
        for at in 0..4 {
            let leaf = if at == 0 { "Noir" } else { "Cozy" };
            books.push(book(
                &format!("Mystery {at}"),
                &format!(
                    "Mystery, Thriller & Suspense > Mystery > {leaf}; \
                     Science Fiction & Fantasy > Science Fiction; \
                     Literature & Fiction > Literary Fiction"
                ),
                &[],
                "",
            ));
        }
        // Plain thrillers: the middle rung is as common outside the
        // technothrillers as in them.
        for at in 0..8 {
            books.push(book(
                &format!("Thriller {at}"),
                "Mystery, Thriller & Suspense > Thriller & Suspense > Suspense",
                &[],
                "",
            ));
        }
        // Six of eight carry the leaf: it names the axis over the rung
        // every one of them carries and as many others do.
        let names = name_axes(
            &[(0..8).collect(), (8..12).collect(), (12..20).collect()],
            &books,
        );
        assert_eq!(names[0], "Technothrillers");
        // A rung only this axis's works carry keeps naming it, though a
        // narrower one under it is carried by all of them; a catch-all
        // rung never names an axis.
        assert_eq!(names[1], "Mystery");
        assert_eq!(names[2], "Suspense");
        let keys: Vec<(String, Vec<String>)> = axis_labels(&ladder("Technothrillers"))
            .into_iter()
            .map(|(_, key, above)| (key, above))
            .collect();
        assert_eq!(
            keys[2],
            (
                "technothrillers".to_string(),
                vec![
                    "mystery, thriller & suspense".to_string(),
                    "thriller & suspense".to_string()
                ]
            )
        );
        assert!(
            axis_labels("Literature & Fiction > Genre Fiction > Westerns")
                .iter()
                .all(|(_, key, _)| key == "westerns")
        );
    }

    #[test]
    fn a_broader_genre_gives_way_only_to_works_that_carry_both() {
        // Three crime novels and three technothrillers filed apart; the
        // other axis's few technothrillers are filed under crime fiction.
        let mut books: Vec<AxisBook> = (0..3)
            .map(|at| book(&format!("Crime {at}"), "Crime Fiction", &[], ""))
            .collect();
        books.extend((0..3).map(|at| book(&format!("Techno {at}"), "Technothrillers", &[], "")));
        books.extend((0..3).map(|at| {
            book(
                &format!("Filed {at}"),
                "Crime Fiction > Technothrillers",
                &[],
                "",
            )
        }));
        books.extend((0..40).map(|at| book(&format!("Romance {at}"), "Romance", &[], "")));
        let names = name_axes(&[(0..6).collect(), (6..49).collect()], &books);
        // No work of the first axis carries technothrillers under crime
        // fiction, so the broader genre is not given up for it.
        assert_eq!(names[0], "Crime Fiction");
    }

    #[test]
    fn a_repeated_rung_counts_a_work_once_and_never_replaces_itself() {
        // A ladder that names a rung twice keeps it as its own key with
        // each ancestor once.
        assert_eq!(
            axis_labels("Crime > Crime > Technothrillers")
                .into_iter()
                .map(|(_, key, above)| (key, above))
                .collect::<Vec<_>>(),
            [
                ("crime".to_string(), Vec::<String>::new()),
                ("technothrillers".to_string(), vec!["crime".to_string()]),
            ]
        );
        // Two technothrillers filed under a doubled crime rung among four
        // plain crime novels do not carry two thirds of the axis's crime
        // weight, so crime still names it.
        let mut books: Vec<AxisBook> = (0..2)
            .map(|at| {
                book(
                    &format!("Techno {at}"),
                    "Crime > Crime > Technothrillers",
                    &[],
                    "",
                )
            })
            .collect();
        books.extend((0..10).map(|at| book(&format!("Crime {at}"), "Crime", &[], "")));
        books.extend((0..18).map(|at| book(&format!("Romance {at}"), "Romance", &[], "")));
        let names = name_axes(&[(0..6).collect(), (6..30).collect()], &books);
        assert_eq!(names[0], "Crime");
        // A doubled rung alone is not a narrower name for itself.
        let mut doubled: Vec<AxisBook> = (0..2)
            .map(|at| book(&format!("Doubled {at}"), "Crime > Crime", &[], ""))
            .collect();
        doubled.extend((0..2).map(|at| book(&format!("Crime {at}"), "Crime", &[], "")));
        doubled.extend((0..6).map(|at| book(&format!("Romance {at}"), "Romance", &[], "")));
        let names = name_axes(&[(0..2).collect(), (2..10).collect()], &doubled);
        assert_eq!(names[0], "Crime");
    }

    #[test]
    fn a_wished_work_is_named_from_what_its_wish_knows() {
        let now = chrono::Utc::now();
        let work = WorkRecord {
            id: "w".into(),
            kind: "book".into(),
            title: "D-Day".into(),
            parent_work_id: None,
            credits: vec!["Stephen E. Ambrose".into()],
            narrators: Vec::new(),
            series: Vec::new(),
            description: None,
            subjects: None,
            categories: Some(" ".into()),
            cover_url: None,
            created_at: now,
            updated_at: now,
        };
        let wish = crate::embed::WishText {
            series: Some("Ambrose".into()),
            genres: Some("History, Military".into()),
            description: Some("The Normandy landings.".into()),
        };
        let named = AxisBook::of_wished(&work, Some(&wish), 1.5);
        assert_eq!(named.genres.as_deref(), Some("History, Military"));
        assert_eq!(named.series, ["Ambrose"]);
        assert_eq!(named.description.as_deref(), Some("The Normandy landings."));
        assert!((named.weight - 1.5).abs() < 1e-9);
        let bare = AxisBook::of(&work);
        assert_eq!((bare.genres, bare.weight), (None, 1.0));
    }

    #[test]
    fn a_shouted_phrase_is_shown_in_plain_capitals() {
        assert_eq!(phrase_display("NEW YORK TIMES"), "New York Times");
        assert_eq!(phrase_display("New York Times"), "New York Times");
        assert_eq!(phrase_display("FBI agent"), "FBI agent");
        // A phrase in lower case reads like the genre labels beside it.
        assert_eq!(phrase_display("science fiction"), "Science Fiction");
        assert_eq!(phrase_display("space opera"), "Space Opera");
        let phrases = description_phrases("A GENERATION SHIP STORY");
        assert!(
            phrases
                .iter()
                .any(|(shown, key)| shown == "Generation Ship Story"
                    && key == "generation ship story")
        );
    }

    #[test]
    fn a_fit_runs_from_the_books_that_do_not_fit_to_the_axis_own() {
        let scale = AxisScale {
            centroid: vec![1.0, 0.0],
            near: 1.0,
            far: 0.0,
            strength: 1.0,
        };
        assert_eq!(scale.fit(scale.closeness(&[1.0, 0.0]).unwrap()), 1.0);
        assert_eq!(scale.fit(scale.closeness(&[0.0, 1.0]).unwrap()), 0.0);
        let between = scale.fit(scale.closeness(&[1.0, 1.0]).unwrap());
        assert!((between - 0.707).abs() < 0.01, "{between}");
        assert_eq!(scale.fit(-0.5), 0.0, "never below nothing");
        assert_eq!(scale.fit(f32::NAN), 0.0);
        // The position keeps what the fit clamps.
        assert_eq!(scale.position(-0.5), -0.5);
        assert_eq!(scale.position(1.5), 1.5);
        assert!((scale.position(0.25) - scale.fit(0.25)).abs() < f32::EPSILON);
        assert_eq!(scale.position(f32::NAN), 0.0);
        assert_eq!(scale.closeness(&[1.0, 0.0, 0.0]), None);
        // Ends that meet still give a band to measure in.
        let flat = AxisScale {
            centroid: vec![1.0, 0.0],
            near: 0.8,
            far: 0.8,
            strength: 0.5,
        };
        assert_eq!(flat.fit(0.8), 0.0);
        assert_eq!(flat.fit(0.9), 1.0);
        assert!((flat.position(0.7) + 5.0).abs() < 1e-4);
    }

    #[test]
    fn a_book_fits_a_taste_as_well_as_its_best_axis() {
        assert_eq!(taste_fit([0.2, 1.0, 0.0]), 1.0);
        assert_eq!(taste_fit([1.0]), 1.0);
        assert_eq!(taste_fit([1.0, 1.0, 1.0, 1.0, 1.0]), 1.0);
        assert_eq!(taste_fit([]), 0.0);
        assert_eq!(taste_fit([f32::NAN, 0.4, 7.0]), 1.0);
        // The best axis decides: fitting two halfway does not pass
        // fitting one in full.
        assert!(taste_fit([0.8, 0.8]) < taste_fit([1.0]));
    }

    /// A book with `genres`, in `series`, described by `description`.
    fn book(title: &str, genres: &str, series: &[&str], description: &str) -> AxisBook {
        AxisBook {
            title: title.to_string(),
            genres: (!genres.is_empty()).then(|| genres.to_string()),
            series: series.iter().map(|s| (*s).to_string()).collect(),
            description: (!description.is_empty()).then(|| description.to_string()),
            weight: 1.0,
        }
    }

    #[test]
    fn a_group_is_named_by_what_its_works_share_and_the_others_lack() {
        let books = [
            book("Dune", "Fiction, Science Fiction", &[], ""),
            book("Hyperion", "Science Fiction, Classics", &[], ""),
            book("Guards! Guards!", "Fiction, Fantasy", &["Discworld"], ""),
            book("Mort", "Fantasy, Humor", &["Discworld"], ""),
            book(
                "Educated",
                "Biography",
                &[],
                "<p>The #1 <b>New York Times</b> bestseller about a mountain childhood.</p>",
            ),
            book(
                "Becoming",
                "Memoir",
                &[],
                "A New York Times bestseller, and a mountain childhood retold.",
            ),
            book("Loner", "", &[], "Nothing in common."),
            book("Other", "", &[], "With anything else at all."),
        ];
        let groups = vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7]];
        assert_eq!(
            name_axes(&groups, &books),
            [
                "Science Fiction",
                "Discworld",
                "Mountain Childhood",
                "Like Loner"
            ],
            "a genre; a series before the genre beside it by name; the longest \
             shared phrase; and the first work when nothing is shared"
        );
    }

    #[test]
    fn a_label_everyone_carries_names_nothing_and_no_name_is_used_twice() {
        let books = [
            book("A", "Fantasy", &[], ""),
            book("B", "Fantasy", &[], ""),
            book("C", "Fantasy", &[], ""),
            book("D", "Fantasy", &[], ""),
        ];
        let groups = vec![vec![0, 1], vec![2, 3]];
        assert_eq!(name_axes(&groups, &books), ["Like A", "Like C"]);
        // Shared by one group and half of the other: still the first's name
        // (1.0 - 0.5), and the other falls back.
        let books = [
            book("A", "Noir", &[], ""),
            book("B", "Noir", &[], ""),
            book("C", "Noir", &[], ""),
            book("D", "Cozy", &[], ""),
        ];
        assert_eq!(name_axes(&groups, &books), ["Noir", "Like C"]);
        // A work nothing is known of has no say: every work that could
        // carry the label does, so it sets no group apart.
        let books = [
            book("A", "Noir", &[], ""),
            book("B", "Noir", &[], ""),
            book("C", "Noir", &[], ""),
            book("D", "", &[], ""),
        ];
        assert_eq!(name_axes(&groups, &books), ["Like A", "Like C"]);
    }

    #[test]
    fn phrases_skip_markup_stopword_ends_and_numbers() {
        let phrases: Vec<String> =
            description_phrases("<i>The</i> tale of the 2019 Mars Colony, at last")
                .into_iter()
                .map(|(phrase, _)| phrase)
                .collect();
        assert!(phrases.contains(&"Mars Colony".to_string()));
        assert!(phrases.iter().all(|p| !p.ends_with("2019")));
        assert!(phrases.iter().all(|p| !p.starts_with("The ")));
        assert!(phrases.iter().all(|p| !p.ends_with(" the")));
        assert!(phrases.iter().all(|p| !p.contains('<')));
    }

    #[test]
    fn praise_and_reviewers_are_not_phrases() {
        // Compared by key: a phrase is shown in title case.
        let phrases: Vec<String> = description_phrases(
            "One of the best books of the year. Library Journal starred review. \
             A New York Times bestseller about a generation ship.",
        )
        .into_iter()
        .map(|(_, key)| key)
        .collect();
        for dull in [
            "best books",
            "best books of the year",
            "Library Journal",
            "starred review",
            "Library Journal starred review",
            "One of the best",
            "New York Times bestseller",
            "New York Times",
        ] {
            assert!(!phrases.iter().any(|p| *p == dull.to_lowercase()), "{dull}");
        }
        // Nor is how a book sold or what it won.
        let sales: Vec<String> = description_phrases(
            "Over ten million copies sold. Winner of the National Book Award. \
             A Reese's Book Club pick about a lighthouse keeper.",
        )
        .into_iter()
        .map(|(_, key)| key)
        .collect();
        for dull in [
            "million copies sold",
            "National Book Award",
            "Book Club pick",
        ] {
            assert!(!sales.iter().any(|p| *p == dull.to_lowercase()), "{dull}");
        }
        assert!(sales.contains(&"lighthouse keeper".to_string()));
        // A phrase with a word of its own stays.
        assert!(phrases.contains(&"generation ship".to_string()));
    }
}
