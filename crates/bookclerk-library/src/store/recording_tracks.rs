//! Kinds of recording ("tracks") of a work, and which the library holds.
//!
//! One work often exists in several kinds of recording: a narrated
//! audiobook, a full-cast dramatisation, an abridged reading, a
//! translation. A *track* names one of them by its expression's kind,
//! whether it is abridged and its language ([`RecordingTrack`]). A series
//! page lists one track at a time, and a wish names the track of the
//! edition it was made on, so only a holding of that track satisfies it
//! (see `docs/internals/discovery.md`, *Series tracks and wishes*).

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};

use bookclerk_resolve::{ExpressionKind, MediaKind, WorkFormat, WorkKind};

use super::library_model::{find_chunked, find_chunked_columns, find_chunked_paged};
use super::LibraryStore;
use crate::entities::{
    edition_acquisitions, edition_progress, editions, expressions, holdings, store_listings,
};
use crate::error::Result;
use crate::models::AcquireStatus;

pub use bookclerk_library_schema::recording_track::{RecordingKind, RecordingTrack};

/// True when the tracks the library holds of a work satisfy a wish.
///
/// # Arguments
///
/// * `wanted` - The wish's track; `None` (a wish naming no edition) is
///   satisfied by any recording.
/// * `held` - The tracks the library holds of the wish's work.
#[must_use]
pub fn wish_satisfied(wanted: Option<&RecordingTrack>, held: &[RecordingTrack]) -> bool {
    match wanted {
        None => !held.is_empty(),
        Some(track) => held.iter().any(|h| track.accepts(h)),
    }
}

/// One recording (expression) of a work, with what the library has of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRecording {
    /// The expression (`expressions.id`).
    pub expression_id: String,
    /// Its track; `None` for an expression kind this version does not know.
    pub track: Option<RecordingTrack>,
    /// True when an account or a branch holds a listing of one of its
    /// editions.
    pub held: bool,
    /// Its listings in the pool (`store_listings.id`), held or not, in id
    /// order.
    pub listing_ids: Vec<String>,
    /// The different titles its editions have and the stores list them
    /// under, each with the subtitle given apart from it
    /// ([`bookclerk_resolve::title_with_subtitle`]), for telling books
    /// apart. A title that has a subtitle somewhere is not there without
    /// one, as that says nothing more.
    pub titles: Vec<String>,
    /// When its first edition came or comes out, as stored; `None` when any
    /// of them names no date, which reads as out.
    pub published_at: Option<String>,
    /// The stored texts its kind, language and `titles` were read from, for
    /// telling later whether they still hold: one for each different name
    /// an edition or a listing gives it, as `EVIDENCE_TEXT` writes it.
    pub evidence: BTreeSet<String>,
    /// What it is as a thing to read or hear ([`ExpressionKind`]); `None` for
    /// a kind this version does not know.
    pub kind: Option<ExpressionKind>,
    /// The media its editions come in.
    pub media: BTreeSet<MediaKind>,
}

impl WorkRecording {
    /// The formats a work of `work` kind has through this recording.
    ///
    /// # Arguments
    ///
    /// * `work` - The kind of the work it is of.
    #[must_use]
    pub fn formats(&self, work: WorkKind) -> BTreeSet<WorkFormat> {
        self.kind
            .into_iter()
            .flat_map(|kind| self.media.iter().map(move |media| WorkFormat::of(work, kind, *media)))
            .collect()
    }
}

/// What SQL makes a text of [`WorkRecording::evidence`] with, of a recording
/// `x` and an edition or listing `n` of it: its kind, language, title and
/// subtitle with `||` between them. A `|` within one is written `|-`, so no
/// two names make one text. [`evidence_text`] makes the same.
pub(super) const EVIDENCE_TEXT: &str = "x.kind || '||' \
     || REPLACE(COALESCE(x.language, ''), '|', '|-') || '||' \
     || REPLACE(n.title, '|', '|-') || '||' \
     || REPLACE(COALESCE(n.subtitle, ''), '|', '|-')";

/// [`EVIDENCE_TEXT`] of a recording of `kind` in `language` that an edition
/// or a listing names `title` and `subtitle`.
fn evidence_text(
    kind: &str,
    language: Option<&str>,
    title: &str,
    subtitle: Option<&str>,
) -> String {
    [
        kind,
        language.unwrap_or_default(),
        title,
        subtitle.unwrap_or_default(),
    ]
    .map(|part| part.replace('|', "|-"))
    .join("||")
}

