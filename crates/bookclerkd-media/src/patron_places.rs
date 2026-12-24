//! How far the other patrons are in the book that plays, so the player can
//! show at a glance what is safe to talk about (`docs/server/playback.md`).
//!
//! Everything a patron may not see is left out here, on the server: with
//! the library-wide switch off nobody is answered to anybody, a patron who
//! hides their place is in nobody's answer and gets nobody in theirs, and
//! an edition outside the caller's scope reads as unknown. An answer holds
//! chapter numbers only, since a chapter's name can give the story away.
//!
//! Every place is put on the timeline of the edition the caller plays. A
//! place in another edition is matched by chapter, which needs two
//! recordings that tell the same book (`Telling::tells_the_same_chapters`)
//! and cut it into as many chapters; without that the patron is listed with
//! no place.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::{patron_sharing, PatchPatronSharing};
use bookclerk_library::{
    ChapterSpan, EditionPlace, FurthestHeard, LibraryStore, PatronFace, PatronPlace, PatronShare,
    PlaybackEdition, PlaybackMs, QueueWisher, WorkPlaces,
};
use bookclerkd_auth::profile;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_user_id, read_failed};
use crate::playback::{
    edition_in_scope, language_param, listener, played_here, timeline, write_failed, PlaybackError,
    PlayedHere,
};
use crate::playback_languages::{map_by_chapter, CopyLanguages};

/// Milliseconds short of its end at which a chapter counts as heard: a
/// player told to stop there may report a moment before it.
const CHAPTER_END_SLACK_MS: u64 = 2_000;

/// `GET /api/library/editions/{id}/patrons` query.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct PatronsQuery {
    /// The language that plays, 2 or 3 lowercase letters, when the copy
    /// offers a choice; the places are then on that language's timeline.
    #[param(example = "en")]
    language: Option<String>,
}

/// How far somebody is in the edition the caller plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PlaceJson {
    /// Whether they finished the book, in any edition or elsewhere.
    #[schema(example = false)]
    finished: bool,
    /// Whether their place can be put on this edition's timeline; the
    /// fields below are null when it cannot (an abridged or dramatised
    /// edition, or one cut into other chapters).
    #[schema(example = true)]
    comparable: bool,
    /// The number of the chapter they are in, from 1; null for one who
    /// finished, or when the edition has no chapters.
    #[schema(example = 7)]
    chapter: Option<usize>,
    /// How many chapters they have heard to the end, counted from the
    /// first; null when the edition has no chapters.
    #[schema(example = 6)]
    chapters_heard: Option<usize>,
    /// The furthest place they have heard, in milliseconds on this
    /// edition's timeline; its end for one who finished, null when that is
    /// not known.
    #[schema(example = 8_540_000)]
    position_ms: Option<u64>,
}

/// One other patron in the book.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PatronPlaceJson {
    /// Who, with what their picture is made from.
    patron: QueueWisher,
    /// How far they are.
    place: PlaceJson,
}

/// Where the patrons are in a book.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct EditionPatronsJson {
    /// Whether the library lets patrons see each other's place. When false
    /// nobody is listed.
    #[schema(example = true)]
    enabled: bool,
    /// Whether the caller shows theirs. When false nobody is listed.
    #[schema(example = true)]
    sharing: bool,
    /// How many chapters this edition has; null when it has none.
    #[schema(example = 34)]
    chapters: Option<usize>,
    /// How far the caller is; null before they have started.
    you: Option<PlaceJson>,
    /// How many chapters, counted from the first, the caller and everybody
    /// listed with a place have heard to the end: what is safe to talk
    /// about with all of them. Null when nobody is listed with a place or
    /// the edition has no chapters.
    #[schema(example = 3)]
    safe_chapters: Option<usize>,
    /// The other patrons who have started the book, furthest first; those
    /// with no comparable place are last.
    patrons: Vec<PatronPlaceJson>,
}

/// Whether one thing patrons may see of each other is shown.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SharedJson {
    /// Whether the library lets patrons see it of each other.
    #[schema(example = true)]
    library: bool,
    /// Whether the caller shows theirs; null for an operator, who has
    /// none.
    #[schema(example = true)]
    me: Option<bool>,
}

/// What patrons see of each other.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SharingJson {
    /// Each other's place in a book.
    places: SharedJson,
    /// The reviews they wrote.
    reviews: SharedJson,
    /// Each other's listening on the Stats page.
    stats: SharedJson,
}

