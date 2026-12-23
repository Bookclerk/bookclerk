//! How a taste takes to dramatisations: full-cast productions, as sold
//! beside the plain narration of the same book.
//!
//! Nobody is asked. The share of dramatisations among the books a taste
//! chose says it: a person who bought a hundred narrations and no
//! dramatisation passes them over, and Discover ranks a dramatisation down
//! for them the more, the surer that is. A title that came with a
//! membership and was never played says little ([`INCLUDED_WEIGHT`]). The
//! share is counted with one dramatisation added, so a small library, which
//! may hold none by chance, hardly moves a rank.

use bookclerk_library::{HeldAs, TasteTitle};

/// Share of dramatisations in a taste from which they rank like any other
/// recording.
const WELCOME_SHARE: f32 = 0.1;

/// What a dramatisation's points are multiplied by for a taste that all
/// but never chose one.
const LEAST_WEIGHT: f32 = 0.25;

/// Share at or under which a taste passes dramatisations over: they stay
/// off the shelves of general suggestions. With the one added, a taste
/// that chose none gets there at 19 books, and one that chose three at 79.
const AVOIDED_SHARE: f32 = 0.05;

/// What a book counts that cost nothing to add and that nobody played or
/// rated, beside 1 for a book someone bought, played or rated. Adding an
/// included title is a click; ten of them say as much as one purchase.
const INCLUDED_WEIGHT: f32 = 0.1;

/// How many books of a taste are dramatisations, each counted by what it
/// says of the taste.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HeldDramatisations {
    /// Books of the taste, podcasts left out.
    books: f32,
    /// Those of them held as a dramatisation.
    dramatised: f32,
}

impl HeldDramatisations {
    /// Counts one book of the taste; a podcast is neither kind.
    ///
    /// # Arguments
    ///
    /// * `book` - The book.
    /// * `listened` - Whether the taste's listening holds the book.
    /// * `multiplier` - How much the book counts in the taste, from 0 to
    ///   1: a household book blended into a member's taste counts less
    ///   than their own.
    pub(crate) fn count(&mut self, book: &TasteTitle, listened: bool, multiplier: f64) {
        if book.is_podcast {
            return;
        }
        let engaged = listened
            || book.is_finished
            || book.rating_overall.is_some()
            || book.rating_story.is_some()
            || book.rating_performance.is_some();
        // Which of two held recordings someone played is not known, so
        // playing the book speaks for the narration.
        let worth = |held: Option<HeldAs>, played: bool| match held {
            None => 0.0,
            Some(HeldAs::Bought) => 1.0,
            Some(HeldAs::Included) if played => 1.0,
            Some(HeldAs::Included) => INCLUDED_WEIGHT,
        };
        let narrated = worth(book.narrated, engaged);
        let dramatised = worth(book.dramatised, engaged && book.narrated.is_none());
        // A multiplier between 0 and 1; its lost digits decide nothing.
        #[allow(clippy::cast_possible_truncation)]
        let multiplier = multiplier as f32;
        self.books += narrated.max(dramatised) * multiplier;
        self.dramatised += dramatised * multiplier;
    }

    /// The share of dramatisations, counted with one more than the taste
    /// holds: 1 for an empty taste.
    fn share(self) -> f32 {
        (self.dramatised + 1.0) / (self.books + 1.0)
    }

    /// What the points of a dramatisation are multiplied by: 1 from
    /// [`WELCOME_SHARE`] up, falling evenly to [`LEAST_WEIGHT`] at none.
    pub(crate) fn weight(self) -> f32 {
        let liking = (self.share() / WELCOME_SHARE).min(1.0);
        LEAST_WEIGHT + (1.0 - LEAST_WEIGHT) * liking
    }

    /// Whether the taste passes dramatisations over ([`AVOIDED_SHARE`]).
    pub(crate) fn avoided(self) -> bool {
        self.share() <= AVOIDED_SHARE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A taste of `books` books, `dramatised` of them dramatisations.
    fn taste(books: f32, dramatised: f32) -> HeldDramatisations {
        HeldDramatisations { books, dramatised }
    }

    #[test]
    fn a_taste_too_small_to_tell_ranks_dramatisations_in_full() {
        for books in [0.0, 1.0, 5.0, 9.0] {
            assert!((taste(books, 0.0).weight() - 1.0).abs() < 1e-6, "{books}");
            assert!(!taste(books, 0.0).avoided());
        }
    }

    #[test]
    fn more_narrations_without_a_dramatisation_weigh_one_down_more() {
        let weights: Vec<f32> = [9.0, 20.0, 50.0, 370.0]
            .iter()
            .map(|books| taste(*books, 0.0).weight())
            .collect();
        assert!(weights.windows(2).all(|w| w[0] > w[1]), "{weights:?}");
        assert!(weights[3] >= LEAST_WEIGHT && weights[3] < 0.3);
        assert!(!taste(18.0, 0.0).avoided());
        assert!(taste(19.5, 0.0).avoided());
        // One or two among hundreds is still passing them over.
        assert!(taste(370.0, 2.0).avoided());
    }

    #[test]
    fn a_taste_that_holds_dramatisations_keeps_them() {
        assert!((taste(370.0, 40.0).weight() - 1.0).abs() < 1e-6);
        assert!(!taste(370.0, 40.0).avoided());
        assert!((taste(30.0, 30.0).weight() - 1.0).abs() < 1e-6);
    }
}
