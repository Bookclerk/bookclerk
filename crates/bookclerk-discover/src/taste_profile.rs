//! A subject's taste profile: the axes of their taste with everything a
//! fit is measured from, stored as one revision.
//!
//! A book's fit to a taste is a property of three things: the book's
//! vector, the profile revision and the embedding space. It is not a
//! property of the request that asks. Discover's ranking, the search
//! tie-breaker and the radar of one book all call [`SemanticProfile::fit`],
//! so the same book against the same revision gets the same numbers on
//! every surface, whatever other candidates are ranked beside it.
//!
//! A profile holds, for each axis ([`ProfileAxis`]): its works with what
//! they are evidence of ([`Evidence`]), where it points (the centroid
//! itself, so a work embedded again later does not move it), and its
//! calibration ([`AxisCalibration`]): how close the axis's own works sit
//! to it, each measured against the axis without that work. A scale is
//! measured from the taste's own works alone: an axis ends where the
//! works of the taste's other interests sit, at most a fixed band below
//! its own. So a scale does not move with the candidates a store happened
//! to return, and nothing but the library's own vectors is needed to
//! build it. The evaluation harness can measure against a background of
//! books instead ([`Reference`]), which no install does.
//!
//! The profile names the space it was built in ([`ProfileSpace`]) and
//! carries a revision: a digest of all of the above. A reader in another
//! space gets [`FitUnavailable`], never a number.
//! See `docs/internals/discovery.md`, *The taste profile*.

use std::collections::{BTreeMap, HashMap};

use bookclerk_library::{DiscoverSubject, LibraryStore, VectorSpace, VECTOR_KIND_WORK};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::embed::{bytes_to_vector, EMBED_TEXT_FORMAT};
use crate::error::Result;
use crate::taste_axes::{
    name_axes, AxisBook, AxisScale, AxisSeed, AXIS_MIN_WORKS, MAX_TASTE_AXES, MIN_TASTE_AXES,
};
use crate::taste_interests::{broad_split, interests, recency, NEW_SIGNALS};

/// The most seed works a profile is built from: the heaviest. Every work
/// of a taste counts up to it; past it, the lightest are left out.
/// Measured (`taste_eval_grouping`): a profile of 5,000 works builds in
/// 0.7 to 1.2 seconds and ranks as well as one of 400.
pub const MAX_PROFILE_SEEDS: usize = 10_000;

/// Version of how a profile's works are grouped. Part of a taste's input
/// digest and stored with the profile ([`SemanticProfile::grouping`]), so
/// a release that groups another way builds every profile again: the next
/// candidate fetch does not reuse a profile of another grouping, and the
/// radar and My Taste queue that fetch when they read one. 2: fine interests by k-means started from the stored ones,
/// joined into broad groups, where 1 split the 400 heaviest works into at
/// most six axes. 4: a broad group lighter than one in twenty of the
/// taste's weight joins the group it is most like. 5: names prefer a
/// narrower genre most of an interest carries over a rung as common
/// outside it, and catch-all genres name nothing. 6: an interest named
/// by the top rung of a store's ladder is split in two where each half
/// is named by something narrower. 7: so is one named by the rung just
/// under the top, and a half may keep the old name when the other half
/// is named apart from it. 8: a rung counts as broad by where most of
/// the ladders naming it file it, not by the deepest one.
const PROFILE_GROUPING: u32 = 8;

/// Format of the stored profile this release writes and reads. A profile
/// of another format does not decode and the taste is built again.
pub const SEMANTIC_PROFILE_FORMAT: u32 = 1;

/// Version of how an axis is calibrated: which statistics of the taste's
/// works make its scale. Part of a profile's identity, so a release that
/// calibrates another way builds profiles again instead of reading old
/// scales as its own. 2: from the seed works alone, where 1 measured
/// against a corpus of invented books. 3: the lower end at least
/// `SEED_AXIS_BAND` below halfway between the axis's own works and where a
/// further book of their kind is expected, where 2 measured it from the
/// works alone. 4: the works of sibling interests (whose centre reads as
/// a further book of the axis's kind) no longer set the lower end
/// (`ScaleFloor::NotSiblings`).
pub const CALIBRATION_VERSION: u32 = 4;

/// The share of a background (numerator, denominator) that sits
/// no closer to an axis than the cosine at which a book does not fit it
/// at all: nine in ten. Measured on the evaluation's tastes
/// (`taste_eval`): with a quarter left over, books of a neighbouring kind
/// read as fitting a broad axis; at nine in ten, as few books of another
/// kind read as similar as with the scale used before (4 in 100), and
/// more books of the axis's own kind do (76 in 100 against 66).
const REFERENCE_FAR_SHARE: (usize, usize) = (9, 10);

/// How much of the best fit left a book must reach to take a place in a
/// row for its interest ([`varied_order`]). Measured
/// (`docs/internals/taste-evaluation.md`).
const VARIETY_SHARE: f32 = 0.75;

/// The fit on another axis from which a work is told as also near it
/// ([`ProfileMember::also`]).
const ALSO_NEAR_FIT: f32 = 0.4;

/// The share of two axes' works that they must have in common for the
/// later one to continue the earlier one and keep its id: works counted
/// once each, whatever they weigh.
const SAME_AXIS_SHARE: f64 = 0.5;

/// The share of the smaller of two axes' works that the other must hold
/// for an axis that grew or shrank past [`SAME_AXIS_SHARE`] to still
/// continue the earlier one, when the two also point the same way
/// ([`SAME_AXIS_DIRECTION`]) and share at least two works.
const GROWN_AXIS_SHARE: f64 = 0.6;

/// The cosine between two axes' centroids from which an axis that grew or
/// shrank is taken as the same interest.
const SAME_AXIS_DIRECTION: f32 = 0.9;

/// The narrowest band between an axis's own works and the books that do
/// not fit it that a fit is measured across.
const AXIS_MIN_BAND: f32 = 0.02;

/// The widest band of an axis measured from the seed works alone: a book
/// fits it in full as close as its own works and not at all this much
/// below halfway between them and where a further book of their kind is
/// expected, or nearer than that where the works of the taste's other
/// interests already sit nearer. Measured on three exports of two models
/// (`docs/internals/taste-evaluation.md`): wider, and books of other
/// kinds read as similar; narrower, and few books of the taste's own do.
/// The halfway point was measured on the committed export.
const SEED_AXIS_BAND: f32 = 0.20;

/// A background of books to measure a taste's axes against, in one
/// space: an axis then ends where nine tenths of them are left behind.
///
/// No install builds one. The evaluation harness does, to compare scales
/// measured from the seed works alone with scales measured against a
/// corpus of invented books or against real ones
/// (`docs/internals/taste-evaluation.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// What names the background.
    pub id: String,
    /// One vector for each of its books.
    pub vectors: Vec<Vec<f32>>,
}

/// What a work on a taste is evidence of. Kept on every member so a
/// reader can tell a book someone finished from one that only sits in the
/// household's library.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// The subject finished it.
    Finished,
    /// The subject rated it three stars or more.
    Rated,
    /// The subject listened to some of it.
    Listened,
    /// It is in the library on an account of the subject's (for the
    /// household's taste, on any account).
    Held,
    /// The subject has an open wish for it (for the household's taste,
    /// anyone has).
    Wished,
    /// The subject visited it from a message or a shelf, and lets visits
    /// count. It says little, so it is noted only where nothing else is.
    Visited,
    /// It is the household's and not the subject's own: blended in while
    /// the subject has few books of their own.
    Household,
}

/// One seed work of a taste as a profile is built from it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileSeed {
    /// How much the work counts in the taste.
    pub weight: f64,
    /// What it is evidence of, each kind once, in [`Evidence`]'s order.
    pub evidence: Vec<Evidence>,
    /// How many seed works have a newer signal: 0 for the work bought,
    /// listened to or wished for last. Works with no date share the
    /// oldest place. The profile weighs a work by
    /// `taste_interests::recency` of this beside `weight`.
    pub age: usize,
    /// How many seed works first showed up after this one: their oldest
    /// purchase, listen or wish is newer than this work's. Works with no
    /// date share the oldest place. New interests and the new mark read
    /// this, so a book listened to again counts more without being new.
    pub first_age: usize,
}

impl ProfileSeed {
    /// Adds `kind` to the evidence, once.
    pub(crate) fn note(&mut self, kind: Evidence) {
        if let Err(at) = self.evidence.binary_search(&kind) {
            self.evidence.insert(at, kind);
        }
    }
}

/// One work on a profile.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProfileMember {
    /// The work.
    pub work_id: String,
    /// How much it counts toward where its axis points.
    pub weight: f64,
    /// What it is evidence of.
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    /// The positions, in the profile's axes, of other axes the work also
    /// fits (a fit of 0.4 or more): a work between two interests is on
    /// the axis it is nearest and is told as near the other. It counts
    /// toward where its own axis points only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<usize>,
    /// The stamp ([`vector_stamp`]) of the vector the work had when the
    /// profile was built: the one that is part of where its axis points.
    /// `None` in a profile stored before members recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_with: Option<String>,
}

/// A short stamp of one vector: 12 hex characters of the SHA-256 of its
/// components' bytes. Two vectors with the same stamp are the same
/// vector; a work embedded again from changed text has another.
#[must_use]
pub fn vector_stamp(vector: &[f32]) -> String {
    let mut digest = Sha256::new();
    for x in vector {
        digest.update(x.to_le_bytes());
    }
    let mut stamp = hex::encode(digest.finalize());
    stamp.truncate(12);
    stamp
}

/// How a set of cosines to one axis is spread.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Spread {
    /// How many cosines were measured.
    pub count: usize,
    /// Their median.
    pub p50: f32,
    /// The cosine three quarters of them stay under.
    pub p75: f32,
    /// The cosine nine tenths of them stay under.
    pub p90: f32,
    /// The highest of them.
    pub max: f32,
}

impl Spread {
    /// The spread of `cosines`; `None` for none.
    fn of(mut cosines: Vec<f32>) -> Option<Self> {
        cosines.retain(|cosine| cosine.is_finite());
        cosines.sort_by(f32::total_cmp);
        let at = |share: (usize, usize)| share_point(&cosines, share);
        Some(Self {
            count: cosines.len(),
            p50: at((1, 2))?,
            p75: at((3, 4))?,
            p90: at((9, 10))?,
            max: cosines.last().copied()?,
        })
    }
}

/// The value of sorted `values` that `share` (numerator, denominator) of
/// them stay under; `None` for none.
fn share_point(values: &[f32], share: (usize, usize)) -> Option<f32> {
    let at = (values.len() * share.0 / share.1.max(1)).min(values.len().checked_sub(1)?);
    values.get(at).copied()
}

/// What an axis's scale was measured from.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AxisCalibration {
    /// Weighted mean cosine of the axis's works to where it points, each
    /// work included in that point. This is the scale's upper end: a
    /// book fits in full when it sits as close as the axis's own works.
    /// A small axis sets the bar high (with two works each is half of
    /// what it is measured against), so a few works do not make much of
    /// the catalog read as a full fit.
    pub own_inside: f32,
    /// Weighted mean cosine of the axis's works to where the axis points
    /// without that work.
    pub own_held_out: f32,
    /// How close a further book of the same kind can be expected to sit
    /// to the axis, from `own_held_out` and the number of works. An axis
    /// is kept only when this passes the cosine at which a book does not
    /// fit at all.
    #[serde(default)]
    pub own_expected: f32,
    /// The lowest held-out cosine among the axis's works.
    pub own_lowest: f32,
    /// How a background's books sit to the axis; `None` when the scale
    /// was measured from the taste's works alone, as every install's is.
    pub reference: Option<Spread>,
}

/// One axis of a profile.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProfileAxis {
    /// What identifies the axis within its profile and, while the work at
    /// its middle stays, across revisions: `ax_` and ten hex digits.
    pub id: String,
    /// What the axis's works have in common, for display.
    pub name: String,
    /// The work whose title `name` carries, when the axis is named after
    /// one work and not after what its works share. A reader who may not
    /// see that work is not shown the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_after: Option<String>,
    /// The works on the axis, heaviest first. Never cut: the profile is
    /// stored whole.
    pub members: Vec<ProfileMember>,
    /// Where the axis points: the weighted mean of its works' unit
    /// vectors when the profile was built. Not unit length.
    #[serde(with = "hex_vector")]
    pub centroid: Vec<f32>,
    /// The summed weight of the works behind `centroid`.
    pub mass: f64,
    /// The cosine at which a book fits the axis in full
    /// ([`AxisCalibration::own_inside`]).
    pub near: f32,
    /// The cosine at which a book does not fit the axis at all: the upper
    /// end of where the works of the taste's other interests sit, at most
    /// a fixed band below `near`.
    pub far: f32,
    /// How strong the evidence for the axis is beside the profile's other
    /// axes, above 0 and at most 1: the square root of its works' mean
    /// weight over that of the heaviest axis. A ranking reads it through
    /// [`ProfileAxis::pull`].
    pub strength: f32,
    /// What `near` and `far` were measured from.
    pub calibration: AxisCalibration,
    /// How much the person asked this axis to count, from
    /// [`IMPORTANCE_LEAST`] to [`IMPORTANCE_MOST`]; 1 unless a reader set
    /// it ([`SemanticProfile::weighing`]). It is this axis's alone: what
    /// is set for another axis does not change it. Never stored: it is
    /// the person's choice, not part of the derived profile or of its
    /// revision.
    #[serde(skip, default = "usual_importance")]
    pub importance: f32,
    /// Whether the axis is a new interest: every one of its works is
    /// among the taste's newest `NEW_SIGNALS` (20) signals, in a taste with
    /// at least as many works again older than those, and fewer than half
    /// of its works were already in the profile built before, outside its
    /// new interests ([`SemanticProfile::continuing`]). A work is among the
    /// newest signals when fewer than `NEW_SIGNALS` other works are at
    /// least as new, so a day many books were bought at once (an account
    /// linked) counts as old, not new. A taste with fewer dated works than
    /// that has none, and so does a profile built with none before it.
    /// My Taste marks it "new" until enough newer signals arrive. Left out
    /// of the stored text when false, so a profile without new interests
    /// reads and digests as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
}

/// The least a person's choice can make an axis count
/// ([`ProfileAxis::importance`]).
pub const IMPORTANCE_LEAST: f32 = 0.25;

/// The most a person's choice can make an axis count: a ranking's score
/// for similarity then reaches at most twice what the profile alone gives.
pub const IMPORTANCE_MOST: f32 = 2.0;

/// The [`ProfileAxis::importance`] of an axis nobody weighed.
fn usual_importance() -> f32 {
    1.0
}

impl ProfileAxis {
    /// The axis as a book is measured against it.
    #[must_use]
    pub fn scale(&self) -> AxisScale {
        AxisScale {
            centroid: self.centroid.clone(),
            near: self.near,
            far: self.far,
            strength: self.strength,
        }
    }

    /// What a ranking multiplies a book's fit on this axis by: half, and
    /// half of the axis's strength, so from above 0.5 to 1, times what the
    /// person asked of the axis.
    ///
    /// The strength alone let an axis of a few heavy works (wishes) take
    /// a whole shelf from an axis of many light ones (books only held in
    /// the library); without it a wish counted no more than a held book.
    /// What the person asked of the axis ([`Self::importance`]) multiplies
    /// that.
    /// Half of each ranked best of the rules measured
    /// (`docs/internals/taste-evaluation.md`).
    #[must_use]
    pub fn pull(&self) -> f32 {
        self.learned_pull() * self.importance.clamp(IMPORTANCE_LEAST, IMPORTANCE_MOST)
    }

    /// The pull the evidence alone gives the axis, from above 0.5 to 1:
    /// [`Self::pull`] before the person's importance.
    #[must_use]
    pub fn learned_pull(&self) -> f32 {
        0.5 + 0.5 * self.strength.clamp(0.0, 1.0)
    }

    /// The axis, the `at`th of its profile, as a row of books is shared by
    /// (`varied_order`).
    #[must_use]
    pub fn row_interest(&self, at: usize) -> RowInterest {
        RowInterest {
            axis: at,
            weight: self.mass * f64::from(self.importance.clamp(IMPORTANCE_LEAST, IMPORTANCE_MOST)),
            pull: self.pull(),
        }
    }

    /// How many works stand behind the axis.
    #[must_use]
    pub fn support(&self) -> usize {
        self.members.len()
    }

    /// How far the axis can be trusted as a lasting interest, from 0 to
    /// below 1: `n / (n + 2)` for `n` works counted by their weights (a
    /// work much lighter than the rest counts as less than one). Two
    /// equal works give 0.5 and eight give 0.8.
    ///
    /// It is told to the reader and not used to rank: lowering the fit of
    /// axes with few works was measured and ranked no better.
    #[must_use]
    pub fn confidence(&self) -> f32 {
        let squares: f64 = self
            .members
            .iter()
            .map(|member| member.weight * member.weight)
            .sum();
        if squares <= 0.0 {
            return 0.0;
        }
        let works = self.mass * self.mass / squares;
        narrow(works / (works + 2.0))
    }
}

