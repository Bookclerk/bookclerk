//! The stored form of one subject's Discover taste.
//!
//! The candidate fetch reads the library once to load a subject's taste
//! ([`crate::precompute::load_subject_taste`]) and stores what the ranking
//! needs from it in one `discover_tastes` cell: the reader's languages,
//! the liked authors, narrators, categories and series
//! ([`TasteScores`]), the seed works whose embeddings make the centroid,
//! and the shelf context ([`ShelfTaste`]). A ranking then reads that cell
//! instead of the whole library, so its cost follows the subject's
//! candidates, not the library's size.
//!
//! The cell is the compact ranking context and is capped like a stored
//! feed: the database plugins refuse a cell or result over 256 KiB, so a
//! taste whose JSON would be larger keeps only its heaviest entries
//! ([`StoredTaste::encode`]). Entries that are cut carry the least weight,
//! so they move a score the least.
//!
//! The taste's profile ([`crate::taste_profile::SemanticProfile`]: its
//! axes, their works and their scales) is not part of that cell and is
//! never cut. It is stored whole beside it, in pieces when the database's
//! statements are small, as one generation a reader sees whole or not at
//! all (`LibraryStore::publish_discover_taste`).

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};

use crate::precompute::SubjectTaste;
use crate::recommend::{
    build_taste_scores, reader_languages, shelf_taste, ShelfLanguages, TasteScores,
};
use crate::shelves::ShelfTaste;
use crate::taste_profile::SemanticProfile;

/// Format of the stored taste this release writes and reads.
///
/// A stored taste with another format does not decode, counts as missing
/// and is loaded from the library again.
pub const STORED_TASTE_FORMAT: u32 = 6;

/// Most bytes a stored taste's JSON may take once escaped as a JSON string.
///
/// Like [`crate::precompute::STORED_FEED_MAX_BYTES`], this stays under the
/// first-party plugins' 256 KiB cell and result cap with room for the row's
/// other columns.
pub const STORED_TASTE_MAX_BYTES: usize = 128 * 1024;

/// Bytes of a statement's payload kept for the taste upsert's SQL text and
/// its other binds (subject key, scope, timestamp).
pub(crate) const TASTE_STATEMENT_HEADROOM: usize = 1024;

/// The byte budget for a stored taste under a database whose statements
/// carry at most `max_payload_bytes` of SQL and binds: the taste is written
/// as one bind of one statement, so it takes what the statement leaves
/// after [`TASTE_STATEMENT_HEADROOM`], never more than
/// [`STORED_TASTE_MAX_BYTES`]. A database with small statements keeps
/// only the heaviest entries.
pub(crate) fn taste_budget(max_payload_bytes: u32) -> usize {
    let payload =
        usize::try_from(max_payload_bytes.min(bookclerk_plugin_abi::MAX_SCALAR_BYTES)).unwrap_or(0);
    payload
        .saturating_sub(TASTE_STATEMENT_HEADROOM)
        .min(STORED_TASTE_MAX_BYTES)
}

/// How long a stored taste is used before a ranking loads it again.
///
/// Every taste event (a wish, a listening sync, an acquire, a holding
/// added or removed) fetches the subjects it affects again, and each fetch
/// stores a fresh taste. Finishes, ratings and tags send no event, so a
/// taste older than this is loaded again to pick them up.
#[must_use]
pub fn stored_taste_max_age() -> Duration {
    Duration::hours(24)
}

/// What a ranking needs from one subject's taste.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredTaste {
    /// [`STORED_TASTE_FORMAT`] when written.
    format: u32,
    /// The languages the shelves are in: the one the person chose, or
    /// those they listen in.
    pub(crate) languages: ShelfLanguages,
    /// Liked authors, narrators, categories and series, and the seed works.
    pub(crate) scores: TasteScores,
    /// Shelf titles and placement context, wish titles and linked stores
    /// included.
    pub(crate) shelf: ShelfTaste,
    /// The taste's profile, stored beside the cell and joined when the
    /// taste is read ([`Self::read`]); `None` when the taste was stored
    /// without a model, or the profile does not read whole.
    #[serde(skip)]
    pub(crate) profile: Option<SemanticProfile>,
}

