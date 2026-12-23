//! What patrons played and liked of the shelves, for the Library's stats.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_library::{LibraryError, LibraryStore, PatronRating, ShelfWork, LISTENED_DAY_MS};
use serde::Serialize;

use super::shelves::{added_rank, first_by, LISTED};

/// How many books that wait for a first listener the page may offer.
const WAITING: usize = 12;

/// How many patrons must have rated a book before their mean is told: the
/// stars a patron gives are their own, and a mean of one or two says what
/// each gave.
const LOVED_BY: u32 = 3;

/// The mean rating from which patrons love a book.
const LOVED_FROM: f64 = 4.0;

/// A book patrons rated.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct LovedJson {
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    pub(super) work_id: String,
    /// The mean of the ratings, up to 5.
    #[schema(example = 4.75)]
    rating: f64,
    /// How many patrons rated it.
    #[schema(example = 4)]
    ratings: usize,
}

/// What the patrons who show their listening did with the shelves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct ReadersJson {
    /// How many of the books at least one of them played or finished.
    #[schema(example = 61)]
    played: usize,
    /// Up to 12 books none of them has, the newest first.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    pub(super) waiting: Vec<String>,
    /// The books they rated highest, from 4 up, of those at least three of
    /// them rated.
    pub(super) loved: Vec<LovedJson>,
}

/// What `ids` did with the held works.
///
/// # Arguments
///
/// * `library` - The library.
/// * `works` - The held works the caller may see.
/// * `ids` - The patrons who show their listening.
///
/// # Errors
///
/// Returns the read error.
pub(super) async fn readers(
    library: &LibraryStore,
    works: &[ShelfWork],
    ids: &[i64],
) -> Result<ReadersJson, LibraryError> {
    let (heard, finished, ratings) = tokio::try_join!(
        library.listening_by_edition(ids, 0..i64::MAX),
        library.finished_works(ids),
        library.ratings_by(ids),
    )?;
    let work_of = library
        .works_of_editions(
            heard
                .iter()
                .filter(|heard| heard.total_ms >= LISTENED_DAY_MS)
                .map(|heard| heard.edition_id.clone())
                .collect(),
        )
        .await?;
    let played: BTreeSet<&str> = work_of
        .values()
        .chain(finished.iter().map(|book| &book.work_id))
        .map(String::as_str)
        .collect();
    let waits: Vec<ShelfWork> = works
        .iter()
        .filter(|work| !played.contains(work.work_id.as_str()))
        .cloned()
        .collect();
    Ok(ReadersJson {
        played: works.len() - waits.len(),
        waiting: first_by(&waits, WAITING, added_rank),
        loved: loved(works, &ratings),
    })
}

/// The works `ratings` put highest, of those [`LOVED_BY`] patrons or more
/// rated 4 or more on the whole.
pub(super) fn loved(works: &[ShelfWork], ratings: &[PatronRating]) -> Vec<LovedJson> {
    let held: BTreeSet<&str> = works.iter().map(|work| work.work_id.as_str()).collect();
    let mut of: BTreeMap<&str, (f64, u32)> = BTreeMap::new();
    for rating in ratings {
        if held.contains(rating.work_id.as_str()) {
            let (sum, count) = of.entry(&rating.work_id).or_default();
            *sum += rating.rating;
            *count += 1;
        }
    }
    let mut loved: Vec<LovedJson> = of
        .into_iter()
        .filter(|(_, (_, count))| *count >= LOVED_BY)
        .map(|(work, (sum, count))| LovedJson {
            work_id: work.to_string(),
            rating: sum / f64::from(count),
            ratings: usize::try_from(count).unwrap_or(usize::MAX),
        })
        .filter(|loved| loved.rating >= LOVED_FROM)
        .collect();
    loved.sort_by(|a, b| {
        b.rating
            .total_cmp(&a.rating)
            .then_with(|| b.ratings.cmp(&a.ratings))
            .then_with(|| a.work_id.cmp(&b.work_id))
    });
    loved.truncate(LISTED);
    loved
}