/// Stores a vector as the hex of its little-endian `f32` bytes: exact, and
/// a third of the size of a list of decimal numbers.
mod hex_vector {
    use serde::{Deserialize, Deserializer, Serializer};

    /// Writes `vector` as hex.
    pub(super) fn serialize<S: Serializer>(vector: &[f32], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&hex::encode(crate::embed::vector_to_bytes(vector)))
    }

    /// Reads a vector from hex.
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<f32>, D::Error> {
        let text = String::deserialize(from)?;
        let bytes = hex::decode(text).map_err(serde::de::Error::custom)?;
        if bytes.len() % 4 != 0 {
            return Err(serde::de::Error::custom("a vector is whole f32s"));
        }
        Ok(crate::embed::bytes_to_vector(&bytes))
    }
}

/// Everything that decides what a vector means: two vectors are compared
/// only when all of it is the same.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileSpace {
    /// What made the vectors ([`VectorSpace::model`]).
    pub model: String,
    /// The model's digest of its weights, tokenizer and language packs.
    pub revision: String,
    /// The languages the model was loaded for; recorded, and covered by
    /// `revision`.
    pub packs: String,
    /// How a book's text is written and its vector made from the model's
    /// answers ([`EMBED_TEXT_FORMAT`]).
    pub text_format: u32,
}

impl ProfileSpace {
    /// The identity of `space` as this release embeds into it.
    #[must_use]
    pub fn of(space: &VectorSpace) -> Self {
        Self {
            model: space.model.clone(),
            revision: space.revision.clone(),
            packs: space.packs.clone(),
            text_format: EMBED_TEXT_FORMAT,
        }
    }

    /// Whether vectors this release reads from `space` are comparable
    /// with the profile's.
    #[must_use]
    pub fn is(&self, space: &VectorSpace) -> bool {
        self.model == space.model
            && self.revision == space.revision
            && self.text_format == EMBED_TEXT_FORMAT
    }
}

/// How many of a taste's seed works a profile could use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SeedCoverage {
    /// Seed works the taste offered, at most [`MAX_PROFILE_SEEDS`].
    pub wanted: usize,
    /// Those with a vector in the profile's space.
    pub with_vector: usize,
}

/// A subject's taste profile in one embedding space.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SemanticProfile {
    /// [`SEMANTIC_PROFILE_FORMAT`] when written.
    format: u32,
    /// What names this profile: a digest of everything below. The same
    /// seeds, vectors and release give the same revision on any
    /// database.
    pub revision: String,
    /// The space its vectors and scales belong to.
    pub space: ProfileSpace,
    /// [`CALIBRATION_VERSION`] when written.
    pub calibration_version: u32,
    /// The grouping version (`PROFILE_GROUPING`) when written; 0 for a
    /// profile written before profiles carried it.
    #[serde(default)]
    pub grouping: u32,
    /// The background the axes were measured against
    /// ([`Reference::id`]); `None` when the scales come from the taste's
    /// own works alone, as every install's do.
    pub reference: Option<String>,
    /// The axes, the one with the most weight first; empty when fewer
    /// than two seed works sit together. They are the taste's fine
    /// interests: what a ranking, search and My Taste read.
    pub axes: Vec<ProfileAxis>,
    /// The broad groups the axes are joined into, the one with the most
    /// weight first: what the taste radar draws. Empty when the profile
    /// has no more axes than a radar draws; each axis is then a group of
    /// its own ([`SemanticProfile::broad_groups`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ProfileGroup>,
    /// Seed works with a vector that are on no axis: nothing is known of
    /// what they are about, they sat alone, or the works they were
    /// grouped with do not sit closer to each other than unrelated books
    /// do. They are evidence of no leaning yet and score nothing.
    pub unplaced: Vec<ProfileMember>,
    /// How many seed works had a vector.
    pub seeds: SeedCoverage,
}

/// A broad group of a profile's axes: what the taste radar draws as one
/// spoke.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileGroup {
    /// What identifies the group while its heaviest axis keeps its id:
    /// `gr_` and ten hex digits, made from that axis's id. A group of one
    /// axis has the axis's id ([`SemanticProfile::broad_groups`]).
    pub id: String,
    /// What the group's works have in common, for display.
    pub name: String,
    /// The work whose title `name` carries, when the group is named after
    /// one work ([`ProfileAxis::named_after`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_after: Option<String>,
    /// The group's axes, as positions in [`SemanticProfile::axes`],
    /// heaviest first; never empty.
    pub axes: Vec<usize>,
}

/// Each weight's share of the heaviest, as the square root of the ratio,
/// so 1 for the heaviest and 0.5 for one a quarter as heavy. With no
/// weight at all every share is 0.
fn shares(masses: Vec<f64>) -> Vec<f32> {
    let heaviest = masses.iter().copied().fold(0.0_f64, f64::max);
    masses
        .into_iter()
        .map(|mass| {
            if heaviest > 0.0 {
                narrow((mass.max(0.0) / heaviest).sqrt())
            } else {
                0.0
            }
        })
        .collect()
}

/// The id of the broad group whose heaviest axis has the id `axis`.
fn group_id(axis: &str) -> String {
    let mut hex = hex::encode(Sha256::digest(axis.as_bytes()));
    hex.truncate(10);
    format!("gr_{hex}")
}

/// Where an axis's scale, measured from the taste's own works, ends at
/// the bottom: what fits it not at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Only the taste harness, a test, builds the floors an install does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ScaleFloor {
    /// Where the works of each of the taste's other interests sit, at
    /// their upper end, or `SEED_AXIS_BAND` below the axis's own band if
    /// that is higher: calibration 3.
    Others,
    /// As [`Self::Others`], without the works of sibling interests: one
    /// whose centre sits at least as close to the axis as a further book
    /// of the axis's kind is expected to. What an install uses.
    NotSiblings,
    /// The axis's own band alone: `SEED_AXIS_BAND` below halfway between
    /// its works and where a further book of their kind is expected.
    OwnBand,
}

/// Why a book has no fit to a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitUnavailable {
    /// The book's vector is of another space than the profile, or was
    /// made from text written another way.
    OtherSpace,
    /// The book's vector has another length than the profile's.
    OtherLength,
    /// The book is one of the taste's own works on an axis, and was
    /// embedded again since the profile was built: the axis still points
    /// where the earlier vector put it, so the work can be measured
    /// neither against the axis without itself nor as a book the axis
    /// does not know. The profile is to be built again.
    KnownWorkChanged,
}

/// A book placed on one axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisFit {
    /// The cosine of the book to where the axis points.
    pub closeness: f32,
    /// Where that lands on the axis's scale: 0 is no closer than books
    /// that do not fit, 1 as close as the axis's own. Little demonstrated
    /// similarity, not dislike, when low.
    pub fit: f32,
}

/// A book's semantic fit to a profile.
#[derive(Debug, Clone, PartialEq)]
pub struct BookFit {
    /// The book on each axis, in the profile's order.
    pub axes: Vec<AxisFit>,
    /// The fit to the taste as a whole: the largest of each axis's fit
    /// times its pull (as [`crate::taste_axes::taste_fit`] takes the best). What a ranking
    /// adds for similarity. From 0 to 1 for a profile as stored; up to
    /// [`IMPORTANCE_MOST`] where a person asked an axis to count for more.
    pub aggregate: f32,
    /// The position of the axis `aggregate` comes from: the one whose fit
    /// times pull is largest, the first of equals; `None` when the book
    /// fits no axis.
    pub ranked_by: Option<usize>,
}

impl BookFit {
    /// The position of the axis the book ranks by: the one its score
    /// comes from ([`Self::ranked_by`]), which a shelf shares its row by
    /// and an explanation names. With axes of different pull this is not
    /// always the axis of the largest raw fit ([`Self::closest_axis`]).
    #[must_use]
    pub fn best_axis(&self) -> Option<usize> {
        self.ranked_by
    }

    /// The position of the axis the book fits best before any pull, when
    /// it fits one at all; the first of equals.
    #[must_use]
    pub fn closest_axis(&self) -> Option<usize> {
        self.axes
            .iter()
            .enumerate()
            .filter(|(_, axis)| axis.fit > 0.0)
            .max_by(|a, b| a.1.fit.total_cmp(&b.1.fit).then(b.0.cmp(&a.0)))
            .map(|(at, _)| at)
    }

    /// The cosine to the axis the book fits best (by fit, then by
    /// cosine); `None` for a profile without axes.
    #[must_use]
    pub fn nearest(&self) -> Option<f32> {
        self.axes
            .iter()
            .max_by(|a, b| {
                a.fit
                    .total_cmp(&b.fit)
                    .then(a.closeness.total_cmp(&b.closeness))
            })
            .map(|axis| axis.closeness)
    }
}

/// `vector` scaled to length 1; `None` when it has no direction.
fn unit(vector: &[f32]) -> Option<Vec<f64>> {
    let norm = vector
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    (norm > 0.0 && norm.is_finite()).then(|| vector.iter().map(|x| f64::from(*x) / norm).collect())
}

/// The cosine of two vectors of one length, 0 when either has none.
fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let (na, nb) = (norm(a), norm(b));
    if na > 0.0 && nb > 0.0 {
        dot / (na * nb)
    } else {
        0.0
    }
}

/// A number within -1..=1 as an `f32`.
#[allow(clippy::cast_possible_truncation)]
fn narrow(x: f64) -> f32 {
    x.clamp(-1.0, 1.0) as f32
}

/// One group of seed works before it is an axis.
#[derive(Debug, Clone)]
pub struct AxisDraft<'a> {
    /// What names the group.
    pub name: String,
    /// The work whose title `name` carries, when the group is named after
    /// one work ("Like *title*") and not after what its works share.
    pub named_after: Option<String>,
    /// Its works with their vectors, in any order.
    pub members: Vec<(ProfileMember, &'a [f32])>,
}

/// One drafted axis measured: its sum of weighted unit vectors, their
/// weight, and its members' unit vectors.
struct Measured {
    /// The draft's name.
    name: String,
    /// The work the name carries the title of, if any.
    named_after: Option<String>,
    /// The members that have a direction, with their unit vectors.
    members: Vec<(ProfileMember, Vec<f64>)>,
    /// The weighted sum of the members' unit vectors.
    sum: Vec<f64>,
    /// The summed weight.
    mass: f64,
}

impl Measured {
    /// Measures `draft`; `None` when no member has a direction or a
    /// weight.
    fn of(draft: AxisDraft<'_>) -> Option<Self> {
        let mut members: Vec<(ProfileMember, Vec<f64>)> = Vec::new();
        let mut sum: Vec<f64> = Vec::new();
        let mut mass = 0.0_f64;
        for (member, vector) in draft.members {
            let Some(unit) = unit(vector) else { continue };
            if sum.is_empty() {
                sum = vec![0.0; unit.len()];
            }
            if unit.len() != sum.len() {
                continue;
            }
            let weight = member.weight.max(0.0);
            for (into, x) in sum.iter_mut().zip(&unit) {
                *into += weight * x;
            }
            mass += weight;
            members.push((member, unit));
        }
        (mass > 0.0).then_some(Self {
            name: draft.name,
            named_after: draft.named_after,
            members,
            sum,
            mass,
        })
    }

    /// The weighted mean cosine of the members to the group's point with
    /// each member in it, the same with each member taken out first, and
    /// the lowest of the latter.
    fn own(&self) -> (f32, f32, f32) {
        let mut inside = 0.0_f64;
        let mut held_out = 0.0_f64;
        let mut held_mass = 0.0_f64;
        let mut lowest = f64::INFINITY;
        for (member, unit) in &self.members {
            let weight = member.weight.max(0.0);
            inside += weight * cosine(&self.sum, unit);
            let rest: Vec<f64> = self
                .sum
                .iter()
                .zip(unit)
                .map(|(sum, x)| sum - weight * x)
                .collect();
            // A work that is all of the group's weight has nothing to be
            // held out against.
            if self.mass - weight > 1e-9 {
                let cosine = cosine(&rest, unit);
                held_out += weight * cosine;
                held_mass += weight;
                lowest = lowest.min(cosine);
            }
        }
        let inside = inside / self.mass;
        if held_mass > 0.0 {
            (narrow(inside), narrow(held_out / held_mass), narrow(lowest))
        } else {
            (narrow(inside), narrow(inside), narrow(inside))
        }
    }

    /// How close a further book of the group's kind can be expected to
    /// sit to the group's point, from the held-out mean `held_out`.
    ///
    /// A member held out is measured against the point of the others,
    /// one work fewer than the group has. That point is rougher than the
    /// group's own: with two works it is a single book. Taking the works
    /// as one shared direction with scatter of their own, the cosine `s`
    /// between two of them follows from the held-out mean `h` of a group
    /// of `n` works (`h = s / sqrt(s + (1 - s) / (n - 1))`), and the
    /// cosine of a new work to the point of all `n` is
    /// `s / sqrt(s + (1 - s) / n)`. `n` is the number of works their
    /// weights amount to (the summed weight squared over the summed
    /// squares), so one heavy work among light ones counts as few.
    fn expected(&self, held_out: f32) -> f32 {
        let squares: f64 = self
            .members
            .iter()
            .map(|(member, _)| member.weight.max(0.0).powi(2))
            .sum();
        let h = f64::from(held_out);
        if squares <= 0.0 || h <= 0.0 {
            return held_out;
        }
        let n = (self.mass * self.mass / squares).max(2.0);
        let less = 1.0 / (n - 1.0);
        let b = h * h * (1.0 - less);
        let s = (b + (b * b + 4.0 * h * h * less).sqrt()) / 2.0;
        let s = s.clamp(0.0, 1.0);
        let spread = (s + (1.0 - s) / n).sqrt();
        if spread > 0.0 {
            narrow(s / spread)
        } else {
            held_out
        }
    }

    /// The mean weight of the group's members.
    fn mean_weight(&self) -> f64 {
        // A count of works, far below 2^52.
        #[allow(clippy::cast_precision_loss)]
        let members = self.members.len() as f64;
        self.mass / members.max(1.0)
    }
}

impl SemanticProfile {
    /// A profile of `drafts` in `space`.
    ///
    /// Each draft becomes an axis with its scale. Without a `reference`,
    /// as on every install, every draft is kept and its scale ends at the
    /// higher of two points: the upper end of where the works of the
    /// taste's other interests sit, and `SEED_AXIS_BAND` (0.20) below
    /// halfway between its own works and where a further book of its kind
    /// is expected. A sibling interest, one whose centre sits as close to
    /// the axis as a further book of its kind is expected to, does not
    /// count among the other interests (`ScaleFloor::NotSiblings`): two
    /// interests split out of one kind of book must not make each other's
    /// books read as unrelated. With one, an axis
    /// whose own works, held out, sit no closer to it than the books of
    /// the background that do not fit is no axis, and its works go to the
    /// unplaced works.
    ///
    /// # Arguments
    ///
    /// * `space` - The space the vectors belong to.
    /// * `drafts` - The groups, the one with the most weight first.
    /// * `unplaced` - Seed works with a vector that are in no group.
    /// * `reference` - A background to measure against; `None` on an install.
    /// * `seeds` - How many seed works had a vector.
    #[must_use]
    pub fn assemble(
        space: &VectorSpace,
        drafts: Vec<AxisDraft<'_>>,
        unplaced: Vec<ProfileMember>,
        reference: Option<&Reference>,
        seeds: SeedCoverage,
    ) -> Self {
        Self::assemble_floored(
            space,
            drafts,
            unplaced,
            reference,
            seeds,
            ScaleFloor::NotSiblings,
        )
    }

