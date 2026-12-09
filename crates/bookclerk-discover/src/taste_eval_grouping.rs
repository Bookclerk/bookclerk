//! Measures other ways to group a taste's seed works into axes beside the
//! one an install uses ([`cluster`]): k-means over every seed work from a
//! coverage-picked start or a k-means++ start, warm-started from the
//! previous build, a deeper list of fine interests with broad groups over
//! them, and new interests found among the newest works.
//!
//! Every grouping goes through [`profile_of_floored`], so the scales, names
//! and fits are the install's and only the grouping differs.
//!
//! The test is ignored: it is a measuring run, not a guard. It always
//! measures the run 7 fixture's cases, and with
//! `BOOKCLERK_TASTE_GROUPING_DIR` set, the Open Library export in that
//! folder (`v3.tsv`, `t1.tsv`, `t2.tsv`, `long.txt`; see
//! `docs/internals/taste-evaluation.md`). With
//! `BOOKCLERK_TASTE_GROUPING_SUB_DIR` set it also measures the sub-genre
//! export in that folder (`sub.tsv`, `sub-kinds.tsv`), whose kinds are
//! close (vampires beside werewolves) and listed per work:
//!
//! ```text
//! BOOKCLERK_TASTE_GROUPING_DIR=<folder> cargo test --release \
//!     -p bookclerk-discover grouping_variants -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::time::Instant;

use super::{cases, float, parse_fixture, space, Case, Dice, Fixture, TOP};
use crate::taste_axes::{
    apart, cluster, groups_of, settle, splits, unit, AxisBook, AxisSeed, AXIS_MIN_WORKS,
};
use crate::taste_profile::{profile_of_floored, Evidence, ScaleFloor, SemanticProfile};

/// Most works the coverage start groups with the merge step.
const START_SEEDS: usize = 400;

/// Rounds of k-means after which it stops even if works still move.
const ROUNDS: usize = 25;

/// How much better a cold split must hold together than the warm one to
/// replace it.
const RESPLIT_MARGIN: f64 = 1.2;

/// The share of the best split's score a split with more groups must hold
/// to be kept instead for a taste large enough to want them.
const SLACK: f64 = 0.8;

/// The least score a split must reach to be used at all.
const MIN_SCORE: f64 = 0.05;

/// How many times the median recency weight a work must weigh to be
/// looked at as the start of a new interest.
const NEWER: f64 = 1.5;

/// How many groups a level may have and how many works each needs.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// The most groups.
    most: usize,
    /// The fewest works in a group.
    min_works: usize,
    /// Works per group a taste reads as: a split with up to `works /
    /// per_group` groups is kept while it holds nearly as well.
    per_group: usize,
}

/// The axes of today: 2 to 6, two works each, one per 15 works.
const AXES: Limits = Limits {
    most: 6,
    min_works: AXIS_MIN_WORKS,
    per_group: 15,
};

/// Fine interests: up to 30, two works each (a smaller interest beside
/// a large one has two), one per 8 works.
const FINE: Limits = Limits {
    most: 30,
    min_works: AXIS_MIN_WORKS,
    per_group: 8,
};

/// Broad groups over fine interests for the radar: 3 to 6.
const BROAD_MOST: usize = 6;

/// A way to group seed works.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Grouping {
    /// What an install does: [`cluster`].
    Today,
    /// The merge step on a coverage-picked start, then k-means over every
    /// work.
    Coverage,
    /// k-means++ from a fixed seed, over every work.
    PlusPlus,
    /// [`Grouping::Coverage`], started from the previous build.
    Warm,
    /// [`Grouping::Warm`] at the fine limits, with broad groups over them.
    TwoLevel,
    /// [`Grouping::TwoLevel`] with signals weighed by how new they are and
    /// new interests split off from where they were placed.
    Recency,
}

impl Grouping {
    /// Every grouping, in report order.
    const ALL: [Self; 6] = [
        Self::Today,
        Self::Coverage,
        Self::PlusPlus,
        Self::Warm,
        Self::TwoLevel,
        Self::Recency,
    ];

    /// What the report calls it.
    fn name(self) -> &'static str {
        match self {
            Self::Today => "G0 six axes",
            Self::Coverage => "G1 coverage start, k-means over all",
            Self::PlusPlus => "G2 k-means++ over all",
            Self::Warm => "G3 warm start",
            Self::TwoLevel => "G4 fine interests + broad groups",
            Self::Recency => "G4R recency weights, new interests",
        }
    }

    /// Whether a build starts from the previous one.
    fn warm(self) -> bool {
        match self {
            Self::Warm | Self::TwoLevel | Self::Recency => true,
            Self::Today | Self::Coverage | Self::PlusPlus => false,
        }
    }
}

/// One built taste.
struct Built {
    /// The profile, as a ranking reads it.
    profile: SemanticProfile,
    /// Each axis's works, by work id.
    groups: Vec<BTreeSet<String>>,
    /// How many broad groups the fine axes make, for two-level groupings.
    broad: usize,
    /// How long the build took.
    millis: f64,
}

impl Built {
    /// Where each axis points, as a later build starts from it.
    fn centres(&self) -> Vec<Vec<f32>> {
        self.profile
            .axes
            .iter()
            .map(|axis| axis.centroid.clone())
            .collect()
    }
}

/// One seed work of a taste: a book, its weight and how new its evidence
/// is.
#[derive(Clone, Copy, Debug)]
struct Seed {
    /// Position in the fixture's items.
    book: usize,
    /// How much it counts.
    weight: f64,
    /// How many of the taste's signals are newer than its own: 0 for the
    /// newest.
    age: usize,
}

/// What a signal counts for by its age: 1 for the newest, then
/// `1 / log2(2 + age)`, so 0.5 two signals on and 0.1 a thousand on.
fn recency(age: usize) -> f64 {
    1.0 / (2.0 + float(age)).log2()
}

/// Seeds of a plain case: all equally new, so recency weights change
/// nothing.
fn plain(seeds: &[(usize, f64)]) -> Vec<Seed> {
    seeds
        .iter()
        .map(|(book, weight)| Seed {
            book: *book,
            weight: *weight,
            age: 0,
        })
        .collect()
}

/// The works prepared for grouping: heaviest first, unit length, with
/// what they all share taken out.
struct Points {
    /// Position in the grouped seeds of each point.
    seed: Vec<usize>,
    /// The vectors, unit length, the shared mean taken out.
    vectors: Vec<Vec<f32>>,
    /// The sum of the plain unit vectors over their count: what was taken
    /// out.
    mean: Vec<f32>,
}

impl Points {
    /// Prepares `seeds` as [`cluster`] does, with no cap.
    fn of(seeds: &[AxisSeed]) -> Self {
        let mut order: Vec<usize> = (0..seeds.len()).collect();
        order.sort_by(|a, b| {
            seeds[*b]
                .weight
                .total_cmp(&seeds[*a].weight)
                .then_with(|| seeds[*a].work_id.cmp(&seeds[*b].work_id))
        });
        let dims = order.first().map_or(0, |first| seeds[*first].vector.len());
        let points: Vec<(usize, Vec<f32>)> = order
            .into_iter()
            .filter(|at| seeds[*at].vector.len() == dims)
            .filter_map(|at| Some((at, unit(&seeds[at].vector)?)))
            .collect();
        let mut mean = vec![0.0_f32; dims];
        for (_, vector) in &points {
            for (into, x) in mean.iter_mut().zip(vector) {
                *into += x;
            }
        }
        let n = float(points.len().max(1));
        #[allow(clippy::cast_possible_truncation)]
        let mean: Vec<f32> = mean
            .into_iter()
            .map(|x| (f64::from(x) / n) as f32)
            .collect();
        let vectors = match apart(&points, dims) {
            Some(parted) => parted.into_iter().map(|(vector, _)| vector).collect(),
            None => points.iter().map(|(_, vector)| vector.clone()).collect(),
        };
        Self {
            seed: points.iter().map(|(at, _)| *at).collect(),
            vectors,
            mean,
        }
    }