impl PatronPlaceJson {
    /// Whether the patron has finished the book.
    pub(crate) fn finished(&self) -> bool {
        self.place.finished
    }
}

impl EditionPatronsJson {
    /// Whether anybody else is part way through the book.
    pub(crate) fn has_company(&self) -> bool {
        self.patrons.iter().any(|patron| !patron.finished())
    }
}

/// How far a place on a timeline is, in its chapters.
///
/// # Arguments
///
/// * `chapters` - The timeline's chapters.
/// * `position` - The furthest place heard.
///
/// # Returns
///
/// The place. The last chapter of a timeline whose length is unknown has
/// no end to reach, so only finishing the book counts it as heard.
fn place_at(chapters: &[ChapterSpan], position: PlaybackMs) -> PlaceJson {
    let at = position.get();
    let ended = match chapters.split_last() {
        Some((last, before)) if last.end_ms <= last.start_ms => before,
        _ => chapters,
    };
    let heard = ended
        .iter()
        .take_while(|chapter| chapter.end_ms <= at.saturating_add(CHAPTER_END_SLACK_MS))
        .count();
    PlaceJson {
        finished: false,
        comparable: true,
        // Before the first chapter's start they are on their way into it.
        chapter: (!chapters.is_empty()).then(|| {
            chapters
                .iter()
                .rposition(|chapter| chapter.start_ms <= at)
                .map_or(1, |index| index + 1)
        }),
        chapters_heard: (!chapters.is_empty()).then_some(heard),
        position_ms: Some(at),
    }
}

/// The place of somebody who finished: the end of the timeline, with every
/// chapter heard.
fn place_at_end(chapters: &[ChapterSpan], duration: Option<PlaybackMs>) -> PlaceJson {
    PlaceJson {
        finished: true,
        comparable: true,
        chapter: None,
        chapters_heard: (!chapters.is_empty()).then_some(chapters.len()),
        position_ms: duration
            .map(PlaybackMs::get)
            .or_else(|| chapters.last().map(|chapter| chapter.end_ms)),
    }
}

/// The place of somebody whose edition does not line up with this one.
const NOWHERE: PlaceJson = PlaceJson {
    finished: false,
    comparable: false,
    chapter: None,
    chapters_heard: None,
    position_ms: None,
};

/// Orders places furthest first: finished, then by position, then those
/// with no place.
fn furthest_first(a: &PlaceJson, b: &PlaceJson) -> std::cmp::Ordering {
    let rank = |place: &PlaceJson| (place.finished, place.comparable, place.position_ms);
    rank(b).cmp(&rank(a))
}

/// How many chapters everybody has heard to the end: the fewest anyone
/// with a place has.
///
/// # Arguments
///
/// * `you` - The caller's place; one who has not started has heard none.
/// * `others` - The others' places.
fn safe_chapters(
    chapters: usize,
    you: Option<&PlaceJson>,
    others: &[PatronPlaceJson],
) -> Option<usize> {
    if chapters == 0 {
        return None;
    }
    let least = others
        .iter()
        .filter(|other| other.place.comparable)
        .map(|other| other.place.chapters_heard.unwrap_or(0))
        .min()?;
    let mine = you
        .filter(|place| place.comparable)
        .and_then(|place| place.chapters_heard)
        .unwrap_or(0);
    Some(least.min(mine))
}

/// Puts the places of a work's patrons on the timeline one edition plays.
struct Comparison<'a> {
    /// The library.
    library: &'a LibraryStore,
    /// The edition the caller plays.
    edition: &'a PlaybackEdition,
    /// What plays of it here, and its timeline.
    here: &'a PlayedHere,
    /// How each edition of the work tells it.
    places: &'a WorkPlaces,
    /// The chapters read so far, by edition and language.
    read: HashMap<(String, Option<String>), Vec<ChapterSpan>>,
}

