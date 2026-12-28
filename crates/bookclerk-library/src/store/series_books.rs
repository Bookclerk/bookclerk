//! The books of a series: which entries belong to which recordings, and how
//! many books they are.
//!
//! A series entry belongs to a language ([`series_entries::Model::language`]):
//! a publisher's series of translations is a series of those recordings, not
//! of the original's. So a work shows the series of the recordings the
//! library holds of it, and a series lists a work only in its own language.
//!
//! Every place that says how much of a series the library has counts with
//! [`SeriesBooks::count`], so a book's page, the series' page and the
//! statistics agree (`docs/internals/discovery.md`, *Series tracks and
//! wishes*).

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_resolve::{BookTitle, Place};
use sea_orm::sea_query::{Condition, Expr, ExprTrait as _, Query};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::entity_pages::{held_recordings, reading_order, EntityRef, SeriesEntryRow, SeriesPlace};
use super::library_model::find_chunked_paged;
use super::recording_tracks::{group_by_track, TrackGroup, WorkRecording};
use super::LibraryStore;
use crate::entities::{contributors, expressions, series, series_entries};
use crate::error::Result;

/// How much of a series the library has, in books.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeriesCount {
    /// How many of its books the library holds.
    pub held: usize,
    /// How many books it is known to have.
    pub books: usize,
}

/// A series with its entries and the recordings they belong to.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesBooks {
    /// The series.
    pub series: EntityRef,
    /// Its entries, one per work, in reading order.
    pub entries: Vec<SeriesEntryRow>,
    /// Its works by kind of recording.
    pub tracks: Vec<TrackGroup>,
    /// The folded names of the authors of each work that shares its place
    /// with another ([`LibraryStore::name_authors_of_shared_places`]). One
    /// that is not here may be by anyone.
    pub authors: BTreeMap<String, BTreeSet<String>>,
}

/// One book of a series while its listings are gathered.
struct Book {
    /// Its place, when the series numbers it.
    place: Option<f64>,
    /// The titles its copies give it, none of which says anything against
    /// another's.
    titles: Vec<BookTitle>,
    /// Its authors, as far as any of its listings' works names them.
    authors: BTreeSet<String>,
    /// Whether the library holds it.
    held: bool,
    /// The works that are copies of it.
    works: Vec<String>,
}

impl Book {
    /// Whether `other` is a copy of it: at its place, not by other authors,
    /// and under one of its titles while no two of theirs name different
    /// books.
    fn is(&self, other: &Self) -> bool {
        self.place.is_some()
            && self.place == other.place
            && (self.authors.is_empty()
                || other.authors.is_empty()
                || !self.authors.is_disjoint(&other.authors))
            && BookTitle::all_name_one_book(self.pairs(other))
    }

    /// Each of its titles with each of `other`'s.
    fn pairs<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = (&'a BookTitle, &'a BookTitle)> {
        let theirs = &other.titles;
        self.titles
            .iter()
            .flat_map(move |a| theirs.iter().map(move |b| (a, b)))
    }

    /// How much the title that says most says ([`BookTitle::detail`]).
    fn detail(&self) -> usize {
        self.titles.iter().map(BookTitle::detail).max().unwrap_or(0)
    }
}

/// One box set of a series while its listings are gathered.
struct BoxSet {
    /// The places it names; empty when the series numbers it as one book or
    /// not at all.
    places: Vec<f64>,
    /// The titles its copies give it.
    titles: Vec<BookTitle>,
    /// Whether the library holds it.
    held: bool,
    /// The works that are copies of it.
    works: Vec<String>,
}

impl BoxSet {
    /// Whether `other` is a copy of it: it names the same places, or they
    /// have a title in common when neither names any.
    fn is(&self, other: &Self) -> bool {
        self.places == other.places
            && (!self.places.is_empty()
                || self.titles.iter().any(|title| other.titles.contains(title)))
    }
}

/// The books of one track of a series.
#[derive(Default)]
struct Gathered {
    /// Those sold on their own.
    books: Vec<Book>,
    /// How many more the library holds in box sets only.
    in_sets_only: usize,
    /// Its box sets.
    sets: Vec<BoxSet>,
}

impl Gathered {
    /// Adds a box set, to the copies of it that are there already.
    fn add_set(&mut self, set: BoxSet) {
        match self.sets.iter_mut().find(|known| known.is(&set)) {
            Some(known) => {
                known.held |= set.held;
                known.titles.extend(set.titles);
                known.works.extend(set.works);
            }
            None => self.sets.push(set),
        }
    }

