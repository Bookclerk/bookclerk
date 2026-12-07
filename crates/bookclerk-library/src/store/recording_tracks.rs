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

#[cfg(test)]
mod tests {
    use super::*;

    /// A track of `kind`, unabridged unless `abridged`, in `language`.
    fn track(kind: RecordingKind, abridged: bool, language: Option<&str>) -> RecordingTrack {
        RecordingTrack {
            kind,
            abridged,
            language: language.map(str::to_string),
        }
    }

    #[test]
    fn an_expression_row_names_its_track() {
        let t = RecordingTrack::of_expression("dramatisation", "unknown", Some(" en ")).unwrap();
        assert_eq!(t, track(RecordingKind::Dramatisation, false, Some("en")));
        assert_eq!(t.key(), "dramatisation:full:en");
        let t = RecordingTrack::of_expression("narration", "abridged", Some("")).unwrap();
        assert_eq!(t.key(), "narration:abridged:*");
        let star = RecordingTrack::of_expression("narration", "abridged", Some("*")).unwrap();
        assert_eq!(star, t, "a literal star is no language");
        assert!(RecordingTrack::of_expression("hologram", "unabridged", None).is_none());
    }

    /// A recording of `track`, held or not, with `listings`.
    fn recording(track: RecordingTrack, held: bool, listings: &[&str]) -> WorkRecording {
        WorkRecording {
            expression_id: format!("x-{}-{held}", track.key()),
            track: Some(track),
            held,
            listing_ids: listings.iter().map(|l| (*l).to_string()).collect(),
        }
    }

    #[test]
    fn a_series_splits_into_tracks_by_kind() {
        let narrated = track(RecordingKind::Narration, false, Some("en"));
        let dramatised = track(RecordingKind::Dramatisation, false, Some("en"));
        let no_language = track(RecordingKind::Narration, false, None);
        let recordings = BTreeMap::from([
            (
                "w1".to_string(),
                vec![
                    recording(narrated.clone(), true, &["l1"]),
                    recording(dramatised.clone(), false, &["l2"]),
                ],
            ),
            (
                "w2".to_string(),
                vec![recording(no_language.clone(), false, &["l3"])],
            ),
            (
                "w3".to_string(),
                vec![
                    recording(dramatised.clone(), false, &["l4"]),
                    // Neither held nor listed: no card can show it.
                    recording(narrated.clone(), false, &[]),
                ],
            ),
        ]);
        let groups = group_by_track(&recordings);
        let keys: Vec<String> = groups.iter().map(|g| g.track.key()).collect();
        assert_eq!(keys, vec!["dramatisation:full:en", "narration:full:en"]);
        let narration = &groups[1];
        assert_eq!(
            narration.works.keys().collect::<Vec<_>>(),
            vec!["w1", "w2"],
            "the recording with no language joins the English narration"
        );
        assert_eq!(narration.held(), 1);
        assert_eq!(groups[0].works["w3"].listing_ids, vec!["l4"]);
        assert_eq!(
            default_track(&groups),
            Some(1),
            "the held track opens first"
        );

        // Nothing held: the track with more works wins, then a narration.
        let unheld = BTreeMap::from([
            (
                "a".to_string(),
                vec![recording(dramatised.clone(), false, &["d1"])],
            ),
            ("b".to_string(), vec![recording(dramatised, false, &["d2"])]),
            (
                "c".to_string(),
                vec![recording(no_language, false, &["n1"])],
            ),
        ]);
        let groups = group_by_track(&unheld);
        assert_eq!(
            groups[default_track(&groups).unwrap()].track.kind,
            RecordingKind::Dramatisation
        );
        assert_eq!(groups[1].track.key(), "narration:full:*");
        assert_eq!(default_track(&[]), None);
    }