impl StoredTaste {
    /// The stored form of `taste`.
    pub(crate) fn of(taste: &SubjectTaste) -> Self {
        let mut shelf = shelf_taste(&taste.books, &taste.weights, &taste.listening);
        shelf.wish_titles.clone_from(&taste.wish_titles);
        for (title, work) in taste.wish_titles.iter().zip(&taste.wish_title_works) {
            if !work.is_empty() {
                shelf.heading_works.insert(
                    crate::shelves::heading_key("wish", title),
                    vec![work.clone()],
                );
            }
        }
        shelf.keep_shown_heading_works();
        shelf.linked_sources.clone_from(&taste.linked_sources);
        let mut scores = build_taste_scores(&taste.books, &taste.weights, &taste.listening);
        // A wish is a seed too: the one signal of a person with no books.
        scores
            .seed_work_ids
            .extend(taste.wish_work_ids.iter().cloned());
        Self {
            format: STORED_TASTE_FORMAT,
            languages: taste.chosen_languages.clone().unwrap_or_else(|| {
                reader_languages(&taste.books, &taste.weights, &taste.listening)
            }),
            scores,
            shelf,
            profile: None,
        }
    }

    /// Whether a ranking in `space` can use this taste as it is.
    ///
    /// Always for the stand-in, whose vectors are not grouped. For a
    /// model's space: when the profile is of that space and was built
    /// once most seed works had a vector, by this release's grouping.
    /// Otherwise the taste is built again.
    pub(crate) fn serves(&self, space: &bookclerk_library::VectorSpace) -> bool {
        crate::embed::is_stand_in(space)
            || self.profile.as_ref().is_some_and(|profile| {
                profile.serves(space) && profile.is_settled() && profile.is_current_grouping()
            })
    }

    /// The stored taste of `row`: its cell with its profile joined.
    /// `None` when the cell is not this release's format.
    pub(crate) fn read(row: &bookclerk_library::StoredDiscoverTaste) -> Option<Self> {
        let mut taste = Self::decode(&row.taste_json)?;
        taste.profile = row
            .profile_json
            .as_deref()
            .and_then(SemanticProfile::decode);
        Some(taste)
    }

    /// Encodes the taste as JSON no larger than `max_bytes` once escaped as
    /// a JSON string, cutting every map and set to its heaviest entries
    /// (and the wish titles to the first ones), halving the count kept
    /// until it fits.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error, or an error when even the uncut parts
    /// (languages and store accounts) pass `max_bytes`.
    pub(crate) fn encode(&mut self, max_bytes: usize) -> serde_json::Result<String> {
        loop {
            let json = serde_json::to_string(self)?;
            let escaped = serde_json::to_string(&json)?.len();
            let largest = self.largest_part();
            if escaped <= max_bytes {
                return Ok(json);
            }
            if largest == 0 {
                return Err(<serde_json::Error as serde::ser::Error>::custom(
                    "the stored taste passes its byte budget with every part cut",
                ));
            }
            self.keep_heaviest(largest / 2);
        }
    }

    /// Decodes a stored taste, or `None` when it is not this release's
    /// format.
    pub(crate) fn decode(json: &str) -> Option<Self> {
        serde_json::from_str::<Self>(json)
            .ok()
            .filter(|t| t.format == STORED_TASTE_FORMAT)
    }