/// The columns [`LibraryStore::work_recordings`] reads of a listing.
#[derive(Debug, sea_orm::FromQueryResult)]
struct ListedEdition {
    /// The listing.
    id: String,
    /// The edition it sells.
    edition_id: String,
    /// The title the store gives, which may say more than the edition's.
    title: String,
    /// The subtitle the store gives, which the edition may lack.
    subtitle: Option<String>,
}

impl LibraryStore {
    /// Every recording of each of `work_ids`, with its track, whether the
    /// library holds it and its pool listings.
    ///
    /// # Returns
    ///
    /// Each work that has an expression, mapped to its recordings in
    /// expression id order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn work_recordings(
        &self,
        work_ids: &[String],
    ) -> Result<BTreeMap<String, Vec<WorkRecording>>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let expressions: Vec<expressions::Model> =
            find_chunked_paged(self, &ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?;
        let expression_ids: Vec<String> = expressions.iter().map(|x| x.id.clone()).collect();
        let released: Vec<editions::Model> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?;
        let expression_of_edition: BTreeMap<String, String> = released
            .iter()
            .map(|e| (e.id.clone(), e.expression_id.clone()))
            .collect();
        let mut editions_of: BTreeMap<String, Vec<editions::Model>> = BTreeMap::new();
        for edition in released {
            editions_of
                .entry(edition.expression_id.clone())
                .or_default()
                .push(edition);
        }
        let edition_ids: Vec<String> = expression_of_edition.keys().cloned().collect();
        let mut listings_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut expression_of_listing: BTreeMap<String, String> = BTreeMap::new();
        // What the listings of each edition call it.
        let mut listed: BTreeMap<String, BTreeSet<Named>> = BTreeMap::new();
        for listing in find_chunked_columns::<store_listings::Entity, ListedEdition, _>(
            self,
            &edition_ids,
            store_listings::Column::Id,
            |row| &row.id,
            |chunk| {
                store_listings::Entity::find()
                    .select_only()
                    .column(store_listings::Column::Id)
                    .column(store_listings::Column::EditionId)
                    .column(store_listings::Column::Title)
                    .column(store_listings::Column::Subtitle)
                    .filter(store_listings::Column::EditionId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        {
            if let Some(expression) = expression_of_edition.get(&listing.edition_id) {
                listed
                    .entry(listing.edition_id)
                    .or_default()
                    .insert((listing.title, listing.subtitle));
                listings_of
                    .entry(expression.clone())
                    .or_default()
                    .push(listing.id.clone());
                expression_of_listing.insert(listing.id, expression.clone());
            }
        }
        let listing_ids: Vec<String> = expression_of_listing.keys().cloned().collect();
        let held: BTreeSet<String> =
            find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |chunk| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|h| expression_of_listing.get(&h.listing_id).cloned())
            .collect();
        let mut out: BTreeMap<String, Vec<WorkRecording>> = BTreeMap::new();
        let mut sorted = expressions;
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        for x in sorted {
            let mut listing_ids = listings_of.remove(&x.id).unwrap_or_default();
            listing_ids.sort();
            let mut own = editions_of.remove(&x.id).unwrap_or_default();
            own.sort_by(|a, b| a.id.cmp(&b.id));
            let dates: Option<Vec<String>> = own.iter().map(|e| e.published_at.clone()).collect();
            let evidence = own
                .iter()
                .flat_map(|edition| {
                    let stores = listed.get(&edition.id).into_iter().flatten();
                    [(&edition.title, &edition.subtitle)]
                        .into_iter()
                        .chain(stores.map(|(title, subtitle)| (title, subtitle)))
                })
                .map(|(title, subtitle)| {
                    evidence_text(&x.kind, x.language.as_deref(), title, subtitle.as_deref())
                })
                .collect();
            let titles = titles_of(&own, &listed);
            out.entry(x.work_id).or_default().push(WorkRecording {
                track: RecordingTrack::of_expression(
                    &x.kind,
                    &x.abridgement,
                    x.language.as_deref(),
                ),
                kind: ExpressionKind::parse(&x.kind),
                media: own
                    .iter()
                    .filter_map(|e| MediaKind::parse(&e.media_kind))
                    .collect(),
                held: held.contains(&x.id),
                expression_id: x.id,
                listing_ids,
                titles,
                published_at: dates.and_then(|dates| dates.into_iter().min()),
                evidence,
            });
        }
        Ok(out)
    }

    /// The tracks the library holds of each of `work_ids`.
    ///
    /// # Returns
    ///
    /// Each held work, mapped to the distinct tracks of its held
    /// recordings. A work held only in a recording of an unknown kind maps
    /// to an empty list, which satisfies only a wish naming no track.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn held_tracks(&self, work_ids: &[String]) -> Result<BTreeMap<String, HeldTracks>> {
        let mut out: BTreeMap<String, HeldTracks> = BTreeMap::new();
        for (work, recordings) in self.work_recordings(work_ids).await? {
            for recording in recordings.into_iter().filter(|r| r.held) {
                let entry = out.entry(work.clone()).or_default();
                if let Some(track) = recording.track {
                    if !entry.tracks.contains(&track) {
                        entry.tracks.push(track);
                    }
                }
            }
        }
        Ok(out)
    }

    /// The editions the library holds of each of `work_ids`, with what of
    /// them can be heard.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works.
    /// * `user_id` - The listener whose positions tell
    ///   [`HeldEdition::played`] (`users.id`); without one nothing is.
    ///
    /// # Returns
    ///
    /// Each held work, mapped to its held editions in id order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn held_editions(
        &self,
        work_ids: &[String],
        user_id: Option<i64>,
    ) -> Result<BTreeMap<String, Vec<HeldEdition>>> {
        let recordings = self.work_recordings(work_ids).await?;
        let mut recording_of: BTreeMap<&str, (&String, &WorkRecording)> = BTreeMap::new();
        for (work, list) in &recordings {
            for recording in list.iter().filter(|r| r.held) {
                recording_of.insert(recording.expression_id.as_str(), (work, recording));
            }
        }
        let expression_ids: Vec<String> = recording_of.keys().map(|id| id.to_string()).collect();
        let released: BTreeMap<String, editions::Model> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| (e.id.clone(), e))
            .collect();
        let listing_ids: Vec<String> = recording_of
            .values()
            .flat_map(|(_, r)| r.listing_ids.iter().cloned())
            .collect();
        let held_listings: Vec<String> =
            find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |chunk| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|h| h.listing_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let held: Vec<String> = find_chunked_paged(
            self,
            &held_listings,
            &[store_listings::Column::Id],
            |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|l| l.edition_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
        let status_of: BTreeMap<String, AcquireStatus> =
            find_chunked::<edition_acquisitions::Entity, _>(self, &held, |chunk| {
                edition_acquisitions::Entity::find()
                    .filter(edition_acquisitions::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|row| Some((row.edition_id, AcquireStatus::parse(&row.status)?)))
            .collect();
        let played: BTreeSet<String> = match user_id {
            None => BTreeSet::new(),
            Some(user_id) => find_chunked::<edition_progress::Entity, _>(self, &held, |chunk| {
                edition_progress::Entity::find()
                    .filter(edition_progress::Column::UserId.eq(user_id))
                    .filter(edition_progress::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| row.edition_id)
            .collect(),
        };
        let mut out: BTreeMap<String, Vec<HeldEdition>> = BTreeMap::new();
        for id in held {
            let Some(edition) = released.get(&id) else {
                continue;
            };
            let Some((work, recording)) = recording_of.get(edition.expression_id.as_str()) else {
                continue;
            };
            out.entry((*work).clone()).or_default().push(HeldEdition {
                track: recording.track.clone(),
                is_audio: edition.media_kind == MediaKind::Audio.as_str(),
                acquire_status: status_of
                    .get(&id)
                    .copied()
                    .unwrap_or(AcquireStatus::NotAcquired),
                played: played.contains(&id),
                edition_id: id,
            });
        }
        Ok(out)
    }

    /// The track a wish naming each of `edition_ids` wants: its
    /// expression's, for an edition a store lists.
    ///
    /// A wish typed in by title and author names a catalog edition the
    /// wish itself wrote, whose expression is assumed to be a narration.
    /// Nobody picked that recording, so such an edition names no track and
    /// the wish keeps wanting any recording. Once a store lists the
    /// edition (a scan or a search found it), its kind is the store's word.
    ///
    /// # Returns
    ///
    /// Each listed edition whose expression has a known kind, mapped to
    /// its track.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wish_tracks(
        &self,
        edition_ids: &[String],
    ) -> Result<BTreeMap<String, RecordingTrack>> {
        let mut tracks = self.edition_tracks(edition_ids).await?;
        if tracks.is_empty() {
            return Ok(tracks);
        }
        let ids: Vec<String> = tracks.keys().cloned().collect();
        let listed: BTreeSet<String> =
            find_chunked_paged(self, &ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|l| l.edition_id)
            .collect();
        tracks.retain(|edition, _| listed.contains(edition));
        Ok(tracks)
    }

    /// The track of each of `edition_ids`: its expression's.
    ///
    /// # Returns
    ///
    /// Each edition whose expression has a known kind, mapped to its track.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edition_tracks(
        &self,
        edition_ids: &[String],
    ) -> Result<BTreeMap<String, RecordingTrack>> {
        let ids: Vec<String> = edition_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let expression_of: BTreeMap<String, String> =
            find_chunked_paged(self, &ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find().filter(editions::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| (e.id, e.expression_id))
            .collect();
        let expression_ids: Vec<String> = expression_of
            .values()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let track_of: BTreeMap<String, RecordingTrack> =
            find_chunked_paged(self, &expression_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|x| {
                let track =
                    RecordingTrack::of_expression(&x.kind, &x.abridgement, x.language.as_deref())?;
                Some((x.id, track))
            })
            .collect();
        Ok(expression_of
            .into_iter()
            .filter_map(|(edition, expression)| Some((edition, track_of.get(&expression)?.clone())))
            .collect())
    }
}

/// One edition the library holds, with what of it can be heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldEdition {
    /// The edition (`editions.id`).
    pub edition_id: String,
    /// Its recording's track; `None` for an expression kind this version
    /// does not know.
    pub track: Option<RecordingTrack>,
    /// True for an audiobook or podcast, false for an ebook or print.
    pub is_audio: bool,
    /// How far its download is.
    pub acquire_status: AcquireStatus,
    /// Whether the listener asked about has a position in it.
    pub played: bool,
}

impl HeldEdition {
    /// True when this edition is one a wish for `wanted` asked for; a wish
    /// naming no track asked for any.
    #[must_use]
    pub fn answers(&self, wanted: Option<&RecordingTrack>) -> bool {
        match wanted {
            None => true,
            Some(wanted) => self
                .track
                .as_ref()
                .is_some_and(|track| wanted.accepts(track)),
        }
    }
}

/// The furthest along of `editions`' downloads.
///
/// # Returns
///
/// `None` for no editions.
#[must_use]
pub fn furthest_acquire<'a>(
    editions: impl IntoIterator<Item = &'a HeldEdition>,
) -> Option<AcquireStatus> {
    editions
        .into_iter()
        .map(|edition| edition.acquire_status)
        .max_by_key(|status| super::library_index::acquire_rank(*status))
}