    /// How many points there are.
    fn len(&self) -> usize {
        self.vectors.len()
    }

    /// A centre of the plain space moved into this one: less the shared
    /// mean, unit length.
    fn parted(&self, centre: &[f32]) -> Option<Vec<f32>> {
        let plain = unit(centre)?;
        let rest: Vec<f32> = plain.iter().zip(&self.mean).map(|(x, m)| x - m).collect();
        unit(&rest)
    }
}

/// The dot product of two vectors of one length.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The unit mean of each group of `assigned`, by group number.
fn centres_of(points: &[Vec<f32>], assigned: &[usize]) -> Vec<Option<Vec<f32>>> {
    let groups = assigned.iter().max().map_or(0, |most| most + 1);
    let dims = points.first().map_or(0, Vec::len);
    let mut sums = vec![vec![0.0_f32; dims]; groups];
    for (point, group) in points.iter().zip(assigned) {
        for (into, x) in sums[*group].iter_mut().zip(point) {
            *into += x;
        }
    }
    sums.iter().map(|sum| unit(sum)).collect()
}

/// Group numbers made consecutive from 0, in the order they first appear.
fn compact(assigned: &[usize]) -> Vec<usize> {
    let mut numbers: Vec<usize> = Vec::new();
    assigned
        .iter()
        .map(
            |group| match numbers.iter().position(|seen| seen == group) {
                Some(at) => at,
                None => {
                    numbers.push(*group);
                    numbers.len() - 1
                }
            },
        )
        .collect()
}

/// Spherical k-means from `centres`: each work moves to the centre it is
/// most like until none moves; a group under `min_works` is dissolved
/// while another remains. Works choose by meaning alone, not weight.
///
/// # Returns
///
/// A group number per work, consecutive from 0.
fn kmeans(points: &[Vec<f32>], centres: Vec<Vec<f32>>, min_works: usize) -> Vec<usize> {
    let mut centres: Vec<Option<Vec<f32>>> = centres.into_iter().map(Some).collect();
    let mut assigned = vec![0_usize; points.len()];
    for _ in 0..=ROUNDS {
        let mut moved = false;
        for (at, point) in points.iter().enumerate() {
            let best = centres
                .iter()
                .enumerate()
                .filter_map(|(group, centre)| Some((group, dot(centre.as_ref()?, point))))
                .fold(None, |best: Option<(usize, f32)>, (group, alike)| {
                    if best.is_none_or(|(_, most)| alike > most) {
                        Some((group, alike))
                    } else {
                        best
                    }
                });
            if let Some((group, _)) = best {
                if assigned[at] != group {
                    assigned[at] = group;
                    moved = true;
                }
            }
        }
        let mut sizes = vec![0_usize; centres.len()];
        for group in &assigned {
            sizes[*group] += 1;
        }
        let live = sizes.iter().filter(|size| **size > 0).count();
        let dissolved = (0..sizes.len())
            .filter(|group| sizes[*group] > 0 && sizes[*group] < min_works)
            .min_by_key(|group| sizes[*group])
            .filter(|_| live > 1);
        let fresh = centres_of(points, &assigned);
        for (group, centre) in centres.iter_mut().enumerate() {
            *centre = if sizes[group] == 0 || dissolved == Some(group) {
                None
            } else {
                fresh.get(group).cloned().flatten()
            };
        }
        if !moved && dissolved.is_none() {
            break;
        }
    }
    compact(&assigned)
}

/// How well a split holds together, from -1 to 1: for each work, how much
/// closer it sits to its own group's centre than to the nearest other
/// (the simplified silhouette), averaged. 0 for one group.
fn score(points: &[Vec<f32>], assigned: &[usize]) -> f64 {
    // A group whose works cancel out has no centre: its works score 0.
    let centres = centres_of(points, assigned);
    if centres.iter().flatten().count() < 2 {
        return 0.0;
    }
    let total: f64 = points
        .iter()
        .zip(assigned)
        .map(|(point, own)| {
            let Some(Some(mine)) = centres.get(*own) else {
                return 0.0;
            };
            let a = 1.0 - f64::from(dot(mine, point));
            let b = centres
                .iter()
                .enumerate()
                .filter(|(group, _)| group != own)
                .filter_map(|(_, centre)| centre.as_ref())
                .map(|centre| 1.0 - f64::from(dot(centre, point)))
                .fold(f64::INFINITY, f64::min);
            let widest = a.max(b);
            if widest > 0.0 && b.is_finite() {
                (b - a) / widest
            } else {
                0.0
            }
        })
        .sum();
    total / float(points.len())
}

/// The number of groups in `assigned`.
fn groups_in(assigned: &[usize]) -> usize {
    assigned.iter().collect::<BTreeSet<_>>().len()
}

/// Picks one split as [`cluster`] does: the best score, of two as good the
/// one with fewer groups; a larger taste keeps the split with the most
/// groups up to `works / per_group` that holds `SLACK` as well. Works that
/// do not split, or fewer than four, are one group.
///
/// # Arguments
///
/// * `scored` - Each candidate split and its score.
/// * `works` - How many works the taste groups.
fn choose(scored: Vec<(Vec<usize>, f64)>, works: usize, limits: Limits) -> Vec<usize> {
    let one = vec![0_usize; works];
    if works < 2 * limits.min_works.max(2) {
        return one;
    }
    let mut held: Vec<(usize, f64, Vec<usize>)> = scored
        .into_iter()
        .map(|(assigned, held)| (groups_in(&assigned), held, assigned))
        .filter(|(groups, held, _)| *groups >= 2 && *held > MIN_SCORE + 1e-6)
        .collect();
    held.sort_by_key(|(groups, ..)| *groups);
    let mut best: Option<usize> = None;
    for (at, (_, score, _)) in held.iter().enumerate() {
        if best.is_none_or(|b| *score > held[b].1 + 1e-6) {
            best = Some(at);
        }
    }
    let Some(best) = best else { return one };
    let wanted = (works / limits.per_group).clamp(2, limits.most);
    // The slack only buys more groups: of the splits with more groups than
    // the best and a score within it, the one with the most groups wins,
    // the higher score breaking a tie; with none, the best stands.
    let kept = held
        .iter()
        .enumerate()
        .filter(|(_, (groups, score, _))| {
            *groups <= wanted && *groups > held[best].0 && *score >= SLACK * held[best].1
        })
        .max_by(|(_, (ga, sa, _)), (_, (gb, sb, _))| ga.cmp(gb).then(sa.total_cmp(sb)))
        .map_or(best, |(at, _)| at);
    held.swap_remove(kept).2
}

/// Up to [`START_SEEDS`] works for the merge step: the heaviest half, then
/// each time the work least like any picked so far.
fn coverage_start(points: &Points) -> Vec<usize> {
    let n = points.len();
    if n <= START_SEEDS {
        return (0..n).collect();
    }
    let mut picked: Vec<usize> = (0..START_SEEDS / 2).collect();
    let mut nearest: Vec<f32> = (0..n)
        .map(|at| {
            picked
                .iter()
                .map(|p| dot(&points.vectors[*p], &points.vectors[at]))
                .fold(f32::NEG_INFINITY, f32::max)
        })
        .collect();
    let mut taken = vec![false; n];
    for p in &picked {
        taken[*p] = true;
    }
    while picked.len() < START_SEEDS {
        let Some(next) = (0..n)
            .filter(|at| !taken[*at])
            .min_by(|a, b| nearest[*a].total_cmp(&nearest[*b]).then(a.cmp(b)))
        else {
            break;
        };
        taken[next] = true;
        picked.push(next);
        for (at, near) in nearest.iter_mut().enumerate() {
            *near = near.max(dot(&points.vectors[next], &points.vectors[at]));
        }
    }
    picked
}