    /// Entries in the largest cuttable map or set.
    fn largest_part(&self) -> usize {
        [
            self.scores.liked_authors.len(),
            self.scores.liked_narrators.len(),
            self.scores.liked_categories.len(),
            self.scores.series_affinity.len(),
            self.scores.seed_work_ids.len(),
            self.shelf.authors.len(),
            self.shelf.narrators.len(),
            self.shelf.categories.len(),
            self.shelf.seed_authors_by_title.len(),
            self.shelf.wish_titles.len(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }

    /// Keeps at most `keep` entries of every cuttable map and set: the
    /// heaviest by weight (series by owned and listened titles), ties and
    /// unweighted entries by key; and the first `keep` wish titles.
    fn keep_heaviest(&mut self, keep: usize) {
        keep_top(&mut self.scores.liked_authors, keep, |w| *w);
        keep_top(&mut self.scores.liked_narrators, keep, |w| *w);
        keep_top(&mut self.scores.liked_categories, keep, |w| *w);
        keep_top(&mut self.scores.series_affinity, keep, |a| {
            f64::from(u32::try_from(a.owned_count).unwrap_or(u32::MAX)) + a.listen_engagement_sum
        });
        keep_top(&mut self.shelf.authors, keep, |(_, w)| *w);
        keep_top(&mut self.shelf.narrators, keep, |(_, w)| *w);
        keep_top(&mut self.shelf.categories, keep, |(_, w)| *w);
        keep_top(&mut self.shelf.seed_authors_by_title, keep, |_| 0.0);
        self.shelf.wish_titles.truncate(keep);
        self.shelf.keep_shown_heading_works();
        self.scores.seed_work_ids = std::mem::take(&mut self.scores.seed_work_ids)
            .into_iter()
            .take(keep)
            .collect();
    }
}

/// Keeps the `keep` entries of `map` with the highest `weight`, ties by key.
fn keep_top<V>(map: &mut HashMap<String, V>, keep: usize, weight: impl Fn(&V) -> f64) {
    if map.len() <= keep {
        return;
    }
    let mut entries: Vec<(String, V)> = std::mem::take(map).into_iter().collect();
    entries
        .sort_by(|(ka, va), (kb, vb)| weight(vb).total_cmp(&weight(va)).then_with(|| ka.cmp(kb)));
    entries.truncate(keep);
    map.extend(entries);
}

/// Whether a taste computed at `computed_at` is still used at `now`.
pub(crate) fn is_fresh(computed_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now.signed_duration_since(computed_at) < stored_taste_max_age()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use sha2::Digest as _;

    /// A statement size that cuts a wide taste down to a few entries.
    const SMALL_STATEMENT_BYTES: u32 = 3_667;

    /// A taste with `n` liked authors weighted by index, and the same
    /// shelf authors.
    fn wide(n: usize) -> StoredTaste {
        let mut taste = StoredTaste {
            format: STORED_TASTE_FORMAT,
            ..Default::default()
        };
        for i in 0..n {
            let name = format!("author number {i:06} with a long name");
            let weight = f64::from(u32::try_from(i).unwrap());
            taste.scores.liked_authors.insert(name.clone(), weight);
            taste.shelf.authors.insert(name.clone(), (name, weight));
            taste.scores.seed_work_ids.insert(format!("work-{i:06}"));
        }
        taste.languages = ShelfLanguages::Only(BTreeSet::from(["en".to_string()]));
        taste
    }

    #[test]
    fn the_budget_follows_the_database_statement_size() {
        assert_eq!(taste_budget(u32::MAX), STORED_TASTE_MAX_BYTES);
        let small = taste_budget(SMALL_STATEMENT_BYTES);
        assert!(small > 0 && small < 4 * 1024);
        assert_eq!(taste_budget(512), 0);
        // A wide taste still stores under a small budget, keeping its
        // heaviest authors.
        let mut taste = wide(500);
        let json = taste.encode(small).unwrap();
        assert!(serde_json::to_string(&json).unwrap().len() <= small);
        let back = StoredTaste::decode(&json).unwrap();
        assert!(back
            .scores
            .liked_authors
            .contains_key("author number 000499 with a long name"));
    }

    #[test]
    fn the_profile_is_not_part_of_the_cell_and_is_never_cut_with_it() {
        use crate::taste_profile::{AxisDraft, ProfileMember, SeedCoverage};
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/test".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let vectors: Vec<Vec<f32>> = (0..300_u16)
            .map(|i| vec![1.0, f32::from(i) * 0.001, 0.0])
            .collect();
        let draft = AxisDraft {
            name: "Wide".into(),
            named_after: None,
            members: vectors
                .iter()
                .enumerate()
                .map(|(i, vector)| {
                    (
                        ProfileMember {
                            work_id: format!("axis-work-{i:04}"),
                            weight: 1.0,
                            evidence: Vec::new(),
                            also: Vec::new(),
                            built_with: None,
                        },
                        vector.as_slice(),
                    )
                })
                .collect(),
        };
        let profile = SemanticProfile::assemble(
            &space,
            vec![draft],
            Vec::new(),
            None,
            SeedCoverage {
                wanted: 300,
                with_vector: 300,
            },
        );
        let mut taste = wide(500);
        taste.profile = Some(profile.clone());
        // A budget that cuts the cell to a few entries leaves the profile
        // with every work.
        let small = taste_budget(SMALL_STATEMENT_BYTES);
        let json = taste.encode(small).unwrap();
        assert!(
            !json.contains("axis-work-0000"),
            "the profile is not in the cell"
        );
        assert!(taste.scores.liked_authors.len() < 500);
        assert_eq!(taste.profile.as_ref().unwrap().axes[0].members.len(), 300);
        let row = bookclerk_library::StoredDiscoverTaste {
            taste_json: json,
            seed_scope: bookclerk_library::SeedScope::Own,
            computed_at: Utc::now(),
            profile_json: Some(profile.encode().unwrap()),
            generation: bookclerk_library::TasteGeneration::new("g1"),
            revision: bookclerk_library::TasteRevision::new(1),
            input_digest: None,
            input_fence: None,
        };
        let back = StoredTaste::read(&row).unwrap();
        assert_eq!(back.profile, Some(profile.clone()));
        // A profile that does not read whole is none, and the taste is
        // then not served in a model's space.
        let torn = bookclerk_library::StoredDiscoverTaste {
            profile_json: row
                .profile_json
                .as_ref()
                .map(|json| json[..200].to_string()),
            ..row.clone()
        };
        let without = StoredTaste::read(&torn).unwrap();
        assert_eq!(without.profile, None);
        assert!(!without.serves(&space));
        assert!(back.serves(&space));
        assert!(without.serves(&crate::embed::stand_in_space()));
        let other = bookclerk_library::VectorSpace {
            revision: "r2".into(),
            ..space.clone()
        };
        assert!(!back.serves(&other));
        // A profile written before profiles carried their grouping reads,
        // but is built again by this release's grouping.
        let json = profile.encode().unwrap();
        // As such a profile was written: no grouping, and its revision the
        // digest of that text.
        let emptied = json
            .replace(&format!(",\"grouping\":{}", profile.grouping), "")
            .replacen(
                &format!("\"revision\":\"{}\"", profile.revision),
                "\"revision\":\"\"",
                1,
            );
        assert!(!emptied.contains("grouping"));
        let mut revision = hex::encode(sha2::Sha256::digest(emptied.as_bytes()));
        revision.truncate(16);
        let old_json = emptied.replacen(
            "\"revision\":\"\"",
            &format!("\"revision\":\"{revision}\""),
            1,
        );
        let old = SemanticProfile::decode(&old_json).unwrap();
        assert_eq!(old.grouping, 0);
        assert!(!old.is_current_grouping());
        assert!(profile.is_current_grouping());
        let regrouped = StoredTaste::read(&bookclerk_library::StoredDiscoverTaste {
            profile_json: Some(old_json),
            ..row.clone()
        })
        .unwrap();
        assert!(regrouped.profile.is_some());
        assert!(!regrouped.serves(&space));
    }

    #[test]
    fn long_wish_titles_are_cut_to_fit() {
        let mut taste = wide(2);
        taste.shelf.wish_titles = (0..64)
            .map(|i| format!("{i:02}{}", "w".repeat(8 * 1024)))
            .collect();
        let json = taste.encode(STORED_TASTE_MAX_BYTES).unwrap();
        assert!(serde_json::to_string(&json).unwrap().len() <= STORED_TASTE_MAX_BYTES);
        let back = StoredTaste::decode(&json).unwrap();
        assert!(!back.shelf.wish_titles.is_empty());
        assert!(back.shelf.wish_titles[0].starts_with("00"));
    }

    #[test]
    fn a_taste_that_cannot_fit_is_refused() {
        let mut taste = wide(2);
        taste.languages = ShelfLanguages::Only(BTreeSet::from(["l".repeat(4 * 1024)]));
        assert!(taste.encode(1024).is_err());
    }

    #[test]
    fn a_small_taste_round_trips_whole() {
        let mut taste = wide(10);
        let json = taste.encode(STORED_TASTE_MAX_BYTES).unwrap();
        assert_eq!(StoredTaste::decode(&json), Some(wide(10)));
    }

    #[test]
    fn a_large_taste_keeps_its_heaviest_entries_within_the_budget() {
        let mut taste = wide(10_000);
        let json = taste.encode(STORED_TASTE_MAX_BYTES).unwrap();
        assert!(serde_json::to_string(&json).unwrap().len() <= STORED_TASTE_MAX_BYTES);
        let back = StoredTaste::decode(&json).unwrap();
        assert!(back.scores.liked_authors.len() < 10_000);
        assert!(!back.scores.liked_authors.is_empty());
        let lightest_kept = back
            .scores
            .liked_authors
            .values()
            .copied()
            .fold(f64::INFINITY, f64::min);
        // Every cut author weighed less than every kept one.
        let kept = back.scores.liked_authors.len();
        assert_eq!(
            lightest_kept,
            f64::from(u32::try_from(10_000 - kept).unwrap())
        );
        assert_eq!(
            back.languages,
            ShelfLanguages::Only(BTreeSet::from(["en".to_string()]))
        );
    }

    #[test]
    fn another_format_does_not_decode() {
        let mut taste = wide(1);
        taste.format = STORED_TASTE_FORMAT + 1;
        let json = serde_json::to_string(&taste).unwrap();
        assert_eq!(StoredTaste::decode(&json), None);
        assert_eq!(StoredTaste::decode("not json"), None);
    }

    #[test]
    fn a_taste_is_fresh_for_a_day() {
        let now = Utc::now();
        assert!(is_fresh(now - Duration::hours(23), now));
        assert!(!is_fresh(now - Duration::hours(25), now));
    }
}
