//! What the books of a series or person are known for: the genres and
//! themes most of them share, named the way a taste's interests are.
//!
//! A genre or theme is a concept of the bundled genre vocabulary, so one
//! kind of book has one name whatever each store calls it, and its id
//! opens the Library filtered by it. The themes the vocabulary has no
//! concept for come from the books' descriptions, by the same phrases
//! [`crate::name_axes`] may name an interest after. See
//! `docs/internals/discovery.md`, *Similar series and people*.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};

use crate::genre_concepts::GenreFacet;
use crate::precompute::BROAD_GENRES;
use crate::taste_axes::{count, description_phrases, NAME_MIN_DISTINCT};

/// Most genres listed.
const MAX_GENRES: usize = 4;

/// Most themes listed.
const MAX_THEMES: usize = 6;

/// Share of the books with a genre that must carry one for it to be
/// listed, or for two series or people to share it.
const GENRE_MIN_SHARE: f64 = 1.0 / 3.0;

/// The same for a theme of the vocabulary: stores name those far less
/// often than genres.
const THEME_MIN_SHARE: f64 = 0.25;

/// Share of the described books a phrase must be in to be a theme.
const PHRASE_MIN_SHARE: f64 = 1.0 / 3.0;

/// A genre is left out for a narrower one below it that at least this
/// share of its books carry: "Epic Fantasy" says more than "Fantasy".
const NARROW_SHARE: f64 = 0.5;

/// Fewest books that must agree on a genre or theme when there are more
/// than one to ask.
const LEAST_BOOKS: usize = 2;

/// A genre or theme of a book.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Label {
    /// What tells it from every other: a concept's id, or a phrase in
    /// lower case.
    key: String,
    /// The name shown.
    name: String,
    /// Where it comes from.
    kind: LabelKind,
}

/// Where a label comes from, which says what share of the books must carry
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LabelKind {
    /// A genre of the vocabulary.
    Genre,
    /// A theme of the vocabulary.
    Theme,
    /// A phrase of the books' descriptions.
    Phrase,
}

impl LabelKind {
    /// The share of the books that could carry it which must.
    const fn least_share(self) -> f64 {
        match self {
            Self::Genre => GENRE_MIN_SHARE,
            Self::Theme => THEME_MIN_SHARE,
            Self::Phrase => PHRASE_MIN_SHARE,
        }
    }
}

/// One book with the genres and themes it carries.
#[derive(Debug, Clone)]
pub struct LabelledBook {
    /// The library's id of the work.
    work_id: String,
    /// What it carries, each once: concepts with those above them, and the
    /// phrases of its description.
    labels: Vec<Label>,
    /// Whether any genre of it is known.
    has_genres: bool,
    /// Whether it has a description.
    has_description: bool,
}

impl LabelledBook {
    /// The library's id of the work.
    #[must_use]
    pub fn work_id(&self) -> &str {
        &self.work_id
    }

    /// Reads what a book carries.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The library's id of the work.
    /// * `genres` - Its genre text, as stores give it.
    /// * `description` - Its synopsis; may contain HTML.
    #[must_use]
    pub fn of(work_id: &str, genres: Option<&str>, description: Option<&str>) -> Self {
        let vocabulary = bookclerk_genres::Vocabulary::bundled();
        let named: Vec<_> = genres
            .map(|text| bookclerk_library::genre_concepts_of(&[text]))
            .unwrap_or_default()
            .iter()
            .filter_map(|genre| {
                vocabulary.concept(&bookclerk_genres::ConceptId::parse(&genre.id).ok()?)
            })
            .collect();
        let mut labels: Vec<Label> = vocabulary
            .with_ancestors(&named)
            .into_iter()
            .filter(|concept| !BROAD_GENRES.contains(&concept.label.to_lowercase().as_str()))
            .filter_map(|concept| {
                let kind = match GenreFacet::from(concept.facet) {
                    GenreFacet::Genre => LabelKind::Genre,
                    GenreFacet::Theme => LabelKind::Theme,
                    // Who a book is for and how it is made say nothing of
                    // what it is about.
                    GenreFacet::Audience | GenreFacet::Form => return None,
                };
                Some(Label {
                    key: concept.id.as_str().to_string(),
                    name: concept.label.clone(),
                    kind,
                })
            })
            .collect();
        let has_genres = !named.is_empty();
        let description = description.filter(|text| !text.trim().is_empty());
        labels.extend(
            description
                .map(description_phrases)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, key)| Label {
                    key,
                    name,
                    kind: LabelKind::Phrase,
                }),
        );
        Self {
            work_id: work_id.to_string(),
            labels,
            has_genres,
            has_description: description.is_some(),
        }
    }

    /// Whether the book carries the label with `key` of `kind`.
    fn carries(&self, key: &str, kind: LabelKind) -> bool {
        self.labels
            .iter()
            .any(|label| label.kind == kind && label.key == key)
    }
}