/// A cold build from the coverage start: the merge step and settling on
/// the start, the split chosen there, then k-means over every work from
/// its centres.
fn coverage(points: &Points, limits: Limits) -> Vec<usize> {
    let start = coverage_start(points);
    let vectors: Vec<&[f32]> = start
        .iter()
        .map(|at| points.vectors[*at].as_slice())
        .collect();
    let owned: Vec<Vec<f32>> = vectors.iter().map(|v| v.to_vec()).collect();
    let likeness: Vec<Vec<f64>> = vectors
        .iter()
        .map(|a| vectors.iter().map(|b| f64::from(dot(a, b))).collect())
        .collect();
    let most = limits.most.min(vectors.len() / limits.min_works.max(1));
    let scored: Vec<(Vec<usize>, f64)> = splits(&likeness, most)
        .into_iter()
        .map(|split| {
            let settled = compact(&settle(&vectors, split));
            let held = score(&owned, &settled);
            (settled, held)
        })
        .collect();
    let chosen = choose(scored, points.len(), limits);
    let centres: Vec<Vec<f32>> = centres_of(&owned, &start_assigned(&chosen, start.len()))
        .into_iter()
        .flatten()
        .collect();
    if centres.len() < 2 {
        return vec![0; points.len()];
    }
    kmeans(&points.vectors, centres, limits.min_works)
}

/// `chosen` as the start's own assignment (it is one when the start is
/// every work, and a single group otherwise when the choice was one).
fn start_assigned(chosen: &[usize], start: usize) -> Vec<usize> {
    if chosen.len() == start {
        chosen.to_vec()
    } else if chosen.iter().all(|group| *group == 0) {
        vec![0; start]
    } else {
        chosen[..start.min(chosen.len())].to_vec()
    }
}

/// A cold build from k-means++ starts seeded by `seed`, one per number of
/// groups, the split chosen over every work.
fn plus_plus(points: &Points, limits: Limits, seed: u64) -> Vec<usize> {
    let n = points.len();
    let most = limits.most.min(n / limits.min_works.max(1));
    let mut scored = Vec::new();
    for k in 2..=most {
        let mut dice = Dice((seed ^ u64::try_from(k).unwrap_or(0)) | 1);
        let mut centres: Vec<Vec<f32>> = vec![points.vectors[0].clone()];
        while centres.len() < k {
            let far: Vec<f64> = points
                .vectors
                .iter()
                .map(|point| {
                    let near = centres
                        .iter()
                        .map(|c| dot(c, point))
                        .fold(f32::NEG_INFINITY, f32::max);
                    let d = (1.0 - f64::from(near)).max(0.0);
                    d * d
                })
                .collect();
            let total: f64 = far.iter().sum();
            if total <= 0.0 {
                break;
            }
            #[allow(clippy::cast_precision_loss)]
            let mut aim = (dice.roll() as f64 / u64::MAX as f64) * total;
            let mut pick = n - 1;
            for (at, d) in far.iter().enumerate() {
                if aim <= *d {
                    pick = at;
                    break;
                }
                aim -= d;
            }
            centres.push(points.vectors[pick].clone());
        }
        let assigned = kmeans(&points.vectors, centres, limits.min_works);
        let held = score(&points.vectors, &assigned);
        scored.push((assigned, held));
    }
    choose(scored, n, limits)
}

/// A build started from `previous` centres (of the plain space): k-means
/// from them, replaced by a cold build only when that holds together
/// [`RESPLIT_MARGIN`] times as well.
fn warm(points: &Points, limits: Limits, previous: Option<&[Vec<f32>]>) -> Vec<usize> {
    let cold = coverage(points, limits);
    let Some(previous) = previous else {
        return cold;
    };
    let centres: Vec<Vec<f32>> = previous.iter().filter_map(|c| points.parted(c)).collect();
    if centres.len() < 2 {
        return cold;
    }
    let started = kmeans(&points.vectors, centres, limits.min_works);
    let warm_score = score(&points.vectors, &started);
    if warm_score <= MIN_SCORE || score(&points.vectors, &cold) >= RESPLIT_MARGIN * warm_score {
        cold
    } else {
        started
    }
}

/// How tightly a set of unit vectors sits together: their mean pairwise
/// dot product.
fn tightness(vectors: &[&[f32]]) -> f64 {
    let m = vectors.len();
    if m < 2 {
        return 0.0;
    }
    let dims = vectors[0].len();
    let mut sum = vec![0.0_f64; dims];
    for vector in vectors {
        for (into, x) in sum.iter_mut().zip(*vector) {
            *into += f64::from(*x);
        }
    }
    let squared: f64 = sum.iter().map(|x| x * x).sum();
    (squared - float(m)) / (float(m) * float(m - 1))
}

/// Finds new interests among the newest works: works that weigh clearly
/// more than most by recency ([`NEWER`] times the median) and sit
/// together, as tightly as the median group, further from every group
/// than the groups' own works sit from theirs, become a group of their
/// own. When that leaves more groups than the level holds, the two
/// closest groups are joined until it fits.
///
/// # Arguments
///
/// * `assigned` - The fine split, groups consecutive from 0.
/// * `fresh` - The recency weight of each point ([`recency`]).
fn sprout(points: &Points, mut assigned: Vec<usize>, fresh: &[f64], limits: Limits) -> Vec<usize> {
    let groups = groups_in(&assigned);
    let mut by_fresh: Vec<f64> = fresh.to_vec();
    by_fresh.sort_by(f64::total_cmp);
    let median_fresh = by_fresh.get(by_fresh.len() / 2).copied().unwrap_or(0.0);
    let newest: Vec<usize> = (0..points.len())
        .filter(|at| fresh[*at] >= NEWER * median_fresh)
        .collect();
    if newest.len() < limits.min_works {
        return assigned;
    }
    // Where the groups point without their newest works, and how alike
    // their other works are to them.
    let mut settled = assigned.clone();
    for at in &newest {
        settled[*at] = groups;
    }
    let centres = centres_of(&points.vectors, &settled);
    let mut own: Vec<f32> = (0..points.len())
        .filter(|at| settled[*at] < groups)
        .filter_map(|at| Some(dot(centres[settled[at]].as_ref()?, &points.vectors[at])))
        .collect();
    own.sort_by(f32::total_cmp);
    let quantile: usize = std::env::var("SPROUT_Q")
        .ok()
        .and_then(|q| q.parse().ok())
        .unwrap_or(10);
    let typical = own.get(own.len() / quantile).copied().unwrap_or(1.0);
    let placed = |at: usize| {
        centres
            .iter()
            .take(groups)
            .flatten()
            .map(|centre| dot(centre, &points.vectors[at]))
            .fold(f32::NEG_INFINITY, f32::max)
    };
    let mut tight: Vec<f64> = (0..groups)
        .map(|group| {
            (0..points.len())
                .filter(|at| settled[*at] == group)
                .map(|at| points.vectors[at].as_slice())
                .collect::<Vec<_>>()
        })
        .filter(|vectors| vectors.len() >= 2)
        .map(|vectors| tightness(&vectors))
        .collect();
    tight.sort_by(f64::total_cmp);
    let median = tight.get(tight.len() / 2).copied().unwrap_or(0.0);
    // The newest works that no group holds well, newest first.
    let mut loose: Vec<usize> = newest
        .into_iter()
        .filter(|at| placed(*at) < typical)
        .collect();
    loose.sort_by(|a, b| fresh[*b].total_cmp(&fresh[*a]));
    let reach: f64 = std::env::var("SPROUT_R")
        .ok()
        .and_then(|q| q.parse().ok())
        .unwrap_or(0.8);
    let mut next = groups;
    while let Some(&anchor) = loose.first() {
        #[allow(clippy::cast_possible_truncation)]
        let near: Vec<usize> = loose
            .iter()
            .copied()
            .filter(|at| {
                f64::from(dot(&points.vectors[anchor], &points.vectors[*at])) >= reach * median
            })
            .collect();
        loose.retain(|at| !near.contains(at));
        let vectors: Vec<&[f32]> = near
            .iter()
            .map(|at| points.vectors[*at].as_slice())
            .collect();
        let mut sum = vec![0.0_f32; points.vectors[anchor].len()];
        for vector in &vectors {
            for (into, x) in sum.iter_mut().zip(*vector) {
                *into += x;
            }
        }
        let held = unit(&sum).map_or(f32::INFINITY, |centre| {
            centres
                .iter()
                .take(groups)
                .flatten()
                .map(|c| dot(c, &centre))
                .fold(f32::NEG_INFINITY, f32::max)
        });
        let mean_gate = std::env::var("SPROUT_M").map_or(true, |m| m != "0");
        if near.len() < limits.min_works
            || tightness(&vectors) < reach * median
            || (mean_gate && held >= typical)
        {
            continue;
        }
        for at in near {
            assigned[at] = next;
        }
        next += 1;
    }
    // A full level joins its two closest groups until it fits.
    while groups_in(&assigned) > limits.most {
        let assigned_now = compact(&assigned);
        let centres = centres_of(&points.vectors, &assigned_now);
        let mut closest: Option<(usize, usize, f32)> = None;
        for (a, ca) in centres.iter().enumerate() {
            let Some(ca) = ca else { continue };
            for (b, cb) in centres.iter().enumerate().skip(a + 1) {
                let Some(cb) = cb else { continue };
                let alike = dot(ca, cb);
                if closest.is_none_or(|(.., most)| alike > most) {
                    closest = Some((a, b, alike));
                }
            }
        }
        let Some((into, from, _)) = closest else {
            break;
        };
        assigned = assigned_now
            .into_iter()
            .map(|group| if group == from { into } else { group })
            .collect();
    }
    compact(&assigned)
}