    #[test]
    fn only_the_same_kind_satisfies_a_wish() {
        let narrated = track(RecordingKind::Narration, false, Some("en"));
        let dramatised = track(RecordingKind::Dramatisation, false, Some("en"));
        let abridged = track(RecordingKind::Narration, true, Some("en"));
        let german = track(RecordingKind::Narration, false, Some("de"));
        let unknown_language = track(RecordingKind::Narration, false, None);
        assert!(!wish_satisfied(
            Some(&dramatised),
            std::slice::from_ref(&narrated)
        ));
        assert!(!wish_satisfied(Some(&narrated), &[abridged]));
        assert!(!wish_satisfied(Some(&narrated), &[german]));
        assert!(wish_satisfied(
            Some(&narrated),
            std::slice::from_ref(&unknown_language)
        ));
        assert!(wish_satisfied(
            Some(&unknown_language),
            std::slice::from_ref(&narrated)
        ));
        assert!(wish_satisfied(
            Some(&dramatised),
            &[narrated.clone(), dramatised.clone()]
        ));
        assert!(wish_satisfied(None, &[narrated]));
        assert!(!wish_satisfied(None, &[]));
        assert!(HeldTracks::default().satisfy(None));
        assert!(!HeldTracks::default().satisfy(Some(&dramatised)));
    }

    /// A store over a fresh in-memory library under `profile`.
    async fn store_under(profile: crate::test_support::Profile) -> LibraryStore {
        crate::test_support::sqlite::memory(profile)
            .await
            .into_store()
    }

