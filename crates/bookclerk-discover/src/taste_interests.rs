//! The interests of a taste: k-means over every seed work into fine
//! interests, started from the stored ones, and the broad groups over
//! them that a radar draws.
//!
//! [`crate::taste_axes::cluster`] joins works two at a time from a table
//! of every pair, so it groups at most a few hundred works and finds a
//! handful of axes. A library of thousands of books has more leanings
//! than that, and a ranking reads them all, so a taste is split here
//! into up to [`MAX_FINE_INTERESTS`] fine interests by spherical k-means
//! over every seed work ([`interests`]), in memory of the works'
//! vectors alone:
//!
//! 1. The first build starts from the merge step on up to
//!    `START_SEEDS` works picked for coverage: the heaviest half, then
//!    each time the work least like any picked so far (`coverage_start`).
//!    The split that holds together best there (`choose`) gives the
//!    centres k-means over every work starts from.
//! 2. Every later build starts from the stored interests' centres, so an
//!    interest stays put while its works do. A cold build is made beside
//!    it and replaces it only when it holds together `RESPLIT_MARGIN`
//!    times as well.
//!
//! The fine interests are then joined into one to [`MAX_TASTE_AXES`]
//! broad groups by the merge step on their centres ([`broad_split`]): a
//! radar draws those, and My Taste lists each with its fine interests
//! under it. Nothing is left to chance: the same taste gives the same
//! interests. See `docs/internals/discovery.md`, *Taste axes*, and the
//! measurements in `docs/internals/taste-evaluation.md`.

use std::collections::{BTreeSet, HashMap};

use crate::taste_axes::{
    apart, cohesion, count, dot, settle, splits, unit, AxisSeed, AXIS_MIN_WORKS, MAX_TASTE_AXES,
};

/// Most fine interests a taste has. A ranking scores a book against each;
/// past this, interests are split finer than a person's books tell apart.
pub const MAX_FINE_INTERESTS: usize = 30;

/// Seed works per fine interest a taste reads as: a split with up to that
/// many groups is kept while it holds nearly as well as the best.
const WORKS_PER_INTEREST: usize = 8;

/// Most works the merge step of a first build groups.
const START_SEEDS: usize = 400;

/// Rounds of k-means after which it stops even if works still move.
const ROUNDS: usize = 25;

/// How much better a cold split must hold together than the one started
/// from the stored interests to replace it. The margin keeps interests
/// from flipping between rebuilds.
const RESPLIT_MARGIN: f64 = 1.2;

/// The share of the best split's score a split with more groups must hold
/// to be kept instead for a taste large enough to want them.
const SLACK: f64 = 0.8;

/// The least score a split must reach to be used at all: under it the
/// works are one group.
const MIN_SCORE: f64 = 0.05;

/// Fewest broad groups a radar draws when there are fine interests enough
/// for them; it takes three to make a shape.
const BROAD_LEAST: usize = 3;

/// The least share of a taste's weight (numerator, denominator) a broad
/// group holds: one in twenty. A group lighter than that joins the group
/// its interests are most like. Without it, an interest or two far from
/// everything else (a handful of politics books in a library of
/// fiction) made the split that holds together best: the outliers each a
/// group, and every other interest one group, so a radar could no longer
/// tell science fiction from mystery.
const BROAD_MIN_SHARE: (f64, f64) = (1.0, 20.0);

/// How many times the median recency weight ([`recency`]) a work must
/// weigh to be looked at as the start of a new interest.
const NEWER: f64 = 1.5;

/// Where the bar for "held by a group" sits among the groups' own works:
/// they are sorted by how alike each is to its group's centre, and the
/// one `1 / LOOSE_SHARE` of the way up is the bar. A new work under it
/// sits further from every group than all but that share of the groups'
/// own works sit from theirs.
const LOOSE_SHARE: usize = 20;

/// How tightly a new interest's works must sit together, as a share of
/// the median group's tightness; a loose work joins the newest one when
/// it is that alike to it.
const REACH: f64 = 0.8;

/// How many of a taste's newest signals all of an interest's works must
/// be among for it to be new. Once about half as many newer signals have
/// come in, it is not.
pub const NEW_SIGNALS: usize = 20;

/// How much a work counts for how new its signal is: `1 / log2(2 + age)`,
/// 1 for the newest work and falling slowly, so the newest signals weigh
/// most without a fixed window of "recent".
///
/// # Arguments
///
/// * `age` - How many seed works have a newer signal.
#[must_use]
pub fn recency(age: usize) -> f64 {
    1.0 / (2.0 + count(age)).log2()
}

/// The seed works prepared for grouping: unit length, with what they all
/// share taken out.
struct Points {
    /// Position in the seeds of each point.
    seed: Vec<usize>,
    /// The vectors, unit length, the shared mean taken out.
    vectors: Vec<Vec<f32>>,
    /// The plain unit vectors' mean: what was taken out.
    mean: Vec<f32>,
}