impl Comparison<'_> {
    /// How far one patron is: their furthest place that lines up with the
    /// edition, or no place when none does.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn place(&mut self, patron: &PatronPlace) -> bookclerk_library::Result<PlaceJson> {
        if patron.finished {
            return Ok(place_at_end(&self.here.chapters, self.here.duration));
        }
        let mut furthest: Option<PlaybackMs> = None;
        for place in &patron.places {
            let at = self.position_here(place).await?;
            furthest = furthest.max(at);
        }
        Ok(furthest.map_or(NOWHERE, |at| place_at(&self.here.chapters, at)))
    }

    /// Where a place in one edition of the work falls on the timeline that
    /// plays; `None` when the two do not line up.
    ///
    /// A place in the edition itself moves to the copy that plays when it
    /// was heard on one cut differently. The chapters of another edition
    /// may be a store's or a copy's, up to the few seconds a copy leaves
    /// out apart, so a place there is matched as it is.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn position_here(
        &mut self,
        place: &EditionPlace,
    ) -> bookclerk_library::Result<Option<PlaybackMs>> {
        let edition_id = place.edition_id.as_str();
        let mut language = place.furthest.language.as_deref();
        let mut position = place.furthest.position;
        if edition_id == self.edition.edition_id {
            position = place.furthest.on_copy(self.here.cut);
            let (ours, languages) = (self.here.language.as_deref(), &self.here.languages);
            // A place with no language was measured on the default stream,
            // which is what plays when there is no choice.
            if ours.is_some() {
                language = language.or_else(|| languages.default_language());
                // That stream names no language: neither does the place.
                if language.is_none() {
                    return Ok(None);
                }
            }
            if language == ours {
                return Ok(Some(position));
            }
            // Nothing says which language the edition's own chapters are in,
            // so nothing says whether the place is on them.
            if self.edition.language.is_none() && languages.default_language().is_none() {
                return Ok(None);
            }
            // The copy here offers no choice, or nothing plays here: the
            // place may still be in the language of the timeline shown.
            let timeline_in = |language| languages.chapter_language(language, self.edition);
            if timeline_in(language) == timeline_in(ours) {
                return Ok(Some(position));
            }
        } else {
            let telling = |id: &str| self.places.tellings.get(id);
            let same = telling(edition_id)
                .zip(telling(&self.edition.edition_id))
                .is_some_and(|(theirs, ours)| theirs.tells_the_same_chapters(ours));
            if !same {
                return Ok(None);
            }
        }
        let key = (edition_id.to_owned(), language.map(str::to_owned));
        if !self.read.contains_key(&key) {
            let chapters = self.chapters_of(edition_id, language).await?;
            self.read.insert(key.clone(), chapters);
        }
        Ok(self
            .read
            .get(&key)
            .and_then(|from| map_by_chapter(position, from, &self.here.chapters)))
    }

    /// The chapters an edition plays in a language: those of the copy that
    /// plays for the edition itself, else as the library resolved them;
    /// empty when it has none, or none known to be in that language.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn chapters_of(
        &self,
        edition_id: &str,
        language: Option<&str>,
    ) -> bookclerk_library::Result<Vec<ChapterSpan>> {
        if edition_id == self.edition.edition_id {
            let copy = self
                .here
                .copy
                .as_ref()
                .map(|(destination, keys)| (destination.as_str(), keys.as_slice()));
            let languages = &self.here.languages;
            return Ok(
                timeline(self.library, self.edition, copy, languages, language, None)
                    .await?
                    .1,
            );
        }
        chapters_of(self.library, edition_id, language).await
    }
}

/// Where places heard in an edition fall on the timeline that plays of it:
/// moved to the copy's cut, and by chapter when heard in another language.
///
/// # Arguments
///
/// * `edition` - The edition the places are in.
/// * `here` - What plays of it here.
/// * `places` - The places, each with the language and cut it was heard on.
///
/// # Returns
///
/// One position for each place, in their order; `None` for one with no
/// counterpart on this timeline.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn places_here(
    library: &LibraryStore,
    edition: &PlaybackEdition,
    here: &PlayedHere,
    places: Vec<FurthestHeard>,
) -> bookclerk_library::Result<Vec<Option<PlaybackMs>>> {
    let mut comparison = Comparison {
        library,
        edition,
        here,
        // One edition only, so no other telling is asked for.
        places: &WorkPlaces::default(),
        read: HashMap::new(),
    };
    let mut found = Vec::with_capacity(places.len());
    for furthest in places {
        let place = EditionPlace {
            edition_id: edition.edition_id.clone(),
            furthest,
        };
        found.push(comparison.position_here(&place).await?);
    }
    Ok(found)
}

/// The chapters an edition plays in a language, as the library resolved
/// them; empty when it has none, or none known to be in that language.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn chapters_of(
    library: &LibraryStore,
    edition_id: &str,
    language: Option<&str>,
) -> bookclerk_library::Result<Vec<ChapterSpan>> {
    let Some(edition) = library.playback_edition(edition_id).await? else {
        return Ok(Vec::new());
    };
    // As in `position_here`: its chapters may be in another language.
    if language.is_some() && edition.language.is_none() {
        return Ok(Vec::new());
    }
    let languages = CopyLanguages::default();
    Ok(
        timeline(library, &edition, None, &languages, language, None)
            .await?
            .1,
    )
}