    /// The GraphicAudio dramatisation of All Systems Red.
    fn dramatised_listing() -> bookclerk_resolve::Listing {
        use bookclerk_resolve as resolve;
        let draft = resolve::ListingDraft {
            plugin_key: "graphicaudio".into(),
            marketplace: Some("us".into()),
            product_id: "GA-ASR".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Dramatisation),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            abridgement: Some(resolve::Abridgement::Unabridged),
            title: "All Systems Red".into(),
            identifiers: vec![(
                resolve::IdentifierScheme::Isbn,
                "9781628517410".into(),
                None,
            )],
            credits: vec![("Martha Wells".into(), resolve::CreditRole::Author, None)],
            ..resolve::ListingDraft::default()
        };
        resolve::Listing::from_draft(&draft).unwrap()
    }

    /// A store listing of the narrated recording of the same book.
    fn narrated_listing() -> bookclerk_resolve::Listing {
        narrated_listing_of("LIBRO-ASR", "All Systems Red", "9781250214720")
    }

    /// A narrated store listing of `title` by the same author, sold as
    /// `product_id` under `isbn`.
    fn narrated_listing_of(
        product_id: &str,
        title: &str,
        isbn: &str,
    ) -> bookclerk_resolve::Listing {
        use bookclerk_resolve as resolve;
        let draft = resolve::ListingDraft {
            plugin_key: "libro".into(),
            marketplace: Some("us".into()),
            product_id: product_id.into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            abridgement: Some(resolve::Abridgement::Unabridged),
            title: title.into(),
            identifiers: vec![(resolve::IdentifierScheme::Isbn, isbn.into(), None)],
            credits: vec![("Martha Wells".into(), resolve::CreditRole::Author, None)],
            ..resolve::ListingDraft::default()
        };
        resolve::Listing::from_draft(&draft).unwrap()
    }

    #[tokio::test]
    async fn owning_the_narrated_book_leaves_a_wish_for_the_dramatisation_open() {
        for profile in crate::test_support::Profile::ALL {
            let store = store_under(profile).await;
            store
                .upsert_account("audible", "acct-1", "us", None, true, "audible")
                .await
                .unwrap();
            let mut book = crate::NewBook::minimal("B0ASR", "acct-1", "us", "All Systems Red");
            book.authors = Some("Martha Wells".into());
            book.narrators = Some("Kevin R. Free".into());
            let saved = store.upsert_book(&book).await.unwrap();
            let work = store
                .work_of_holding(&saved.holding_id)
                .await
                .unwrap()
                .unwrap();
            store
                .record_catalog_listing(&dramatised_listing())
                .await
                .unwrap();

            let recordings = store
                .work_recordings(std::slice::from_ref(&work))
                .await
                .unwrap();
            let kinds: Vec<(Option<RecordingKind>, bool)> = recordings[&work]
                .iter()
                .map(|r| (r.track.as_ref().map(|t| t.kind), r.held))
                .collect();
            assert!(
                kinds.contains(&(Some(RecordingKind::Narration), true))
                    && kinds.contains(&(Some(RecordingKind::Dramatisation), false)),
                "{profile:?}: {kinds:?}"
            );
            let held = store
                .held_tracks(std::slice::from_ref(&work))
                .await
                .unwrap();
            assert_eq!(held[&work].tracks.len(), 1, "{profile:?}");

            // A wish made on the dramatisation's store card is for that
            // track, and is not the same wish as one for the narration.
            let dramatised_edition = {
                use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
                let expression = recordings[&work]
                    .iter()
                    .find(|r| {
                        r.track.as_ref().map(|t| t.kind) == Some(RecordingKind::Dramatisation)
                    })
                    .unwrap()
                    .expression_id
                    .clone();
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.eq(expression))
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap()
                    .id
            };
            let request = |title: &str| crate::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: title.into(),
                authors: Some("Martha Wells".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            };
            let any = store
                .create_title_request(&request("All Systems Red"))
                .await
                .unwrap();
            assert_eq!(any.work_id, work, "{profile:?}");
            assert_eq!(any.recording, None);
            let wish = store
                .create_title_request_for(
                    &request("All Systems Red"),
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(dramatised_edition.clone()),
                    }),
                )
                .await
                .unwrap();
            // The wish for any recording takes the track once one is named.
            assert_eq!(wish.uuid, any.uuid, "{profile:?}");
            let wanted = wish.recording.clone().expect("the wish names its track");
            assert_eq!(wanted.kind, RecordingKind::Dramatisation);
            assert!(!held[&work].satisfy(Some(&wanted)), "{profile:?}");
            assert!(held[&work].satisfy(None));

            let queue = store.list_global_request_queue().await.unwrap();
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].recording.as_ref(), Some(&wanted));
            // The work's one tracked entry takes wishes for any recording.
            assert!(!queue[0].own_track_only, "{profile:?}");
            assert_eq!(
                queue[0].entry_key(),
                format!("{work}#dramatisation:full:en"),
                "{profile:?}"
            );
            // The page reads only answer this wish on its own track.
            let ids = [work.clone()];
            let narrated = held[&work].tracks[0].clone();
            assert!(store
                .wished_among(&ids, None, Some(&narrated))
                .await
                .unwrap()
                .is_empty());
            assert_eq!(
                store
                    .wished_among(&ids, None, Some(&wanted))
                    .await
                    .unwrap()
                    .len(),
                1
            );

            // Once someone else wishes for the narration, the work is wished
            // in two tracks: a wish for any recording is an entry of its own
            // and neither tracked entry takes it.
            store
                .record_catalog_listing(&narrated_listing())
                .await
                .unwrap();
            let narrated_edition = {
                use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
                crate::entities::store_listings::Entity::find()
                    .filter(crate::entities::store_listings::Column::ProductId.eq("LIBRO-ASR"))
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap()
                    .edition_id
            };
            let bob = store
                .upsert_portal_identity("audiobookshelf", "u2", Some("bob"))
                .await
                .unwrap();
            let carol = store
                .upsert_portal_identity("audiobookshelf", "u3", Some("carol"))
                .await
                .unwrap();
            let narration = store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        identity_id: Some(bob.id),
                        ..request("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(narrated_edition.clone()),
                    }),
                )
                .await
                .unwrap();
            assert_eq!(
                narration.recording.as_ref().map(|t| t.kind),
                Some(RecordingKind::Narration),
                "{profile:?}"
            );
            store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        identity_id: Some(carol.id),
                        ..request("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: None,
                    }),
                )
                .await
                .unwrap();
            let queue = store.list_global_request_queue().await.unwrap();
            let flags: BTreeMap<Option<RecordingKind>, bool> = queue
                .iter()
                .map(|e| (e.recording.as_ref().map(|t| t.kind), e.own_track_only))
                .collect();
            assert_eq!(
                flags,
                BTreeMap::from([
                    (None, false),
                    (Some(RecordingKind::Narration), true),
                    (Some(RecordingKind::Dramatisation), true),
                ]),
                "{profile:?}: {queue:?}"
            );

            // The same person's wish for the dramatisation is a wish of its
            // own beside the narration; when the stores then place the
            // narration wish on the dramatised edition of the same work, it
            // folds into that wish instead of counting the person twice.
            let bob_dramatised = store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        identity_id: Some(bob.id),
                        ..request("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(dramatised_edition.clone()),
                    }),
                )
                .await
                .unwrap();
            assert_ne!(bob_dramatised.uuid, narration.uuid, "{profile:?}");
            let moved = store
                .repoint_title_request(
                    &narration.uuid,
                    &crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(dramatised_edition.clone()),
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                moved,
                crate::Repointed::Folded(bob_dramatised.uuid.clone()),
                "{profile:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_typed_wish_wants_any_recording_and_a_fold_keeps_the_track() {
        for profile in crate::test_support::Profile::ALL {
            let store = store_under(profile).await;
            store
                .record_catalog_listing(&dramatised_listing())
                .await
                .unwrap();
            let (work, dramatised) = {
                use sea_orm::EntityTrait as _;
                let listing = crate::entities::store_listings::Entity::find()
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap();
                let edition = editions::Entity::find_by_id(listing.edition_id.clone())
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap();
                let expression =
                    crate::entities::expressions::Entity::find_by_id(edition.expression_id.clone())
                        .one(&store.db)
                        .await
                        .unwrap()
                        .unwrap();
                (expression.work_id, edition.id)
            };
            let request = |title: &str| crate::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: title.into(),
                authors: Some("Martha Wells".into()),
                asin: None,
                isbn: Some("9780000000001".into()),
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            };
            // A book typed in by title gets a catalog edition nobody picked:
            // the wish still wants any recording.
            let typed = store
                .create_title_request(&request("Artificial Condition"))
                .await
                .unwrap();
            assert!(typed.edition_id.is_some(), "{profile:?}");
            assert_eq!(typed.recording, None, "{profile:?}");

            // A wish for any recording of the dramatised work, then the typed
            // wish's lookups move it there: it folds, and the survivor takes
            // the dramatisation's track.
            let any = store
                .create_title_request_for(
                    &request("All Systems Red"),
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: None,
                    }),
                )
                .await
                .unwrap();
            assert_eq!(any.recording, None);
            let moved = store
                .repoint_title_request(
                    &typed.uuid,
                    &crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(dramatised.clone()),
                    },
                )
                .await
                .unwrap();
            assert!(
                matches!(&moved, crate::Repointed::Folded(u) if *u == any.uuid),
                "{profile:?}: {moved:?}"
            );
            let survivor = store
                .get_title_request_by_uuid(&any.uuid)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                survivor.recording.map(|t| t.kind),
                Some(RecordingKind::Dramatisation),
                "{profile:?}"
            );

            // A refinement read before another changed the wish loses.
            assert!(matches!(
                store
                    .refine_title_request(&any, Some(&dramatised))
                    .await
                    .unwrap(),
                crate::store::Refined::Kept(_) | crate::store::Refined::Lost
            ));
            let mut stale = any.clone();
            stale.edition_id = Some(String::from("another-edition"));
            assert!(
                matches!(
                    store
                        .refine_title_request(&stale, Some(&dramatised))
                        .await
                        .unwrap(),
                    crate::store::Refined::Lost
                ),
                "{profile:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_intake_pass_never_overwrites_a_track_named_after_its_read() {
        use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
        for profile in crate::test_support::Profile::ALL {
            let store = store_under(profile).await;
            store
                .record_catalog_listing(&dramatised_listing())
                .await
                .unwrap();
            store
                .record_catalog_listing(&narrated_listing())
                .await
                .unwrap();
            let edition_of = |product: &'static str| {
                let store = &store;
                async move {
                    crate::entities::store_listings::Entity::find()
                        .filter(crate::entities::store_listings::Column::ProductId.eq(product))
                        .one(&store.db)
                        .await
                        .unwrap()
                        .unwrap()
                        .edition_id
                }
            };
            let narrated = edition_of("LIBRO-ASR").await;
            let dramatised = {
                let listing = crate::entities::store_listings::Entity::find()
                    .filter(crate::entities::store_listings::Column::ProductId.ne("LIBRO-ASR"))
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap();
                listing.edition_id
            };
            let work = {
                let edition = editions::Entity::find_by_id(narrated.clone())
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap();
                crate::entities::expressions::Entity::find_by_id(edition.expression_id)
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap()
                    .work_id
            };
            let request = |title: &str| crate::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: title.into(),
                authors: Some("Martha Wells".into()),
                asin: None,
                isbn: Some("9780000000001".into()),
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            };
            let read = |uuid: String| {
                let store = &store;
                async move {
                    crate::entities::title_requests::Entity::find()
                        .filter(crate::entities::title_requests::Column::Uuid.eq(uuid))
                        .one(&store.db)
                        .await
                        .unwrap()
                        .unwrap()
                }
            };
            // The person names the narration while intake's lookups (which
            // placed the wish on the dramatisation) were running.
            let name_narration = |uuid: String| {
                let store = &store;
                let work = work.clone();
                let narrated = narrated.clone();
                async move {
                    crate::entities::title_requests::Entity::update_many()
                        .col_expr(
                            crate::entities::title_requests::Column::WorkId,
                            sea_orm::sea_query::Expr::value(work),
                        )
                        .col_expr(
                            crate::entities::title_requests::Column::EditionId,
                            sea_orm::sea_query::Expr::value(narrated),
                        )
                        .filter(crate::entities::title_requests::Column::Uuid.eq(uuid))
                        .exec(&store.db)
                        .await
                        .unwrap();
                }
            };
            let placed = crate::WishWork {
                work_id: work.clone(),
                edition_id: Some(dramatised.clone()),
            };

            let any = store
                .create_title_request_for(
                    &request("All Systems Red"),
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: None,
                    }),
                )
                .await
                .unwrap();
            assert_eq!(any.recording, None, "{profile:?}");
            // The move: another person's wish, so no survivor of theirs can
            // take it. Intake's write misses and the named track stays.
            let bob = store
                .upsert_portal_identity("audiobookshelf", "u2", Some("bob"))
                .await
                .unwrap();
            let typed = store
                .create_title_request(&crate::NewTitleRequest {
                    identity_id: Some(bob.id),
                    ..request("Artificial Condition")
                })
                .await
                .unwrap();
            let stale = read(typed.uuid.clone()).await;
            let as_read = crate::WishWork {
                work_id: stale.work_id.clone(),
                edition_id: stale.edition_id.clone(),
            };
            name_narration(typed.uuid.clone()).await;
            // The production pass compares the wish with its pre-lookup
            // read before anything else.
            assert_eq!(
                store
                    .repoint_title_request_as_read(&typed.uuid, &as_read, &placed)
                    .await
                    .unwrap(),
                crate::Repointed::Unchanged,
                "{profile:?}"
            );
            let moved = store.repoint_read_wish(stale, &placed).await.unwrap();
            assert_eq!(moved, crate::Repointed::Unchanged, "{profile:?}");
            let now = read(typed.uuid.clone()).await;
            assert_eq!(
                now.edition_id.as_deref(),
                Some(narrated.as_str()),
                "{profile:?}"
            );
            assert_eq!(now.status, "open", "{profile:?}");

            // The fold: the wish for any recording of the work (made before
            // the others) would take this one, but the cancel misses, so
            // neither wish changes.
            let second = store
                .create_title_request(&request("Rogue Protocol"))
                .await
                .unwrap();
            let stale = read(second.uuid.clone()).await;
            name_narration(second.uuid.clone()).await;
            let folded = store.repoint_read_wish(stale, &placed).await.unwrap();
            assert_eq!(folded, crate::Repointed::Unchanged, "{profile:?}");
            let now = read(second.uuid.clone()).await;
            assert_eq!(now.status, "open", "{profile:?}");
            assert_eq!(
                now.edition_id.as_deref(),
                Some(narrated.as_str()),
                "{profile:?}"
            );
            assert_ne!(second.uuid, any.uuid, "{profile:?}");
            let survivor = store
                .get_title_request_by_uuid(&any.uuid)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(survivor.status, crate::RequestStatus::Open, "{profile:?}");
            assert_eq!(survivor.recording, None, "{profile:?}");
            assert_eq!(survivor.edition_id, any.edition_id, "{profile:?}");

            // The atomic fold: when the survivor changed after it was read,
            // the batch reopens the wish it cancelled, so neither changes.
            let third = store
                .create_title_request(&request("Exit Strategy"))
                .await
                .unwrap();
            let third_row = read(third.uuid.clone()).await;
            let mut stale_survivor = survivor.clone();
            stale_survivor.edition_id = Some(String::from("another-edition"));
            let fold = store
                .fold_into_survivor(&third_row, &stale_survivor, Some(&dramatised))
                .await
                .unwrap();
            assert_eq!(
                fold,
                crate::store::catalog_intake::Fold::SurvivorChanged,
                "{profile:?}"
            );
            assert_eq!(read(third.uuid.clone()).await.status, "open", "{profile:?}");
            let kept = read(any.uuid.clone()).await;
            assert_eq!(kept.edition_id, any.edition_id, "{profile:?}");
            // A survivor read on another work misses the guard too, with or
            // without a track to take.
            let mut moved_survivor = survivor.clone();
            moved_survivor.work_id = String::from("another-work");
            for refine in [Some(dramatised.as_str()), None] {
                let fold = store
                    .fold_into_survivor(&third_row, &moved_survivor, refine)
                    .await
                    .unwrap();
                assert_eq!(
                    fold,
                    crate::store::catalog_intake::Fold::SurvivorChanged,
                    "{profile:?}"
                );
                assert_eq!(read(third.uuid.clone()).await.status, "open", "{profile:?}");
            }

            // With the survivor as read, it takes the track and the wish
            // is cancelled together.
            let fold = store
                .fold_into_survivor(&third_row, &survivor, Some(&dramatised))
                .await
                .unwrap();
            assert_eq!(
                fold,
                crate::store::catalog_intake::Fold::Done,
                "{profile:?}"
            );
            assert_eq!(
                read(third.uuid.clone()).await.status,
                "cancelled",
                "{profile:?}"
            );
            assert_eq!(
                read(any.uuid.clone()).await.edition_id.as_deref(),
                Some(dramatised.as_str()),
                "{profile:?}"
            );

            // A wish naming an edition the pool cannot place yet does not
            // join the person's wish for a named recording: intake later
            // places it on the narration and the dramatised wish stays.
            let carol = store
                .upsert_portal_identity("audiobookshelf", "u3", Some("carol"))
                .await
                .unwrap();
            let carols = |title: &str| crate::NewTitleRequest {
                identity_id: Some(carol.id),
                ..request(title)
            };
            let carol_dramatised = store
                .create_title_request_for(
                    &carols("All Systems Red"),
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(dramatised.clone()),
                    }),
                )
                .await
                .unwrap();
            let carol_unplaced = store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        isbn: Some("9781250214720".into()),
                        ..carols("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: None,
                    }),
                )
                .await
                .unwrap();
            assert_ne!(carol_unplaced.uuid, carol_dramatised.uuid, "{profile:?}");
            let moved = store
                .repoint_title_request(
                    &carol_unplaced.uuid,
                    &crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(narrated.clone()),
                    },
                )
                .await
                .unwrap();
            assert_eq!(moved, crate::Repointed::Moved, "{profile:?}");
            assert_eq!(
                read(carol_dramatised.uuid.clone())
                    .await
                    .edition_id
                    .as_deref(),
                Some(dramatised.as_str()),
                "{profile:?}"
            );

            // Two editions the pool cannot place yet stay two wishes: their
            // recordings may differ, so neither joins the other.
            let dave = store
                .upsert_portal_identity("audiobookshelf", "u4", Some("dave"))
                .await
                .unwrap();
            let unplaced = |isbn: Option<&str>, asin: Option<&str>| crate::NewTitleRequest {
                identity_id: Some(dave.id),
                isbn: isbn.map(str::to_string),
                asin: asin.map(str::to_string),
                ..request("All Systems Red")
            };
            let unknown = crate::WishWork {
                work_id: work.clone(),
                edition_id: None,
            };
            let first = store
                .create_title_request_for(&unplaced(Some("9781250214720"), None), Some(&unknown))
                .await
                .unwrap();
            let other = store
                .create_title_request_for(&unplaced(None, Some("B0UNPLACED1")), Some(&unknown))
                .await
                .unwrap();
            assert_ne!(first.uuid, other.uuid, "{profile:?}");

            // An edition no store lists names no track either: a wish
            // naming it by ISBN does not join a wish for a named recording.
            let unlisted_listing =
                narrated_listing_of("LIBRO-ASR-UNLISTED", "All Systems Red", "9781250214737");
            store
                .record_catalog_listing(&unlisted_listing)
                .await
                .unwrap();
            let unlisted = edition_of("LIBRO-ASR-UNLISTED").await;
            crate::entities::store_listings::Entity::delete_many()
                .filter(crate::entities::store_listings::Column::ProductId.eq("LIBRO-ASR-UNLISTED"))
                .exec(&store.db)
                .await
                .unwrap();
            let erin = store
                .upsert_portal_identity("audiobookshelf", "u5", Some("erin"))
                .await
                .unwrap();
            let erins = |title: &str| crate::NewTitleRequest {
                identity_id: Some(erin.id),
                ..request(title)
            };
            let erin_dramatised = store
                .create_title_request_for(&erins("All Systems Red"), Some(&placed))
                .await
                .unwrap();
            let erin_unlisted = store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        isbn: Some("9781250214737".into()),
                        ..erins("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: Some(unlisted.clone()),
                    }),
                )
                .await
                .unwrap();
            assert_ne!(erin_unlisted.uuid, erin_dramatised.uuid, "{profile:?}");

            // A refinement checks the work it read: a wish that moved to
            // another work meanwhile does not take this work's track.
            let frank = store
                .upsert_portal_identity("audiobookshelf", "u6", Some("frank"))
                .await
                .unwrap();
            let franks = store
                .create_title_request_for(
                    &crate::NewTitleRequest {
                        identity_id: Some(frank.id),
                        isbn: None,
                        ..request("All Systems Red")
                    },
                    Some(&crate::WishWork {
                        work_id: work.clone(),
                        edition_id: None,
                    }),
                )
                .await
                .unwrap();
            let other_book = narrated_listing_of("LIBRO-NE", "Network Effect", "9781250229861");
            store.record_catalog_listing(&other_book).await.unwrap();
            let other_work = {
                let edition = editions::Entity::find_by_id(edition_of("LIBRO-NE").await)
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap();
                crate::entities::expressions::Entity::find_by_id(edition.expression_id)
                    .one(&store.db)
                    .await
                    .unwrap()
                    .unwrap()
                    .work_id
            };
            assert_ne!(other_work, work, "{profile:?}");
            crate::entities::title_requests::Entity::update_many()
                .col_expr(
                    crate::entities::title_requests::Column::WorkId,
                    sea_orm::sea_query::Expr::value(other_work.clone()),
                )
                .filter(crate::entities::title_requests::Column::Uuid.eq(franks.uuid.clone()))
                .exec(&store.db)
                .await
                .unwrap();
            assert!(
                matches!(
                    store
                        .refine_title_request(&franks, Some(narrated.as_str()))
                        .await
                        .unwrap(),
                    crate::store::Refined::Lost
                ),
                "{profile:?}"
            );
            let franks_now = read(franks.uuid.clone()).await;
            assert_eq!(franks_now.work_id, other_work, "{profile:?}");
            assert_eq!(franks_now.edition_id, None, "{profile:?}");
        }
    }
}