/// The broad groups over fine centres: the merge step on the centres, the
/// split that holds together best with 3 to [`BROAD_MOST`] groups.
fn broad_groups(centres: &[Vec<f32>]) -> usize {
    if centres.len() <= 3 {
        return centres.len();
    }
    let vectors: Vec<&[f32]> = centres.iter().map(Vec::as_slice).collect();
    let likeness: Vec<Vec<f64>> = vectors
        .iter()
        .map(|a| vectors.iter().map(|b| f64::from(dot(a, b))).collect())
        .collect();
    let owned: Vec<Vec<f32>> = centres.to_vec();
    splits(&likeness, BROAD_MOST.min(centres.len()))
        .into_iter()
        .map(|split| {
            let groups = groups_in(&split);
            (groups, score(&owned, &compact(&split)))
        })
        .filter(|(groups, _)| *groups >= 3)
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or(centres.len().min(BROAD_MOST), |(groups, _)| groups)
}

/// Groups `seeds` with `grouping`, as [`cluster`]'s contract asks: groups
/// as positions in `seeds`, the heaviest group first, each group's
/// heaviest work first.
fn group(
    seeds: &[AxisSeed],
    grouping: Grouping,
    previous: Option<&[Vec<f32>]>,
    ages: &HashMap<String, usize>,
    subject: u64,
) -> Vec<Vec<usize>> {
    // Today's grouping is the install's, with no check of its own.
    if grouping == Grouping::Today {
        return cluster(seeds);
    }
    let points = Points::of(seeds);
    if points.len() < AXIS_MIN_WORKS {
        return Vec::new();
    }
    let assigned = match grouping {
        Grouping::Today => return cluster(seeds),
        Grouping::Coverage => coverage(&points, AXES),
        Grouping::PlusPlus => plus_plus(&points, AXES, subject),
        Grouping::Warm => warm(&points, AXES, previous),
        Grouping::TwoLevel => warm(&points, FINE, previous),
        Grouping::Recency => {
            let fine = warm(&points, FINE, previous);
            let fresh: Vec<f64> = points
                .seed
                .iter()
                .map(|at| recency(ages.get(&seeds[*at].work_id).copied().unwrap_or(0)))
                .collect();
            sprout(&points, fine, &fresh, FINE)
        }
    };
    let least = match grouping {
        Grouping::TwoLevel | Grouping::Recency => FINE.min_works,
        Grouping::Today | Grouping::Coverage | Grouping::PlusPlus | Grouping::Warm => {
            AXES.min_works
        }
    };
    let mut groups: Vec<Vec<usize>> = groups_of(&assigned)
        .into_iter()
        .filter(|members| members.len() >= least)
        .map(|members| members.into_iter().map(|p| points.seed[p]).collect())
        .collect();
    for members in &mut groups {
        members.sort_by(|a, b| {
            seeds[*b]
                .weight
                .total_cmp(&seeds[*a].weight)
                .then_with(|| seeds[*a].work_id.cmp(&seeds[*b].work_id))
        });
    }
    let weight = |members: &Vec<usize>| members.iter().map(|m| seeds[*m].weight).sum::<f64>();
    groups.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    groups
}

/// Builds a taste with `grouping`.
///
/// # Arguments
///
/// * `books` - The fixture the seeds name.
/// * `previous` - The previous build of this taste, which warm groupings
///   start from.
fn build(fixture: &Fixture, seeds: &[Seed], grouping: Grouping, previous: Option<&Built>) -> Built {
    build_floored(fixture, seeds, grouping, previous, ScaleFloor::NotSiblings)
}