    /// [`Self::assemble`] with each axis's scale ending at `floor` when
    /// there is no `reference`, so the taste harness can compare floors.
    pub(crate) fn assemble_floored(
        space: &VectorSpace,
        drafts: Vec<AxisDraft<'_>>,
        mut unplaced: Vec<ProfileMember>,
        reference: Option<&Reference>,
        seeds: SeedCoverage,
        floor: ScaleFloor,
    ) -> Self {
        let measured: Vec<Measured> = drafts.into_iter().filter_map(Measured::of).collect();
        let mut kept: Vec<(&Measured, AxisCalibration, f32)> = Vec::new();
        for (at, group) in measured.iter().enumerate() {
            let own = group.own();
            // The scale's upper end is where the axis's own works sit, each
            // counted in it. Whether the works are a leaning at all is
            // judged by where a further book of their kind would sit.
            let near = own.0;
            let expected = group.expected(own.1);
            let spread = reference.and_then(|reference| {
                Spread::of(
                    reference
                        .vectors
                        .iter()
                        .filter(|vector| vector.len() == group.sum.len())
                        .filter_map(|vector| unit(vector))
                        .map(|unit| narrow(cosine(&group.sum, &unit)))
                        .collect(),
                )
            });
            let far = match reference {
                Some(reference) => {
                    let mut cosines: Vec<f32> = reference
                        .vectors
                        .iter()
                        .filter(|vector| vector.len() == group.sum.len())
                        .filter_map(|vector| unit(vector))
                        .map(|unit| narrow(cosine(&group.sum, &unit)))
                        .collect();
                    cosines.sort_by(f32::total_cmp);
                    let Some(far) = share_point(&cosines, REFERENCE_FAR_SHARE) else {
                        continue;
                    };
                    if expected <= far {
                        // No closer to each other than unrelated books.
                        unplaced.extend(group.members.iter().map(|(member, _)| member.clone()));
                        continue;
                    }
                    far
                }
                None => {
                    // Where the works of the taste's other interests sit
                    // on this axis, at their upper end: books of another
                    // kind that the person is known to like.
                    // A sibling's centre reads as a further book of this
                    // axis's own kind.
                    let counted = |other: &Measured| match floor {
                        ScaleFloor::Others => true,
                        ScaleFloor::NotSiblings => {
                            narrow(cosine(&group.sum, &other.sum)) < expected
                        }
                        ScaleFloor::OwnBand => false,
                    };
                    let mut cosines: Vec<f32> = measured
                        .iter()
                        .enumerate()
                        .filter(|(other, measured)| *other != at && counted(measured))
                        .flat_map(|(_, other)| &other.members)
                        .filter(|(_, unit)| unit.len() == group.sum.len())
                        .map(|(_, unit)| narrow(cosine(&group.sum, unit)))
                        .collect();
                    cosines.sort_by(f32::total_cmp);
                    // The lower end is at least `SEED_AXIS_BAND` below
                    // halfway between the axis's own works and where a
                    // further book of their kind is expected. A small
                    // axis's own works sit far above any further book, and
                    // a band measured from the works alone left most books
                    // of the axis's own kind reading as unrelated. Measured
                    // on the evaluation's tastes (`taste_eval`): books of
                    // the taste's kinds read as similar 53 in 100 against
                    // 41, books of another kind 3 in 100 against 1, and the
                    // ten best are as relevant (NDCG 0.965 against 0.967).
                    // Lowering the upper end instead ordered worse (0.954).
                    let widest = f32::midpoint(expected.min(near), near) - SEED_AXIS_BAND;
                    share_point(&cosines, REFERENCE_FAR_SHARE).map_or(widest, |far| far.max(widest))
                }
            };
            kept.push((
                group,
                AxisCalibration {
                    own_inside: own.0,
                    own_held_out: own.1,
                    own_expected: expected,
                    own_lowest: own.2,
                    reference: spread,
                },
                far.min(near - AXIS_MIN_BAND),
            ));
        }
        let heaviest = kept
            .iter()
            .map(|(group, ..)| group.mean_weight())
            .fold(0.0_f64, f64::max);
        let mut taken: Vec<String> = Vec::new();
        // Each kept group's works with their directions, to see which
        // other axes a work is near once the axes are measured.
        let directions: Vec<Vec<(String, Vec<f32>)>> = kept
            .iter()
            .map(|(group, ..)| {
                group
                    .members
                    .iter()
                    .map(|(member, unit)| {
                        (
                            member.work_id.clone(),
                            unit.iter().map(|x| narrow(*x)).collect(),
                        )
                    })
                    .collect()
            })
            .collect();
        let mut axes: Vec<ProfileAxis> = kept
            .into_iter()
            .map(|(group, calibration, far)| {
                // The member nearest where the group points names the id.
                let middle = group
                    .members
                    .iter()
                    .max_by(|a, b| {
                        cosine(&group.sum, &a.1)
                            .total_cmp(&cosine(&group.sum, &b.1))
                            .then_with(|| b.0.work_id.cmp(&a.0.work_id))
                    })
                    .map_or("", |(member, _)| member.work_id.as_str());
                let mut id = axis_id(middle, 0);
                let mut nth = 0_u32;
                while taken.contains(&id) {
                    nth += 1;
                    id = axis_id(middle, nth);
                }
                taken.push(id.clone());
                let mut members: Vec<ProfileMember> = group
                    .members
                    .iter()
                    .map(|(member, _)| member.clone())
                    .collect();
                members.sort_by(|a, b| {
                    b.weight
                        .total_cmp(&a.weight)
                        .then_with(|| a.work_id.cmp(&b.work_id))
                });
                let strength = if heaviest > 0.0 {
                    narrow((group.mean_weight() / heaviest).sqrt())
                } else {
                    1.0
                };
                ProfileAxis {
                    id,
                    name: group.name.clone(),
                    named_after: group.named_after.clone(),
                    members,
                    centroid: group.sum.iter().map(|x| narrow(x / group.mass)).collect(),
                    mass: group.mass,
                    near: calibration.own_inside,
                    far,
                    strength,
                    calibration,
                    new: false,
                    importance: 1.0,
                }
            })
            .collect();
        let scales: Vec<AxisScale> = axes.iter().map(ProfileAxis::scale).collect();
        for (at, axis) in axes.iter_mut().enumerate() {
            for member in &mut axis.members {
                let Some((_, direction)) = directions[at]
                    .iter()
                    .find(|(work, _)| *work == member.work_id)
                else {
                    continue;
                };
                member.also = scales
                    .iter()
                    .enumerate()
                    .filter(|(other, scale)| {
                        *other != at
                            && scale
                                .closeness(direction)
                                .is_some_and(|closeness| scale.fit(closeness) >= ALSO_NEAR_FIT)
                    })
                    .map(|(other, _)| other)
                    .collect();
            }
        }
        unplaced.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.work_id.cmp(&b.work_id))
        });
        let mut profile = Self {
            format: SEMANTIC_PROFILE_FORMAT,
            revision: String::new(),
            space: ProfileSpace::of(space),
            calibration_version: CALIBRATION_VERSION,
            grouping: PROFILE_GROUPING,
            reference: reference.map(|reference| reference.id.clone()),
            axes,
            groups: Vec::new(),
            unplaced,
            seeds,
        };
        profile.revision = profile.digest();
        profile
    }

    /// The broad groups a radar draws: [`Self::groups`], or each axis a
    /// group of its own (with the axis's id and name) when the profile
    /// has no more axes than a radar draws.
    #[must_use]
    pub fn broad_groups(&self) -> Vec<ProfileGroup> {
        if !self.groups.is_empty() {
            return self.groups.clone();
        }
        self.axes
            .iter()
            .enumerate()
            .map(|(at, axis)| ProfileGroup {
                id: axis.id.clone(),
                name: axis.name.clone(),
                named_after: axis.named_after.clone(),
                axes: vec![at],
            })
            .collect()
    }

    /// How much of the taste each axis carries, in the order of
    /// [`Self::axes`], 0 to 1: the square root of its weight (the sum of
    /// its works' weights, [`ProfileAxis::mass`]) over the heaviest
    /// axis's, so 1 for the heaviest. Unlike [`ProfileAxis::strength`],
    /// which is how much each of its works weighs on average, it grows
    /// with the axis's works: nine wished books do not outweigh two
    /// hundred on the shelves.
    #[must_use]
    pub fn axis_shares(&self) -> Vec<f32> {
        shares(self.axes.iter().map(|axis| axis.mass).collect())
    }

    /// [`Self::axis_shares`] for broad groups: each group's weight is the
    /// sum of its axes', over the heaviest group's.
    ///
    /// # Arguments
    ///
    /// * `groups` - The groups, as [`Self::broad_groups`] gives them.
    ///
    /// # Returns
    ///
    /// One share per group, in the order of `groups`.
    #[must_use]
    pub fn group_shares(&self, groups: &[ProfileGroup]) -> Vec<f32> {
        shares(
            groups
                .iter()
                .map(|group| {
                    group
                        .axes
                        .iter()
                        .filter_map(|at| self.axes.get(*at))
                        .map(|axis| axis.mass)
                        .sum()
                })
                .collect(),
        )
    }

    /// The profile with its axes joined into broad groups when it has
    /// more than a radar draws ([`broad_split`] on where they point),
    /// each group named by `name` from its axes' positions.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of each group and the work it is named after,
    ///   given each group's axes as positions in [`Self::axes`], heaviest
    ///   first.
    fn grouped(
        mut self,
        name: impl FnOnce(&[Vec<usize>]) -> Vec<(String, Option<String>)>,
    ) -> Self {
        self.groups = Vec::new();
        if self.axes.len() > MAX_TASTE_AXES {
            let centres: Vec<Vec<f32>> = self.axes.iter().map(|a| a.centroid.clone()).collect();
            let masses: Vec<f64> = self.axes.iter().map(|a| a.mass).collect();
            let split = broad_split(&centres, &masses);
            let count = split.iter().copied().max().map_or(0, |most| most + 1);
            let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
            for (at, label) in split.iter().enumerate() {
                members[*label].push(at);
            }
            members.retain(|axes| !axes.is_empty());
            let mass = |axes: &Vec<usize>| axes.iter().map(|at| self.axes[*at].mass).sum::<f64>();
            // The axes are heaviest first already; so are the groups.
            members.sort_by(|a, b| mass(b).total_cmp(&mass(a)));
            let names = name(&members);
            self.groups = members
                .into_iter()
                .zip(names)
                .map(|(axes, (name, named_after))| ProfileGroup {
                    id: group_id(&self.axes[axes[0]].id),
                    name,
                    named_after,
                    axes,
                })
                .collect();
        }
        self.revision = self.digest();
        self
    }

    /// A profile without axes in `space`: what a taste with too few works
    /// stores, so a reader can tell "no axes here" from "not built yet".
    #[must_use]
    pub fn empty(space: &VectorSpace, seeds: SeedCoverage) -> Self {
        Self::assemble(space, Vec::new(), Vec::new(), None, seeds)
    }

    /// A profile whose axes are given outright, for tests of what reads
    /// one: each axis as where it points, the cosines at which a book fits
    /// in full and not at all, and its strength.
    #[cfg(test)]
    pub(crate) fn measured(space: &VectorSpace, axes: &[(&[f32], f32, f32, f32)]) -> Self {
        let mut profile = Self::empty(space, SeedCoverage::default());
        profile.axes = axes
            .iter()
            .enumerate()
            .map(|(at, (centroid, near, far, strength))| ProfileAxis {
                id: format!("ax_{at}"),
                name: format!("Axis {at}"),
                named_after: None,
                members: Vec::new(),
                centroid: centroid.to_vec(),
                mass: 0.0,
                near: *near,
                far: *far,
                strength: *strength,
                calibration: AxisCalibration {
                    own_inside: *near,
                    own_held_out: *near,
                    own_expected: *near,
                    own_lowest: *near,
                    reference: None,
                },
                importance: 1.0,
                new: false,
            })
            .collect();
        profile.revision = profile.digest();
        profile
    }

    /// The digest that names the profile: the first 16 hex digits of the
    /// SHA-256 of its JSON with an empty revision.
    fn digest(&self) -> String {
        let mut unnamed = self.clone();
        unnamed.revision = String::new();
        let json = serde_json::to_string(&unnamed).unwrap_or_default();
        let mut digest = hex::encode(Sha256::digest(json.as_bytes()));
        digest.truncate(16);
        digest
    }

    /// The profile with each axis counting as the person asked.
    ///
    /// `factor` gives what the person chose for an axis id (1 when they
    /// chose nothing). Each axis takes its own factor, kept within
    /// [`IMPORTANCE_LEAST`] and [`IMPORTANCE_MOST`]: a choice for one axis
    /// changes that axis alone, and a person with one axis can still make
    /// it count for more or less beside the other things a ranking
    /// weighs. A ranking's score for similarity can then pass 1. The
    /// revision stays: the stored profile is the same one, and the
    /// person's choices have their own revision.
    ///
    /// # Arguments
    ///
    /// * `factor` - An axis id's factor; a value that is not above 0
    ///   counts as 1.
    #[must_use]
    pub fn weighing(mut self, factor: impl Fn(&str) -> f32) -> Self {
        for axis in &mut self.axes {
            axis.importance = Some(factor(&axis.id))
                .filter(|chosen| *chosen > 0.0)
                .unwrap_or(1.0)
                .clamp(IMPORTANCE_LEAST, IMPORTANCE_MOST);
        }
        self
    }

    /// The profile with each axis counting as `choices` say
    /// ([`Self::weighing`] with each choice's
    /// [`bookclerk_library::TasteImportance::factor`]): what every
    /// personalized ranking reads, on shelves and in search alike.
    #[must_use]
    pub fn weighing_choices(self, choices: &bookclerk_library::TasteChoices) -> Self {
        self.weighing(|axis| {
            choices
                .axis(axis)
                .map_or(1.0, |choice| choice.importance.factor())
        })
    }

    /// Gives each axis the id of the axis of `previous` it continues, and
    /// unmarks as new an axis at least half of whose works `previous`
    /// already had outside its new axes, so
    /// what a person set for an axis (a name, how much it counts) and
    /// what a reader remembers of it stay with it when the profile is
    /// built again.
    ///
    /// An axis continues an earlier axis made of mostly the same works,
    /// counted once each whatever they weigh, or one it grew out of or
    /// shrank from while pointing the same way (`same_interest`). Of all
    /// the ways to pair the axes, the one whose pairs are most alike in
    /// all is taken, and an earlier id is given once. An axis that
    /// continues none is new: it takes the id of its middle work, changed
    /// when a carried id took it. An id is only born from a work; from
    /// then on it is carried, so it stays when the middle work changes or
    /// leaves. An axis that goes away and comes back with the same middle
    /// work has its old id again; the choices for it were kept. The
    /// revision follows.
    #[must_use]
    pub fn continuing(mut self, previous: &Self) -> Self {
        // How far each new axis continues each earlier one; 0 when it
        // does not.
        let comparable = self.space == previous.space;
        let likeness: Vec<Vec<f64>> = self
            .axes
            .iter()
            .map(|axis| {
                previous
                    .axes
                    .iter()
                    .map(|earlier| same_interest(axis, earlier, comparable))
                    .collect()
            })
            .collect();
        let carried: BTreeMap<usize, String> = best_matching(&likeness)
            .into_iter()
            .map(|(at, earlier_at)| (at, previous.axes[earlier_at].id.clone()))
            .collect();
        // An interest at least half of whose works the profile before
        // already had, in interests that were not new or in none, goes on
        // from them and is not new: works of an old interest that happen
        // to be among the newest (listened to again, or split off it), or
        // one new work paired with an old one, do not make it new.
        let old_works: std::collections::BTreeSet<&str> = previous
            .axes
            .iter()
            .filter(|earlier| !earlier.new)
            .flat_map(|earlier| earlier.members.iter())
            .chain(&previous.unplaced)
            .map(|m| m.work_id.as_str())
            .collect();
        for axis in &mut self.axes {
            let from_old = axis
                .members
                .iter()
                .filter(|m| old_works.contains(m.work_id.as_str()))
                .count()
                * 2
                >= axis.members.len();
            if from_old {
                axis.new = false;
            }
        }
        let mut taken: Vec<String> = carried.values().cloned().collect();
        for (at, axis) in self.axes.iter_mut().enumerate() {
            if let Some(id) = carried.get(&at) {
                axis.id.clone_from(id);
                continue;
            }
            let mut nth = 0_u32;
            let own = axis.id.clone();
            while taken.contains(&axis.id) {
                nth += 1;
                axis.id = axis_id(&own, nth);
            }
            taken.push(axis.id.clone());
        }
        for group in &mut self.groups {
            if let Some(heaviest) = group.axes.first().and_then(|at| self.axes.get(*at)) {
                group.id = group_id(&heaviest.id);
            }
        }
        self.revision = self.digest();
        self
    }

    /// The profile with no axis marked new, its revision computed again
    /// for what it now holds: a taste's first profile, which has no
    /// profile before it to tell a new interest from an old one by.
    #[must_use]
    pub(crate) fn without_new(mut self) -> Self {
        for axis in &mut self.axes {
            axis.new = false;
        }
        self.revision = self.digest();
        self
    }

    /// Whether the axes were measured against a background of books, as
    /// only the evaluation harness does.
    #[must_use]
    pub fn has_background(&self) -> bool {
        self.reference.is_some()
    }

    /// Whether at least half of the taste's seed works had a vector when
    /// the profile was built. One built while the library was still
    /// being embedded is built again.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.seeds.with_vector * 2 >= self.seeds.wanted
    }

    /// Whether this release groups works as the profile was grouped. One
    /// grouped another way still serves a ranking, but is built again.
    #[must_use]
    pub fn is_current_grouping(&self) -> bool {
        self.grouping == PROFILE_GROUPING
    }

    /// Whether this release can measure vectors of `space` against the
    /// profile.
    #[must_use]
    pub fn serves(&self, space: &VectorSpace) -> bool {
        self.space.is(space) && self.calibration_version == CALIBRATION_VERSION
    }

    /// The profile as JSON. Never cut: it is stored whole or not at all.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error.
    pub fn encode(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }

    /// Reads a stored profile; `None` when it is not this release's
    /// format, or its revision is not the digest of its content (a
    /// profile cut or changed after it was written).
    ///
    /// The digest is checked on the stored text, not on the profile read
    /// from it: a number read from JSON and written again is not always
    /// the same digits (`227.42857142857162` comes back as
    /// `227.4285714285716`), so a digest of the re-encoded profile would
    /// refuse a profile nobody changed.
    #[must_use]
    pub fn decode(json: &str) -> Option<Self> {
        serde_json::from_str::<Self>(json)
            .ok()
            .filter(|profile| profile.format == SEMANTIC_PROFILE_FORMAT)
            .filter(|profile| Self::names(json, &profile.revision))
    }

    /// Whether `revision` is the digest of the profile text `json` as it
    /// was written: of `json` with its revision emptied
    /// ([`Self::digest`]).
    fn names(json: &str, revision: &str) -> bool {
        let named = format!("\"revision\":\"{revision}\"");
        // The space carries a revision of its own under the same key; the
        // profile's is the one whose emptying gives the digest.
        json.match_indices(&named).any(|(at, _)| {
            let mut hasher = Sha256::new();
            hasher.update(&json.as_bytes()[..at]);
            hasher.update(b"\"revision\":\"\"");
            hasher.update(&json.as_bytes()[at + named.len()..]);
            let mut digest = hex::encode(hasher.finalize());
            digest.truncate(16);
            digest == revision
        })
    }

    /// The fit of a book that is not one of the taste's own works.
    ///
    /// # Arguments
    ///
    /// * `space` - The space `vector` belongs to.
    /// * `vector` - The book's vector.
    ///
    /// # Errors
    ///
    /// Returns [`FitUnavailable`] when the vector cannot be compared with
    /// the profile's. That is never a fit of 0.
    pub fn fit(
        &self,
        space: &VectorSpace,
        vector: &[f32],
    ) -> std::result::Result<BookFit, FitUnavailable> {
        self.fit_of(space, vector, None)
    }

    /// The fit of a library work, which may be one of the taste's own.
    ///
    /// A work on an axis is part of where that axis points, so it would
    /// sit closer to it than any other book could. It is measured
    /// against the axis without itself instead: the fit says how well
    /// the work goes with the person's other works on that axis.
    ///
    /// The work is found by its work id, the library's identity for it
    /// whatever edition or store listing it is reached through: a caller
    /// that knows the work passes its id and the work's own vector, never
    /// one made from a listing's text, so one work has one fit. Its share
    /// is taken out only when `vector` is the one the profile was built
    /// with ([`ProfileMember::built_with`]): what is in the axis is that
    /// vector, and taking another one out would move the axis somewhere
    /// no work put it.
    ///
    /// A work on an axis that was embedded again since the build has no
    /// fit until the profile is built again
    /// ([`FitUnavailable::KnownWorkChanged`]). Measured as any other
    /// book, it would be compared with an axis its own earlier vector is
    /// still part of, which reads as a closer fit than it has. Its
    /// changed vector moves the catalog's input revision, so the next
    /// build takes it in; the caller shows the taste as being rebuilt
    /// and asks for that build. A work the profile left unplaced is on no
    /// axis and is measured as any book.
    ///
    /// # Errors
    ///
    /// Returns [`FitUnavailable`] when the vector cannot be compared with
    /// the profile's, or the work's vector is not the one its axis was
    /// built with.
    pub fn fit_known(
        &self,
        space: &VectorSpace,
        vector: &[f32],
        work_id: &str,
    ) -> std::result::Result<BookFit, FitUnavailable> {
        self.fit_of(space, vector, Some((work_id, vector_stamp(vector), vector)))
    }

    /// [`Self::fit_known`] for a caller that holds the work's vector in
    /// another form than it is stored in (scaled to unit length, say):
    /// `stamp` is the [`vector_stamp`] of the vector as stored, which is
    /// what a member's [`ProfileMember::built_with`] is compared with.
    /// Scaling a vector does not change its fit.
    ///
    /// # Errors
    ///
    /// As [`Self::fit_known`].
    pub fn fit_known_stamped(
        &self,
        space: &VectorSpace,
        vector: &[f32],
        work_id: &str,
        stamp: &str,
    ) -> std::result::Result<BookFit, FitUnavailable> {
        self.fit_of(space, vector, Some((work_id, stamp.to_string(), vector)))
    }

    /// The fit of a library work the library knows by little more than
    /// its title, read from a store listing's text instead: `listing` is
    /// what is measured, while the work is found in the profile by its id
    /// and its own vector (`built`, stored with `stamp`), as
    /// [`Self::fit_known_stamped`] finds it.
    ///
    /// The share a member has of its axis is that of `built`, so `built`
    /// is what is taken out of the axis before `listing` is measured
    /// against the rest: taking `listing` out would move the axis where
    /// no work put it.
    ///
    /// # Errors
    ///
    /// As [`Self::fit_known`]: a work on an axis whose vector was
    /// embedded again since the build has no fit until the profile is
    /// built again.
    pub fn fit_known_by_listing(
        &self,
        space: &VectorSpace,
        listing: &[f32],
        work_id: &str,
        built: &[f32],
        stamp: &str,
    ) -> std::result::Result<BookFit, FitUnavailable> {
        if built.len() != listing.len() {
            return Err(FitUnavailable::OtherLength);
        }
        self.fit_of(space, listing, Some((work_id, stamp.to_string(), built)))
    }

    /// The fit of `vector`, measured without the share of the axis that
    /// `known` (a work id, the stamp of its stored vector and that vector)
    /// has.
    fn fit_of(
        &self,
        space: &VectorSpace,
        vector: &[f32],
        known: Option<(&str, String, &[f32])>,
    ) -> std::result::Result<BookFit, FitUnavailable> {
        if !self.serves(space) {
            return Err(FitUnavailable::OtherSpace);
        }
        if self
            .axes
            .iter()
            .any(|axis| axis.centroid.len() != vector.len())
        {
            return Err(FitUnavailable::OtherLength);
        }
        let book = unit(vector);
        let (known, stamp, built) = match known {
            Some((id, stamp, built)) => (Some(id), Some(stamp), unit(built)),
            None => (None, None, None),
        };
        let changed = known.is_some_and(|id| {
            self.axes
                .iter()
                .flat_map(|axis| axis.members.iter())
                .any(|member| {
                    member.work_id == id
                        && member.built_with.is_some()
                        && member.built_with != stamp
                })
        });
        if changed {
            return Err(FitUnavailable::KnownWorkChanged);
        }
        let axes: Vec<AxisFit> = self
            .axes
            .iter()
            .map(|axis| {
                let weight = known.and_then(|id| {
                    axis.members
                        .iter()
                        .find(|member| member.work_id == id)
                        .filter(|member| member.built_with.is_none() || member.built_with == stamp)
                        .map(|member| member.weight.max(0.0))
                });
                let closeness = match (weight, &book, &built) {
                    (Some(weight), Some(book), Some(built)) if axis.mass - weight > 1e-9 => {
                        let rest: Vec<f64> = axis
                            .centroid
                            .iter()
                            .zip(built)
                            .map(|(mean, x)| f64::from(*mean) * axis.mass - weight * x)
                            .collect();
                        narrow(cosine(&rest, book))
                    }
                    _ => crate::embed::cosine(&axis.centroid, vector),
                };
                AxisFit {
                    closeness,
                    fit: axis.scale().fit(closeness),
                }
            })
            .collect();
        let pulled: Vec<f32> = axes
            .iter()
            .zip(&self.axes)
            .map(|(fit, axis)| fit.fit * axis.pull())
            .collect();
        // The best axis, as `taste_fit` takes it; a person's "more" may
        // carry it past 1.
        let aggregate = pulled
            .iter()
            .copied()
            .filter(|pulled| pulled.is_finite())
            .fold(0.0_f32, f32::max)
            .clamp(0.0, IMPORTANCE_MOST);
        let ranked_by = pulled
            .iter()
            .enumerate()
            .filter(|(_, pulled)| **pulled > 0.0)
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(&a.0)))
            .map(|(at, _)| at);
        Ok(BookFit {
            axes,
            aggregate,
            ranked_by,
        })
    }
}