    /// The box sets there are to have in a series that is sold no other
    /// way: those held, and those that contain a place no held one does.
    fn sets_to_have(&self) -> impl Iterator<Item = &BoxSet> {
        let held: Vec<f64> = self
            .sets
            .iter()
            .filter(|set| set.held)
            .flat_map(|set| set.places.iter().copied())
            .collect();
        self.sets.iter().filter(move |set| {
            set.held || set.places.is_empty() || set.places.iter().any(|at| !held.contains(at))
        })
    }
}

impl SeriesBooks {
    /// Counts the books of one track.
    ///
    /// - Works at one place with one title are one book, however many
    ///   stores sell it.
    /// - A box set is no book of its own. One the library holds counts for
    ///   the books at the places it names, also for those no store sells on
    ///   their own; it is counted itself only in a series that is sold no
    ///   other way, once for all stores' copies, and not when the sets the
    ///   library holds contain all of it.
    /// - A held copy whose title fits several books at its place is one of
    ///   them: it counts for one only when the library holds none of them
    ///   otherwise.
    /// - A book or box set that is not out yet counts once the library holds
    ///   it.
    ///
    /// # Arguments
    ///
    /// * `track` - One of [`Self::tracks`].
    /// * `visible` - The works the reader may see; `None` for all of them.
    /// * `today` - The date (`2026-12-26`) that tells what is out.
    #[must_use]
    pub fn count(
        &self,
        track: &TrackGroup,
        visible: Option<&BTreeSet<String>>,
        today: &str,
    ) -> SeriesCount {
        let gathered = self.gather(track, visible, today);
        if gathered.books.is_empty() {
            return SeriesCount {
                held: gathered.sets_to_have().filter(|set| set.held).count(),
                books: gathered.sets_to_have().count(),
            };
        }
        let held = gathered.books.iter().filter(|book| book.held).count();
        SeriesCount {
            held: held + gathered.in_sets_only,
            books: gathered.books.len() + gathered.in_sets_only,
        }
    }

    /// The books [`Self::count`] counts that the library lacks.
    ///
    /// # Arguments
    ///
    /// As [`Self::count`].
    ///
    /// # Returns
    ///
    /// The works that are copies of each such book, any of which would do.
    #[must_use]
    pub fn lacking(
        &self,
        track: &TrackGroup,
        visible: Option<&BTreeSet<String>>,
        today: &str,
    ) -> Vec<Vec<String>> {
        let gathered = self.gather(track, visible, today);
        if gathered.books.is_empty() {
            return gathered
                .sets_to_have()
                .filter(|set| !set.held)
                .map(|set| set.works.clone())
                .collect();
        }
        let books = gathered.books.into_iter();
        books
            .filter(|book| !book.held)
            .map(|book| book.works)
            .collect()
    }