/// A patron's name and what their picture is made from, as the web app's
/// avatars read it.
///
/// # Arguments
///
/// * `patron` - The patron.
/// * `files` - The files folder, where uploaded pictures are.
/// * `covers` - Signs the same-origin copy of an identity picture.
pub(crate) fn face(
    patron: PatronFace,
    files: Option<&Path>,
    covers: &crate::covers::CoverService,
) -> QueueWisher {
    let mut shown = QueueWisher {
        user_id: Some(patron.user_id),
        display_name: patron.name,
        has_avatar: files.is_some_and(|dir| profile::avatar_exists(dir, patron.user_id)),
        avatar_source: Some(profile::avatar_source_wire(patron.avatar_source.as_deref())),
        gravatar_hash: patron.gravatar_hash,
        picture_path: patron
            .picture_url
            .as_deref()
            .and_then(|url| covers.thumb_src(url)),
        picture_url: patron.picture_url,
        ..QueueWisher::default()
    };
    shown.drop_unshown_gravatar();
    shown
}

/// Reads where the patrons of the library are in the book an edition
/// releases, on that edition's timeline.
///
/// Nobody is listed while the library's switch is off or the caller hides
/// their own place, and a patron who hides theirs is never listed.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/patrons",
    params(("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."), PatronsQuery),
    responses(
        (status = 200, description = "The caller and the other patrons who have started the book.", body = EditionPatronsJson),
        (status = 400, description = "The language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "language must be 2 or 3 lowercase letters"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_edition_patrons(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<PatronsQuery>,
) -> Result<Json<EditionPatronsJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/patrons";
    let asked = language_param(query.language)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    edition_patrons(
        &state,
        &library,
        user_id,
        &edition,
        asked.as_deref(),
        None,
        ROUTE,
    )
    .await
    .map(Json)
}

/// Where the patrons are in the book an edition releases, on that edition's
/// timeline.
///
/// # Arguments
///
/// * `user_id` - Who asks.
/// * `edition` - The edition, already checked against their scope.
/// * `asked` - The language they asked for (a normalized code).
/// * `among` - List only these patrons; `None` for everyone who shows
///   their place.
/// * `route` - The route, for the log.
///
/// # Errors
///
/// A 500 when the library cannot be read.
pub(crate) async fn edition_patrons(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    edition: &PlaybackEdition,
    asked: Option<&str>,
    among: Option<&BTreeSet<i64>>,
    route: &'static str,
) -> Result<EditionPatronsJson, PlaybackError> {
    let failed = |err: &bookclerk_library::LibraryError| read_failed(route, err);
    let enabled = patron_sharing(library)
        .await
        .map_err(|err| failed(&err))?
        .places;
    let sharing = library
        .shares(user_id, PatronShare::Places)
        .await
        .map_err(|err| failed(&err))?;
    let mut answer = EditionPatronsJson {
        enabled,
        sharing,
        chapters: None,
        you: None,
        safe_chapters: None,
        patrons: Vec::new(),
    };
    let Some(work_id) = edition.work_id.as_deref().filter(|_| enabled && sharing) else {
        return Ok(answer);
    };
    let here = played_here(state, library, user_id, edition, asked, route).await?;
    let places = library
        .patron_places(user_id, work_id)
        .await
        .map_err(|err| failed(&err))?;
    let mut comparison = Comparison {
        library,
        edition,
        here: &here,
        places: &places,
        read: HashMap::new(),
    };
    let files = profile::files_dir(state).await;
    for patron in &places.patrons {
        let id = patron.face.user_id;
        if id != user_id && among.is_some_and(|among| !among.contains(&id)) {
            continue;
        }
        let place = comparison.place(patron).await.map_err(|err| failed(&err))?;
        if id == user_id {
            answer.you = Some(place);
        } else {
            answer.patrons.push(PatronPlaceJson {
                patron: face(patron.face.clone(), files.as_deref(), &state.covers),
                place,
            });
        }
    }
    answer
        .patrons
        .sort_by(|a, b| furthest_first(&a.place, &b.place));
    let count = here.chapters.len();
    answer.chapters = (count > 0).then_some(count);
    answer.safe_chapters = safe_chapters(count, answer.you.as_ref(), &answer.patrons);
    Ok(answer)
}