/// How many books carry each label, and how many could, counted once for
/// all labels.
struct Tally<'a> {
    /// Books that carry a label, by its kind and key.
    carriers: HashMap<(LabelKind, &'a str), usize>,
    /// Books with a genre known.
    with_genres: usize,
    /// Books with a description.
    with_description: usize,
}

impl<'a> Tally<'a> {
    /// Counts `books`.
    fn of(books: impl IntoIterator<Item = &'a LabelledBook>) -> Self {
        let mut tally = Self {
            carriers: HashMap::new(),
            with_genres: 0,
            with_description: 0,
        };
        for book in books {
            tally.with_genres += usize::from(book.has_genres);
            tally.with_description += usize::from(book.has_description);
            // A book has each label once.
            for label in &book.labels {
                *tally
                    .carriers
                    .entry((label.kind, label.key.as_str()))
                    .or_default() += 1;
            }
        }
        tally
    }

    /// The books that could carry a label of `kind` at all: one nothing is
    /// known of has no say in what the books share.
    const fn voters(&self, kind: LabelKind) -> usize {
        match kind {
            LabelKind::Genre | LabelKind::Theme => self.with_genres,
            LabelKind::Phrase => self.with_description,
        }
    }

    /// The share of the books that could carry the label and do, and how
    /// many they are.
    fn share(&self, key: &str, kind: LabelKind) -> (f64, usize) {
        let carriers = self.carriers.get(&(kind, key)).copied().unwrap_or(0);
        (count(carriers) / count(self.voters(kind).max(1)), carriers)
    }
}

/// A genre or theme the books of a series or person are known for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct KnownLabel {
    /// The genre concept's id, which `genre` of `GET /api/library/works`
    /// takes; absent for a theme read from the books' descriptions.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "space-opera")]
    pub id: Option<String>,
    /// The name shown.
    #[schema(example = "Space Opera")]
    pub label: String,
    /// What two books' labels are compared by: the id, or the phrase in
    /// lower case as it was read, which the name shown need not lead back
    /// to.
    #[serde(skip)]
    key: String,
    /// The works of the series or person that carry it.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    pub work_ids: Vec<String>,
}

/// What the books of a series or person are known for, best first.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct KnownFor {
    /// Genres, at most 4.
    pub genres: Vec<KnownLabel>,
    /// Themes, at most 6.
    pub themes: Vec<KnownLabel>,
}

impl KnownFor {
    /// The genres and themes `books` carry as well, by name: why the two
    /// are alike.
    ///
    /// # Arguments
    ///
    /// * `books` - The books of another series or person.
    /// * `most` - Most names given.
    ///
    /// # Returns
    ///
    /// The names, genres first, each in this order.
    #[must_use]
    pub fn shared_with<B: Borrow<LabelledBook>>(&self, books: &[B], most: usize) -> Vec<String> {
        let tally = Tally::of(books.iter().map(Borrow::borrow));
        let genres = self.genres.iter().map(|label| (label, LabelKind::Genre));
        let themes = self.themes.iter().map(|label| {
            let kind = match label.id {
                Some(_) => LabelKind::Theme,
                None => LabelKind::Phrase,
            };
            (label, kind)
        });
        genres
            .chain(themes)
            .filter(|(label, kind)| tally.share(&label.key, *kind).0 >= kind.least_share())
            .map(|(label, _)| label.label.clone())
            .take(most)
            .collect()
    }
}