    /// Gathers the books of one track; see [`Self::count`].
    fn gather(
        &self,
        track: &TrackGroup,
        visible: Option<&BTreeSet<String>>,
        today: &str,
    ) -> Gathered {
        let language = track.track.language.as_deref();
        let mut copies: Vec<Book> = Vec::new();
        let mut out = Gathered::default();
        for entry in &self.entries {
            let Some(work) = track.works.get(&entry.work_id) else {
                continue;
            };
            if visible.is_some_and(|ids| !ids.contains(&entry.work_id)) {
                continue;
            }
            // Stored dates start with the day, so they compare as text.
            let announced = work
                .published_at
                .as_deref()
                .is_some_and(|date| date.get(..10).unwrap_or(date) > today);
            if announced && !work.held {
                continue;
            }
            let mut titles: Vec<BookTitle> = work
                .titles
                .iter()
                .map(|title| BookTitle::read(title, &self.series.name))
                .collect();
            let sold_as_set = !titles.is_empty() && titles.iter().all(BookTitle::is_box_set);
            let place = entry
                .place_in(language)
                .position
                .as_deref()
                .and_then(Place::read);
            let place = match place {
                Some(Place::Several(..)) => {
                    out.add_set(BoxSet {
                        places: place.map(|place| place.named()).unwrap_or_default(),
                        titles,
                        held: work.held,
                        works: vec![entry.work_id.clone()],
                    });
                    continue;
                }
                Some(Place::One(_)) | None if sold_as_set => {
                    out.add_set(BoxSet {
                        places: Vec::new(),
                        titles,
                        held: work.held,
                        works: vec![entry.work_id.clone()],
                    });
                    continue;
                }
                Some(Place::One(at)) => Some(at),
                None => None,
            };
            // Sold on its own as well, so it counts as that book.
            titles.retain(|title| !title.is_box_set());
            copies.push(Book {
                place,
                titles,
                authors: self
                    .authors
                    .get(&entry.work_id)
                    .cloned()
                    .unwrap_or_default(),
                held: work.held,
                works: vec![entry.work_id.clone()],
            });
        }
        // The most detailed titles first: one that says less can be either
        // of two books and must not make them one.
        copies.sort_by_key(|copy| std::cmp::Reverse(copy.detail()));
        let books = &mut out.books;
        // The books each held copy may be that could be several.
        let mut unclear: Vec<Vec<usize>> = Vec::new();
        for copy in copies {
            let alike: Vec<usize> = books
                .iter()
                .enumerate()
                .filter(|(_, book)| book.is(&copy))
                .map(|(at, _)| at)
                .collect();
            match alike.as_slice() {
                [] => books.push(copy),
                [one] => {
                    if let Some(book) = books.get_mut(*one) {
                        book.held |= copy.held;
                        book.titles.extend(copy.titles);
                        book.authors.extend(copy.authors);
                        book.works.extend(copy.works);
                    }
                }
                [_, _, ..] if copy.held => unclear.push(alike),
                [_, _, ..] => {}
            }
        }
        if books.is_empty() {
            return out;
        }
        // The places of held sets that no book above stands at. A set names a
        // place and not which of several books there it holds, so it holds one:
        // the one the library has already, else the first.
        let mut only_in_sets: Vec<f64> = Vec::new();
        for set in out.sets.iter().filter(|set| set.held) {
            for at in &set.places {
                let mut there = books.iter_mut().filter(|book| book.place == Some(*at));
                match there.next() {
                    None if only_in_sets.contains(at) => {}
                    None => only_in_sets.push(*at),
                    Some(first) => first.held |= !there.any(|book| book.held),
                }
            }
        }
        for alike in unclear {
            let known = alike
                .iter()
                .any(|at| books.get(*at).is_some_and(|book| book.held));
            let first = alike.first().and_then(|at| books.get_mut(*at));
            if let Some(book) = first.filter(|_| !known) {
                book.held = true;
            }
        }
        out.in_sets_only = only_in_sets.len();
        out
    }
}

/// Merges the rows of one work, which has one per language, into one entry.
///
/// # Returns
///
/// The entries in reading order.
pub(super) fn entries_by_work(rows: Vec<series_entries::Model>) -> Vec<SeriesEntryRow> {
    let mut of_work: BTreeMap<String, SeriesEntryRow> = BTreeMap::new();
    for row in rows {
        let entry = of_work
            .entry(row.work_id.clone())
            .or_insert_with(|| SeriesEntryRow {
                work_id: row.work_id,
                places: BTreeMap::new(),
            });
        entry.places.insert(
            row.language,
            SeriesPlace {
                position: row.position,
                sort_position: row.sort_position,
            },
        );
    }
    let mut entries: Vec<SeriesEntryRow> = of_work.into_values().collect();
    sort_entries(&mut entries, None);
    entries
}

/// The works of `entries` that stand at one place with another, in any
/// language.
fn works_sharing_a_place(entries: &[SeriesEntryRow]) -> BTreeSet<String> {
    let mut at_place: BTreeMap<u64, BTreeSet<&String>> = BTreeMap::new();
    for entry in entries {
        for place in entry.places.values() {
            if let Some(Place::One(at)) = place.position.as_deref().and_then(Place::read) {
                at_place
                    .entry(at.to_bits())
                    .or_default()
                    .insert(&entry.work_id);
            }
        }
    }
    at_place
        .into_values()
        .filter(|works| works.len() > 1)
        .flatten()
        .cloned()
        .collect()
}

/// Puts a series' entries in the reading order of its recordings in one
/// language.
///
/// # Arguments
///
/// * `entries` - The entries.
/// * `language` - The recordings' language; `None` when it is unknown.
pub fn sort_entries(entries: &mut [SeriesEntryRow], language: Option<&str>) {
    entries.sort_by(|a, b| reading_order(a, b, language));
}

/// The kinds of recording `entries` exist in: [`group_by_track`] over the
/// recordings in each entry's own languages.
///
/// # Arguments
///
/// * `entries` - A series' entries.
/// * `recordings` - Their works' recordings
///   ([`LibraryStore::work_recordings`]).
#[must_use]
pub fn series_tracks(
    entries: &[SeriesEntryRow],
    recordings: &BTreeMap<String, Vec<WorkRecording>>,
) -> Vec<TrackGroup> {
    let own: BTreeMap<String, Vec<WorkRecording>> = entries
        .iter()
        .filter_map(|entry| {
            let all = recordings.get(&entry.work_id)?;
            let own = all
                .iter()
                .filter(|recording| {
                    let language = recording
                        .track
                        .as_ref()
                        .and_then(|track| track.language.as_deref());
                    entry.covers(language)
                })
                .cloned()
                .collect();
            Some((entry.work_id.clone(), own))
        })
        .collect();
    group_by_track(&own)
}