/// The interest a ranked book stands for in a row (`varied_order`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowInterest {
    /// The position of the interest in its profile's axes.
    pub axis: usize,
    /// How much of the taste the interest is: the summed weight of its
    /// works, which the radar draws its size by, times what the person
    /// asked of it. Only its size beside the other interests' matters.
    pub weight: f64,
    /// What the book's score was multiplied by for the interest
    /// ([`ProfileAxis::pull`]).
    pub pull: f32,
}

/// The order of a row of books ranked by fit so that each interest of the
/// taste has about as much of it as it has of the taste.
///
/// Every place goes to the interest furthest behind its part of the row
/// (its weight over twice the places it has, and one), and there to its
/// best book left. Only interests whose best book left fits nearly as well
/// as the best of them take part: a book that fits much worse is never
/// moved up for variety. That is judged before the pull, which already
/// tells interests of heavy works from interests of light ones: judged
/// after it, a few wishes filled a row on their own.
///
/// The first `screen` places are only for books that are `fresh`, while any
/// are left. They count for their interests, so the row as a whole keeps
/// its parts.
///
/// # Arguments
///
/// * `ranked` - The books best first: each one's score and the interest it
///   ranks by ([`BookFit::best_axis`]), `None` for a book that fits none,
///   which keeps its place among the others.
/// * `row` - How many places are shared out: those seen first.
/// * `screen` - How many places are for fresh books only.
/// * `fresh` - Whether the book at a position of `ranked` is one, such as a
///   book no earlier row opens with.
///
/// # Returns
///
/// Positions in `ranked`, each once, in the order to show them. Books
/// past the first `row` places follow in their ranked order.
#[must_use]
pub fn varied_order(
    ranked: &[(f32, Option<RowInterest>)],
    row: usize,
    screen: usize,
    fresh: impl Fn(usize) -> bool,
) -> Vec<usize> {
    varied_order_near(ranked, row, VARIETY_SHARE, screen, fresh)
}

/// [`varied_order`], a book taking part from `near` of the best fit left.
pub(crate) fn varied_order_near(
    ranked: &[(f32, Option<RowInterest>)],
    row: usize,
    near: f32,
    screen: usize,
    fresh: impl Fn(usize) -> bool,
) -> Vec<usize> {
    /// The books of one interest and the places it has.
    struct Part {
        /// The interest's weight.
        weight: f64,
        /// Its books, best first: position and fit before the pull.
        books: Vec<(usize, f32)>,
        /// Twice the places it has, and one.
        divisor: f64,
    }
    let mut parts: BTreeMap<usize, Part> = BTreeMap::new();
    let mut plain: Vec<usize> = Vec::new();
    for (at, (score, interest)) in ranked.iter().enumerate() {
        let Some(interest) = interest else {
            plain.push(at);
            continue;
        };
        parts
            .entry(interest.axis)
            .or_insert_with(|| Part {
                weight: interest.weight,
                books: Vec::new(),
                divisor: 1.0,
            })
            .books
            .push((at, score / interest.pull.max(f32::MIN_POSITIVE)));
    }
    let row = row.min(ranked.len());
    let mut order: Vec<usize> = Vec::with_capacity(ranked.len());
    let mut placed = vec![false; ranked.len()];
    let mut opening = screen > 0;
    while order.len() < row {
        opening = opening && order.len() < screen;
        let open = |at: usize| !placed[at] && (!opening || fresh(at));
        // The best book left of each interest.
        let heads: Vec<(usize, usize, f32)> = parts
            .iter()
            .filter_map(|(axis, part)| {
                let (at, fit) = part.books.iter().find(|(at, _)| open(*at))?;
                Some((*axis, *at, *fit))
            })
            .collect();
        let best = heads.iter().map(|head| head.2).fold(0.0_f32, f32::max);
        // A book on no interest goes where it ranks: before the rest once
        // it is ahead of every one of them.
        let ahead = plain
            .iter()
            .copied()
            .find(|at| open(*at))
            .filter(|at| heads.iter().all(|head| at < &head.1));
        let next = ahead.or_else(|| {
            heads
                .iter()
                .filter(|(_, _, fit)| *fit >= near * best)
                .filter_map(|(axis, at, _)| {
                    let part = parts.get(axis)?;
                    Some((part.weight / part.divisor, *at))
                })
                // Of interests equally behind, the one whose book ranks first.
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
                .map(|(_, at)| at)
        });
        let Some(at) = next else {
            if opening {
                // No fresh book is left: the rest of the row is for all.
                opening = false;
                continue;
            }
            break;
        };
        if let Some(part) = ranked[at].1.and_then(|on| parts.get_mut(&on.axis)) {
            part.divisor += 2.0;
        }
        placed[at] = true;
        order.push(at);
    }
    order.extend((0..ranked.len()).filter(|at| !placed[*at]));
    order
}

/// How far `axis` continues `earlier`, from 0 (it does not) to 1 (the
/// same works).
///
/// The works are counted once each: a work that went from only held to
/// finished is the same work, so a taste whose weights all changed keeps
/// its axes. Two axes are the same interest when at least
/// [`SAME_AXIS_SHARE`] of the works of either are in both. An axis that
/// grew or shrank past that is still the same when the smaller one is
/// mostly inside the other ([`GROWN_AXIS_SHARE`], and two works at least)
/// and, where the two profiles are of one space (`comparable`), their
/// centroids point the same way: shared works alone must not hand a
/// person's choice for one interest to another.
fn same_interest(axis: &ProfileAxis, earlier: &ProfileAxis, comparable: bool) -> f64 {
    let ours: std::collections::BTreeSet<&str> = axis
        .members
        .iter()
        .map(|member| member.work_id.as_str())
        .collect();
    let theirs: std::collections::BTreeSet<&str> = earlier
        .members
        .iter()
        .map(|member| member.work_id.as_str())
        .collect();
    let shared = ours.intersection(&theirs).count();
    let either = ours.union(&theirs).count();
    let smaller = ours.len().min(theirs.len());
    if shared == 0 || either == 0 || smaller == 0 {
        return 0.0;
    }
    let ratio = |part: usize, whole: usize| {
        f64::from(u32::try_from(part).unwrap_or(u32::MAX))
            / f64::from(u32::try_from(whole).unwrap_or(u32::MAX))
    };
    let overlap = ratio(shared, either);
    if overlap >= SAME_AXIS_SHARE {
        return overlap;
    }
    let inside = ratio(shared, smaller);
    let same_way = comparable
        && axis.centroid.len() == earlier.centroid.len()
        && crate::embed::cosine(&axis.centroid, &earlier.centroid) >= SAME_AXIS_DIRECTION;
    if shared >= 2 && inside >= GROWN_AXIS_SHARE && same_way {
        overlap
    } else {
        0.0
    }
}

/// The pairing of rows with columns that makes the summed `likeness` of
/// the pairs largest, each row and column used once and only pairs above
/// 0 made, in row order.
///
/// A profile has up to [`crate::MAX_FINE_INTERESTS`] axes, too many to
/// try every pairing, so the assignment is solved outright (the Hungarian
/// method, `O(n³)`): a pair of likeness 0 costs nothing and is dropped
/// afterwards.
fn best_matching(likeness: &[Vec<f64>]) -> Vec<(usize, usize)> {
    let rows = likeness.len();
    let columns = likeness.iter().map(Vec::len).max().unwrap_or(0);
    let n = rows.max(columns);
    // The likeness of a pair, 0 outside the table or when not above 0.
    let like = |row: usize, column: usize| {
        likeness
            .get(row)
            .and_then(|of_row| of_row.get(column))
            .copied()
            .filter(|like| *like > 0.0)
            .unwrap_or(0.0)
    };
    // Positions from 1; 0 is the method's free start. `row_of[c]` is the
    // row column `c` is given to.
    let mut row_potential = vec![0.0_f64; n + 1];
    let mut column_potential = vec![0.0_f64; n + 1];
    let mut row_of = vec![0_usize; n + 1];
    let mut came_from = vec![0_usize; n + 1];
    for row in 1..=n {
        row_of[0] = row;
        let mut column = 0_usize;
        let mut least = vec![f64::INFINITY; n + 1];
        let mut visited = vec![false; n + 1];
        loop {
            visited[column] = true;
            let from = row_of[column];
            let mut step = f64::INFINITY;
            let mut next = 0_usize;
            for to in 1..=n {
                if visited[to] {
                    continue;
                }
                let reduced = -like(from - 1, to - 1) - row_potential[from] - column_potential[to];
                if reduced < least[to] {
                    least[to] = reduced;
                    came_from[to] = column;
                }
                if least[to] < step {
                    step = least[to];
                    next = to;
                }
            }
            for at in 0..=n {
                if visited[at] {
                    row_potential[row_of[at]] += step;
                    column_potential[at] -= step;
                } else {
                    least[at] -= step;
                }
            }
            column = next;
            if row_of[column] == 0 {
                break;
            }
        }
        while column != 0 {
            let back = came_from[column];
            row_of[column] = row_of[back];
            column = back;
        }
    }
    let mut pairs: Vec<(usize, usize)> = (1..=n)
        .filter(|column| row_of[*column] >= 1)
        .map(|column| (row_of[column] - 1, column - 1))
        .filter(|(row, column)| like(*row, *column) > 0.0)
        .collect();
    pairs.sort_unstable();
    pairs
}