/// [`build`] with each axis's scale ending at `floor`.
fn build_floored(
    fixture: &Fixture,
    seeds: &[Seed],
    grouping: Grouping,
    previous: Option<&Built>,
    floor: ScaleFloor,
) -> Built {
    let started = Instant::now();
    let dated = grouping == Grouping::Recency;
    let axis_seeds: Vec<AxisSeed> = seeds
        .iter()
        .map(|seed| AxisSeed {
            work_id: fixture.items[seed.book].id.clone(),
            weight: if dated {
                seed.weight * recency(seed.age)
            } else {
                seed.weight
            },
            vector: fixture.items[seed.book].vector.clone(),
        })
        .collect();
    let books: Vec<AxisBook> = seeds
        .iter()
        .zip(&axis_seeds)
        .map(|(seed, axis)| AxisBook {
            title: fixture.items[seed.book].title.clone(),
            genres: Some(fixture.items[seed.book].genres.clone()),
            weight: axis.weight,
            ..AxisBook::default()
        })
        .collect();
    let ages: HashMap<String, usize> = seeds
        .iter()
        .map(|seed| (fixture.items[seed.book].id.clone(), seed.age))
        .collect();
    let subject = seeds.iter().fold(0x9e37_79b9_u64, |hash, seed| {
        hash.rotate_left(5) ^ u64::try_from(seed.book).unwrap_or(0)
    });
    let centres = previous
        .filter(|_| grouping.warm())
        .map(Built::centres)
        .filter(|centres| !centres.is_empty());
    let wanted = axis_seeds.len();
    let profile = profile_of_floored(
        &space(),
        axis_seeds,
        books,
        &|_| vec![Evidence::Held],
        None,
        wanted,
        |seeds| group(seeds, grouping, centres.as_deref(), &ages, subject),
        floor,
    );
    let groups: Vec<BTreeSet<String>> = profile
        .axes
        .iter()
        .map(|axis| axis.members.iter().map(|m| m.work_id.clone()).collect())
        .collect();
    let broad = match grouping {
        Grouping::TwoLevel | Grouping::Recency => broad_groups(&profile_centres(&profile)),
        Grouping::Today | Grouping::Coverage | Grouping::PlusPlus | Grouping::Warm => groups.len(),
    };
    Built {
        profile,
        groups,
        broad,
        millis: started.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Where each axis of a profile points, unit length.
fn profile_centres(profile: &SemanticProfile) -> Vec<Vec<f32>> {
    profile
        .axes
        .iter()
        .filter_map(|axis| unit(&axis.centroid))
        .collect()
}

/// The ranking measures of one built taste.
#[derive(Default, Clone, Copy)]
struct Ranked {
    /// NDCG of the ten best.
    ndcg: f64,
    /// Relevant books among the ten best, over the most there could be.
    recall: f64,
    /// The share of the taste's interests among the ten best.
    interests: f64,
    /// Whether the small interest is among the ten best, when there is
    /// one.
    minority: Option<f64>,
    /// The share of the books of the taste's kinds whose aggregate fit
    /// passes the similar bar ([`super::SIMILAR`]).
    own_similar: f64,
    /// The share of the books of other kinds that pass it.
    other_similar: f64,
    /// The share of the books of the taste's kinds with any fit above 0.
    own_fitting: f64,
    /// The share of the books of other kinds with any fit above 0.
    other_fitting: f64,
}

/// Ranks every book that is no seed for `built` and measures the ten
/// best.
fn rank(fixture: &Fixture, case: &Case, built: &Built) -> Ranked {
    let seeded: BTreeSet<usize> = case.seeds.iter().map(|(book, _)| *book).collect();
    let pool: Vec<usize> = (0..fixture.items.len())
        .filter(|book| !seeded.contains(book))
        .collect();
    let relevant = |book: usize| {
        fixture.items[book]
            .kinds
            .iter()
            .any(|kind| case.interests.contains(kind))
    };
    let mut scored: Vec<(usize, f32, f32)> = pool
        .iter()
        .map(|book| {
            let vector = &fixture.items[*book].vector;
            match built.profile.fit(&space(), vector) {
                Ok(fit) => (
                    *book,
                    fit.aggregate,
                    fit.axes.iter().map(|a| a.closeness).fold(-1.0, f32::max),
                ),
                Err(_) => (*book, 0.0, -1.0),
            }
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(b.2.total_cmp(&a.2))
            .then_with(|| fixture.items[a.0].id.cmp(&fixture.items[b.0].id))
    });
    let top: Vec<usize> = scored.iter().take(TOP).map(|(book, ..)| *book).collect();
    // Of the books whose kinds are known, the share of the taste's own
    // kinds (or of the others) whose aggregate fit is above `bar`.
    let share = |of_taste: bool, bar: f32| {
        let judged: Vec<&(usize, f32, f32)> = scored
            .iter()
            .filter(|(book, ..)| !fixture.items[*book].kinds.is_empty())
            .filter(|(book, ..)| relevant(*book) == of_taste)
            .collect();
        let passing = judged.iter().filter(|(_, fit, _)| *fit > bar).count();
        float(passing) / float(judged.len().max(1))
    };
    let most = pool.iter().filter(|book| relevant(**book)).count().min(TOP);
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
    let hits = top.iter().filter(|book| relevant(**book)).count();
    let represented = case
        .interests
        .iter()
        .filter(|kind| {
            top.iter()
                .any(|book| fixture.items[*book].kinds.contains(kind))
        })
        .count();
    Ranked {
        ndcg: if ideal > 0.0 { dcg / ideal } else { 0.0 },
        recall: float(hits) / float(most.max(1)),
        interests: float(represented) / float(case.interests.len().max(1)),
        minority: case.minority.map(|kind| {
            f64::from(u8::from(
                top.iter()
                    .any(|book| fixture.items[*book].kinds.contains(&kind)),
            ))
        }),
        own_similar: share(true, super::SIMILAR),
        other_similar: share(false, super::SIMILAR),
        own_fitting: share(true, 0.0),
        other_fitting: share(false, 0.0),
    }
}

/// The partition of a build, order free.
fn partition(built: &Built) -> BTreeSet<BTreeSet<String>> {
    built.groups.iter().cloned().collect()
}

/// The share of `before`'s groups that a group of `after` continues: one
/// that holds at least half of the group's works that are still seeds.
fn kept(before: &Built, after: &Built) -> (usize, usize) {
    let mut continued = 0;
    for group in &before.groups {
        let best = after
            .groups
            .iter()
            .map(|other| group.intersection(other).count())
            .max()
            .unwrap_or(0);
        if best * 2 >= group.len().max(1) {
            continued += 1;
        }
    }
    (continued, before.groups.len())
}

/// A copy of `fixture` with every vector moved by about `by` in cosine,
/// by noise drawn from `dice`.
fn jittered(fixture: &Fixture, dice: &mut Dice, by: f64) -> Fixture {
    let spread = (2.0 * by).sqrt();
    let items = fixture
        .items
        .iter()
        .map(|item| {
            let length = item
                .vector
                .iter()
                .map(|x| f64::from(*x) * f64::from(*x))
                .sum::<f64>()
                .sqrt();
            let noise: Vec<f64> = item
                .vector
                .iter()
                .map(|_| {
                    #[allow(clippy::cast_precision_loss)]
                    let u = dice.roll() as f64 / u64::MAX as f64;
                    u - 0.5
                })
                .collect();
            let norm = noise.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
            #[allow(clippy::cast_possible_truncation)]
            let vector: Vec<f32> = item
                .vector
                .iter()
                .zip(&noise)
                .map(|(x, n)| (f64::from(*x) + n / norm * spread * length) as f32)
                .collect();
            super::Item {
                id: item.id.clone(),
                title: item.title.clone(),
                authors: item.authors.clone(),
                genres: item.genres.clone(),
                kinds: item.kinds.clone(),
                vector,
            }
        })
        .collect();
    Fixture {
        items,
        reference: super::Reference {
            id: fixture.reference.id.clone(),
            vectors: Vec::new(),
        },
        tastes: BTreeMap::new(),
    }
}

/// `fixture` with each book's kinds read from `kinds` (work id, tab,
/// kind, a line each) instead of from its genre line. A book `kinds`
/// does not name is of no kind. The labels are leaked to live as long as
/// the run, as the harness's kinds do.
fn relabeled(mut fixture: Fixture, kinds: &str) -> Fixture {
    let mut labels: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut of: BTreeMap<&str, &'static str> = BTreeMap::new();
    for line in kinds.lines() {
        let Some((id, kind)) = line.split_once('\t') else {
            continue;
        };
        let label = *labels
            .entry(kind.to_string())
            .or_insert_with(|| Box::leak(kind.to_string().into_boxed_str()));
        of.insert(id, label);
    }
    for item in &mut fixture.items {
        item.kinds = of
            .get(item.id.as_str())
            .map(|kind| vec![*kind])
            .unwrap_or_default();
    }
    fixture
}

/// The books of each kind that name only that kind.
fn by_kind(fixture: &Fixture) -> Vec<(&'static str, Vec<usize>)> {
    super::kinds_in(fixture)
        .into_iter()
        .map(|kind| {
            (
                kind,
                fixture
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.kinds == [kind])
                    .map(|(at, _)| at)
                    .collect::<Vec<usize>>(),
            )
        })
        .filter(|(_, books)| books.len() >= 16)
        .collect()
}

/// Means of ranking measures, as one report row's cells.
fn ranked_cells(all: &[Ranked]) -> String {
    let n = float(all.len().max(1));
    let minorities: Vec<f64> = all.iter().filter_map(|m| m.minority).collect();
    let mean = |of: fn(&Ranked) -> f64| all.iter().map(of).sum::<f64>() / n;
    format!(
        "{:.3} | {:.3} | {:.2} | {} | {:.2} / {:.2} | {:.2} / {:.2}",
        all.iter().map(|m| m.ndcg).sum::<f64>() / n,
        all.iter().map(|m| m.recall).sum::<f64>() / n,
        all.iter().map(|m| m.interests).sum::<f64>() / n,
        if minorities.is_empty() {
            "n/a".to_string()
        } else {
            format!(
                "{:.2}",
                minorities.iter().sum::<f64>() / float(minorities.len())
            )
        },
        mean(|m| m.own_similar),
        mean(|m| m.other_similar),
        mean(|m| m.own_fitting),
        mean(|m| m.other_fitting),
    )
}

/// Ranking measures of the plain cases of `fixture` for each grouping.
fn ranking_table(
    report: &mut String,
    title: &str,
    fixture: &Fixture,
    groupings: &[Grouping],
    scale: &Scale,
) {
    writeln!(report, "\n### {title}\n").unwrap();
    writeln!(
        report,
        "| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |"
    )
    .unwrap();
    writeln!(
        report,
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    )
    .unwrap();
    let all_cases = cases(fixture);
    let families: BTreeSet<&str> = all_cases.iter().map(|case| case.family).collect();
    for grouping in groupings {
        for family in families.iter().copied().chain(std::iter::once("all")) {
            let mut measured = Vec::new();
            let mut axes = 0.0;
            let mut broad = 0.0;
            let chosen: Vec<&Case> = all_cases
                .iter()
                .filter(|case| family == "all" || case.family == family)
                .take(scale.cases)
                .collect();
            for case in &chosen {
                let built = build(fixture, &plain(&case.seeds), *grouping, None);
                axes += float(built.groups.len());
                broad += float(built.broad);
                measured.push(rank(fixture, case, &built));
            }
            let n = float(chosen.len().max(1));
            writeln!(
                report,
                "| {family} | {} | {} | {} | {:.1} | {:.1} |",
                grouping.name(),
                chosen.len(),
                ranked_cells(&measured),
                axes / n,
                broad / n,
            )
            .unwrap();
        }
    }
}

/// Ranking and similarity measures of the plain cases of `fixture` for
/// the six axes and fine interests, with each way a scale can end.
fn floors_table(report: &mut String, title: &str, fixture: &Fixture, scale: &Scale) {
    writeln!(report, "\n### {title}: where a scale ends\n").unwrap();
    writeln!(
        report,
        "| Family | Grouping | Scale ends | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other |"
    )
    .unwrap();
    writeln!(
        report,
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    )
    .unwrap();
    let all_cases = cases(fixture);
    let families: BTreeSet<&str> = all_cases.iter().map(|case| case.family).collect();
    let floors = [
        (ScaleFloor::Others, "other interests"),
        (ScaleFloor::NotSiblings, "other interests, not siblings"),
        (ScaleFloor::OwnBand, "own band"),
    ];
    for grouping in [Grouping::Today, Grouping::TwoLevel] {
        for (floor, floor_name) in floors {
            for family in families.iter().copied().chain(std::iter::once("all")) {
                let chosen: Vec<&Case> = all_cases
                    .iter()
                    .filter(|case| family == "all" || case.family == family)
                    .take(scale.cases)
                    .collect();
                let measured: Vec<Ranked> = chosen
                    .iter()
                    .map(|case| {
                        let built =
                            build_floored(fixture, &plain(&case.seeds), grouping, None, floor);
                        rank(fixture, case, &built)
                    })
                    .collect();
                writeln!(
                    report,
                    "| {family} | {} | {floor_name} | {} | {} |",
                    grouping.name(),
                    chosen.len(),
                    ranked_cells(&measured),
                )
                .unwrap();
            }
        }
    }
}

/// How often a rebuild with vectors moved about 0.01 in cosine keeps the
/// same groups.
fn jitter_table(report: &mut String, fixture: &Fixture, groupings: &[Grouping], scale: &Scale) {
    let trials = scale.trials;
    writeln!(
        report,
        "\n### Same groups with vectors moved about 0.01 in cosine\n"
    )
    .unwrap();
    writeln!(report, "| Grouping | Cases | Trials | Same groups |").unwrap();
    writeln!(report, "| --- | --- | --- | --- |").unwrap();
    let all_cases: Vec<Case> = cases(fixture)
        .into_iter()
        .filter(|case| case.seeds.len() >= 8)
        .take(scale.cases)
        .collect();
    let mut dice = Dice(0x5151_aaaa_0f0f_7777);
    let moved: Vec<Fixture> = (0..trials)
        .map(|_| jittered(fixture, &mut dice, 0.01))
        .collect();
    for grouping in groupings {
        let mut same = 0_usize;
        let mut total = 0_usize;
        for case in &all_cases {
            let seeds = plain(&case.seeds);
            let first = build(fixture, &seeds, *grouping, None);
            let groups = partition(&first);
            for other in &moved {
                let again = build(other, &seeds, *grouping, Some(&first));
                total += 1;
                same += usize::from(partition(&again) == groups);
            }
        }
        writeln!(
            report,
            "| {} | {} | {trials} | {:.2} |",
            grouping.name(),
            all_cases.len(),
            float(same) / float(total.max(1))
        )
        .unwrap();
    }
}

/// Grows tastes of 40 works by 10 works of the same kinds ten times, and
/// counts the groups each rebuild continues.
///
/// A small kind can run out before the last round: a round that adds no
/// work is not counted, and the table gives the works a taste ended with.
fn growth_table(report: &mut String, fixture: &Fixture, groupings: &[Grouping], scale: &Scale) {
    writeln!(
        report,
        "\n### Groups kept as a taste grows (40 works, then 10 more ten times)\n"
    )
    .unwrap();
    writeln!(
        report,
        "| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |"
    )
    .unwrap();
    writeln!(report, "| --- | --- | --- | --- | --- | --- |").unwrap();
    let kinds = by_kind(fixture);
    if kinds.len() < 3 {
        return;
    }
    for grouping in groupings {
        let mut continued = 0;
        let mut total = 0;
        let mut first_groups = 0.0;
        let mut last_groups = 0.0;
        let mut last_works = 0.0;
        let mut tastes = 0;
        for at in 0..kinds.len().min(scale.kinds) {
            let three: Vec<&(&str, Vec<usize>)> =
                (0..3).map(|i| &kinds[(at + i) % kinds.len()]).collect();
            let mut dice = Dice(0x00c0_ffee ^ u64::try_from(at).unwrap_or(0) << 8 | 1);
            let mut pools: Vec<Vec<usize>> = three.iter().map(|(_, books)| books.clone()).collect();
            let mut seeds: Vec<Seed> = Vec::new();
            let take = |dice: &mut Dice,
                        pools: &mut Vec<Vec<usize>>,
                        count: usize,
                        seeds: &mut Vec<Seed>| {
                for i in 0..count {
                    let pool = &mut pools[i % 3];
                    if pool.is_empty() {
                        continue;
                    }
                    let pick =
                        usize::try_from(dice.roll() % u64::try_from(pool.len()).unwrap()).unwrap();
                    seeds.push(Seed {
                        book: pool.swap_remove(pick),
                        weight: 1.0,
                        age: 0,
                    });
                }
            };
            take(&mut dice, &mut pools, 40, &mut seeds);
            let mut built = build(fixture, &aged(&seeds), *grouping, None);
            first_groups += float(built.groups.len());
            for _ in 0..10 {
                let before = seeds.len();
                take(&mut dice, &mut pools, 10, &mut seeds);
                if seeds.len() == before {
                    break;
                }
                let next = build(fixture, &aged(&seeds), *grouping, Some(&built));
                let (c, t) = kept(&built, &next);
                continued += c;
                total += t;
                built = next;
            }
            last_groups += float(built.groups.len());
            last_works += float(seeds.len());
            tastes += 1;
        }
        let n = float(tastes);
        writeln!(
            report,
            "| {} | {tastes} | {:.2} | {:.1} | {:.0} | {:.1} |",
            grouping.name(),
            float(continued) / float(total.max(1)),
            first_groups / n,
            last_works / n,
            last_groups / n,
        )
        .unwrap();
    }
}

/// `seeds` aged by the order they were added: the last the newest.
fn aged(seeds: &[Seed]) -> Vec<Seed> {
    let newest = seeds.len().saturating_sub(1);
    seeds
        .iter()
        .enumerate()
        .map(|(at, seed)| Seed {
            age: newest - at,
            ..*seed
        })
        .collect()
}

/// A steady taste of 40 old works in three kinds gains 3 recent works of
/// a fourth kind (or, for false alarms, of its own kinds).
fn new_interest_table(
    report: &mut String,
    fixture: &Fixture,
    groupings: &[Grouping],
    scale: &Scale,
) {
    writeln!(
        report,
        "\n### New interests (40 old works in three kinds, then 3 recent)\n"
    )
    .unwrap();
    writeln!(
        report,
        "| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |"
    )
    .unwrap();
    writeln!(report, "| --- | --- | --- | --- | --- |").unwrap();
    let kinds = by_kind(fixture);
    if kinds.len() < 4 {
        return;
    }
    let found = |built: &Built, newcomers: &BTreeSet<String>| {
        built.groups.iter().any(|group| {
            let new = group.intersection(newcomers).count();
            new >= 2 && new * 3 >= group.len() * 2
        })
    };
    for grouping in groupings {
        let mut tastes = 0;
        let mut detected = 0;
        let mut false_alarms = 0;
        let mut continued = 0;
        let mut total = 0;
        for at in 0..kinds.len().min(scale.kinds) {
            for draw in 0..3_u64 {
                let mut dice = Dice(
                    ((0xbeef_u64 << 16) ^ (u64::try_from(at).unwrap_or(0) << 4) ^ (draw << 1)) | 1,
                );
                let old: Vec<Seed> = (0..3)
                    .flat_map(|i| {
                        let books = &kinds[(at + i) % kinds.len()].1;
                        dice.draw(books, if i == 0 { 14 } else { 13 })
                    })
                    .enumerate()
                    .map(|(at, book)| Seed {
                        book,
                        weight: 3.0,
                        // Older than the 3 added below, in the order drawn.
                        age: 3 + at,
                    })
                    .collect();
                let taken: BTreeSet<usize> = old.iter().map(|seed| seed.book).collect();
                let fourth: Vec<usize> = kinds[(at + 3) % kinds.len()]
                    .1
                    .iter()
                    .copied()
                    .filter(|book| !taken.contains(book))
                    .collect();
                // The control's 3 come from what the three old kinds have
                // left, so both trials add 3 recent works.
                let own: Vec<usize> = (0..3)
                    .flat_map(|i| kinds[(at + i) % kinds.len()].1.iter().copied())
                    .filter(|book| !taken.contains(book))
                    .collect();
                if fourth.len() < 3 || own.len() < 3 {
                    continue;
                }
                let before = build(fixture, &old, *grouping, None);
                for (newcomers, is_new) in
                    [(dice.draw(&fourth, 3), true), (dice.draw(&own, 3), false)]
                {
                    let mut seeds = old.clone();
                    seeds.extend(newcomers.iter().enumerate().map(|(at, book)| Seed {
                        book: *book,
                        weight: 3.0,
                        age: at,
                    }));
                    let after = build(fixture, &seeds, *grouping, Some(&before));
                    let ids: BTreeSet<String> = newcomers
                        .iter()
                        .map(|book| fixture.items[*book].id.clone())
                        .collect();
                    if is_new {
                        detected += usize::from(found(&after, &ids));
                        let (c, t) = kept(&before, &after);
                        continued += c;
                        total += t;
                    } else {
                        false_alarms += usize::from(found(&after, &ids));
                    }
                }
                tastes += 1;
            }
        }
        writeln!(
            report,
            "| {} | {tastes} | {:.2} | {:.2} | {:.2} |",
            grouping.name(),
            float(detected) / float(tastes.max(1)),
            float(continued) / float(total.max(1)),
            float(false_alarms) / float(tastes.max(1)),
        )
        .unwrap();
    }
}

/// Library-sized tastes: most works held (0.5), 30 finished in two kinds
/// (3), 5 wished in a third (1.5).
fn large_table(report: &mut String, fixture: &Fixture, groupings: &[Grouping], sizes: &[usize]) {
    writeln!(
        report,
        "\n### Large tastes (held 0.5, 30 finished in two kinds, 5 wishes in a third)\n"
    )
    .unwrap();
    writeln!(
        report,
        "| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes | Build (ms) |"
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
            let mut axes = 0.0;
            let mut millis = 0.0;
            for draw in 0..3_usize {
                let at = draw * 2 % kinds.len();
                let (a, a_books) = &kinds[at];
                let (b, b_books) = &kinds[(at + 1) % kinds.len()];
                let (c, c_books) = &kinds[(at + 2) % kinds.len()];
                let mut dice = Dice(
                    (0x1a2b_3c4d
                        ^ (u64::try_from(*size).unwrap_or(0) << 4)
                        ^ (u64::try_from(draw).unwrap_or(0) << 1))
                        | 1,
                );
                let mut seeds: Vec<(usize, f64)> = dice
                    .draw(a_books, 15)
                    .into_iter()
                    .chain(dice.draw(b_books, 15))
                    .map(|book| (book, 3.0))
                    .chain(dice.draw(c_books, 5).into_iter().map(|book| (book, 1.5)))
                    .collect();
                let taken: BTreeSet<usize> = seeds.iter().map(|(book, _)| *book).collect();
                let rest: Vec<usize> = (0..fixture.items.len())
                    .filter(|book| !taken.contains(book))
                    .collect();
                seeds.extend(
                    dice.draw(&rest, size - seeds.len())
                        .into_iter()
                        .map(|book| (book, 0.5)),
                );
                let case = Case {
                    family: "large",
                    seeds,
                    interests: vec![a, b, c],
                    minority: Some(c),
                };
                let built = build(fixture, &plain(&case.seeds), *grouping, None);
                axes += float(built.groups.len());
                millis += built.millis;
                measured.push(rank(fixture, &case, &built));
            }
            writeln!(
                report,
                "| {size} | {} | {} | {} | {:.1} | {:.0} |",
                grouping.name(),
                measured.len(),
                ranked_cells(&measured),
                axes / float(measured.len()),
                millis / float(measured.len()),
            )
            .unwrap();
        }
    }
}