/// One track of a set of works (a series), with what each work has in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackGroup {
    /// The track.
    pub track: RecordingTrack,
    /// The works with a recording in this track, by work id.
    pub works: BTreeMap<String, TrackWork>,
}

impl TrackGroup {
    /// How many of its works the library holds in this track.
    #[must_use]
    pub fn held(&self) -> usize {
        self.works.values().filter(|w| w.held).count()
    }
}

/// What one work has in one track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackWork {
    /// True when the library holds one of its recordings in the track.
    pub held: bool,
    /// The pool listings of its recordings in the track, in id order.
    pub listing_ids: Vec<String>,
    /// The different titles of its recordings in the track, each with its
    /// subtitle ([`WorkRecording::titles`]), in recording id order. A work
    /// joined from several copies can have a title that says more than its
    /// first.
    pub titles: Vec<String>,
    /// When its first recording in the track came or comes out, as stored;
    /// `None` when one names no date, which reads as out.
    pub published_at: Option<String>,
}

/// A title and the subtitle given apart from it.
type Named = (String, Option<String>);

/// The titles of one recording ([`WorkRecording::titles`]).
///
/// # Arguments
///
/// * `editions` - Its editions, in the order wanted.
/// * `listed` - What the listings of an edition call it, by edition id.
fn titles_of(
    editions: &[editions::Model],
    listed: &BTreeMap<String, BTreeSet<Named>>,
) -> Vec<String> {
    let named: Vec<(&str, Option<&str>)> = editions
        .iter()
        .flat_map(|edition| {
            let stores = listed.get(&edition.id).into_iter().flatten();
            [(edition.title.as_str(), edition.subtitle.as_deref())]
                .into_iter()
                .chain(stores.map(|(title, subtitle)| (title.as_str(), subtitle.as_deref())))
        })
        .map(|(title, subtitle)| (title, subtitle.filter(|text| !text.trim().is_empty())))
        .collect();
    let narrowed: BTreeSet<&str> = named
        .iter()
        .filter_map(|(title, subtitle)| subtitle.map(|_| *title))
        .collect();
    let mut titles: Vec<String> = Vec::new();
    for (title, subtitle) in named {
        if subtitle.is_none() && narrowed.contains(title) {
            continue;
        }
        let title = bookclerk_resolve::title_with_subtitle(title, subtitle);
        if !titles.contains(&title) {
            titles.push(title);
        }
    }
    titles
}

