//! Where a person's bookmarks fall on the timeline that plays here
//! (`docs/server/playback.md`, "Books in several languages").
//!
//! Each language of a book has a timeline of its own, so a bookmark keeps
//! the language it was made in. Listed while another language plays, it
//! moves to the same point of the same chapter, as a listening position
//! does ([`crate::patron_places::places_here`]); one with no counterpart
//! there is left out of that language's list, and shows again in its own.

use std::collections::HashMap;

use bookclerk_library::{
    Bookmark, FurthestHeard, LibraryError, LibraryStore, PlaybackEdition, PlaybackMs, PlayerKind,
};

use crate::api::AppState;
use crate::patron_places::places_here;
use crate::playback::{played_in, PlayedHere};

/// A bookmark and where it is on the timeline it is listed on.
#[derive(Debug, Clone)]
pub(crate) struct PlacedBookmark {
    /// The bookmark, with the place and language it was made at.
    pub(crate) bookmark: Bookmark,
    /// Its place on the timeline listed.
    pub(crate) position: PlaybackMs,
    /// That timeline's language; `None` when the copy that plays has no
    /// choice of languages.
    pub(crate) language: Option<String>,
}

impl PlacedBookmark {
    /// `bookmark` at the place it was made.
    pub(crate) fn as_made(bookmark: Bookmark) -> Self {
        Self {
            position: bookmark.position,
            language: bookmark.language.clone(),
            bookmark,
        }
    }
}

/// Puts one edition's `bookmarks` on the timeline `here` plays, in timeline
/// order; those with no counterpart there are left out.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn bookmarks_here(
    library: &LibraryStore,
    edition: &PlaybackEdition,
    here: &PlayedHere,
    bookmarks: Vec<Bookmark>,
) -> Result<Vec<PlacedBookmark>, LibraryError> {
    let places = bookmarks
        .iter()
        .map(|bookmark| FurthestHeard {
            position: bookmark.position,
            language: bookmark.language.clone(),
            cut: None,
        })
        .collect();
    let positions = places_here(library, edition, here, places).await?;
    let mut placed: Vec<PlacedBookmark> = bookmarks
        .into_iter()
        .zip(positions)
        .filter_map(|(bookmark, position)| {
            Some(PlacedBookmark {
                bookmark,
                position: position?,
                language: here.language.clone(),
            })
        })
        .collect();
    placed.sort_by_key(|placed| placed.position);
    Ok(placed)
}

/// The language a place a player names is measured in: the one it says,
/// else the one its newest open session of the edition plays, else the one
/// a new session would play.
///
/// # Arguments
///
/// * `asked` - The language the player says it plays.
/// * `kind` - The kind of player asking.
///
/// # Returns
///
/// What plays here in that language; [`PlayedHere::language`] is `None`
/// when the copy has no choice.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn heard_here(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    edition: &PlaybackEdition,
    asked: Option<&str>,
    kind: PlayerKind,
    route: &'static str,
) -> Result<PlayedHere, LibraryError> {
    let open = match asked {
        Some(_) => None,
        None => library
            .open_session_language(user_id, &edition.edition_id, kind)
            .await?
            .flatten(),
    };
    played_in(
        state,
        library,
        user_id,
        edition,
        asked.or(open.as_deref()),
        route,
    )
    .await
}

/// The language to store with a place named on the timeline of `here`:
/// the one that plays, or, where nothing plays here to tell, the one the
/// player said.
pub(crate) fn language_to_store<'a>(
    here: &'a PlayedHere,
    asked: Option<&'a str>,
) -> Option<&'a str> {
    match here.copy {
        Some(_) => here.language.as_deref(),
        None => asked,
    }
}

/// A person's `bookmarks`, of any editions, as their player apps list them:
/// each on the timeline the app plays its edition on.
///
/// A bookmark that names no language stays where it is, so an edition is
/// only looked at when its copy offered a choice when one was made, and not
/// even then while the app plays the language all of them were made in.
///
/// # Arguments
///
/// * `played_last` - By edition, the language the person's position is in.
///
/// # Returns
///
/// The bookmarks in the order given, less those with no counterpart on the
/// timeline their edition plays.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn app_bookmarks(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    bookmarks: Vec<Bookmark>,
    played_last: &HashMap<String, String>,
    route: &'static str,
) -> Result<Vec<PlacedBookmark>, LibraryError> {
    let mut moving: HashMap<String, Vec<Bookmark>> = HashMap::new();
    for bookmark in bookmarks.iter().filter(|mark| mark.language.is_some()) {
        moving
            .entry(bookmark.edition_id.clone())
            .or_default()
            .push(bookmark.clone());
    }
    // Where each bookmark with a language is now; `None` for none.
    let mut moved: HashMap<String, Option<PlacedBookmark>> = HashMap::new();
    for (edition_id, marks) in moving {
        let open = library
            .open_session_language(user_id, &edition_id, PlayerKind::App)
            .await?
            .flatten();
        let playing = open.as_ref().or_else(|| played_last.get(&edition_id));
        if playing.is_some() && marks.iter().all(|mark| mark.language.as_ref() == playing) {
            continue;
        }
        let Some(edition) = library.playback_edition(&edition_id).await? else {
            continue;
        };
        let here = played_in(state, library, user_id, &edition, open.as_deref(), route).await?;
        moved.extend(marks.iter().map(|mark| (mark.id.clone(), None)));
        for placed in bookmarks_here(library, &edition, &here, marks).await? {
            moved.insert(placed.bookmark.id.clone(), Some(placed));
        }
    }
    Ok(bookmarks
        .into_iter()
        .filter_map(|mark| match moved.remove(&mark.id) {
            Some(placed) => placed,
            None => Some(PlacedBookmark::as_made(mark)),
        })
        .collect())
}
