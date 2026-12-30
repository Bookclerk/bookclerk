//! How much two tastes have in common.

use bookclerk_library::{MatchPercent, VectorSpace};

use crate::taste_profile::{Evidence, ProfileMember, SemanticProfile};

/// Fewest works of a person's own on the interests of a taste that is
/// compared: with fewer, one book in common would make two people the
/// same.
const LEAST_OWN: usize = 5;

/// Whether a member is the person's own: not lent by the household's taste,
/// and more than a page they looked at from a suggestion, which says too
/// little to know them by.
fn is_own(member: &ProfileMember) -> bool {
    !member.evidence.contains(&Evidence::Household)
        && member.evidence.iter().any(|e| *e != Evidence::Visited)
}

/// Whether a taste says enough about its person to be compared: at least
/// five works of their own on its interests, and at least half
/// of the weight there theirs. Until then a taste is mostly the
/// household's, and all of its new patrons would come out the same.
fn tells_who(taste: &SemanticProfile) -> bool {
    let members = || taste.axes.iter().flat_map(|axis| &axis.members);
    let weight = |own: bool| -> f64 {
        members()
            .filter(|member| is_own(member) == own)
            .map(|member| member.weight.max(0.0))
            .sum()
    };
    members().filter(|member| is_own(member)).count() >= LEAST_OWN && weight(true) >= weight(false)
}

/// How well the interests of `of` fit the taste `to`: the fit of the
/// middle of each interest, by how much of the taste the interest is.
///
/// # Returns
///
/// `None` when the two cannot be measured against each other.
fn fits(of: &SemanticProfile, to: &SemanticProfile) -> Option<f64> {
    let space = VectorSpace {
        model: of.space.model.clone(),
        revision: of.space.revision.clone(),
        packs: of.space.packs.clone(),
    };
    let (mut sum, mut mass) = (0.0, 0.0);
    for axis in &of.axes {
        let fit = to.fit(&space, &axis.centroid).ok()?.aggregate;
        sum += axis.mass * f64::from(fit);
        mass += axis.mass;
    }
    (mass > 0.0).then_some(sum / mass)
}

/// How alike two tastes are, in percent: 100 for two tastes with the same
/// interests, 0 for two with none in common.
///
/// Each taste is measured against the other, interest by interest, on the
/// scales books are matched by ([`SemanticProfile::fit`]). What the two fit
/// each other is then told as a part of what they fit themselves, since even
/// a taste's own interests do not all count in full for it. The order of
/// the two does not matter.
///
/// # Arguments
///
/// * `one` - A profile as stored, without what its person asked of its
///   interests: that is a wish for the future, not what they like.
/// * `other` - The other person's, likewise.
///
/// # Returns
///
/// `None` when the tastes are of different embedding spaces, or one of them
/// has too few works of its person's own to say who they are.
#[must_use]
pub fn taste_alike(one: &SemanticProfile, other: &SemanticProfile) -> Option<MatchPercent> {
    if one.space != other.space || !tells_who(one) || !tells_who(other) {
        return None;
    }
    let each_other = fits(one, other)? + fits(other, one)?;
    let themselves = fits(one, one)? + fits(other, other)?;
    if themselves <= 0.0 {
        return None;
    }
    // Between 0 and 1 but for rounding, which `nearest` holds in.
    #[allow(clippy::cast_possible_truncation)]
    let share = (each_other / themselves) as f32;
    Some(MatchPercent::nearest(share * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taste_profile::{AxisDraft, SeedCoverage};

    /// A taste in `model`'s space with six works around each of `interests`
    /// (directions of an eight-wide space), each known by `evidence`.
    fn taste(model: &str, interests: &[usize], evidence: Evidence) -> SemanticProfile {
        let space = VectorSpace {
            model: model.into(),
            revision: "r1".into(),
            packs: "en".into(),
        };
        let vectors: Vec<Vec<Vec<f32>>> = interests
            .iter()
            .map(|at| {
                (0..6_u8)
                    .map(|nth| {
                        let mut vector = vec![0.0; 8];
                        vector[*at] = 1.0;
                        vector[7] = 0.1 * f32::from(nth);
                        vector
                    })
                    .collect()
            })
            .collect();
        let drafts = interests
            .iter()
            .zip(&vectors)
            .map(|(at, works)| AxisDraft {
                name: format!("Interest {at}"),
                named_after: None,
                members: works
                    .iter()
                    .enumerate()
                    .map(|(nth, vector)| {
                        let member = ProfileMember {
                            work_id: format!("w-{at}-{nth}"),
                            weight: 1.0,
                            evidence: vec![evidence],
                            also: Vec::new(),
                            built_with: None,
                        };
                        (member, vector.as_slice())
                    })
                    .collect(),
            })
            .collect();
        let seeds = SeedCoverage {
            wanted: 6 * interests.len(),
            with_vector: 6 * interests.len(),
        };
        SemanticProfile::assemble(&space, drafts, Vec::new(), None, seeds)
    }

    /// The percent `one` and `other` are alike.
    fn percent(one: &SemanticProfile, other: &SemanticProfile) -> Option<u8> {
        let alike = taste_alike(one, other).map(MatchPercent::get);
        assert_eq!(alike, taste_alike(other, one).map(MatchPercent::get));
        alike
    }

    #[test]
    fn tastes_are_alike_by_the_interests_they_share() {
        let both = taste("m", &[0, 1], Evidence::Finished);
        assert_eq!(percent(&both, &both), Some(100));
        let half = percent(&both, &taste("m", &[1, 2], Evidence::Finished)).unwrap();
        assert!((40..=60).contains(&half), "{half}");
        assert_eq!(
            percent(&both, &taste("m", &[3, 4], Evidence::Finished)),
            Some(0)
        );
    }

    #[test]
    fn a_taste_that_does_not_say_who_it_is_of_is_not_compared() {
        let mine = taste("m", &[0, 1], Evidence::Finished);
        let lent = taste("m", &[0, 1], Evidence::Household);
        assert_eq!(percent(&mine, &lent), None, "the household's");
        assert_eq!(
            percent(&mine, &taste("other", &[0, 1], Evidence::Finished)),
            None,
            "another model's"
        );
        assert_eq!(
            percent(&mine, &taste("m", &[0, 1], Evidence::Visited)),
            None,
            "only visited"
        );
        assert_eq!(
            percent(&mine, &taste("m", &[], Evidence::Finished)),
            None,
            "no interests yet"
        );
        let mut few = mine.clone();
        few.axes.truncate(1);
        few.axes[0].members.truncate(LEAST_OWN - 1);
        assert_eq!(percent(&mine, &few), None, "too few books");
    }
}
