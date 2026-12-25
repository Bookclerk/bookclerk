//! The wished books the library now holds, as the Wishlist shows them.
//!
//! A wish stays open after its book arrives, so a reader's list has to say
//! which of its books can be heard already. The answer goes by the same rule
//! that takes a book off the shared request queue (the library holds the
//! kind of recording the wish is for) and by the reader's patron scope. It
//! is about that recording alone: a narration someone downloaded does not
//! make a wished dramatisation playable.

use std::collections::{BTreeMap, BTreeSet};

use axum::http::HeaderMap;
use bookclerk_library::{
    furthest_acquire, AcquireStatus, HeldEdition, TitleRequestRecord, WorkListening,
};
use serde::Serialize;

use crate::api::AppState;
use crate::library_works::{caller_view, read_failed, WorksError};

/// How far a wished recording has come since the library got hold of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct WishArrivalJson {
    /// How far its download is: the furthest state of its held editions.
    acquire_status: AcquireStatus,
    /// The edition to play, once its audio is stored.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    #[serde(skip_serializing_if = "Option::is_none")]
    play_edition_id: Option<String>,
    /// Whether the caller has begun or finished it.
    #[schema(example = false)]
    is_started: bool,
}

/// What has come of a wish for `wanted` out of a work's `held` editions.
///
/// # Arguments
///
/// * `listening` - How far the caller is in the work. Other players tell the
///   work and not the recording, so for a wish that names a recording this
///   counts only when every held edition is one the wish is for, and the
///   caller has played none of the work here (a position says which edition
///   was heard, also one the library no longer holds).
///
/// # Returns
///
/// `None` when the library holds none the wish is for.
fn arrival(
    wanted: Option<&bookclerk_library::RecordingTrack>,
    held: &[HeldEdition],
    listening: Option<&WorkListening>,
) -> Option<WishArrivalJson> {
    let wished: Vec<&HeldEdition> = held.iter().filter(|e| e.answers(wanted)).collect();
    let acquire_status = furthest_acquire(wished.iter().copied())?;
    let play = wished
        .iter()
        .find(|e| e.is_audio && e.acquire_status == AcquireStatus::Acquired);
    let work_heard = listening.is_some_and(|work| {
        (work.is_started || work.is_finished)
            && (wanted.is_none() || (!work.played_here && wished.len() == held.len()))
    });
    Some(WishArrivalJson {
        acquire_status,
        play_edition_id: play.map(|e| e.edition_id.clone()),
        is_started: work_heard || wished.iter().any(|e| e.played),
    })
}

/// How far each wish the library now satisfies has come.
///
/// # Arguments
///
/// * `library` - The handle `wishes` were read from.
/// * `wishes` - The caller's own wishes.
/// * `route` - The route, for the log line of a failed read.
///
/// # Returns
///
/// Wish uuid to the wished recording's state. A wish for a recording the
/// library does not hold, or for a work outside the caller's scope, is left
/// out, so a patron cannot tell a hidden book from a missing one.
///
/// # Errors
///
/// A 401 when the caller's session ended, a 500 when the library, the caller
/// or their scope cannot be read.
pub async fn wish_arrivals(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
    wishes: &[TitleRequestRecord],
    route: &str,
) -> Result<BTreeMap<String, WishArrivalJson>, WorksError> {
    if wishes.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (user_id, scope) = caller_view(state, library, headers, route).await?;
    let wished: BTreeSet<String> = wishes.iter().map(|wish| wish.work_id.clone()).collect();
    let wished: Vec<String> = wished.into_iter().collect();
    let visible: Vec<String> = library
        .held_works_among(&wished, scope.as_ref())
        .await
        .map_err(|err| read_failed(route, &err))?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
    let listening = async {
        match user_id {
            Some(user_id) => library.work_listening(user_id, &visible).await,
            None => Ok(std::collections::HashMap::new()),
        }
    };
    let (held, listening) = tokio::try_join!(library.held_editions(&visible, user_id), listening)
        .map_err(|err| read_failed(route, &err))?;
    Ok(wishes
        .iter()
        .filter_map(|wish| {
            let held = held.get(&wish.work_id)?;
            let arrival = arrival(wish.recording.as_ref(), held, listening.get(&wish.work_id))?;
            Some((wish.uuid.clone(), arrival))
        })
        .collect())
}

#[cfg(test)]
#[path = "wished_works_tests.rs"]
mod tests;