/// Splits works' recordings into tracks.
///
/// A track is a kind, abridgement and language some recording has. A
/// recording with no language joins every track of its kind and
/// abridgement that has one, and forms a track of its own only when there
/// is none, so a store that leaves the language out does not split a
/// series. A recording with neither a holding nor a pool listing, or of an
/// unknown kind, is left out.
///
/// # Arguments
///
/// * `recordings` - Each work's recordings ([`LibraryStore::work_recordings`]).
///
/// # Returns
///
/// The tracks in key order.
#[must_use]
pub fn group_by_track(recordings: &BTreeMap<String, Vec<WorkRecording>>) -> Vec<TrackGroup> {
    let usable = || {
        recordings.iter().flat_map(|(work, list)| {
            list.iter()
                .filter(|r| r.held || !r.listing_ids.is_empty())
                .filter_map(move |r| Some((work, r, r.track.as_ref()?)))
        })
    };
    let mut tracks: BTreeSet<RecordingTrack> = usable()
        .filter(|(_, _, t)| t.language.is_some())
        .map(|(_, _, t)| t.clone())
        .collect();
    for (_, _, t) in usable().filter(|(_, _, t)| t.language.is_none()) {
        if !tracks.iter().any(|known| t.accepts(known)) {
            tracks.insert(t.clone());
        }
    }
    let mut groups: Vec<TrackGroup> = tracks
        .into_iter()
        .map(|track| TrackGroup {
            track,
            works: BTreeMap::new(),
        })
        .collect();
    for (work, recording, track) in usable() {
        for group in groups.iter_mut().filter(|g| g.track.accepts(track)) {
            let entry = group
                .works
                .entry(work.clone())
                .and_modify(|entry| {
                    // `None` is out already, so it is the earliest there is.
                    entry.published_at = entry
                        .published_at
                        .take()
                        .min(recording.published_at.clone());
                })
                .or_insert_with(|| TrackWork {
                    published_at: recording.published_at.clone(),
                    ..TrackWork::default()
                });
            for title in &recording.titles {
                if !entry.titles.contains(title) {
                    entry.titles.push(title.clone());
                }
            }
            entry.held |= recording.held;
            entry
                .listing_ids
                .extend(recording.listing_ids.iter().cloned());
            entry.listing_ids.sort();
            entry.listing_ids.dedup();
        }
    }
    groups.sort_by_key(|g| g.track.key());
    groups
}