/// Tastes seeded only with books whose descriptions run past 1,200
/// characters, for comparing text formats.
fn long_table(
    report: &mut String,
    label: &str,
    fixture: &Fixture,
    long: &BTreeSet<String>,
    groupings: &[Grouping],
    scale: &Scale,
) {
    let kinds: Vec<(&'static str, Vec<usize>)> = by_kind(fixture)
        .into_iter()
        .map(|(kind, books)| {
            (
                kind,
                books
                    .into_iter()
                    .filter(|book| long.contains(&fixture.items[*book].id))
                    .collect::<Vec<usize>>(),
            )
        })
        .filter(|(_, books)| books.len() >= 8)
        .collect();
    if kinds.len() < 2 {
        writeln!(report, "\n{label}: too few long descriptions per kind").unwrap();
        return;
    }
    for grouping in groupings {
        let mut measured = Vec::new();
        let mut dice = Dice(0x10e6_d35c | 1);
        for at in 0..kinds.len().min(scale.kinds) {
            let (a, a_books) = &kinds[at];
            let (b, b_books) = &kinds[(at + 1) % kinds.len()];
            for case in [
                Case {
                    family: "one interest",
                    seeds: dice
                        .draw(a_books, 8)
                        .into_iter()
                        .map(|book| (book, 1.0))
                        .collect(),
                    interests: vec![a],
                    minority: None,
                },
                Case {
                    family: "two interests",
                    seeds: dice
                        .draw(a_books, 5)
                        .into_iter()
                        .chain(dice.draw(b_books, 5))
                        .map(|book| (book, 1.0))
                        .collect(),
                    interests: vec![a, b],
                    minority: None,
                },
            ] {
                let built = build(fixture, &plain(&case.seeds), *grouping, None);
                measured.push(rank(fixture, &case, &built));
            }
        }
        writeln!(
            report,
            "| {label} | {} | {} | {} |",
            grouping.name(),
            measured.len(),
            ranked_cells(&measured)
        )
        .unwrap();
    }
}

/// How much a measuring run does: the full run's sizes, or a smoke run's.
struct Scale {
    /// Most cases a table measures for each family.
    cases: usize,
    /// Most kinds a growing or new-interest taste starts from.
    kinds: usize,
    /// Draws of jitter per grouping.
    trials: usize,
    /// Seed counts of the large tastes on the Open Library export.
    large: &'static [usize],
    /// Seed counts of the large tastes on the sub-genre export.
    large_sub: &'static [usize],
}

/// The full measuring run.
const FULL: Scale = Scale {
    cases: usize::MAX,
    kinds: usize::MAX,
    trials: 10,
    large: &[500, 1000, 2000],
    large_sub: &[500, 1000, 2000, 5000],
};

/// Reads one file of an export by name.
type Read<'a> = &'a dyn Fn(&str) -> String;

/// The report of a measuring run over `run7`, the Open Library export
/// `open` reads (`v3.tsv`, `t1.tsv`, `t2.tsv`, `long.txt`) when given, and
/// the sub-genre export `sub` reads (`sub.tsv`, `sub-kinds.tsv`) when
/// given.
fn measure(run7: &Fixture, open: Option<Read<'_>>, sub: Option<Read<'_>>, scale: &Scale) -> String {
    let mut report = String::from("## Grouping variants\n");
    ranking_table(
        &mut report,
        "Run 7 fixture, today's cases",
        run7,
        &Grouping::ALL,
        scale,
    );
    jitter_table(&mut report, run7, &Grouping::ALL, scale);
    floors_table(&mut report, "Run 7 fixture", run7, scale);
    if let Some(read) = open {
        let long: BTreeSet<String> = read("long.txt").lines().map(str::to_string).collect();
        let formats: Vec<(&str, Fixture)> = [
            ("format 3", "v3.tsv"),
            ("format 4, cut at 512 tokens", "t1.tsv"),
            ("format 4, chunked", "t2.tsv"),
        ]
        .into_iter()
        .map(|(label, file)| (label, parse_fixture(read(file).lines(), "none")))
        .collect();
        let v3 = &formats[0].1;
        ranking_table(
            &mut report,
            "Open Library, today's cases (format 3)",
            v3,
            &Grouping::ALL,
            scale,
        );
        jitter_table(&mut report, v3, &Grouping::ALL, scale);
        growth_table(&mut report, v3, &Grouping::ALL, scale);
        new_interest_table(&mut report, v3, &Grouping::ALL, scale);
        large_table(&mut report, v3, &Grouping::ALL, scale.large);
        writeln!(report, "\n### Text formats\n").unwrap();
        for (label, fixture) in &formats {
            ranking_table(
                &mut report,
                &format!("Open Library, today's cases ({label})"),
                fixture,
                &[Grouping::Today, Grouping::TwoLevel],
                scale,
            );
        }
        writeln!(
            report,
            "\n### Text formats, tastes of long descriptions only\n"
        )
        .unwrap();
        writeln!(
            report,
            "| Format | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other |"
        )
        .unwrap();
        writeln!(
            report,
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
        )
        .unwrap();
        for (label, fixture) in &formats {
            long_table(
                &mut report,
                label,
                fixture,
                &long,
                &[Grouping::Today, Grouping::TwoLevel],
                scale,
            );
        }
    }
    if let Some(read) = sub {
        // Sub-genres: close kinds, each its own, from `sub.tsv` and
        // `sub-kinds.tsv` (format 4).
        let sub = relabeled(
            parse_fixture(read("sub.tsv").lines(), "none"),
            &read("sub-kinds.tsv"),
        );
        writeln!(report, "\n## Sub-genres ({} works)\n", sub.items.len()).unwrap();
        ranking_table(
            &mut report,
            "Sub-genres, today's cases",
            &sub,
            &Grouping::ALL,
            scale,
        );
        jitter_table(&mut report, &sub, &Grouping::ALL, scale);
        floors_table(&mut report, "Sub-genres", &sub, scale);
        growth_table(&mut report, &sub, &Grouping::ALL, scale);
        new_interest_table(&mut report, &sub, &Grouping::ALL, scale);
        large_table(&mut report, &sub, &Grouping::ALL, scale.large_sub);
    }
    report
}

/// A reader of the export folder an environment variable names.
fn folder(variable: &str) -> Option<impl Fn(&str) -> String> {
    let dir = std::path::PathBuf::from(std::env::var(variable).ok()?);
    Some(move |name: &str| std::fs::read_to_string(dir.join(name)).expect("the export"))
}

#[test]
#[ignore = "a measuring run: see the module documentation"]
fn grouping_variants() {
    let open = folder("BOOKCLERK_TASTE_GROUPING_DIR");
    let sub = folder("BOOKCLERK_TASTE_GROUPING_SUB_DIR");
    let report = measure(
        &super::parse_fixture(super::FIXTURE.lines(), "run7"),
        open.as_ref().map(|read| read as Read<'_>),
        sub.as_ref().map(|read| read as Read<'_>),
        &FULL,
    );
    println!("{report}");
    if let Ok(path) = std::env::var("BOOKCLERK_TASTE_GROUPING_REPORT") {
        std::fs::write(path, &report).expect("the report");
    }
}

/// The measuring run end to end at a small scale, with the run 7 fixture
/// standing in for both exports, so the harness keeps working between
/// runs.
#[test]
fn the_grouping_measurements_run_on_a_small_scale() {
    let rows: Vec<&str> = super::FIXTURE
        .lines()
        .filter(|line| line.starts_with("work\t") || line.starts_with("candidate\t"))
        .collect();
    let export = rows.join("\n");
    let run7 = parse_fixture(export.lines(), "none");
    let ids: Vec<&str> = rows
        .iter()
        .filter_map(|line| line.split('\t').nth(1))
        .collect();
    let long = ids
        .iter()
        .step_by(3)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let kinds = run7
        .items
        .iter()
        .filter_map(|item| Some(format!("{}\t{}", item.id, item.kinds.first()?)))
        .collect::<Vec<_>>()
        .join("\n");
    let read = |name: &str| match name {
        "long.txt" => long.clone(),
        "sub-kinds.tsv" => kinds.clone(),
        _ => export.clone(),
    };
    let report = measure(
        &run7,
        Some(&read),
        Some(&read),
        &Scale {
            cases: 1,
            kinds: 1,
            trials: 1,
            large: &[150],
            large_sub: &[150],
        },
    );
    for section in [
        "Run 7 fixture",
        "Same groups",
        "Groups kept as a taste grows",
        "New interests",
        "Large tastes",
        "tastes of long descriptions only",
        "Sub-genres, today's cases",
    ] {
        assert!(report.contains(section), "{section} is missing:\n{report}");
    }
    for grouping in Grouping::ALL {
        assert!(report.contains(grouping.name()), "{}", grouping.name());
    }
    // Every measured row carries numbers, not an empty table.
    assert!(report.contains("| 150 |"), "{report}");
}

/// New interests, growth and jitter for the two-level groupings on the
/// exports, for each setting of the new-interest finder named in
/// `SPROUT_COMBOS` (`quantile,reach,gate;...`).
#[test]
#[ignore = "a measuring run: see the module documentation"]
fn recency_variants() {
    let groupings = [Grouping::TwoLevel, Grouping::Recency];
    let combos = std::env::var("SPROUT_COMBOS").unwrap_or_else(|_| "10,0.8,1".into());
    let mut fixtures: Vec<(String, Fixture)> = vec![(
        "Run 7".into(),
        parse_fixture(super::FIXTURE.lines(), "run7"),
    )];
    if let Some(read) = folder("BOOKCLERK_TASTE_GROUPING_DIR") {
        fixtures.push((
            "Open Library (format 3)".into(),
            parse_fixture(read("v3.tsv").lines(), "none"),
        ));
    }
    if let Some(read) = folder("BOOKCLERK_TASTE_GROUPING_SUB_DIR") {
        fixtures.push((
            "Sub-genres".into(),
            relabeled(
                parse_fixture(read("sub.tsv").lines(), "none"),
                &read("sub-kinds.tsv"),
            ),
        ));
    }
    let mut report = String::from("## Recency and new interests\n");
    for combo in combos.split(';') {
        let parts: Vec<&str> = combo.split(',').collect();
        std::env::set_var("SPROUT_Q", parts[0]);
        std::env::set_var("SPROUT_R", parts[1]);
        std::env::set_var("SPROUT_M", parts[2]);
        for (label, fixture) in &fixtures {
            writeln!(
                report,
                "\n## {label}, finder quantile 1/{}, reach {}, gate {}\n",
                parts[0], parts[1], parts[2]
            )
            .unwrap();
            new_interest_table(&mut report, fixture, &groupings, &FULL);
            growth_table(&mut report, fixture, &groupings, &FULL);
            jitter_table(&mut report, fixture, &groupings, &FULL);
        }
    }
    println!("{report}");
    if let Ok(path) = std::env::var("BOOKCLERK_TASTE_GROUPING_REPORT") {
        std::fs::write(path, &report).expect("the report");
    }
}