impl Points {
    /// Prepares `seeds`, heaviest first; a work without a direction or of
    /// another length than the heaviest is left out.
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
        let mut sum = vec![0.0_f64; dims];
        for (_, vector) in &points {
            for (into, x) in sum.iter_mut().zip(vector) {
                *into += f64::from(*x);
            }
        }
        let n = count(points.len().max(1));
        // A mean of numbers within -1..=1.
        #[allow(clippy::cast_possible_truncation)]
        let mean: Vec<f32> = sum.into_iter().map(|x| (x / n) as f32).collect();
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
    /// mean, unit length; `None` when it has no direction there.
    fn parted(&self, centre: &[f32]) -> Option<Vec<f32>> {
        if centre.len() != self.mean.len() {
            return None;
        }
        let plain = unit(centre)?;
        let rest: Vec<f32> = plain.iter().zip(&self.mean).map(|(x, m)| x - m).collect();
        unit(&rest)
    }
}

/// The unit mean of each group of `assigned`, by group number; `None` for
/// a group whose works cancel out.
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

/// The number of groups in `assigned`.
fn groups_in(assigned: &[usize]) -> usize {
    assigned.iter().collect::<BTreeSet<_>>().len()
}

/// Spherical k-means from `centres`: each work moves to the centre it is
/// most like until none moves; a group under [`AXIS_MIN_WORKS`] works is
/// dissolved while another remains. Works choose by meaning alone, not
/// by weight.
///
/// # Returns
///
/// A group number per work, consecutive from 0.
fn kmeans(points: &[Vec<f32>], centres: Vec<Vec<f32>>) -> Vec<usize> {
    let mut centres: Vec<Option<Vec<f32>>> = centres.into_iter().map(Some).collect();
    let mut assigned = vec![0_usize; points.len()];
    for _ in 0..=ROUNDS {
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
        let mut sizes = vec![0_usize; centres.len()];
        for group in &assigned {
            sizes[*group] += 1;
        }
        let live = sizes.iter().filter(|size| **size > 0).count();
        let dissolved = (0..sizes.len())
            .filter(|group| sizes[*group] > 0 && sizes[*group] < AXIS_MIN_WORKS)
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
    let centres = centres_of(points, assigned);
    if centres.iter().flatten().count() < 2 {
        return 0.0;
    }
    let total: f64 = points
        .iter()
        .zip(assigned)
        .map(|(point, own)| {
            // A group whose works cancel out has no centre: its works
            // score 0.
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
    total / count(points.len().max(1))
}

/// Picks one split: the best score, of two as good the one with fewer
/// groups; a larger taste keeps the split with the most groups up to one
/// per [`WORKS_PER_INTEREST`] works that holds [`SLACK`] as well. Works
/// that do not split, or too few of them, are one group.
///
/// # Arguments
///
/// * `scored` - Each candidate split and its score.
/// * `works` - How many works the taste groups.
fn choose(scored: Vec<(Vec<usize>, f64)>, works: usize) -> Vec<usize> {
    let one = vec![0_usize; works];
    if works < 2 * AXIS_MIN_WORKS.max(2) {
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
    let wanted = (works / WORKS_PER_INTEREST).clamp(2, MAX_FINE_INTERESTS);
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

/// Up to [`START_SEEDS`] points for the merge step: the heaviest half,
/// then each time the point least like any picked so far.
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

/// A cold build: the merge step and settling on the coverage start, the
/// split chosen there, then k-means over every point from its centres.
fn cold(points: &Points) -> Vec<usize> {
    let start = coverage_start(points);
    let owned: Vec<Vec<f32>> = start.iter().map(|at| points.vectors[*at].clone()).collect();
    let vectors: Vec<&[f32]> = owned.iter().map(Vec::as_slice).collect();
    let likeness: Vec<Vec<f64>> = vectors
        .iter()
        .map(|a| vectors.iter().map(|b| f64::from(dot(a, b))).collect())
        .collect();
    let most = MAX_FINE_INTERESTS.min(vectors.len() / AXIS_MIN_WORKS);
    let scored: Vec<(Vec<usize>, f64)> = splits(&likeness, most)
        .into_iter()
        .map(|split| {
            let settled = compact(&settle(&vectors, split));
            let held = score(&owned, &settled);
            (settled, held)
        })
        .collect();
    // The start chooses for the whole taste: a taste of many works keeps
    // more interests than its start alone would.
    let chosen = choose(scored, points.len());
    let on_start = if chosen.len() == start.len() {
        chosen
    } else if chosen.iter().all(|group| *group == 0) {
        vec![0; start.len()]
    } else {
        chosen[..start.len().min(chosen.len())].to_vec()
    };
    let centres: Vec<Vec<f32>> = centres_of(&owned, &on_start)
        .into_iter()
        .flatten()
        .collect();
    if centres.len() < 2 {
        return vec![0; points.len()];
    }
    kmeans(&points.vectors, centres)
}

/// Splits the seed works of a taste into fine interests.
///
/// # Arguments
///
/// * `seeds` - The seed works; a work without a direction, or whose vector
///   differs in length from the heaviest work's, is left out.
/// * `previous` - Where the stored interests point (in the seeds' space,
///   any length), which the build starts from; `None` for a first build.
///
/// # Returns
///
/// The groups as positions in `seeds`, as [`crate::taste_axes::cluster`]
/// gives them: the group with the most weight first, each group's
/// heaviest work first, every group of at least [`AXIS_MIN_WORKS`] works.
/// Empty when fewer than [`AXIS_MIN_WORKS`] works have a vector.
#[must_use]
pub fn interests(seeds: &[AxisSeed], previous: Option<&[Vec<f32>]>) -> Vec<Vec<usize>> {
    let points = Points::of(seeds);
    if points.len() < AXIS_MIN_WORKS {
        return Vec::new();
    }
    let fresh = cold(&points);
    let started: Vec<Vec<f32>> = previous
        .unwrap_or_default()
        .iter()
        .filter_map(|centre| points.parted(centre))
        .collect();
    let assigned = if started.len() < 2 {
        fresh
    } else {
        let warm = kmeans(&points.vectors, started);
        let warm_score = score(&points.vectors, &warm);
        if warm_score <= MIN_SCORE || score(&points.vectors, &fresh) >= RESPLIT_MARGIN * warm_score
        {
            fresh
        } else {
            warm
        }
    };
    let fresh: Vec<f64> = points
        .seed
        .iter()
        .map(|at| recency(seeds[*at].first_age))
        .collect();
    let assigned = sprout(&points.vectors, &assigned, &fresh);
    let mut groups: Vec<Vec<usize>> = crate::taste_axes::groups_of(&assigned)
        .into_iter()
        .filter(|members| members.len() >= AXIS_MIN_WORKS)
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
    let weight = |members: &Vec<usize>| {
        members
            .iter()
            .map(|m| seeds[*m].weight.max(0.0))
            .sum::<f64>()
    };
    // A stable sort: equal weights keep the order of their first works.
    groups.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    groups
}

/// How tightly a set of unit vectors sits together: their mean pairwise
/// dot product; 0 for fewer than two.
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
    (squared - count(m)) / (count(m) * count(m - 1))
}

/// The best likeness of `vector` to any of `centres`; minus infinity
/// when there are none.
fn best(centres: &[Option<Vec<f32>>], vector: &[f32]) -> f32 {
    centres
        .iter()
        .flatten()
        .map(|centre| dot(centre, vector))
        .fold(f32::NEG_INFINITY, f32::max)
}

/// Finds new interests among the newest works, then fits the split into
/// [`MAX_FINE_INTERESTS`].
///
/// The newest works are those that weigh [`NEWER`] times the median by
/// recency. Those no group holds (less alike to every group's centre,
/// taken without them, than the bar of [`LOOSE_SHARE`]) are gathered,
/// newest first, with the loose works alike to them; a gathering of at
/// least [`AXIS_MIN_WORKS`] works that sits [`REACH`] times as tightly
/// as the median group, and whose middle no group holds either, becomes
/// a group of its own. A split of more than [`MAX_FINE_INTERESTS`]
/// groups then joins its two closest groups until it fits. When every
/// work is as new as the others, nothing is new and only the fit is done.
///
/// # Arguments
///
/// * `points` - The works' vectors, unit length, the shared mean out.
/// * `assigned` - The split, a group number per work.
/// * `fresh` - The recency weight of when each work first showed up
///   ([`recency`] of its `first_age`).
///
/// # Returns
///
/// A group number per work, consecutive from 0.
fn sprout(points: &[Vec<f32>], assigned: &[usize], fresh: &[f64]) -> Vec<usize> {
    let mut assigned = compact(assigned);
    let groups = groups_in(&assigned);
    let mut by_fresh: Vec<f64> = fresh.to_vec();
    by_fresh.sort_by(f64::total_cmp);
    let median_fresh = by_fresh.get(by_fresh.len() / 2).copied().unwrap_or(0.0);
    let newest: Vec<usize> = (0..points.len())
        .filter(|at| fresh[*at] >= NEWER * median_fresh)
        .collect();
    if newest.len() >= AXIS_MIN_WORKS {
        // Where the groups point without their newest works, and how
        // alike their other works are to them.
        let mut settled = assigned.clone();
        for at in &newest {
            settled[*at] = groups;
        }
        let mut centres = centres_of(points, &settled);
        centres.truncate(groups);
        let mut own: Vec<f32> = (0..points.len())
            .filter(|at| settled[*at] < groups)
            .filter_map(|at| Some(dot(centres[settled[at]].as_ref()?, &points[at])))
            .collect();
        own.sort_by(f32::total_cmp);
        let bar = own.get(own.len() / LOOSE_SHARE).copied().unwrap_or(1.0);
        let mut tight: Vec<f64> = (0..groups)
            .map(|group| {
                (0..points.len())
                    .filter(|at| settled[*at] == group)
                    .map(|at| points[at].as_slice())
                    .collect::<Vec<_>>()
            })
            .filter(|vectors| vectors.len() >= 2)
            .map(|vectors| tightness(&vectors))
            .collect();
        tight.sort_by(f64::total_cmp);
        let median = tight.get(tight.len() / 2).copied().unwrap_or(0.0);
        // The newest works no group holds, newest first.
        let mut loose: Vec<usize> = newest
            .into_iter()
            .filter(|at| best(&centres, &points[*at]) < bar)
            .collect();
        loose.sort_by(|a, b| fresh[*b].total_cmp(&fresh[*a]).then_with(|| a.cmp(b)));
        let mut next = groups;
        while let Some(&anchor) = loose.first() {
            let near: Vec<usize> = loose
                .iter()
                .copied()
                .filter(|at| f64::from(dot(&points[anchor], &points[*at])) >= REACH * median)
                .collect();
            loose.retain(|at| !near.contains(at));
            let vectors: Vec<&[f32]> = near.iter().map(|at| points[*at].as_slice()).collect();
            let mut sum = vec![0.0_f32; points[anchor].len()];
            for vector in &vectors {
                for (into, x) in sum.iter_mut().zip(*vector) {
                    *into += x;
                }
            }
            let held = unit(&sum).map_or(f32::INFINITY, |middle| best(&centres, &middle));
            if near.len() < AXIS_MIN_WORKS || tightness(&vectors) < REACH * median || held >= bar {
                continue;
            }
            for at in near {
                assigned[at] = next;
            }
            next += 1;
        }
        // A group the new interests took nearly all of: its last works
        // join the group they are most like rather than fall out of the
        // taste.
        let mut sizes = vec![0_usize; next];
        for group in &assigned {
            sizes[*group] += 1;
        }
        let remnants: Vec<usize> = (0..groups)
            .filter(|group| sizes[*group] > 0 && sizes[*group] < AXIS_MIN_WORKS)
            .collect();
        if !remnants.is_empty() && sizes.iter().any(|size| *size >= AXIS_MIN_WORKS) {
            let mut centres = centres_of(points, &assigned);
            for (group, centre) in centres.iter_mut().enumerate() {
                if sizes.get(group).is_none_or(|size| *size < AXIS_MIN_WORKS) {
                    *centre = None;
                }
            }
            for at in 0..points.len() {
                if !remnants.contains(&assigned[at]) {
                    continue;
                }
                let mut closest: Option<(usize, f32)> = None;
                for (group, centre) in centres.iter().enumerate() {
                    let Some(centre) = centre else { continue };
                    let alike = dot(centre, &points[at]);
                    if closest.is_none_or(|(_, most)| alike > most) {
                        closest = Some((group, alike));
                    }
                }
                if let Some((group, _)) = closest {
                    assigned[at] = group;
                }
            }
        }
    }
    // A full split joins its two closest groups until it fits.
    while groups_in(&assigned) > MAX_FINE_INTERESTS {
        let now = compact(&assigned);
        let centres = centres_of(points, &now);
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
        assigned = now
            .into_iter()
            .map(|group| if group == from { into } else { group })
            .collect();
    }
    compact(&assigned)
}

/// `split` with each group lighter than [`BROAD_MIN_SHARE`] of the
/// summed `weights` joined to the group its interests are most like on
/// average (`likeness`), lightest first, until every group has the share
/// or one group is left. Weights that sum to nothing fold nothing.
fn fold_light(likeness: &[Vec<f64>], weights: &[f64], split: &[usize]) -> Vec<usize> {
    let mut assigned = compact(split);
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return assigned;
    }
    let least = total * BROAD_MIN_SHARE.0 / BROAD_MIN_SHARE.1;
    loop {
        let groups = groups_in(&assigned);
        if groups < 2 {
            break;
        }
        let mut mass = vec![0.0_f64; groups];
        for (at, group) in assigned.iter().enumerate() {
            mass[*group] += weights.get(at).copied().unwrap_or(0.0);
        }
        let Some(light) = (0..groups)
            .filter(|group| mass[*group] < least)
            .min_by(|a, b| mass[*a].total_cmp(&mass[*b]).then(a.cmp(b)))
        else {
            break;
        };
        let members = |group: usize| {
            assigned
                .iter()
                .enumerate()
                .filter(move |(_, g)| **g == group)
                .map(|(at, _)| at)
        };
        let Some(into) = (0..groups)
            .filter(|group| *group != light)
            .map(|group| {
                let mut sum = 0.0_f64;
                let mut pairs = 0_u32;
                for a in members(light) {
                    for b in members(group) {
                        sum += likeness[a][b];
                        pairs += 1;
                    }
                }
                (group, sum / f64::from(pairs.max(1)))
            })
            .max_by(|(a, alike_a), (b, alike_b)| alike_a.total_cmp(alike_b).then(b.cmp(a)))
            .map(|(group, _)| group)
        else {
            break;
        };
        assigned = compact(
            &assigned
                .iter()
                .map(|group| if *group == light { into } else { *group })
                .collect::<Vec<_>>(),
        );
    }
    assigned
}

/// Joins fine interests into broad groups: the merge step on where they
/// point, then, of its splits into up to [`MAX_TASTE_AXES`] groups with
/// each group lighter than one in twenty of the weight folded into
/// the group it is most like, the one of at least `BROAD_LEAST` (3)
/// groups that holds together best (the silhouette, an interest alone
/// counting 0). When no split keeps three groups of that weight, the
/// splits are taken unfolded. Three interests or fewer are each a group.
///
/// # Arguments
///
/// * `centres` - Where each fine interest points, any length.
/// * `masses` - How much each interest weighs, in the order of
///   `centres`; an interest without one weighs nothing.
///
/// # Returns
///
/// A group number per interest, consecutive from 0 in the order of the
/// interests: the group of the first interest is 0.
#[must_use]
pub fn broad_split(centres: &[Vec<f32>], masses: &[f64]) -> Vec<usize> {
    let n = centres.len();
    if n <= BROAD_LEAST {
        return (0..n).collect();
    }
    let dims = centres[0].len();
    let units: Vec<Option<Vec<f32>>> = centres
        .iter()
        .map(|centre| unit(centre).filter(|u| u.len() == dims))
        .collect();
    // An interest without a direction cannot be joined to another: it is
    // its own group, after the rest.
    let usable: Vec<usize> = (0..n).filter(|at| units[*at].is_some()).collect();
    let owned: Vec<Vec<f32>> = usable.iter().filter_map(|at| units[*at].clone()).collect();
    let vectors: Vec<&[f32]> = owned.iter().map(Vec::as_slice).collect();
    let likeness: Vec<Vec<f64>> = vectors
        .iter()
        .map(|a| vectors.iter().map(|b| f64::from(dot(a, b))).collect())
        .collect();
    let weights: Vec<f64> = usable
        .iter()
        .map(|at| {
            masses
                .get(*at)
                .copied()
                .filter(|m| m.is_finite())
                .unwrap_or(0.0)
                .max(0.0)
        })
        .collect();
    let chosen: Vec<usize> = if usable.len() <= BROAD_LEAST {
        (0..usable.len()).collect()
    } else {
        let candidates = splits(&likeness, MAX_TASTE_AXES.min(usable.len()));
        let best = |fold: bool| {
            candidates
                .iter()
                .map(|split| {
                    let split = if fold {
                        fold_light(&likeness, &weights, split)
                    } else {
                        compact(split)
                    };
                    // The full silhouette: an interest alone in its group
                    // counts 0, so lone interests do not look tight.
                    let held = cohesion(&likeness, &crate::taste_axes::groups_of(&split));
                    (split, held)
                })
                .filter(|(split, _)| groups_in(split) >= BROAD_LEAST)
                .max_by(|(a, held_a), (b, held_b)| {
                    held_a
                        .total_cmp(held_b)
                        .then(groups_in(b).cmp(&groups_in(a)))
                })
                .map(|(split, _)| split)
        };
        best(true)
            .or_else(|| best(false))
            .unwrap_or_else(|| (0..usable.len()).collect())
    };
    let mut assigned = vec![usize::MAX; n];
    for (position, at) in usable.iter().enumerate() {
        assigned[*at] = chosen[position];
    }
    let mut next = chosen.iter().max().map_or(0, |most| most + 1);
    for group in &mut assigned {
        if *group == usize::MAX {
            *group = next;
            next += 1;
        }
    }
    compact(&assigned)
}

/// The cosine of two label profiles (weight by lowercase label key); 0
/// when either is empty.
fn label_cosine(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
    let norm = |of: &HashMap<String, f64>| of.values().map(|w| w * w).sum::<f64>().sqrt();
    let (na, nb) = (norm(a), norm(b));
    if na <= 0.0 || nb <= 0.0 {
        return 0.0;
    }
    a.iter()
        .filter_map(|(key, wa)| b.get(key).map(|wb| wa * wb))
        .sum::<f64>()
        / (na * nb)
}

/// `split` with each interest moved to the broad group it is most like
/// by where it points and by its genres together, where that is another
/// group than the merge step gave it.
///
/// Where interests point is one reading of them; the genre ladders their
/// works carry are another, and a store's labels can tell apart what an
/// embedding puts side by side (science fiction technothrillers sit
/// closer to mysteries than to space opera, though every one of them is
/// shelved under Science Fiction). An interest's likeness to a group is
/// its mean cosine to the group's other interests, by their weight, plus
/// the cosine of its genre profile to theirs. Every interest is judged
/// against the split as given, then all move at once; an interest alone
/// in its group stays, and so does every interest when no genres are
/// known.
///
/// # Arguments
///
/// * `split` - A group number per interest ([`broad_split`]).
/// * `centres` - Where each interest points, in the same order.
/// * `masses` - How much each interest weighs.
/// * `labels` - Each interest's genre profile: by label key, the weight
///   of its works carrying it, each label weighed by how rare it is in
///   the taste. Empty when the profile is built without them.
///
/// # Returns
///
/// A group number per interest, consecutive from 0 in the order of the
/// interests.
#[must_use]
pub fn regroup_by_labels(
    split: &[usize],
    centres: &[Vec<f32>],
    masses: &[f64],
    labels: &[HashMap<String, f64>],
) -> Vec<usize> {
    let n = split.len();
    if labels.len() != n || centres.len() != n || labels.iter().all(HashMap::is_empty) {
        return compact(split);
    }
    let units: Vec<Option<Vec<f32>>> = centres.iter().map(|centre| unit(centre)).collect();
    let weight = |at: usize| {
        masses
            .get(at)
            .copied()
            .filter(|m| m.is_finite())
            .unwrap_or(0.0)
            .max(0.0)
    };
    let groups = split.iter().copied().max().map_or(0, |most| most + 1);
    let mut moved = split.to_vec();
    for at in 0..n {
        let Some(own) = units[at].as_ref() else {
            continue;
        };
        let alone = split
            .iter()
            .enumerate()
            .all(|(other, group)| other == at || *group != split[at]);
        if alone {
            continue;
        }
        // (group, likeness) of each group with interests besides this one.
        let likeness = (0..groups).filter_map(|group| {
            let rest: Vec<usize> = (0..n)
                .filter(|other| *other != at && split[*other] == group)
                .collect();
            let mut pointed = 0.0_f64;
            let mut weighed = 0.0_f64;
            let mut genres: HashMap<String, f64> = HashMap::new();
            for other in &rest {
                let Some(theirs) = units[*other].as_ref() else {
                    continue;
                };
                let w = weight(*other);
                pointed += w * f64::from(dot(own, theirs));
                weighed += w;
                for (key, value) in &labels[*other] {
                    *genres.entry(key.clone()).or_insert(0.0) += value;
                }
            }
            (weighed > 0.0).then(|| {
                (
                    group,
                    pointed / weighed + label_cosine(&labels[at], &genres),
                )
            })
        });
        if let Some((best, _)) = likeness.max_by(|(a, like_a), (b, like_b)| {
            like_a
                .total_cmp(like_b)
                // The group it is in wins a tie, then the lower number.
                .then((*a == split[at]).cmp(&(*b == split[at])))
                .then(b.cmp(a))
        }) {
            moved[at] = best;
        }
    }
    compact(&moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit vector of `dims` numbers pointing along `axis`, turned a
    /// little toward `lean` by `by`.
    fn toward(dims: usize, axis: usize, lean: usize, by: f32) -> Vec<f32> {
        let mut vector = vec![0.0_f32; dims];
        vector[axis] = 1.0;
        vector[lean] += by;
        vector
    }

    /// Seed works in `themes` themes of `each` works, each work leaning a
    /// little its own way so no two are one point.
    fn themed(themes: usize, each: usize, dims: usize) -> Vec<AxisSeed> {
        let mut seeds = Vec::new();
        for theme in 0..themes {
            for nth in 0..each {
                seeds.push(AxisSeed {
                    age: 0,
                    first_age: 0,
                    work_id: format!("t{theme}-{nth:02}"),
                    weight: 1.0 + f64::from(u32::try_from(nth % 3).unwrap_or(0)),
                    vector: toward(dims, theme, themes + nth % (dims - themes), 0.15),
                });
            }
        }
        seeds
    }

    /// The theme of each group, by its works' ids, sorted.
    fn themes(seeds: &[AxisSeed], groups: &[Vec<usize>]) -> Vec<BTreeSet<String>> {
        let mut found: Vec<BTreeSet<String>> = groups
            .iter()
            .map(|members| {
                members
                    .iter()
                    .map(|m| seeds[*m].work_id[..2].to_string())
                    .collect()
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn works_of_one_theme_make_one_interest_each() {
        let seeds = themed(4, 6, 16);
        let groups = interests(&seeds, None);
        assert_eq!(groups.len(), 4);
        for theme in themes(&seeds, &groups) {
            assert_eq!(theme.len(), 1, "a group mixes themes: {theme:?}");
        }
        // Heaviest group first, heaviest work first in each.
        for members in &groups {
            assert!(members
                .windows(2)
                .all(|pair| seeds[pair[0]].weight >= seeds[pair[1]].weight));
        }
    }

    #[test]
    fn too_few_works_make_no_interest_and_one_theme_makes_one() {
        let seeds = themed(1, 1, 8);
        assert!(interests(&seeds, None).is_empty());
        assert!(interests(&[], None).is_empty());
        let one = themed(1, 3, 8);
        let groups = interests(&one, None);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 3);
    }

    #[test]
    fn a_build_started_from_the_stored_interests_keeps_them() {
        let seeds = themed(5, 5, 16);
        let first = interests(&seeds, None);
        let centres: Vec<Vec<f32>> = first
            .iter()
            .map(|members| {
                let mut sum = vec![0.0_f32; 16];
                for m in members {
                    for (into, x) in sum.iter_mut().zip(&seeds[*m].vector) {
                        *into += x;
                    }
                }
                sum
            })
            .collect();
        let again = interests(&seeds, Some(&centres));
        assert_eq!(themes(&seeds, &first), themes(&seeds, &again));
        // Centres of another length are not a start.
        let short = vec![vec![1.0_f32; 3]; 4];
        assert_eq!(
            themes(&seeds, &interests(&seeds, Some(&short))),
            themes(&seeds, &first)
        );
    }

    #[test]
    fn a_large_taste_is_grouped_past_the_merge_steps_start() {
        let seeds = themed(6, 80, 24);
        let groups = interests(&seeds, None);
        let grouped: usize = groups.iter().map(Vec::len).sum();
        assert_eq!(grouped, seeds.len(), "every work joins an interest");
        assert!(groups.len() >= 6 && groups.len() <= MAX_FINE_INTERESTS);
    }

    /// Where each group of `seeds` points: the sum of its works' vectors.
    fn sums(seeds: &[AxisSeed], groups: &[Vec<usize>], dims: usize) -> Vec<Vec<f32>> {
        groups
            .iter()
            .map(|members| {
                let mut sum = vec![0.0_f32; dims];
                for m in members {
                    for (into, x) in sum.iter_mut().zip(&seeds[*m].vector) {
                        *into += x;
                    }
                }
                sum
            })
            .collect()
    }

    #[test]
    fn the_newest_signal_counts_most_and_older_ones_fall_slowly() {
        assert!((recency(0) - 1.0).abs() < 1e-12);
        assert!((recency(2) - 0.5).abs() < 1e-12);
        assert!(recency(10) > recency(11));
        assert!(recency(1_000) > 0.09);
    }

    #[test]
    fn a_tight_group_of_the_newest_works_becomes_an_interest_of_its_own() {
        let dims = 20;
        let mut seeds = themed(4, 8, dims);
        for (at, seed) in seeds.iter_mut().enumerate() {
            seed.age = 5 + at;
            seed.first_age = 5 + at;
        }
        let stored = sums(&seeds, &interests(&seeds, None), dims);
        // Five works of a fifth kind, the newest of the taste.
        for nth in 0..5 {
            seeds.push(AxisSeed {
                age: nth,
                first_age: nth,
                work_id: format!("t4-{nth:02}"),
                weight: 1.0,
                vector: toward(dims, 4, 5 + nth, 0.15),
            });
        }
        let groups = interests(&seeds, Some(&stored));
        let found = themes(&seeds, &groups);
        assert!(
            found.contains(&BTreeSet::from(["t4".to_string()])),
            "the new kind is an interest: {found:?}"
        );
        for theme in &found {
            assert_eq!(theme.len(), 1, "a group mixes kinds: {theme:?}");
        }
    }

    #[test]
    fn a_work_the_new_interest_leaves_alone_joins_another_group() {
        let dims = 8;
        let unit_toward = |axis: usize, lean: usize| {
            let mut vector = toward(dims, axis, lean, 0.15);
            let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
            vector.iter_mut().for_each(|x| *x /= length);
            vector
        };
        // Four old works of one kind; one old work of another kind shares
        // a group with three of the newest works, of a third kind.
        let mut points: Vec<Vec<f32>> = (0..4).map(|nth| unit_toward(0, 3 + nth)).collect();
        let mut assigned = vec![0; 4];
        let mut fresh = vec![1.0; 4];
        // The other kind leans a little toward the first.
        points.push(unit_toward(1, 0));
        assigned.push(1);
        fresh.push(1.0);
        for nth in 0..3 {
            points.push(unit_toward(2, 3 + nth));
            assigned.push(1);
            fresh.push(10.0);
        }
        let split = sprout(&points, &assigned, &fresh);
        assert_eq!(
            split[5], split[6],
            "the newest works are one interest: {split:?}"
        );
        assert_eq!(split[5], split[7]);
        assert_ne!(split[5], split[0]);
        // The old work they left is not alone in a group of one.
        assert_eq!(split[4], split[0], "the left work joined the old kind");
        assert_eq!(groups_in(&split), 2);
    }

    #[test]
    fn a_split_past_the_most_interests_joins_its_closest_groups() {
        let groups = MAX_FINE_INTERESTS + 1;
        let dims = groups + 1;
        let mut points: Vec<Vec<f32>> = Vec::new();
        let mut assigned: Vec<usize> = Vec::new();
        for group in 0..groups {
            for _ in 0..2 {
                // The last two groups lean toward each other.
                let lean = if group + 2 >= groups { groups } else { group };
                let mut vector = toward(dims, group, lean, 0.9);
                let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
                vector.iter_mut().for_each(|x| *x /= length);
                points.push(vector);
                assigned.push(group);
            }
        }
        let fresh = vec![1.0; points.len()];
        let fitted = sprout(&points, &assigned, &fresh);
        assert_eq!(groups_in(&fitted), MAX_FINE_INTERESTS);
        let last = points.len() - 1;
        assert_eq!(fitted[last], fitted[last - 2], "the two closest joined");
        assert_ne!(fitted[0], fitted[2]);
    }

    #[test]
    fn broad_groups_join_the_closest_interests() {
        // Six interests in three pairs.
        let centres: Vec<Vec<f32>> = (0..6)
            .map(|at| toward(8, at / 2, 3 + at % 2, 0.2))
            .collect();
        let split = broad_split(&centres, &[1.0; 6]);
        assert_eq!(split.len(), 6);
        assert_eq!(split[0], 0);
        assert_eq!(split[0], split[1]);
        assert_eq!(split[2], split[3]);
        assert_eq!(split[4], split[5]);
        assert_eq!(groups_in(&split), 3);
        // Three or fewer are each a group.
        assert_eq!(broad_split(&centres[..3], &[1.0; 3]), vec![0, 1, 2]);
        assert!(broad_split(&[], &[]).is_empty());
        // One without a direction is a group of its own.
        let mut with_empty = centres.clone();
        with_empty.push(vec![0.0; 8]);
        let split = broad_split(&with_empty, &[1.0; 7]);
        assert_eq!(split.len(), 7);
        assert_eq!(
            split.iter().filter(|g| **g == split[6]).count(),
            1,
            "{split:?}"
        );
    }

    /// Two light interests far from everything else no longer make two
    /// of the three groups while the heavy interests share the third: they
    /// join the group they are most like, and the heavy interests split
    /// by kind.
    #[test]
    fn light_outlying_interests_do_not_take_a_group_each() {
        // Three kinds of four heavy interests each, close within a kind,
        // and two light interests pointing elsewhere.
        let mut centres: Vec<Vec<f32>> = (0..12)
            .map(|at| {
                let mut vector = toward(20, 0, 1 + at / 4, 0.35);
                vector[5 + at] += 0.25;
                vector
            })
            .collect();
        centres.push(toward(20, 18, 1, 0.1));
        centres.push(toward(20, 19, 1, 0.1));
        let mut masses = vec![30.0; 12];
        masses.extend([3.0, 2.0]);
        // Unweighted, the two outliers take two groups and every heavy
        // interest shares the third.
        let unweighted = broad_split(&centres, &[]);
        assert_eq!(groups_in(&unweighted), 3, "{unweighted:?}");
        assert!(unweighted[..12].iter().all(|g| *g == unweighted[0]));
        let split = broad_split(&centres, &masses);
        assert!(groups_in(&split) >= BROAD_LEAST, "{split:?}");
        for kind in 0..3 {
            let first = split[kind * 4];
            assert!(
                split[kind * 4..kind * 4 + 4].iter().all(|g| *g == first),
                "{split:?}"
            );
        }
        assert_ne!(split[0], split[4], "{split:?}");
        assert_ne!(split[4], split[8], "{split:?}");
        assert_ne!(split[0], split[8], "{split:?}");
        // The outliers sit in heavy groups.
        assert!(split[12] < 3 && split[13] < 3, "{split:?}");
    }

    #[test]
    fn a_light_group_joins_the_group_it_is_most_like() {
        let likeness = vec![
            vec![1.0, 0.9, 0.1, 0.5],
            vec![0.9, 1.0, 0.1, 0.5],
            vec![0.1, 0.1, 1.0, 0.2],
            vec![0.5, 0.5, 0.2, 1.0],
        ];
        // Groups {0,1}, {2}, {3}; group {3} is light and nearer {0,1}.
        let folded = fold_light(&likeness, &[10.0, 10.0, 10.0, 0.5], &[0, 0, 1, 2]);
        assert_eq!(folded, vec![0, 0, 1, 0]);
        // No weight folds nothing.
        assert_eq!(
            fold_light(&likeness, &[0.0; 4], &[0, 0, 1, 2]),
            vec![0, 0, 1, 2]
        );
        // Every group light still leaves one.
        let all = fold_light(&likeness, &[1.0, 1.0, 1.0, 100.0], &[0, 1, 2, 3]);
        assert_eq!(groups_in(&all), 1, "{all:?}");
    }

    #[test]
    fn no_more_broad_groups_than_a_radar_draws() {
        let centres: Vec<Vec<f32>> = (0..12).map(|at| toward(16, at, 15, 0.0)).collect();
        let split = broad_split(&centres, &[1.0; 12]);
        assert!(groups_in(&split) >= BROAD_LEAST);
        assert!(groups_in(&split) <= MAX_TASTE_AXES);
    }

    #[test]
    fn an_interest_joins_the_group_its_genres_and_direction_are_most_like() {
        let genres = |pairs: &[(&str, f64)]| -> HashMap<String, f64> {
            pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
        };
        // Two mysteries and two space operas; the technothriller points a
        // little nearer the mysteries but is shelved with science fiction.
        let centres = vec![
            toward(4, 0, 1, 0.1),
            toward(4, 0, 1, 0.2),
            toward(4, 2, 3, 0.1),
            toward(4, 2, 3, 0.2),
            toward(4, 0, 2, 0.9),
        ];
        let masses = [1.0, 1.0, 1.0, 1.0, 1.0];
        let labels = vec![
            genres(&[("mystery", 2.0), ("cozy", 1.5)]),
            genres(&[("mystery", 2.0), ("crime", 1.5)]),
            genres(&[("science fiction", 1.0), ("space opera", 2.0)]),
            genres(&[("science fiction", 1.0), ("military", 2.0)]),
            genres(&[("science fiction", 1.0), ("technothrillers", 2.5)]),
        ];
        let split = [0, 0, 1, 1, 0];
        assert_eq!(
            regroup_by_labels(&split, &centres, &masses, &labels),
            [0, 0, 1, 1, 1]
        );
        // Without genres the merge step's split stands.
        assert_eq!(
            regroup_by_labels(&split, &centres, &masses, &[]),
            [0, 0, 1, 1, 0]
        );
        // An interest alone in its group stays there.
        assert_eq!(
            regroup_by_labels(&[0, 0, 1, 1, 2], &centres, &masses, &labels),
            [0, 0, 1, 1, 2]
        );
    }
}