/// The id of the axis whose middle work is `work_id`; `nth` tells apart
/// two axes of one profile that would share it (0 for the first). The
/// digest only shortens the id; nothing secret goes in or comes out.
fn axis_id(work_id: &str, nth: u32) -> String {
    let mut digest = Sha256::new();
    digest.update(work_id.as_bytes());
    digest.update(nth.to_le_bytes());
    let mut hex = hex::encode(digest.finalize());
    hex.truncate(10);
    format!("ax_{hex}")
}

/// What a profile is built from, read from the library once: the seed
/// works that count, their vectors and what naming knows of each.
///
/// The build and the taste's input digest both read this one value, so
/// the digest names exactly what the profile was made of.
#[derive(Debug, Clone)]
pub(crate) struct ProfileInputs {
    /// How many seed works the profile wants (the heaviest, at most
    /// [`MAX_PROFILE_SEEDS`]).
    wanted: usize,
    /// The seed works that have a current vector, heaviest first.
    axis_seeds: Vec<AxisSeed>,
    /// What naming knows of each work of `axis_seeds`, in their order.
    books: Vec<AxisBook>,
}

impl ProfileInputs {
    /// Reads what a profile of `seeds` is built from.
    ///
    /// # Arguments
    ///
    /// * `library` - The library store.
    /// * `space` - The model's space whose stored work vectors are grouped.
    /// * `seeds` - Each seed work, how much it counts and what it is
    ///   evidence of.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    pub(crate) async fn read(
        library: &LibraryStore,
        space: &VectorSpace,
        seeds: &BTreeMap<String, ProfileSeed>,
    ) -> Result<Self> {
        // A work counts by its evidence and by how new its signal is:
        // the newest count most.
        let mut heaviest: Vec<(&String, &ProfileSeed, f64)> = seeds
            .iter()
            .filter(|(_, seed)| seed.weight > 0.0)
            .map(|(id, seed)| (id, seed, seed.weight * recency(seed.age)))
            .collect();
        heaviest.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(b.0)));
        heaviest.truncate(MAX_PROFILE_SEEDS);
        let wanted = heaviest.len();
        if wanted < MIN_TASTE_AXES * AXIS_MIN_WORKS {
            return Ok(Self {
                wanted,
                axis_seeds: Vec::new(),
                books: Vec::new(),
            });
        }
        let ids: Vec<String> = heaviest.iter().map(|(id, ..)| (*id).clone()).collect();
        let stored = library.vectors(VECTOR_KIND_WORK, space, &ids).await?;
        // A vector made by an earlier release's text format is of another
        // kind of space: the work counts as not embedded yet, so the profile
        // is never built from two formats.
        let current: std::collections::HashSet<String> = library
            .vector_text_hashes(VECTOR_KIND_WORK, space, &ids)
            .await?
            .into_iter()
            .filter(|(_, stamp)| crate::embed::is_current_stamp(stamp))
            .map(|(id, _)| id)
            .collect();
        let axis_seeds: Vec<AxisSeed> = heaviest
            .iter()
            .filter_map(|(id, seed, weight)| {
                Some(AxisSeed {
                    age: seed.age,
                    first_age: seed.first_age,
                    work_id: (*id).clone(),
                    weight: *weight,
                    vector: bytes_to_vector(stored.get(*id).filter(|_| current.contains(*id))?),
                })
            })
            .collect();
        let with_vector: Vec<String> = axis_seeds.iter().map(|seed| seed.work_id.clone()).collect();
        let works = library.works_by_ids(&with_vector).await?;
        // A wished work is named from what its wish knows of the book, and
        // a work the catalog added with a title alone from its store
        // listing, as it was embedded.
        let mut wished: HashMap<String, crate::embed::WishText> = library
            .list_global_request_queue()
            .await?
            .iter()
            .map(|entry| (entry.work_id.clone(), crate::embed::WishText::of(entry)))
            .collect();
        let listed: Vec<bookclerk_library::WorkRecord> = works.values().cloned().collect();
        crate::embed::fill_from_listings(library, &listed, &mut wished).await?;
        let books: Vec<AxisBook> = axis_seeds
            .iter()
            .map(|seed| {
                works
                    .get(&seed.work_id)
                    .map(|work| AxisBook::of_wished(work, wished.get(&seed.work_id), seed.weight))
                    .unwrap_or_default()
            })
            .collect();
        Ok(Self {
            wanted,
            axis_seeds,
            books,
        })
    }

    /// One line per seed work read, for the taste's input digest: the
    /// work, the stamp of its vector and everything naming read of it.
    /// The same inputs give the same lines.
    pub(crate) fn digest_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("profile grouping {PROFILE_GROUPING}"),
            format!("profile wants {}", self.wanted),
        ];
        lines.extend(self.axis_seeds.iter().zip(&self.books).map(|(seed, book)| {
            format!(
                "profile seed {} {} {} {} {:?} {:?} {:?} {:?}",
                seed.work_id,
                seed.age,
                seed.first_age,
                vector_stamp(&seed.vector),
                book.title,
                book.genres,
                book.series,
                book.description
            )
        }));
        lines
    }

    /// The profile of what was read; without axes when fewer than
    /// [`AXIS_MIN_WORKS`] seed works have a vector.
    ///
    /// # Arguments
    ///
    /// * `space` - The space the vectors belong to.
    /// * `seeds` - The seeds the inputs were read for, for what each work
    ///   is evidence of.
    /// * `earlier` - The profile stored before, if any: its interests are
    ///   where the grouping starts, so they stay while the works do.
    ///   Without one no interest is marked new.
    pub(crate) fn build(
        self,
        space: &VectorSpace,
        seeds: &BTreeMap<String, ProfileSeed>,
        earlier: Option<&SemanticProfile>,
    ) -> SemanticProfile {
        if self.wanted < MIN_TASTE_AXES * AXIS_MIN_WORKS {
            return SemanticProfile::empty(
                space,
                SeedCoverage {
                    wanted: self.wanted,
                    with_vector: self.wanted,
                },
            );
        }
        let evidence = |work: &str| {
            seeds
                .get(work)
                .map(|seed| seed.evidence.clone())
                .unwrap_or_default()
        };
        // Interests of another space point somewhere else: start afresh.
        let previous: Option<Vec<Vec<f32>>> = earlier
            .filter(|earlier| earlier.space.is(space))
            .map(|earlier| earlier.axes.iter().map(|a| a.centroid.clone()).collect());
        let profile = profile_of(
            space,
            self.axis_seeds,
            self.books,
            &evidence,
            None,
            self.wanted,
            previous.as_deref(),
        );
        // With no profile before it nothing tells a new interest from an
        // old one whose works were listened to lately: none is new.
        if earlier.is_none() {
            profile.without_new()
        } else {
            profile
        }
    }
}

/// The profile of seed works already read: grouped, named and measured.
///
/// # Arguments
///
/// * `space` - The space the vectors belong to.
/// * `axis_seeds` - The seed works that have a vector.
/// * `books` - What is known of each seed work, in the order of
///   `axis_seeds`.
/// * `evidence` - What a work is evidence of.
/// * `reference` - A background to measure against; `None` on an install.
/// * `wanted` - How many seed works the taste has, with or without a
///   vector.
/// * `previous` - Where the interests of the profile stored before point,
///   in this space: the grouping starts from them ([`interests`]).
pub(crate) fn profile_of(
    space: &VectorSpace,
    axis_seeds: Vec<AxisSeed>,
    books: Vec<AxisBook>,
    evidence: &dyn Fn(&str) -> Vec<Evidence>,
    reference: Option<&Reference>,
    wanted: usize,
    previous: Option<&[Vec<f32>]>,
) -> SemanticProfile {
    profile_of_groups(
        space,
        axis_seeds,
        books,
        evidence,
        reference,
        wanted,
        |seeds: &[AxisSeed]| interests(seeds, previous),
    )
}

/// [`profile_of`] with the seed works grouped by `group` instead of
/// [`interests`], so the taste harness can measure other groupings on the
/// same scales, names and fits. The axes are then joined into broad
/// groups ([`SemanticProfile::broad_groups`]).
///
/// # Arguments
///
/// * `group` - Splits the seed works that are grouped into axes, as
///   [`interests`] does: positions in its argument, each group's first
///   work its heaviest.
///
/// The other arguments are [`profile_of`]'s.
pub(crate) fn profile_of_groups(
    space: &VectorSpace,
    axis_seeds: Vec<AxisSeed>,
    books: Vec<AxisBook>,
    evidence: &dyn Fn(&str) -> Vec<Evidence>,
    reference: Option<&Reference>,
    wanted: usize,
    group: impl FnOnce(&[AxisSeed]) -> Vec<Vec<usize>>,
) -> SemanticProfile {
    profile_of_floored(
        space,
        axis_seeds,
        books,
        evidence,
        reference,
        wanted,
        group,
        ScaleFloor::NotSiblings,
    )
}

/// The fewest works an interest named by a broad genre rung must have to
/// be split in two ([`split_mixed`]).
const MIXED_MIN_WORKS: usize = 12;

/// The fewest works each half of a split interest must keep.
const MIXED_MIN_HALF: usize = 5;

/// Interests named by a broad rung of a store's genre ladder, the top one
/// or the one just under it ("Mystery, Thriller & Suspense", "Thriller &
/// Suspense", "Science Fiction"), split in two by meaning where the
/// halves are named apart.
///
/// Such a name is what an interest falls back to when its works are of
/// several kinds the store files under one shelf (military thrillers,
/// detective mysteries and westerns) and none of the narrower rungs
/// covers enough of it. An interest of at least [`MIXED_MIN_WORKS`] works
/// is split ([`crate::taste_interests::split_in_two`]) when each half
/// keeps [`MIXED_MIN_HALF`] works and both halves are named, among the
/// other interests, by a genre or series other than each other's and a
/// work's title. One half may keep the old name: a mixed "Thriller &
/// Suspense" of spy thrillers and detective mysteries leaves the spy
/// thrillers under it and names the rest "Mystery". One split per
/// interest and build, and none that would take the taste past
/// [`crate::MAX_FINE_INTERESTS`]. A half that kept the broad name may be
/// split again on a later build, which starts from it: only while it is
/// still large enough and its halves are named apart, so each split
/// leaves smaller, more alike interests and the splitting stops.
///
/// # Arguments
///
/// * `groups` - The interests, positions in `seeds` and `books`.
/// * `seeds` - The works' vectors and weights.
/// * `books` - What naming reads of each work.
///
/// # Returns
///
/// The interests, a split one's first half in its place and its second
/// after the others.
fn split_mixed(
    mut groups: Vec<Vec<usize>>,
    seeds: &[AxisSeed],
    books: &[AxisBook],
) -> Vec<Vec<usize>> {
    let names = name_axes(&groups, books);
    let count = groups.len();
    for at in 0..count {
        // A split adds an interest: none past the most a taste holds.
        if groups.len() >= crate::MAX_FINE_INTERESTS {
            break;
        }
        let Some(name) = names.get(at) else {
            continue;
        };
        if groups[at].len() < MIXED_MIN_WORKS || !names_broad_rung(name, &groups[at], books) {
            continue;
        }
        let works = groups[at].len();
        let vectors: Vec<&[f32]> = groups[at]
            .iter()
            .map(|m| seeds[*m].vector.as_slice())
            .collect();
        let weights: Vec<f64> = groups[at].iter().map(|m| seeds[*m].weight).collect();
        let Some(halves) = crate::taste_interests::split_in_two(&vectors, &weights) else {
            tracing::debug!(
                name,
                works,
                "a broad interest has no two halves to split into"
            );
            continue;
        };
        let (first, second): (Vec<usize>, Vec<usize>) = {
            let mut parts = (Vec::new(), Vec::new());
            for (member, half) in groups[at].iter().zip(&halves) {
                if *half == 0 {
                    parts.0.push(*member);
                } else {
                    parts.1.push(*member);
                }
            }
            parts
        };
        if first.len() < MIXED_MIN_HALF || second.len() < MIXED_MIN_HALF {
            tracing::debug!(
                name,
                works,
                first = first.len(),
                second = second.len(),
                "a broad interest's halves are too small to split"
            );
            continue;
        }
        let mut tried = groups.clone();
        tried[at] = first;
        tried.push(second);
        let renamed = name_axes(&tried, books);
        let (Some(one), Some(other)) = (renamed.get(at), renamed.last()) else {
            continue;
        };
        let named = |half: &String| !half.starts_with("Like ");
        if named(one) && named(other) && one != other {
            groups = tried;
        } else {
            tracing::debug!(
                name,
                works,
                one = one.as_str(),
                other = other.as_str(),
                "a broad interest's halves are not named apart"
            );
        }
    }
    // Heaviest first again, as grouping leaves them: a half pushed to the
    // end may outweigh the interests after the one it came from. Stable,
    // so equal weights keep their order.
    let weight = |members: &Vec<usize>| {
        members
            .iter()
            .map(|m| seeds[*m].weight.max(0.0))
            .sum::<f64>()
    };
    groups.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    groups
}

/// Whether `name` is a broad genre of the ladders `members` file it in:
/// in at least half of the ladders that name it, at most one rung that
/// names a genre sits above it (the top of a ladder, or the shelf just
/// under it). One store that files it deeper does not make it narrow.
fn names_broad_rung(name: &str, members: &[usize], books: &[AxisBook]) -> bool {
    let key = name.to_lowercase();
    let (mut broad, mut ladders) = (0_usize, 0_usize);
    for book in members.iter().filter_map(|m| books.get(*m)) {
        for depth in
            crate::taste_axes::rung_depths(book.genres.as_deref().unwrap_or_default(), &key)
        {
            ladders += 1;
            if depth <= 1 {
                broad += 1;
            }
        }
    }
    ladders > 0 && broad * 2 >= ladders
}

/// [`profile_of_groups`] with each axis's scale ending at `floor`
/// ([`SemanticProfile::assemble_floored`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn profile_of_floored(
    space: &VectorSpace,
    axis_seeds: Vec<AxisSeed>,
    books: Vec<AxisBook>,
    evidence: &dyn Fn(&str) -> Vec<Evidence>,
    reference: Option<&Reference>,
    wanted: usize,
    group: impl FnOnce(&[AxisSeed]) -> Vec<Vec<usize>>,
    floor: ScaleFloor,
) -> SemanticProfile {
    let coverage = SeedCoverage {
        wanted,
        with_vector: axis_seeds.len(),
    };
    let member = |seed: &AxisSeed| ProfileMember {
        work_id: seed.work_id.clone(),
        weight: seed.weight,
        evidence: evidence(&seed.work_id),
        also: Vec::new(),
        built_with: Some(vector_stamp(&seed.vector)),
    };
    // A work nothing is known of is embedded from its title and author
    // alone. Such works sit together whatever they are about, so they
    // are left out while the works something is known of are at least
    // half of the taste.
    // Whether the taste has a history older than its newest signals: as
    // many works again past them, counted before any is left out below. A
    // work with no date sits past every dated one, so a taste of fewer
    // dated works than that, or none, has no history and nothing is new.
    // A work is among the newest signals while fewer than NEW_SIGNALS
    // works have a newer signal and fewer than NEW_SIGNALS others are at
    // least as new: works that share a date (bought the same day) take
    // the last of the places they share, so a day an account's whole
    // library was bought counts as old.
    let mut ages_sorted: Vec<usize> = axis_seeds.iter().map(|seed| seed.first_age).collect();
    ages_sorted.sort_unstable();
    let newest = |age: usize| {
        age < NEW_SIGNALS && ages_sorted.partition_point(|other| *other <= age) <= NEW_SIGNALS
    };
    let history = axis_seeds
        .iter()
        .filter(|seed| !newest(seed.first_age))
        .count()
        >= NEW_SIGNALS;
    let known: Vec<bool> = books.iter().map(AxisBook::says_something).collect();
    let mut unplaced: Vec<ProfileMember> = Vec::new();
    let (axis_seeds, books): (Vec<AxisSeed>, Vec<AxisBook>) =
        if known.iter().filter(|known| **known).count() * 2 >= axis_seeds.len() {
            let mut kept = (Vec::new(), Vec::new());
            for ((seed, book), known) in axis_seeds.into_iter().zip(books).zip(known) {
                if known {
                    kept.0.push(seed);
                    kept.1.push(book);
                } else {
                    unplaced.push(member(&seed));
                }
            }
            kept
        } else {
            (axis_seeds, books)
        };
    let groups = split_mixed(group(&axis_seeds), &axis_seeds, &books);
    let grouped: std::collections::HashSet<usize> = groups.iter().flatten().copied().collect();
    unplaced.extend(
        axis_seeds
            .iter()
            .enumerate()
            .filter(|(at, _)| !grouped.contains(at))
            .map(|(_, seed)| member(seed)),
    );
    // A group is named after its first work when nothing else stands
    // out: put the work nearest where the group points first.
    let groups: Vec<Vec<usize>> = groups
        .into_iter()
        .map(|mut members| {
            let of_group: Vec<(f64, &[f32])> = members
                .iter()
                .map(|m| (axis_seeds[*m].weight, axis_seeds[*m].vector.as_slice()))
                .collect();
            if let Some(centre) = crate::taste_axes::axis_centroid(&of_group) {
                let likeness = |m: &usize| crate::embed::cosine(&centre, &axis_seeds[*m].vector);
                if let Some(nearest) = (0..members.len()).max_by(|a, b| {
                    likeness(&members[*a])
                        .total_cmp(&likeness(&members[*b]))
                        .then_with(|| b.cmp(a))
                }) {
                    members.swap(0, nearest);
                }
            }
            members
        })
        .collect();
    let names = name_axes(&groups, &books);
    let drafts: Vec<AxisDraft<'_>> = groups
        .iter()
        .zip(names)
        .map(|(members, name)| AxisDraft {
            // The name of last resort is the title of the group's first
            // work (`name_axes`); a name its works share is no one work's.
            named_after: members
                .first()
                .filter(|first| {
                    books
                        .get(**first)
                        .is_some_and(|book| name == format!("Like {}", book.title.trim()))
                })
                .map(|first| axis_seeds[*first].work_id.clone()),
            name,
            members: members
                .iter()
                .map(|m| (member(&axis_seeds[*m]), axis_seeds[*m].vector.as_slice()))
                .collect(),
        })
        .collect();
    let mut profile =
        SemanticProfile::assemble_floored(space, drafts, unplaced, reference, coverage, floor);
    // An interest is new while all of its works are among the newest
    // signals, in a taste with a history past them.
    let ages: HashMap<&str, usize> = axis_seeds
        .iter()
        .map(|seed| (seed.work_id.as_str(), seed.first_age))
        .collect();
    if history {
        for axis in &mut profile.axes {
            axis.new = axis.members.iter().all(|member| {
                ages.get(member.work_id.as_str())
                    .is_some_and(|age| newest(*age))
            });
        }
    }
    // A broad group is named from all of its axes' works, the heaviest
    // axis's first, beside the other groups.
    let position: HashMap<&str, usize> = axis_seeds
        .iter()
        .enumerate()
        .map(|(at, seed)| (seed.work_id.as_str(), at))
        .collect();
    let works_of: Vec<Vec<usize>> = profile
        .axes
        .iter()
        .map(|axis| {
            axis.members
                .iter()
                .filter_map(|member| position.get(member.work_id.as_str()).copied())
                .collect()
        })
        .collect();
    profile.grouped(|groups| {
        let works: Vec<Vec<usize>> = groups
            .iter()
            .map(|axes| axes.iter().flat_map(|at| works_of[*at].clone()).collect())
            .collect();
        name_axes(&works, &books)
            .into_iter()
            .zip(&works)
            .map(|(name, works)| {
                let named_after = works
                    .first()
                    .filter(|first| {
                        books
                            .get(**first)
                            .is_some_and(|book| name == format!("Like {}", book.title.trim()))
                    })
                    .map(|first| axis_seeds[*first].work_id.clone());
                (name, named_after)
            })
            .collect()
    })
}

