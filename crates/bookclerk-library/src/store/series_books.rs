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
use crate::entities::{expressions, series, series_entries};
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
}

/// One book of a series while its listings are gathered.
struct Book {
    /// Its place, when the series numbers it.
    place: Option<f64>,
    /// Its title, as the most specific of its listings gives it.
    title: BookTitle,
    /// Whether the library holds it.
    held: bool,
}

impl SeriesBooks {
    /// Counts the books of one track.
    ///
    /// - Works at one place with one title are one book, however many
    ///   stores sell it.
    /// - A box set is no book of its own. One the library holds counts for
    ///   the books at the places it names, also for those no store sells on
    ///   their own; it is counted itself only in a series that is sold no
    ///   other way.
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
        let language = track.track.language.as_deref();
        let mut copies: Vec<Book> = Vec::new();
        let (mut sets, mut held_sets) = (0usize, Vec::new());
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
            let title = BookTitle::read(&work.title, &self.series.name);
            let place = entry
                .place_in(language)
                .position
                .as_deref()
                .and_then(Place::read);
            if title.is_box_set() || matches!(place, Some(Place::Several(..))) {
                sets += 1;
                if work.held {
                    held_sets.push(place);
                }
                continue;
            }
            let place = match place {
                Some(Place::One(at)) => Some(at),
                Some(Place::Several(..)) | None => None,
            };
            copies.push(Book {
                place,
                title,
                held: work.held,
            });
        }
        // The most detailed titles first: one that says less can be either
        // of two books and must not make them one.
        copies.sort_by_key(|copy| std::cmp::Reverse(copy.title.detail()));
        let mut books: Vec<Book> = Vec::new();
        for copy in copies {
            let same = books.iter_mut().find(|book| {
                copy.place.is_some()
                    && book.place == copy.place
                    && book.title.same_book(&copy.title)
            });
            match same {
                Some(book) => book.held |= copy.held,
                None => books.push(copy),
            }
        }
        if books.is_empty() {
            return SeriesCount {
                held: held_sets.len(),
                books: sets,
            };
        }
        // The places of held sets that no book above stands at.
        let mut only_in_sets: Vec<f64> = Vec::new();
        for set in held_sets {
            let Some(set) = set.filter(|place| matches!(place, Place::Several(_))) else {
                continue;
            };
            for at in set.named() {
                if !only_in_sets.contains(&at) && books.iter().all(|book| book.place != Some(at)) {
                    only_in_sets.push(at);
                }
            }
            for book in &mut books {
                book.held |= book.place.is_some_and(|at| set.covers(at));
            }
        }
        SeriesCount {
            held: books.iter().filter(|book| book.held).count() + only_in_sets.len(),
            books: books.len() + only_in_sets.len(),
        }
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

/// One entry per series and work, of rows ordered by language: the first
/// that has a position, else the first.
fn one_per_series(rows: Vec<series_entries::Model>) -> Vec<series_entries::Model> {
    let mut out: BTreeMap<(String, String), series_entries::Model> = BTreeMap::new();
    for row in rows {
        let key = (row.work_id.clone(), row.series_id.clone());
        match out.get(&key) {
            Some(kept) if kept.position.is_some() || row.position.is_none() => {}
            _ => {
                out.insert(key, row);
            }
        }
    }
    out.into_values().collect()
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
        Ok(named
            .into_iter()
            .map(|(id, name)| {
                let entries = entries_by_work(rows_of.remove(&id).unwrap_or_default());
                SeriesBooks {
                    tracks: series_tracks(&entries, &recordings),
                    series: EntityRef { id, name },
                    entries,
                }
            })
            .collect())
    }
}