/// A label with how it is judged.
struct Judged {
    /// The label.
    label: Label,
    /// How many of the books carry it.
    books: usize,
    /// Its share among the books, and what of that the other books lack.
    score: f64,
}

/// What `own` is known for.
///
/// A genre or theme is listed when enough of the books that could carry it
/// do; those the other books lack come first. A phrase must also set the
/// books apart, or it is only how descriptions are written.
///
/// # Arguments
///
/// * `own` - The books of the series or person.
/// * `others` - Other books of the library, to tell what is theirs from
///   what most books carry; may be empty.
/// * `names` - The series or person and those named with them: a phrase
///   that holds a word of these ("Expanse Novel") is no theme.
#[must_use]
pub fn known_for(own: &[LabelledBook], others: &[LabelledBook], names: &[&str]) -> KnownFor {
    let named: HashSet<String> = names
        .iter()
        .flat_map(|name| name.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| word.chars().count() > 2)
        .map(str::to_lowercase)
        .collect();
    let mut seen: HashMap<(&str, bool), &Label> = HashMap::new();
    for label in own.iter().flat_map(|book| &book.labels) {
        let phrase = label.kind == LabelKind::Phrase;
        if phrase && label.key.split(' ').any(|word| named.contains(word)) {
            continue;
        }
        seen.entry((label.key.as_str(), phrase)).or_insert(label);
    }
    let (inside_own, elsewhere) = (Tally::of(own), Tally::of(others));
    let mut judged: Vec<Judged> = seen
        .into_values()
        .filter_map(|label| {
            let voters = inside_own.voters(label.kind);
            let (inside, books) = inside_own.share(&label.key, label.kind);
            let least = match label.kind {
                LabelKind::Genre | LabelKind::Theme => LEAST_BOOKS.min(voters),
                // One description is one book's own words.
                LabelKind::Phrase => LEAST_BOOKS,
            };
            if books < least || inside < label.kind.least_share() {
                return None;
            }
            let distinct = inside - elsewhere.share(&label.key, label.kind).0;
            if label.kind == LabelKind::Phrase && distinct < NAME_MIN_DISTINCT {
                return None;
            }
            Some(Judged {
                label: label.clone(),
                books,
                score: inside + distinct,
            })
        })
        .collect();
    judged.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.label.key.len().cmp(&a.label.key.len()))
            .then_with(|| a.label.key.cmp(&b.label.key))
    });
    let narrower = |of: &Judged| {
        judged.iter().any(|other| {
            other.label.kind == of.label.kind
                && count(other.books) >= count(of.books) * NARROW_SHARE
                && is_above(&of.label.key, &other.label.key)
        })
    };
    let concepts = |kind: LabelKind, most: usize| -> Vec<KnownLabel> {
        judged
            .iter()
            .filter(|judged| judged.label.kind == kind && !narrower(judged))
            .take(most)
            .map(|judged| known(judged, own))
            .collect()
    };
    let genres = concepts(LabelKind::Genre, MAX_GENRES);
    let mut themes = concepts(LabelKind::Theme, MAX_THEMES);
    for phrase in judged
        .iter()
        .filter(|judged| judged.label.kind == LabelKind::Phrase)
    {
        if themes.len() >= MAX_THEMES {
            break;
        }
        let said = genres.iter().chain(&themes).any(|kept| {
            let kept = kept.label.to_lowercase();
            kept.contains(&phrase.label.key) || phrase.label.key.contains(&kept)
        });
        if !said {
            themes.push(known(phrase, own));
        }
    }
    KnownFor { genres, themes }
}

/// Whether the concept `above` is one of those over `below`.
fn is_above(above: &str, below: &str) -> bool {
    bookclerk_genres::ConceptId::parse(below).is_ok_and(|below| {
        bookclerk_genres::Vocabulary::bundled()
            .ancestors(&below)
            .iter()
            .any(|concept| concept.id.as_str() == above)
    })
}