/// One subject's stored taste profile.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredProfile {
    /// When the taste was stored.
    pub computed_at: DateTime<Utc>,
    /// The profile; `None` when the taste was stored without one (no
    /// model served) or it does not read whole in this release's format:
    /// it is then being built, not empty.
    pub profile: Option<SemanticProfile>,
    /// Whether the stored taste names any seed work. A taste without one
    /// (an empty library, a person with no books and no wishes) has
    /// nothing a profile could be built from: it is empty, not being
    /// built, whatever [`Self::profile`] says.
    pub seeded: bool,
}

/// The profile stored with `subject`'s taste.
///
/// Reads only what a candidate fetch or a ranking stored. A taste past
/// its age is still read: a profile a day old is better than none, and
/// the next fetch replaces it.
///
/// # Returns
///
/// `None` when the subject has no stored taste.
///
/// # Errors
///
/// Returns the library read error.
pub async fn stored_profile(
    library: &LibraryStore,
    subject: &DiscoverSubject,
) -> Result<Option<StoredProfile>> {
    Ok(library
        .get_discover_taste(subject)
        .await?
        .map(|row| StoredProfile {
            computed_at: row.computed_at,
            // A cell of another format is being replaced: not known empty.
            seeded: crate::stored_taste::StoredTaste::decode(&row.taste_json)
                .is_none_or(|taste| !taste.scores.seed_work_ids.is_empty()),
            profile: row
                .profile_json
                .as_deref()
                .and_then(SemanticProfile::decode),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model's space.
    fn space() -> VectorSpace {
        VectorSpace {
            model: "@embedder/test".into(),
            revision: "r1".into(),
            packs: "en".into(),
        }
    }

    #[test]
    fn an_interest_named_by_a_top_rung_is_split_in_two_narrower_ones() {
        // One grouped interest of military thrillers and police
        // procedurals the store shelves together, and science fiction.
        let ladders = [
            "Mystery, Thriller & Suspense > Thriller & Suspense > Military",
            "Mystery, Thriller & Suspense > Mystery > Police Procedurals",
            "Science Fiction & Fantasy > Science Fiction > Space Opera",
        ];
        let mut seeds: Vec<AxisSeed> = Vec::new();
        let mut books: Vec<AxisBook> = Vec::new();
        for (kind, ladder) in ladders.iter().enumerate() {
            for nth in 0..8_usize {
                let mut vector = vec![0.0_f32; 8];
                // The two thriller kinds sit close; science fiction apart.
                if kind < 2 {
                    vector[0] = 1.0;
                    vector[1 + kind] = 0.4;
                } else {
                    vector[3] = 1.0;
                }
                vector[4 + nth % 3] = 0.05;
                seeds.push(AxisSeed {
                    work_id: format!("k{kind}-{nth}"),
                    weight: 1.0,
                    vector,
                    age: 50,
                    first_age: 50,
                });
                books.push(AxisBook {
                    title: format!("k{kind}-{nth}"),
                    genres: Some((*ladder).to_string()),
                    weight: 1.0,
                    ..AxisBook::default()
                });
            }
        }
        let as_grouped =
            |_: &[AxisSeed]| -> Vec<Vec<usize>> { vec![(0..16).collect(), (16..24).collect()] };
        let profile = profile_of_groups(
            &space(),
            seeds.clone(),
            books.clone(),
            &|_| vec![Evidence::Held],
            None,
            seeds.len(),
            as_grouped,
        );
        let mut names: Vec<&str> = profile.axes.iter().map(|axis| axis.name.as_str()).collect();
        names.sort_unstable();
        // Each half named by its own narrower rung (the military half by
        // the rung every one of its works carries, and only they).
        assert_eq!(
            names,
            [
                "Police Procedurals",
                "Science Fiction & Fantasy",
                "Thriller & Suspense"
            ]
        );
        // The halves take their places by weight: one of 8 is not left
        // behind an interest of 7.
        let split = split_mixed(vec![(0..16).collect(), (16..23).collect()], &seeds, &books);
        assert_eq!(split.iter().map(Vec::len).collect::<Vec<_>>(), [8, 8, 7]);
        // No split takes a taste past the most interests it may hold.
        let mut full: Vec<Vec<usize>> = vec![(0..16).collect(), (16..23).collect()];
        full.extend((2..crate::MAX_FINE_INTERESTS).map(|_| Vec::new()));
        assert_eq!(
            split_mixed(full, &seeds, &books).len(),
            crate::MAX_FINE_INTERESTS
        );
        // An interest named by a narrower rung is left whole, and so is
        // one too small to split.
        let one_kind =
            |_: &[AxisSeed]| -> Vec<Vec<usize>> { vec![(0..8).collect(), (16..24).collect()] };
        let whole = profile_of_groups(
            &space(),
            seeds.clone(),
            books.clone(),
            &|_| vec![Evidence::Held],
            None,
            seeds.len(),
            one_kind,
        );
        assert_eq!(whole.axes.len(), 2);
        let small = |_: &[AxisSeed]| -> Vec<Vec<usize>> {
            vec![(0..4).chain(8..12).collect(), (16..24).collect()]
        };
        let kept = profile_of_groups(
            &space(),
            seeds,
            books,
            &|_| vec![Evidence::Held],
            None,
            24,
            small,
        );
        assert_eq!(kept.axes.len(), 2);
    }

    #[test]
    fn the_top_rung_and_the_shelf_under_it_are_broad_and_narrower_ones_are_not() {
        let book = |genres: &str| AxisBook {
            title: "t".into(),
            genres: Some(genres.into()),
            weight: 1.0,
            ..AxisBook::default()
        };
        let books = [
            book("Mystery, Thriller & Suspense > Thriller & Suspense > Military"),
            book("Mystery, Thriller & Suspense > Mystery > Traditional Detectives"),
        ];
        let all = [0, 1];
        assert!(names_broad_rung(
            "Mystery, Thriller & Suspense",
            &all,
            &books
        ));
        // The shelf just under the top: a mixed "Thriller & Suspense" of
        // spy thrillers and detective mysteries is split too.
        assert!(names_broad_rung("Thriller & Suspense", &all, &books));
        assert!(names_broad_rung("Mystery", &all, &books));
        assert!(!names_broad_rung("Military", &all, &books));
        assert!(!names_broad_rung("Traditional Detectives", &all, &books));
        // A name no member's ladder holds is no genre of theirs.
        assert!(!names_broad_rung("Space Opera", &all, &books));
        // Two rungs above it in every ladder make it narrow; one ladder
        // filing it deeper than the others does not.
        let deep = [book(
            "Mystery, Thriller & Suspense > Thriller & Suspense > Military; \
             Mystery, Thriller & Suspense > Mystery > Thriller & Suspense > Military",
        )];
        assert!(!names_broad_rung("Military", &[0], &deep));
        assert!(names_broad_rung("Thriller & Suspense", &[0], &deep));
        let deeper = [
            book("Science Fiction & Fantasy > Science Fiction > Thriller & Suspense"),
            book("Science Fiction & Fantasy > Science Fiction > Thriller & Suspense"),
            book("Mystery, Thriller & Suspense > Thriller & Suspense"),
        ];
        assert!(!names_broad_rung(
            "Thriller & Suspense",
            &[0, 1, 2],
            &deeper
        ));
    }

    #[test]
    fn an_interest_of_only_the_newest_works_is_new() {
        // Four kinds of ten older works, then a kind of four of the
        // newest, each kind along its own direction.
        let mut seeds: Vec<AxisSeed> = Vec::new();
        for kind in 0..5_usize {
            let size = if kind == 4 { 4 } else { 10 };
            for nth in 0..size {
                let mut vector = vec![0.0_f32; 8];
                vector[kind] = 1.0;
                vector[5 + nth % 3] = 0.1;
                seeds.push(AxisSeed {
                    work_id: format!("k{kind}-{nth}"),
                    weight: 1.0,
                    vector,
                    age: if kind == 4 { nth } else { 20 + kind * 10 + nth },
                    first_age: if kind == 4 { nth } else { 20 + kind * 10 + nth },
                });
            }
        }
        let books: Vec<AxisBook> = seeds
            .iter()
            .map(|seed| AxisBook {
                title: seed.work_id.clone(),
                genres: Some(format!("Kind {}", &seed.work_id[1..2])),
                weight: 1.0,
                ..AxisBook::default()
            })
            .collect();
        let kinds = |seeds: &[AxisSeed]| -> Vec<Vec<usize>> {
            (0..5)
                .map(|kind| {
                    (0..seeds.len())
                        .filter(|at| seeds[*at].work_id.starts_with(&format!("k{kind}-")))
                        .collect()
                })
                .collect()
        };
        let wanted = seeds.len();
        let profile = profile_of_groups(
            &space(),
            seeds.clone(),
            books.clone(),
            &|_| vec![Evidence::Held],
            None,
            wanted,
            kinds,
        );
        let new: Vec<bool> = profile.axes.iter().map(|axis| axis.new).collect();
        let newest = profile
            .axes
            .iter()
            .find(|axis| axis.members.iter().all(|m| m.work_id.starts_with("k4-")))
            .expect("the newest kind is an axis");
        assert!(newest.new, "{new:?}");
        assert_eq!(new.iter().filter(|new| **new).count(), 1);
        // The flag is stored only when set.
        let text = serde_json::to_string(&profile).unwrap();
        assert_eq!(text.matches("\"new\":true").count(), 1);
        assert!(!text.contains("\"new\":false"));
        // In a taste without as many works again past the newest, nothing
        // is new.
        let split = |seeds: &[AxisSeed]| -> Vec<Vec<usize>> {
            let n = seeds.len();
            vec![(0..5).collect(), (5..n - 4).collect(), (n - 4..n).collect()]
        };
        let small = profile_of_groups(
            &space(),
            seeds[25..].to_vec(),
            books[25..].to_vec(),
            &|_| vec![Evidence::Held],
            None,
            wanted - 25,
            split,
        );
        assert!(small.axes.iter().all(|axis| !axis.new));
        // A taste with no dates (every work as new as the others) has
        // nothing new either.
        let undated: Vec<AxisSeed> = seeds
            .iter()
            .map(|seed| AxisSeed {
                age: 0,
                first_age: 0,
                ..seed.clone()
            })
            .collect();
        let flat = profile_of_groups(
            &space(),
            undated,
            books.clone(),
            &|_| vec![Evidence::Held],
            None,
            wanted,
            kinds,
        );
        assert!(flat.axes.iter().all(|axis| !axis.new));
        assert!(small.axes.iter().all(|axis| !axis.new));
        // Older works bought on one day (an account linked) share a place
        // in the order but are not among the newest: the newest kind is
        // still new, and the day's works are not.
        let import_day: Vec<AxisSeed> = seeds
            .iter()
            .map(|seed| {
                let age = if seed.work_id.starts_with("k4-") {
                    seed.age
                } else {
                    4
                };
                AxisSeed {
                    age,
                    first_age: age,
                    ..seed.clone()
                }
            })
            .collect();
        let imported = profile_of_groups(
            &space(),
            import_day,
            books.clone(),
            &|_| vec![Evidence::Held],
            None,
            wanted,
            kinds,
        );
        let marked: Vec<bool> = imported.axes.iter().map(|axis| axis.new).collect();
        assert_eq!(marked, new, "{marked:?}");
        // Built again, an interest that goes on from one that was not new
        // is not new; one that goes on from a new one stays new.
        let mut before = profile.clone();
        for axis in &mut before.axes {
            axis.new = false;
        }
        let relistened = profile.clone().continuing(&before);
        assert!(relistened.axes.iter().all(|axis| !axis.new));
        let again = profile.clone().continuing(&profile);
        let kept: Vec<bool> = again.axes.iter().map(|axis| axis.new).collect();
        assert_eq!(kept, new);
        // An interest that continues none of the earlier ones keeps its
        // mark.
        let mut without_newest = before.clone();
        without_newest
            .axes
            .retain(|axis| !axis.members.iter().any(|m| m.work_id.starts_with("k4-")));
        let arrived = profile.clone().continuing(&without_newest);
        let arrived: Vec<bool> = arrived.axes.iter().map(|axis| axis.new).collect();
        assert_eq!(arrived, new);
        // A first profile has none marked, and still reads back: its
        // revision is that of what it holds.
        let first = profile.clone().without_new();
        assert!(first.axes.iter().all(|axis| !axis.new));
        assert_ne!(first.revision, profile.revision);
        let read = SemanticProfile::decode(&first.encode().unwrap()).expect("it reads back");
        assert_eq!(read.revision, first.revision);
    }

    /// A member that counts `weight`.
    fn member(work_id: &str, weight: f64) -> ProfileMember {
        ProfileMember {
            work_id: work_id.into(),
            weight,
            evidence: vec![Evidence::Held],
            also: Vec::new(),
            built_with: None,
        }
    }

    /// Two axes: three works near `x`, two near `y`.
    fn vectors() -> Vec<(&'static str, [f32; 3])> {
        vec![
            ("x1", [1.0, 0.05, 0.0]),
            ("x2", [1.0, -0.05, 0.05]),
            ("x3", [0.95, 0.0, -0.1]),
            ("y1", [0.0, 1.0, 0.05]),
            ("y2", [0.05, 1.0, -0.05]),
        ]
    }

    /// The drafts of [`vectors`].
    fn drafts<'a>(vectors: &'a [(&'static str, [f32; 3])]) -> Vec<AxisDraft<'a>> {
        let group = |name: &str, prefix: &str| AxisDraft {
            name: name.into(),
            named_after: None,
            members: vectors
                .iter()
                .filter(|(id, _)| id.starts_with(prefix))
                .map(|(id, vector)| (member(id, 1.0), vector.as_slice()))
                .collect(),
        };
        vec![group("X", "x"), group("Y", "y")]
    }

    /// A reference corpus spread around the sphere, far from both axes on
    /// the whole.
    fn reference() -> Reference {
        let mut vectors = Vec::new();
        for i in 0..40_u8 {
            let t = f32::from(i) * 0.37;
            vectors.push(vec![
                t.sin() * 0.6,
                t.cos() * 0.6,
                1.0 - f32::from(i % 5) * 0.2,
            ]);
        }
        Reference {
            id: "test-corpus".into(),
            vectors,
        }
    }

    /// The profile of [`vectors`] against [`reference`].
    fn profile() -> SemanticProfile {
        let vectors = vectors();
        SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            vec![member("alone", 0.5)],
            Some(&reference()),
            SeedCoverage {
                wanted: 6,
                with_vector: 6,
            },
        )
    }

    #[test]
    fn an_axis_built_again_from_mostly_the_same_works_keeps_its_id() {
        let earlier = profile();
        // X gains a work that becomes its middle; Y is other works now.
        let mut vectors = vectors();
        vectors.retain(|(id, _)| id.starts_with('x'));
        vectors.push(("x-new", [1.0, 0.0, 0.0]));
        vectors.push(("y-other-1", [0.0, 1.0, 0.1]));
        vectors.push(("y-other-2", [0.1, 1.0, 0.0]));
        let rebuilt = SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            Vec::new(),
            Some(&reference()),
            SeedCoverage {
                wanted: vectors.len(),
                with_vector: vectors.len(),
            },
        );
        let continued = rebuilt.clone().continuing(&earlier);
        assert_eq!(continued.axes[0].id, earlier.axes[0].id);
        assert_ne!(continued.axes[1].id, earlier.axes[1].id);
        assert_ne!(continued.axes[1].id, continued.axes[0].id);
        // The revision names the profile as it is stored, ids included.
        assert_eq!(continued.revision, continued.digest());
        // The same works in the same axes are the same profile.
        assert_eq!(earlier.clone().continuing(&earlier), earlier);
        // Nothing to continue: nothing changes.
        let none = SemanticProfile::empty(&space(), SeedCoverage::default());
        assert_eq!(rebuilt.clone().continuing(&none), rebuilt);
        // An earlier id is given once, to the axis that shares the most.
        let mut twice = earlier.clone();
        twice.axes[1] = twice.axes[0].clone();
        twice.axes[1].id = "ax_0000000000".into();
        let once = rebuilt.continuing(&twice);
        assert_eq!(once.axes[0].id, earlier.axes[0].id);
        assert_ne!(once.axes[1].id, "ax_0000000000");
    }

    /// An axis keeps its id when every weight changes, when it grows,
    /// and when its middle work leaves; a choice never moves to another
    /// interest.
    #[test]
    fn an_axis_keeps_its_id_through_weights_growth_and_a_lost_middle() {
        let earlier = profile();
        let ids: Vec<String> = earlier.axes.iter().map(|a| a.id.clone()).collect();

        // Every work went from held to finished: the same works.
        let mut heavier = profile();
        for axis in &mut heavier.axes {
            axis.id = "ax_ffffffffff".into();
            axis.mass *= 7.0;
            for member in &mut axis.members {
                member.weight *= 7.0;
            }
        }
        heavier.axes[1].id = "ax_eeeeeeeeee".into();
        let kept = heavier.continuing(&earlier);
        let kept_ids: Vec<String> = kept.axes.iter().map(|a| a.id.clone()).collect();
        assert_eq!(kept_ids, ids);

        // The first axis lost its middle work (the id's source) and the
        // second doubled in works: both are still the same interests.
        let mut changed = profile();
        let middle = changed.axes[0].members.remove(0);
        assert!(!changed.axes[0].members.is_empty());
        changed.axes[0].id = axis_id(&changed.axes[0].members[0].work_id, 0);
        let grown: Vec<ProfileMember> = (0..changed.axes[1].members.len() + 1)
            .map(|at| member(&format!("y-more-{at}"), 1.0))
            .collect();
        changed.axes[1].members.extend(grown);
        changed.axes[1].id = "ax_dddddddddd".into();
        let continued = changed.continuing(&earlier);
        assert_eq!(continued.axes[0].id, ids[0], "without {}", middle.work_id);
        assert_eq!(continued.axes[1].id, ids[1], "grown, pointing the same way");

        // Grown the same way but pointing elsewhere: another interest.
        let mut elsewhere = profile();
        let grown: Vec<ProfileMember> = (0..elsewhere.axes[1].members.len() + 1)
            .map(|at| member(&format!("z-{at}"), 1.0))
            .collect();
        elsewhere.axes[1].members.extend(grown);
        elsewhere.axes[1].centroid = vec![0.0, 0.0, 1.0];
        elsewhere.axes[1].id = "ax_cccccccccc".into();
        let apart = elsewhere.continuing(&earlier);
        assert_eq!(apart.axes[1].id, "ax_cccccccccc");

        // Two new axes both come from one earlier axis: the one more like
        // it has its id, and the pairing as a whole is the best one.
        assert_eq!(
            best_matching(&[vec![0.6, 0.9], vec![0.7, 0.0]]),
            [(0, 1), (1, 0)]
        );
        assert_eq!(best_matching(&[vec![0.0], vec![0.0]]), []);
    }

    /// A person's importance is the axis's own, and the axis a book ranks
    /// by is the one its score comes from.
    #[test]
    fn importance_is_an_axis_s_own_and_decides_the_ranking_axis() {
        let space = space();
        let plain = SemanticProfile::measured(
            &space,
            &[
                (&[1.0, 0.0, 0.0], 1.0, 0.0, 1.0),
                (&[0.0, 1.0, 0.0], 1.0, 0.0, 1.0),
            ],
        );
        // A book a little nearer the first axis.
        let book = [0.8, 0.6, 0.0];
        let raw = plain.fit(&space, &book).unwrap();
        assert_eq!(raw.closest_axis(), Some(0));
        assert_eq!(raw.best_axis(), Some(0));

        // "More" on the second: it alone changes, and the book ranks by it.
        let second = plain.axes[1].id.clone();
        let more = plain
            .clone()
            .weighing(|axis| if axis == second { 1.5 } else { 1.0 });
        assert_eq!(more.axes[0].importance, 1.0);
        assert_eq!(more.axes[1].importance, 1.5);
        assert_eq!(more.revision, plain.revision);
        let ranked = more.fit(&space, &book).unwrap();
        assert_eq!(ranked.axes, raw.axes, "the raw fits are the profile's");
        assert_eq!(ranked.closest_axis(), Some(0));
        assert_eq!(ranked.best_axis(), Some(1));
        assert!((ranked.aggregate - raw.axes[1].fit * 1.5).abs() < 1e-6);

        // One axis: less and more still move its score.
        let one = SemanticProfile::measured(&space, &[(&[1.0, 0.0, 0.0], 1.0, 0.0, 1.0)]);
        let usual = one.fit(&space, &book).unwrap().aggregate;
        let less = one.clone().weighing(|_| 0.5).fit(&space, &book).unwrap();
        let most = one.clone().weighing(|_| 1.5).fit(&space, &book).unwrap();
        assert!((less.aggregate - usual * 0.5).abs() < 1e-6);
        assert!((most.aggregate - usual * 1.5).abs() < 1e-6);
        // All less, all more: each axis by its own factor, none by another's.
        let all_less = plain.clone().weighing(|_| 0.5);
        assert!(all_less.axes.iter().all(|axis| axis.importance == 0.5));
        // Out of bounds or not a factor: kept inside the policy's bounds.
        let wild = plain
            .clone()
            .weighing(|axis| if axis == second { 40.0 } else { -1.0 });
        assert_eq!(wild.axes[0].importance, 1.0);
        assert_eq!(wild.axes[1].importance, IMPORTANCE_MOST);
        // A book that fits nothing ranks by no axis.
        let none = plain.fit(&space, &[0.0, 0.0, 1.0]).unwrap();
        assert_eq!((none.best_axis(), none.closest_axis()), (None, None));
    }

    /// A book scoring `score` on interest `axis` of weight `weight`, whose
    /// pull is 1.
    fn on(score: f32, axis: usize, weight: f64) -> (f32, Option<RowInterest>) {
        let pull = 1.0;
        (score, Some(RowInterest { axis, weight, pull }))
    }

    /// The order of a row of `row` places that any book may open.
    fn shared(ranked: &[(f32, Option<RowInterest>)], row: usize) -> Vec<usize> {
        varied_order(ranked, row, 0, |_| true)
    }

    #[test]
    fn a_row_is_shared_by_how_much_of_the_taste_each_interest_is() {
        // Interest 0 is three times interest 1: three places in four.
        let ranked: Vec<_> = (0..8)
            .map(|_| on(1.0, 0, 6.0))
            .chain((0..8).map(|_| on(0.9, 1, 2.0)))
            .collect();
        let row = shared(&ranked, 8);
        assert_eq!(row[..8], [0, 1, 8, 2, 3, 4, 9, 5]);
        // Every book is placed once, those past the row as ranked.
        assert_eq!(row[8..], [6, 7, 10, 11, 12, 13, 14, 15]);
        // The larger interest leads though the smaller one's books score
        // higher, and an interest with no books left leaves its places.
        let ranked = [on(1.0, 1, 2.0), on(0.95, 1, 2.0), on(0.9, 0, 6.0)];
        assert_eq!(shared(&ranked, 3), [2, 0, 1]);
        assert!(shared(&[], 4).is_empty());
        assert_eq!(shared(&ranked, 0), [0, 1, 2]);
    }

    #[test]
    fn a_book_that_fits_much_worse_takes_no_place_for_variety() {
        let ranked = [on(1.0, 0, 1.0), on(0.9, 0, 1.0), on(0.3, 1, 9.0)];
        assert_eq!(shared(&ranked, 3), [0, 1, 2]);
        assert_eq!(shared(&ranked, 1), [0, 1, 2]);
        // A book on no interest keeps its place.
        let plain = [on(1.0, 0, 1.0), (0.95, None), on(0.9, 1, 9.0)];
        assert_eq!(shared(&plain, 3), [2, 0, 1]);
        let plain = [(1.0, None), on(0.9, 0, 1.0), (0.5, None)];
        assert_eq!(shared(&plain, 3), [0, 1, 2]);
    }

    #[test]
    fn a_rows_fresh_opening_counts_for_the_interests_it_shows() {
        // Interest 0 is three times interest 1. The books at the head of
        // both opened an earlier row; the first three places are for others.
        let ranked: Vec<_> = (0..8)
            .map(|_| on(1.0, 0, 6.0))
            .chain((0..8).map(|_| on(0.9, 1, 2.0)))
            .collect();
        let fresh = |at: usize| ![0, 1, 8].contains(&at);
        let row = varied_order(&ranked, 8, 3, fresh);
        assert_eq!(row[..8], [2, 3, 9, 0, 1, 4, 8, 5]);
        // With too few fresh books the rest of the row is for all.
        let one = varied_order(&ranked, 4, 3, |at| at == 9);
        assert_eq!(one[..4], [9, 0, 1, 2]);
        // A book on no interest opens a row only when it is fresh.
        let plain = [(1.0, None), (0.9, None)];
        let row = varied_order(&plain, 2, 1, |at| at == 1);
        assert_eq!(row, [1, 0]);
    }

    #[test]
    fn heavy_works_do_not_keep_a_large_interest_off_a_row() {
        // Books as close to a few wishes as to many books held: the pull
        // of the held ones lowers their score, and their weight still
        // gives them their part of the row.
        let held = |score| {
            let interest = RowInterest {
                axis: 0,
                weight: 30.0,
                pull: 0.6,
            };
            (score, Some(interest))
        };
        let ranked = [
            on(1.0, 1, 10.0),
            on(1.0, 1, 10.0),
            on(1.0, 1, 10.0),
            held(0.6),
            held(0.6),
            held(0.6),
        ];
        assert_eq!(shared(&ranked, 4), [3, 0, 4, 5, 1, 2]);
    }

    #[test]
    fn a_work_between_two_interests_is_told_as_near_the_other() {
        // One work of X leans toward Y; the rest sit on their own axis.
        let vectors = vec![
            ("x1", [1.0_f32, 0.05, 0.0]),
            ("x2", [1.0, -0.05, 0.05]),
            ("x3", [0.95, 0.0, -0.1]),
            ("x-between", [0.5, 0.86, 0.0]),
            ("y1", [0.0, 1.0, 0.05]),
            ("y2", [0.05, 1.0, -0.05]),
        ];
        let profile = SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            Vec::new(),
            Some(&reference()),
            SeedCoverage {
                wanted: 6,
                with_vector: 6,
            },
        );
        let also = |work: &str| {
            profile
                .axes
                .iter()
                .flat_map(|axis| &axis.members)
                .find(|member| member.work_id == work)
                .map(|member| member.also.clone())
                .unwrap()
        };
        assert_eq!(also("x-between"), [1], "{:?}", profile.axes[1]);
        assert!(also("x1").is_empty());
        assert!(also("y1").is_empty());
        // It reads back, and a member that is near no other axis is
        // stored without the field.
        let read = SemanticProfile::decode(&profile.encode().unwrap()).unwrap();
        assert_eq!(read, profile);
        assert_eq!(profile.encode().unwrap().matches("\"also\"").count(), 1);
    }

    #[test]
    fn a_fit_is_the_same_whoever_asks_and_whatever_else_is_asked() {
        let profile = profile();
        assert_eq!(profile.axes.len(), 2);
        let book = [0.9_f32, 0.1, 0.05];
        let alone = profile.fit(&space(), &book).unwrap();
        // The same book, asked again among others in any order.
        let others = [[0.0_f32, 0.0, 1.0], [0.5, 0.5, 0.5], [0.1, 0.9, 0.0]];
        let mut order: Vec<&[f32]> = others.iter().map(<[f32; 3]>::as_slice).collect();
        order.insert(1, &book);
        let among: Vec<BookFit> = order
            .iter()
            .map(|vector| profile.fit(&space(), vector).unwrap())
            .collect();
        assert_eq!(among[1], alone);
        order.reverse();
        let reversed = profile.fit(&space(), order[2]).unwrap();
        assert_eq!(reversed, alone);
        // It fits the axis it is near and not the other.
        assert!(alone.axes[0].fit > 0.9, "{alone:?}");
        assert!(alone.axes[1].fit < 0.2, "{alone:?}");
        assert_eq!(alone.nearest(), Some(alone.axes[0].closeness));
        // The book scores as its best axis, here the strongest one.
        assert!((alone.aggregate - alone.axes[0].fit).abs() < 1e-5);
        // A book near neither fits neither: little similarity, not none
        // measured.
        let far = profile.fit(&space(), &[0.0, 0.0, 1.0]).unwrap();
        assert!(far.axes.iter().all(|axis| axis.fit == 0.0), "{far:?}");
        assert_eq!(far.aggregate, 0.0);
    }

    #[test]
    fn a_vector_of_another_space_or_length_has_no_fit_rather_than_zero() {
        let profile = profile();
        let other_model = VectorSpace {
            model: "@embedder/other".into(),
            ..space()
        };
        let other_revision = VectorSpace {
            revision: "r2".into(),
            ..space()
        };
        let book = [1.0_f32, 0.0, 0.0];
        assert_eq!(
            profile.fit(&other_model, &book),
            Err(FitUnavailable::OtherSpace)
        );
        assert_eq!(
            profile.fit(&other_revision, &book),
            Err(FitUnavailable::OtherSpace)
        );
        assert_eq!(
            profile.fit(&space(), &[1.0, 0.0]),
            Err(FitUnavailable::OtherLength)
        );
        // Other language packs are the same space: the revision covers
        // what decides a vector.
        let other_packs = VectorSpace {
            packs: "en,de".into(),
            ..space()
        };
        assert!(profile.fit(&other_packs, &book).is_ok());
        // Text written another way, or scales measured another way, are
        // not this release's.
        let mut old_text = profile.clone();
        old_text.space.text_format += 1;
        assert_eq!(
            old_text.fit(&space(), &book),
            Err(FitUnavailable::OtherSpace)
        );
        let mut old_scales = profile.clone();
        old_scales.calibration_version += 1;
        assert!(!old_scales.serves(&space()));
        // A profile without axes has a fit: nothing.
        let empty = SemanticProfile::empty(&space(), SeedCoverage::default());
        let none = empty.fit(&space(), &book).unwrap();
        assert!(none.axes.is_empty());
        assert_eq!(none.aggregate, 0.0);
        assert_eq!(none.nearest(), None);
    }

    #[test]
    fn a_taste_s_own_work_is_measured_against_its_axis_without_itself() {
        let profile = profile();
        let vectors = vectors();
        let (id, vector) = vectors[3];
        let as_stranger = profile.fit(&space(), &vector).unwrap();
        let as_itself = profile.fit_known(&space(), &vector, id).unwrap();
        // Held out, a work of a two-work axis sits as far from the axis
        // as from its one companion, not at the middle of the two.
        assert!(as_itself.axes[1].closeness < as_stranger.axes[1].closeness);
        let companion = crate::embed::cosine(&vectors[3].1, &vectors[4].1);
        assert!((as_itself.axes[1].closeness - companion).abs() < 1e-4);
        // On the axis it is not on, nothing changes.
        assert_eq!(as_itself.axes[0], as_stranger.axes[0]);
        // A work the profile does not know is measured as any book.
        assert_eq!(
            profile.fit_known(&space(), &vector, "unknown").unwrap(),
            as_stranger
        );
        // The work embedded again since the profile was built: what is
        // in the axis is not this vector, so the work has no fit until
        // the profile is built again. It is neither held out with a
        // vector the axis never had nor passed off as a stranger.
        let mut stamped = profile.clone();
        for member in &mut stamped.axes[1].members {
            if member.work_id == id {
                member.built_with = Some(vector_stamp(&vector));
            }
        }
        assert_eq!(stamped.fit_known(&space(), &vector, id).unwrap(), as_itself);
        let moved = [vector[0] + 0.05, vector[1], vector[2] - 0.02];
        assert_eq!(
            stamped.fit_known(&space(), &moved, id),
            Err(FitUnavailable::KnownWorkChanged)
        );
        // A caller holding the vector at another length names the stored
        // vector's stamp: the same work, the same fit.
        let doubled = vector.map(|x| x * 2.0);
        assert_eq!(
            stamped.fit_known(&space(), &doubled, id),
            Err(FitUnavailable::KnownWorkChanged)
        );
        let scaled = stamped
            .fit_known_stamped(&space(), &doubled, id, &vector_stamp(&vector))
            .unwrap();
        for (scaled, exact) in scaled.axes.iter().zip(&as_itself.axes) {
            assert!((scaled.closeness - exact.closeness).abs() < 1e-5);
        }
        // The same vector for a work the axis does not hold is a book
        // like any other, and so is the member's companion with its own.
        assert_eq!(
            stamped.fit_known(&space(), &moved, "unknown").unwrap(),
            stamped.fit(&space(), &moved).unwrap()
        );
        let (other, other_vector) = vectors[4];
        assert!(stamped.fit_known(&space(), &other_vector, other).is_ok());
        // A profile stored before members recorded their vector cannot
        // tell: the work is held out, as it always was.
        assert_ne!(
            profile.fit_known(&space(), &moved, id).unwrap(),
            profile.fit(&space(), &moved).unwrap()
        );
        // A work the profile left unplaced is on no axis: any vector of
        // it is measured as a book's.
        let mut unplaced = stamped.clone();
        unplaced.unplaced.push(ProfileMember {
            built_with: Some(vector_stamp(&vector)),
            ..member("loose", 1.0)
        });
        assert_eq!(
            unplaced.fit_known(&space(), &moved, "loose").unwrap(),
            unplaced.fit(&space(), &moved).unwrap()
        );
        // A vector that cannot be compared says so before anything else.
        assert_eq!(
            stamped.fit_known(&space(), &moved[..2], id),
            Err(FitUnavailable::OtherLength)
        );
        // Read from a listing's text, the work is still found by its own
        // vector: that is what is taken out of its axis, the listing is
        // what is measured, and a changed vector still waits.
        let listing = vectors[4].1;
        let by_listing = stamped
            .fit_known_by_listing(&space(), &listing, id, &vector, &vector_stamp(&vector))
            .unwrap();
        // The listing is the companion's own text: with the work taken
        // out, the axis is that companion alone.
        assert!((by_listing.axes[1].closeness - 1.0).abs() < 1e-4);
        assert_eq!(
            by_listing.axes[0],
            stamped.fit(&space(), &listing).unwrap().axes[0]
        );
        assert_eq!(
            stamped.fit_known_by_listing(&space(), &listing, id, &moved, &vector_stamp(&moved)),
            Err(FitUnavailable::KnownWorkChanged)
        );
        assert_eq!(
            stamped.fit_known_by_listing(&space(), &listing, id, &moved[..2], "x"),
            Err(FitUnavailable::OtherLength)
        );
        // The scale's upper end is where the works sit with themselves
        // counted, so a held-out work of a small axis is short of a full
        // fit; what a further book would reach is between the two.
        let y = &profile.axes[1];
        assert!((y.calibration.own_held_out - companion).abs() < 1e-4);
        assert!((y.near - y.calibration.own_inside).abs() < f32::EPSILON);
        assert!(y.calibration.own_inside > y.calibration.own_expected);
        assert!(y.calibration.own_expected > y.calibration.own_held_out);
        assert_eq!(y.calibration.own_lowest, y.calibration.own_held_out);
    }

    #[test]
    fn works_no_closer_than_unrelated_books_are_unplaced_not_an_axis() {
        let vectors = vec![
            ("x1", [1.0_f32, 0.05, 0.0]),
            ("x2", [1.0, -0.05, 0.05]),
            // Two works that point apart from each other.
            ("y1", [0.0, 1.0, 0.0]),
            ("y2", [0.0, -0.2, 1.0]),
        ];
        let profile = SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            Vec::new(),
            Some(&reference()),
            SeedCoverage {
                wanted: 4,
                with_vector: 4,
            },
        );
        let names: Vec<&str> = profile.axes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["X"]);
        let unplaced: Vec<&str> = profile
            .unplaced
            .iter()
            .map(|m| m.work_id.as_str())
            .collect();
        assert_eq!(unplaced, ["y1", "y2"]);
        // Without a background, as on an install, both drafts are axes,
        // measured against each other.
        let provisional = SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            Vec::new(),
            None,
            SeedCoverage::default(),
        );
        assert_eq!(provisional.axes.len(), 2);
        assert!(!provisional.has_background());
        assert!(provisional
            .axes
            .iter()
            .all(|a| a.calibration.reference.is_none()));
        assert!(profile.has_background());
    }

    #[test]
    fn a_profile_is_named_by_its_content_and_reads_back_whole() {
        let profile = profile();
        assert_eq!(profile.revision.len(), 16);
        // Built again from the same things, it is the same revision.
        assert_eq!(profile, self::profile());
        let json = profile.encode().unwrap();
        assert_eq!(SemanticProfile::decode(&json), Some(profile.clone()));
        // The centroid reads back exactly.
        let back = SemanticProfile::decode(&json).unwrap();
        assert_eq!(back.axes[0].centroid, profile.axes[0].centroid);
        // Another weight is another revision.
        let vectors = vectors();
        let mut changed = drafts(&vectors);
        changed[0].members[0].0.weight = 2.0;
        let other = SemanticProfile::assemble(
            &space(),
            changed,
            vec![member("alone", 0.5)],
            Some(&reference()),
            profile.seeds,
        );
        assert_ne!(other.revision, profile.revision);
        // And so is another reference corpus.
        let mut corpus = reference();
        corpus.id = "another".into();
        let recalibrated = SemanticProfile::assemble(
            &space(),
            drafts(&vectors),
            vec![member("alone", 0.5)],
            Some(&corpus),
            profile.seeds,
        );
        assert_ne!(recalibrated.revision, profile.revision);
        // A profile changed after it was written, cut short, or of
        // another format does not read.
        let cut = json.replacen("\"x3\"", "\"x4\"", 1);
        assert_ne!(cut, json);
        assert_eq!(SemanticProfile::decode(&cut), None);
        assert_eq!(SemanticProfile::decode(&json[..json.len() / 2]), None);
        let mut newer = profile.clone();
        newer.format += 1;
        newer.revision = newer.digest();
        assert_eq!(SemanticProfile::decode(&newer.encode().unwrap()), None);
        assert_eq!(SemanticProfile::decode("not json"), None);
    }

    /// A number that does not come back from JSON as the digits it was
    /// written with (found on a library of twenty thousand works) does
    /// not make its profile unreadable.
    #[test]
    fn a_profile_reads_back_whatever_its_numbers() {
        let mut profile = profile();
        for mass in [227.428_571_428_571_62_f64, 0.1 + 0.2, 1.0 / 3.0, 1e-7 / 3.0] {
            profile.axes[0].mass = mass;
            profile.revision = profile.digest();
            let json = profile.encode().unwrap();
            let back = SemanticProfile::decode(&json)
                .unwrap_or_else(|| panic!("a mass of {mass} reads back"));
            assert_eq!(back.revision, profile.revision);
            assert!((back.axes[0].mass - mass).abs() < 1e-9);
        }
        // The text still has to be the one the revision names.
        let json = profile.encode().unwrap();
        let other = json.replacen(&profile.revision, "0000000000000000", 1);
        assert_eq!(SemanticProfile::decode(&other), None);
    }

    #[test]
    fn a_share_grows_with_an_axis_works_not_their_average_weight() {
        // Nine heavy wishes weigh less in all than two hundred library
        // books at half weight.
        let split = shares(vec![200.0 * 0.5, 9.0 * 1.0]);
        assert_eq!(split[0], 1.0);
        assert!((split[1] - 0.3).abs() < 1e-6, "{split:?}");
        assert_eq!(shares(vec![0.0, 0.0]), [0.0, 0.0]);
        assert_eq!(shares(vec![4.0, -1.0]), [1.0, 0.0]);
        assert!(shares(Vec::new()).is_empty());
    }

    #[test]
    fn axes_keep_stable_ids_and_strengths_follow_their_weights() {
        let vectors = vectors();
        let mut weighted = drafts(&vectors);
        for (member, _) in &mut weighted[0].members {
            member.weight = 4.0;
            member.evidence = vec![Evidence::Finished, Evidence::Held];
        }
        let profile = SemanticProfile::assemble(
            &space(),
            weighted,
            Vec::new(),
            Some(&reference()),
            SeedCoverage::default(),
        );
        assert_eq!(profile.axes[0].strength, 1.0);
        assert!((profile.axes[1].strength - 0.5).abs() < 1e-6);
        // The share counts every work's weight, so it follows the axes'
        // whole weights, heaviest 1.
        let shares = profile.axis_shares();
        let expected = (profile.axes[1].mass / profile.axes[0].mass).sqrt();
        assert_eq!(shares[0], 1.0);
        assert!((f64::from(shares[1]) - expected).abs() < 1e-6, "{shares:?}");
        let groups = profile.broad_groups();
        assert_eq!(profile.group_shares(&groups), shares);
        let together = [ProfileGroup {
            id: "gr_all".into(),
            name: "All".into(),
            named_after: None,
            axes: vec![0, 1],
        }];
        assert_eq!(profile.group_shares(&together), [1.0]);
        // A ranking counts the weaker axis for more than its strength
        // alone, and never for less than half.
        assert_eq!(profile.axes[0].pull(), 1.0);
        assert!((profile.axes[1].pull() - 0.75).abs() < 1e-6);
        assert_eq!(profile.axes[0].support(), profile.axes[0].members.len());
        let confidence = profile.axes[0].confidence();
        assert!(confidence > 0.0 && confidence < 1.0, "{confidence}");
        assert_eq!(
            profile.axes[0].members[0].evidence,
            [Evidence::Finished, Evidence::Held]
        );
        // Ids differ within a profile and stay when the weights change.
        let ids: Vec<&str> = profile.axes.iter().map(|a| a.id.as_str()).collect();
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|id| id.starts_with("ax_") && id.len() == 13));
        let plain = self::profile();
        assert_eq!(plain.axes[0].id, profile.axes[0].id);
        assert_eq!(plain.axes[1].id, profile.axes[1].id);
        assert_eq!(axis_id("w", 0), axis_id("w", 0));
        assert_ne!(axis_id("w", 0), axis_id("w", 1));
    }

    #[test]
    fn a_seed_notes_each_kind_of_evidence_once_in_order() {
        let mut seed = ProfileSeed::default();
        seed.note(Evidence::Wished);
        seed.note(Evidence::Finished);
        seed.note(Evidence::Wished);
        assert_eq!(seed.evidence, [Evidence::Finished, Evidence::Wished]);
    }

    #[test]
    fn a_spread_reads_its_points_from_sorted_cosines() {
        let spread = Spread::of((0..100_u8).map(|i| f32::from(i) / 100.0).collect()).unwrap();
        assert_eq!(spread.count, 100);
        assert!((spread.p50 - 0.50).abs() < 1e-6);
        assert!((spread.p75 - 0.75).abs() < 1e-6);
        assert!((spread.p90 - 0.90).abs() < 1e-6);
        assert!((spread.max - 0.99).abs() < 1e-6);
        assert_eq!(Spread::of(Vec::new()), None);
        assert_eq!(Spread::of(vec![f32::NAN]), None);
        assert_eq!(share_point(&[0.5], (17, 20)), Some(0.5));
    }

    /// Eight interests pointing three ways: four near x, two near y, two
    /// near z.
    fn eight_interests() -> SemanticProfile {
        let ways: [[f32; 3]; 8] = [
            [1.0, 0.05, 0.0],
            [1.0, 0.0, 0.05],
            [1.0, -0.05, 0.0],
            [1.0, 0.0, -0.05],
            [0.05, 1.0, 0.0],
            [0.0, 1.0, 0.05],
            [0.0, 0.05, 1.0],
            [0.05, 0.0, 1.0],
        ];
        let axes: Vec<(&[f32], f32, f32, f32)> = ways
            .iter()
            .map(|way| (way.as_slice(), 0.9, 0.5, 1.0))
            .collect();
        SemanticProfile::measured(&space(), &axes)
    }

    #[test]
    fn many_interests_are_joined_into_broad_groups_by_where_they_point() {
        let profile = eight_interests().grouped(|groups| {
            groups
                .iter()
                .map(|axes| (format!("Group of {}", axes.len()), None))
                .collect()
        });
        assert_eq!(profile.groups.len(), 3, "{:?}", profile.groups);
        let mut placed: Vec<usize> = profile.groups.iter().flat_map(|g| g.axes.clone()).collect();
        placed.sort_unstable();
        assert_eq!(placed, (0..8).collect::<Vec<_>>());
        let of = |axis: usize| {
            profile
                .groups
                .iter()
                .position(|group| group.axes.contains(&axis))
                .unwrap()
        };
        assert!(of(0) == of(1) && of(1) == of(2) && of(2) == of(3));
        assert_eq!(of(4), of(5));
        assert_eq!(of(6), of(7));
        for group in &profile.groups {
            assert_eq!(group.id, group_id(&profile.axes[group.axes[0]].id));
            assert_eq!(group.name, format!("Group of {}", group.axes.len()));
        }
        // The groups are part of what the revision names, and read back.
        assert_ne!(profile.revision, eight_interests().revision);
        let read = SemanticProfile::decode(&profile.encode().unwrap()).unwrap();
        assert_eq!(read.groups, profile.groups);
        assert_eq!(read.broad_groups(), profile.groups);
    }

    #[test]
    fn a_taste_of_six_interests_or_fewer_draws_each_on_its_own() {
        let ways: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let axes: Vec<(&[f32], f32, f32, f32)> = ways
            .iter()
            .map(|way| (way.as_slice(), 0.9, 0.5, 1.0))
            .collect();
        let plain = SemanticProfile::measured(&space(), &axes);
        let profile = plain.clone().grouped(|_| unreachable!("no group is named"));
        assert!(profile.groups.is_empty());
        // A profile without groups is written as it was before groups.
        assert_eq!(profile.revision, plain.revision);
        assert!(!profile.encode().unwrap().contains("\"groups\""));
        let groups = profile.broad_groups();
        assert_eq!(groups.len(), 3);
        for (at, group) in groups.iter().enumerate() {
            assert_eq!(group.id, profile.axes[at].id);
            assert_eq!(group.name, profile.axes[at].name);
            assert_eq!(group.axes, vec![at]);
        }
    }

    #[test]
    fn a_group_follows_the_id_its_heaviest_interest_carries() {
        let name = |groups: &[Vec<usize>]| -> Vec<(String, Option<String>)> {
            groups.iter().map(|_| ("G".to_string(), None)).collect()
        };
        let earlier = eight_interests().grouped(name);
        let mut renamed = eight_interests();
        for axis in &mut renamed.axes {
            axis.id = format!("{}_new", axis.id);
        }
        // Without members nothing continues: the ids stay new, and each
        // group's id follows its heaviest interest's.
        let built = renamed.grouped(name).continuing(&earlier);
        for group in &built.groups {
            assert_eq!(group.id, group_id(&built.axes[group.axes[0]].id));
        }
        assert_eq!(
            SemanticProfile::decode(&built.encode().unwrap()),
            Some(built)
        );
    }

    #[test]
    fn thirty_interests_are_paired_with_their_earlier_selves_at_once() {
        // Each interest is most like its own earlier self and a little like
        // its neighbours: trying every pairing would take for ever.
        let n: usize = 30;
        let likeness: Vec<Vec<f64>> = (0..n)
            .map(|row| {
                (0..n)
                    .map(|column| match row.abs_diff(column) {
                        0 => 0.9,
                        1 => 0.5,
                        _ => 0.0,
                    })
                    .collect()
            })
            .collect();
        let pairs = best_matching(&likeness);
        assert_eq!(pairs, (0..n).map(|at| (at, at)).collect::<Vec<_>>());
        // Two rows that want one column: the pairing of more likeness in
        // all wins, and a pair of no likeness is never made.
        let pairs = best_matching(&[vec![0.9, 0.8], vec![0.85, 0.0], vec![0.0, 0.0]]);
        assert_eq!(pairs, vec![(0, 1), (1, 0)]);
    }
}