/// Whether a series entry is one of the recordings the library holds of its
/// work, as a condition on `series_entries`: it names no language, its is
/// that of a held recording, or a held recording names none. Every entry of
/// a work the library does not hold is.
pub(super) fn of_held_recordings() -> Condition {
    let held = |languages: Option<Condition>| {
        let mut own = Condition::all()
            .add(
                Expr::col((expressions::Entity, expressions::Column::WorkId))
                    .equals((series_entries::Entity, series_entries::Column::WorkId)),
            )
            .add(expressions::Column::Id.in_subquery(held_recordings()));
        if let Some(languages) = languages {
            own = own.add(languages);
        }
        Expr::exists(
            Query::select()
                .expr(Expr::val(1))
                .from(expressions::Entity)
                .cond_where(own)
                .to_owned(),
        )
    };
    let spoken = Condition::any()
        .add(expressions::Column::Language.is_null())
        .add(expressions::Column::Language.eq(""))
        .add(
            Expr::col((expressions::Entity, expressions::Column::Language))
                .equals((series_entries::Entity, series_entries::Column::Language)),
        );
    Condition::any()
        .add(series_entries::Column::Language.eq(""))
        .add(held(Some(spoken)))
        .add(held(None).not())
}

/// One entry per series and work, of rows ordered by language.
///
/// Languages can number a series otherwise, and a listing that names no
/// language says nothing about which it follows. So the place of the
/// languages named stands when they agree on one, else that of no language,
/// else the first.
fn one_per_series(rows: Vec<series_entries::Model>) -> Vec<series_entries::Model> {
    let mut of_entry: BTreeMap<(String, String), Vec<series_entries::Model>> = BTreeMap::new();
    for row in rows {
        of_entry
            .entry((row.work_id.clone(), row.series_id.clone()))
            .or_default()
            .push(row);
    }
    of_entry
        .into_values()
        .filter_map(|rows| {
            let numbered = |row: &&series_entries::Model| row.position.is_some();
            let spoken: Vec<&series_entries::Model> = rows
                .iter()
                .filter(numbered)
                .filter(|row| !row.language.is_empty())
                .collect();
            let agreed = spoken
                .first()
                .filter(|first| spoken.iter().all(|row| row.position == first.position));
            agreed
                .copied()
                .or_else(|| rows.iter().find(numbered))
                .or_else(|| rows.first())
                .cloned()
        })
        .collect()
}