/// The track a series page opens on: the one the library holds most of,
/// then the one with most works, then a narration before other kinds, then
/// by key.
///
/// # Returns
///
/// The index into `groups`, or `None` when it is empty.
#[must_use]
pub fn default_track(groups: &[TrackGroup]) -> Option<usize> {
    groups
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| {
            a.held()
                .cmp(&b.held())
                .then_with(|| a.works.len().cmp(&b.works.len()))
                .then_with(|| {
                    (a.track.kind == RecordingKind::Narration)
                        .cmp(&(b.track.kind == RecordingKind::Narration))
                })
                .then_with(|| b.track.key().cmp(&a.track.key()))
        })
        .map(|(i, _)| i)
}

/// The tracks the library holds of one work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldTracks {
    /// The distinct tracks of its held recordings of a known kind.
    pub tracks: Vec<RecordingTrack>,
}

impl HeldTracks {
    /// True when these holdings satisfy a wish for `wanted` (see
    /// [`wish_satisfied`]); a work in the map is held, so a wish naming no
    /// track is satisfied even when every held recording is of an unknown
    /// kind.
    #[must_use]
    pub fn satisfy(&self, wanted: Option<&RecordingTrack>) -> bool {
        match wanted {
            None => true,
            Some(_) => wish_satisfied(wanted, &self.tracks),
        }
    }
}