/// Whose choices the sharing routes read and write.
#[derive(Debug, Clone, Copy)]
struct Sharer {
    /// The patron whose place and listening are shared: the [`listener`].
    listening: i64,
    /// The patron whose reviews are shared. A review is written as the
    /// person impersonated, also in the desktop window, where the listener
    /// stays the window's own patron.
    reviews: i64,
}

/// Whose choices this request reads and writes.
///
/// # Errors
///
/// As [`listener`] and [`caller_user_id`].
async fn sharer(state: &AppState, headers: &HeaderMap) -> Result<Sharer, PlaybackError> {
    let listening = listener(state, headers).await?;
    let reviews = caller_user_id(state, headers).await?.unwrap_or(listening);
    Ok(Sharer { listening, reviews })
}

/// The library's switches and the caller's choices, as the sharing routes
/// answer them.
///
/// # Arguments
///
/// * `library` - The library database.
/// * `me` - The caller; an operator has no user, and no choices.
///
/// # Errors
///
/// Returns the read error.
async fn sharing_json(
    library: &LibraryStore,
    me: Option<Sharer>,
) -> Result<Json<SharingJson>, bookclerk_library::LibraryError> {
    let switches = patron_sharing(library).await?;
    let (mut places, mut reviews, mut stats) = (None, None, None);
    if let Some(me) = me {
        places = Some(library.shares(me.listening, PatronShare::Places).await?);
        reviews = Some(library.shares(me.reviews, PatronShare::Reviews).await?);
        stats = Some(library.shares(me.listening, PatronShare::Stats).await?);
    }
    Ok(Json(SharingJson {
        places: SharedJson {
            library: switches.places,
            me: places,
        },
        reviews: SharedJson {
            library: switches.reviews,
            me: reviews,
        },
        stats: SharedJson {
            library: switches.stats,
            me: stats,
        },
    }))
}

/// Reads what patrons see of each other: the library's switches, and the
/// caller's own choices.
#[utoipa::path(
    get,
    path = "/api/sharing",
    responses(
        (status = 200, description = "The library's switches and the caller's choices.", body = SharingJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_sharing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SharingJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/sharing";
    let library = state.library_snapshot().await;
    let me = match sharer(&state, &headers).await {
        Ok(me) => Some(me),
        Err((StatusCode::FORBIDDEN, _)) => None,
        Err(refusal) => return Err(refusal),
    };
    sharing_json(&library, me)
        .await
        .map_err(|err| read_failed(ROUTE, &err))
}

/// Changes what the caller lets the other patrons see of them. Hiding is
/// mutual: with `places` false the others do not see where the caller is
/// in a book, and the caller does not see where they are; with `reviews`
/// false the same goes for written reviews; with `stats` false neither sees
/// the other's listening, and the caller's is left out of what the patrons
/// add up to. A choice left out keeps its value.
#[utoipa::path(
    patch,
    path = "/api/sharing/me",
    request_body = PatchPatronSharing,
    responses(
        (status = 200, description = "The library's switches and the caller's choices after the change.", body = SharingJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 500, description = "The choice could not be written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn patch_my_sharing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatchPatronSharing>,
) -> Result<Json<SharingJson>, PlaybackError> {
    const ROUTE: &str = "PATCH /api/sharing/me";
    let me = sharer(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let choices: Vec<(PatronShare, bool)> = [
        (PatronShare::Places, body.places),
        (PatronShare::Reviews, body.reviews),
        (PatronShare::Stats, body.stats),
    ]
    .into_iter()
    .filter_map(|(share, choice)| Some((share, choice?)))
    .collect();
    // One write when both are the same person's, which is all but the
    // desktop window's impersonation.
    let written = if me.listening == me.reviews {
        library.set_shares(me.listening, &choices).await
    } else {
        let (reviews, listening): (Vec<_>, Vec<_>) = choices
            .into_iter()
            .partition(|(share, _)| *share == PatronShare::Reviews);
        match library.set_shares(me.listening, &listening).await {
            Ok(()) => library.set_shares(me.reviews, &reviews).await,
            Err(err) => Err(err),
        }
    };
    written.map_err(|err| write_failed(ROUTE, &err))?;
    sharing_json(&library, Some(me))
        .await
        .map_err(|err| read_failed(ROUTE, &err))
}

#[cfg(test)]
#[path = "patron_places_tests.rs"]
mod tests;