impl LibraryStore {
    /// The series entries of `work_ids` in the languages the library holds
    /// each in, all of them for a work it does not hold.
    ///
    /// # Returns
    ///
    /// One entry per work and series, by work id, then series id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn series_entries_of(
        &self,
        work_ids: &[String],
    ) -> Result<Vec<series_entries::Model>> {
        Ok(one_per_series(self.series_rows_of(work_ids).await?))
    }

    /// The rows behind [`Self::series_entries_of`], one per language.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn series_rows_of(
        &self,
        work_ids: &[String],
    ) -> Result<Vec<series_entries::Model>> {
        find_chunked_paged(
            self,
            work_ids,
            &[
                series_entries::Column::WorkId,
                series_entries::Column::SeriesId,
                series_entries::Column::Language,
            ],
            |part| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.is_in(part.iter().cloned()))
                    .filter(of_held_recordings())
            },
        )
        .await
    }

    /// The rows of `work_ids` a reader of `languages` is shown.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works.
    /// * `languages` - As [`Self::series_of_works`] takes them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn series_rows_in(
        &self,
        work_ids: &[String],
        languages: Option<&BTreeSet<String>>,
    ) -> Result<Vec<series_entries::Model>> {
        let mut rows = self.series_rows_of(work_ids).await?;
        let Some(languages) = languages else {
            return Ok(rows);
        };
        let wanted = |language: &str| language.is_empty() || languages.contains(language);
        let foreign: BTreeSet<String> = rows
            .iter()
            .filter(|row| !wanted(&row.language))
            .map(|row| row.work_id.clone())
            .collect();
        if foreign.is_empty() {
            return Ok(rows);
        }
        let foreign: Vec<String> = foreign.into_iter().collect();
        // Works to be had in a language the reader wants. A held work is
        // left as it is: its rows are those of the recordings held.
        let to_be_had: BTreeSet<String> = self
            .work_recordings(&foreign)
            .await?
            .into_iter()
            .filter(|(_, recordings)| {
                !recordings.iter().any(|recording| recording.held)
                    && recordings.iter().any(|recording| {
                        recording
                            .track
                            .as_ref()
                            .and_then(|track| track.language.as_deref())
                            .is_some_and(|language| languages.contains(language))
                    })
            })
            .map(|(work, _)| work)
            .collect();
        rows.retain(|row| wanted(&row.language) || !to_be_had.contains(&row.work_id));
        Ok(rows)
    }

    /// Each of `series_ids` with its entries and their recordings.
    ///
    /// # Returns
    ///
    /// The series in id order; one that is gone is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn series_books(&self, series_ids: &[String]) -> Result<Vec<SeriesBooks>> {
        let named: BTreeMap<String, String> =
            find_chunked_paged(self, series_ids, &[series::Column::Id], |chunk| {
                series::Entity::find().filter(series::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id, row.name))
            .collect();
        let mut rows_of: BTreeMap<String, Vec<series_entries::Model>> = BTreeMap::new();
        for row in find_chunked_paged(
            self,
            series_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
                series_entries::Column::Language,
            ],
            |chunk| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::SeriesId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        {
            rows_of.entry(row.series_id.clone()).or_default().push(row);
        }
        let works: Vec<String> = rows_of
            .values()
            .flatten()
            .map(|row| row.work_id.clone())
            .collect();
        let recordings = self.work_recordings(&works).await?;
        let mut books: Vec<SeriesBooks> = named
            .into_iter()
            .map(|(id, name)| {
                let entries = entries_by_work(rows_of.remove(&id).unwrap_or_default());
                SeriesBooks {
                    tracks: series_tracks(&entries, &recordings),
                    series: EntityRef { id, name },
                    entries,
                    authors: BTreeMap::new(),
                }
            })
            .collect();
        self.name_authors_of_shared_places(&mut books).await?;
        Ok(books)
    }

    /// Fills [`SeriesBooks::authors`] of each of `books`, which tells apart
    /// two books of one title at one place. Reads nothing when no two works
    /// of a series share a place.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn name_authors_of_shared_places(&self, books: &mut [SeriesBooks]) -> Result<()> {
        let shared: Vec<BTreeSet<String>> = books
            .iter()
            .map(|series| works_sharing_a_place(&series.entries))
            .collect();
        let works: Vec<String> = shared
            .iter()
            .flatten()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if works.is_empty() {
            return Ok(());
        }
        let authors = self.authors_of(&works).await?;
        let people: Vec<String> = authors
            .values()
            .flatten()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: BTreeMap<String, String> =
            find_chunked_paged(self, &people, &[contributors::Column::Id], |chunk| {
                contributors::Entity::find()
                    .filter(contributors::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|person| (person.id, person.name_key))
            .collect();
        for (series, shared) in books.iter_mut().zip(shared) {
            series.authors = shared
                .into_iter()
                .filter_map(|work| {
                    let own = authors.get(&work)?;
                    let own = own.iter().filter_map(|id| names.get(id).cloned()).collect();
                    Some((work, own))
                })
                .collect();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row that places the work at `position` in `language`.
    fn row(language: &str, position: Option<&str>) -> series_entries::Model {
        series_entries::Model {
            series_id: "s".into(),
            work_id: "w".into(),
            language: language.into(),
            position: position.map(str::to_string),
            sort_position: position.and_then(|at| at.parse().ok()),
            created_at: String::new(),
        }
    }

    #[test]
    fn a_named_language_places_a_work_before_no_language() {
        let kept = |rows: &[(&str, Option<&str>)]| {
            let rows = rows.iter().map(|(l, at)| row(l, *at)).collect();
            one_per_series(rows).remove(0).position
        };
        assert_eq!(
            kept(&[("", Some("1")), ("en", Some("4"))]).as_deref(),
            Some("4")
        );
        assert_eq!(kept(&[("", Some("1")), ("en", None)]).as_deref(), Some("1"));
        // Two that differ: neither speaks for the work.
        assert_eq!(
            kept(&[("", Some("1")), ("de", Some("2")), ("en", Some("4"))]).as_deref(),
            Some("1")
        );
        assert_eq!(
            kept(&[("de", Some("2")), ("en", Some("4"))]).as_deref(),
            Some("2")
        );
        assert_eq!(kept(&[("", None), ("en", None)]), None);
    }
}
