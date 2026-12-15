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

use bookclerk_resolve::{Abridgement, ExpressionKind};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};

use super::library_model::find_chunked_paged;
use super::LibraryStore;
use crate::entities::{editions, expressions, holdings, store_listings};
use crate::error::Result;

/// How a recording realises its work, as a track names it
/// (`expressions.kind`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RecordingKind {
    /// A reading of the text by one or more narrators.
    Narration,
    /// A full-cast dramatisation or performance.
    Dramatisation,
    /// Audio that is itself the first realisation (a podcast episode, an
    /// original single-voice production).
    OriginalAudio,
    /// The written text, as sold in print and ebook editions.
    Text,
    /// Sequential art: comics, graphic novels, manga.
    Graphic,
}

impl From<ExpressionKind> for RecordingKind {
    fn from(kind: ExpressionKind) -> Self {
        match kind {
            ExpressionKind::Narration => Self::Narration,
            ExpressionKind::Dramatisation => Self::Dramatisation,
            ExpressionKind::OriginalAudio => Self::OriginalAudio,
            ExpressionKind::Text => Self::Text,
            ExpressionKind::Graphic => Self::Graphic,
        }
    }
}

impl RecordingKind {
    /// The stored spelling of this kind (`expressions.kind`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Narration => ExpressionKind::Narration.as_str(),
            Self::Dramatisation => ExpressionKind::Dramatisation.as_str(),
            Self::OriginalAudio => ExpressionKind::OriginalAudio.as_str(),
            Self::Text => ExpressionKind::Text.as_str(),
            Self::Graphic => ExpressionKind::Graphic.as_str(),
        }
    }
}

/// One kind of recording of a work: its expression's kind, whether it is
/// abridged and its language.
///
/// An expression whose abridgement the store did not say counts as
/// unabridged, so a missing value never splits a series into two tracks.
/// A track with no language matches a track of any language
/// ([`RecordingTrack::accepts`]).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, utoipa::ToSchema,
)]
pub struct RecordingTrack {
    /// How the recording realises the work.
    pub kind: RecordingKind,
    /// True for an abridged recording.
    #[schema(example = false)]
    pub abridged: bool,
    /// The recording's language, in the resolver's one spelling per
    /// language (`en`); absent when no store said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "en")]
    pub language: Option<String>,
}

impl RecordingTrack {
    /// The track of a stored expression row.
    ///
    /// # Arguments
    ///
    /// * `kind` - `expressions.kind`.
    /// * `abridgement` - `expressions.abridgement`.
    /// * `language` - `expressions.language`; blank, or the `*` a
    ///   [`key`](Self::key) spells no language with, counts as unknown, so
    ///   two different tracks never share a key.
    ///
    /// # Returns
    ///
    /// `None` when `kind` names no expression kind (a row written by a
    /// newer version).
    #[must_use]
    pub fn of_expression(kind: &str, abridgement: &str, language: Option<&str>) -> Option<Self> {
        let kind = ExpressionKind::parse(kind)?;
        Some(Self {
            kind: kind.into(),
            abridged: Abridgement::parse(abridgement) == Some(Abridgement::Abridged),
            language: language
                .map(str::trim)
                .filter(|l| !l.is_empty() && *l != "*")
                .map(str::to_string),
        })
    }

    /// The key that names this track in a URL or a queue entry:
    /// `kind:full|abridged:language`, with `*` for no language
    /// (`narration:full:en`). Keys are compared, never parsed.
    #[must_use]
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.kind.as_str(),
            if self.abridged { "abridged" } else { "full" },
            self.language.as_deref().unwrap_or("*"),
        )
    }

    /// True when a holding of `held` satisfies a wish for this track: the
    /// same kind and abridgement, and the same language where both say one.
    #[must_use]
    pub fn accepts(&self, held: &Self) -> bool {
        self.kind == held.kind
            && self.abridged == held.abridged
            && match (&self.language, &held.language) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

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
        let expression_of_edition: BTreeMap<String, String> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| (e.id, e.expression_id))
            .collect();
        let edition_ids: Vec<String> = expression_of_edition.keys().cloned().collect();
        let mut listings_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut expression_of_listing: BTreeMap<String, String> = BTreeMap::new();
        for listing in
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
        {
            if let Some(expression) = expression_of_edition.get(&listing.edition_id) {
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
            out.entry(x.work_id).or_default().push(WorkRecording {
                track: RecordingTrack::of_expression(
                    &x.kind,
                    &x.abridgement,
                    x.language.as_deref(),
                ),
                held: held.contains(&x.id),
                expression_id: x.id,
                listing_ids,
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
            let entry = group.works.entry(work.clone()).or_default();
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
