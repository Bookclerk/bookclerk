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

use std::collections::BTreeSet;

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

/// Joins fine interests into broad groups: the merge step on where they
/// point, the split of `BROAD_LEAST` (3) to [`MAX_TASTE_AXES`] groups that
/// holds together best (the silhouette, an interest alone counting 0). Three interests or fewer are each a group.
///
/// # Arguments
///
/// * `centres` - Where each fine interest points, any length.
///
/// # Returns
///
/// A group number per interest, consecutive from 0 in the order of the
/// interests: the group of the first interest is 0.
#[must_use]
pub fn broad_split(centres: &[Vec<f32>]) -> Vec<usize> {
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
    let chosen: Vec<usize> = if usable.len() <= BROAD_LEAST {
        (0..usable.len()).collect()
    } else {
        splits(&likeness, MAX_TASTE_AXES.min(usable.len()))
            .into_iter()
            .map(|split| {
                // The full silhouette: an interest alone in its group
                // counts 0, so lone interests do not look tight.
                let split = compact(&split);
                let held = cohesion(&likeness, &crate::taste_axes::groups_of(&split));
                (split, held)
            })
            .filter(|(split, _)| groups_in(split) >= BROAD_LEAST)
            .max_by(|(a, held_a), (b, held_b)| {
                held_a
                    .total_cmp(held_b)
                    .then(groups_in(b).cmp(&groups_in(a)))
            })
            .map_or_else(|| (0..usable.len()).collect(), |(split, _)| split)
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

    #[test]
    fn broad_groups_join_the_closest_interests() {
        // Six interests in three pairs.
        let centres: Vec<Vec<f32>> = (0..6)
            .map(|at| toward(8, at / 2, 3 + at % 2, 0.2))
            .collect();
        let split = broad_split(&centres);
        assert_eq!(split.len(), 6);
        assert_eq!(split[0], 0);
        assert_eq!(split[0], split[1]);
        assert_eq!(split[2], split[3]);
        assert_eq!(split[4], split[5]);
        assert_eq!(groups_in(&split), 3);
        // Three or fewer are each a group.
        assert_eq!(broad_split(&centres[..3]), vec![0, 1, 2]);
        assert!(broad_split(&[]).is_empty());
        // One without a direction is a group of its own.
        let mut with_empty = centres.clone();
        with_empty.push(vec![0.0; 8]);
        let split = broad_split(&with_empty);
        assert_eq!(split.len(), 7);
        assert_eq!(
            split.iter().filter(|g| **g == split[6]).count(),
            1,
            "{split:?}"
        );
    }

    #[test]
    fn no_more_broad_groups_than_a_radar_draws() {
        let centres: Vec<Vec<f32>> = (0..12).map(|at| toward(16, at, 15, 0.0)).collect();
        let split = broad_split(&centres);
        assert!(groups_in(&split) >= BROAD_LEAST);
        assert!(groups_in(&split) <= MAX_TASTE_AXES);
    }
}