/// `judged` as it is listed, with the books of `own` that carry it.
fn known(judged: &Judged, own: &[LabelledBook]) -> KnownLabel {
    let label = &judged.label;
    KnownLabel {
        id: (label.kind != LabelKind::Phrase).then(|| label.key.clone()),
        label: label.name.clone(),
        key: label.key.clone(),
        work_ids: own
            .iter()
            .filter(|book| book.carries(&label.key, label.kind))
            .map(|book| book.work_id.clone())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A book filed under `genres` and described by `description`.
    fn book(id: &str, genres: &str, description: &str) -> LabelledBook {
        LabelledBook::of(id, Some(genres), Some(description))
    }

    /// The names of `labels`.
    fn names(labels: &[KnownLabel]) -> Vec<&str> {
        labels.iter().map(|label| label.label.as_str()).collect()
    }

    /// The name shown of a phrase in Turkish does not lower to the phrase.
    #[test]
    fn a_phrase_is_compared_as_it_was_read() {
        let own = [
            book("a", "Fantasy", "ışık hızı"),
            book("b", "Fantasy", "ışık hızı"),
        ];
        let known = known_for(&own, &[], &[]);
        assert_eq!(names(&known.themes), ["Işık Hızı"]);
        let shared = known.shared_with(&[book("c", "Horror", "ışık hızı")], 3);
        assert_eq!(shared, ["Işık Hızı"]);
    }

    #[test]
    fn a_narrow_genre_stands_for_the_broad_one_above_it() {
        let own = [
            book(
                "a",
                "Science Fiction & Fantasy > Fantasy > Epic Fantasy",
                "A war.",
            ),
            book("b", "Epic Fantasy, Fiction", "A quest."),
            book("c", "Fantasy", "A tower."),
        ];
        let known = known_for(&own, &[], &[]);
        assert_eq!(names(&known.genres), ["Epic Fantasy"], "{known:?}");
        assert_eq!(known.genres[0].id.as_deref(), Some("epic-fantasy"));
        assert_eq!(known.genres[0].work_ids, ["a", "b"]);
    }

    #[test]
    fn what_other_books_lack_comes_first_and_one_book_of_many_says_nothing() {
        let own = [
            book("a", "Epic Fantasy, Romance", ""),
            book("b", "Epic Fantasy, Romance", ""),
            book("c", "Epic Fantasy, Romance, Horror", ""),
        ];
        let others = [book("x", "Epic Fantasy", ""), book("y", "Epic Fantasy", "")];
        let known = known_for(&own, &others, &[]);
        assert_eq!(names(&known.genres), ["Romance", "Epic Fantasy"]);
        let one = known_for(&own[2..], &[], &[]);
        assert!(
            names(&one.genres).contains(&"Horror"),
            "a single book speaks for itself: {one:?}"
        );
    }

    #[test]
    fn a_phrase_the_books_share_is_a_theme_unless_it_names_them() {
        let own = [
            book(
                "a",
                "",
                "A generation ship drifts. The third Expanse novel.",
            ),
            book("b", "", "Aboard a generation ship. Another Expanse novel."),
            book("c", "Coming of Age", "The generation ship lands."),
        ];
        let known = known_for(&own, &[], &["The Expanse"]);
        assert_eq!(
            names(&known.themes),
            ["Coming of Age", "Generation Ship"],
            "{known:?}"
        );
        assert_eq!(known.themes[1].id, None);
        assert_eq!(known.themes[1].work_ids, ["a", "b", "c"]);
        // Every book says it: it tells nothing of these.
        let same = known_for(&own, &own, &["The Expanse"]);
        assert_eq!(names(&same.themes), ["Coming of Age"]);
    }

    #[test]
    fn two_are_alike_by_what_enough_of_both_carry() {
        let own = [
            book("a", "Epic Fantasy", "The dragon rider falls."),
            book("b", "Epic Fantasy", "The dragon rider returns."),
        ];
        let known = known_for(&own, &[], &[]);
        let other = [
            book("x", "Epic Fantasy", "One dragon rider."),
            book("y", "Horror", "Nothing."),
        ];
        assert_eq!(
            known.shared_with(&other, 3),
            ["Epic Fantasy", "Dragon Rider"]
        );
        assert_eq!(known.shared_with(&other, 1), ["Epic Fantasy"]);
        assert!(known
            .shared_with(&[book("z", "History", "A siege.")], 3)
            .is_empty());
        assert!(known.shared_with::<LabelledBook>(&[], 3).is_empty());
    }
}
