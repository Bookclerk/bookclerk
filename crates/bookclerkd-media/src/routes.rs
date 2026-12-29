//! The HTTP routes this crate serves, by who may call them.
//!
//! The daemon's router composes every crate's [`route_groups`]: it wraps
//! each group in the auth layer its [`Access`] names, and the OpenAPI
//! document reads the same groups, so a served route always has its spec
//! entry and states the access that is enforced.

use crate::api::AppState;
use crate::openapi::{Access, RouteGroup};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

/// Every route group this crate serves, with who may call it.
///
/// # Returns
///
/// The groups for chapters, playback, samples and uploads.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(user_scoped_routes(), Access::OperatorOrUser),
        RouteGroup::new(shared_routes(), Access::OperatorOrPortal),
    ]
}

/// The route groups this crate's modules register themselves, in a fixed order.
///
/// The daemon appends these after every crate's [`route_groups`], in this
/// order, so their place in the OpenAPI document does not move.
///
/// # Returns
///
/// The player API (`/player`).
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn module_route_groups() -> Vec<RouteGroup> {
    crate::player::route_groups()
}

/// Routes any signed-in user calls for themselves.
///
/// Kept out of line so the optimizer works on one group at a time: inlined
/// together, the whole route table is a single function that the
/// fat-LTO release build spends minutes optimizing.
///
/// # Returns
///
/// The group's routes, without auth layers (see [`route_groups`]).
#[inline(never)]
fn user_scoped_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(crate::library_chapters::list_chapter_claims))
        .routes(routes!(crate::library_evidence::get_edition_evidence))
        .routes(routes!(crate::library_evidence::get_evidence_review))
        .routes(routes!(crate::library_evidence::post_evidence_reviewed))
        .routes(routes!(crate::library_chapters::post_chapter_realign))
        .routes(routes!(
            crate::library_transcripts::get_edition_transcript,
            crate::library_transcripts::post_edition_transcript
        ))
        .routes(routes!(
            crate::library_transcripts::post_edition_transcript_full
        ))
        .routes(routes!(
            crate::library_chapters::put_edition_chapters,
            crate::library_chapters::delete_edition_chapters
        ))
        .routes(routes!(
            crate::library_chapters::put_chapter_pin,
            crate::library_chapters::delete_chapter_pin
        ))
}

/// Routes for the operator or any signed-in patron, a library card included.
///
/// Kept out of line so the optimizer works on one group at a time: inlined
/// together, the whole route table is a single function that the
/// fat-LTO release build spends minutes optimizing.
///
/// # Returns
///
/// The group's routes, without auth layers (see [`route_groups`]).
#[inline(never)]
fn shared_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(crate::library_chapters::get_edition_chapters))
        .routes(routes!(crate::playback::get_edition_playback))
        .routes(routes!(crate::ebooks::get_edition_ebook))
        .routes(routes!(crate::patron_places::get_edition_patrons))
        .routes(routes!(crate::patron_places::get_sharing))
        .routes(routes!(crate::patron_places::patch_my_sharing))
        .routes(routes!(crate::up_next::get_edition_history))
        .routes(routes!(
            crate::up_next::get_queue,
            crate::up_next::put_queue
        ))
        .routes(routes!(crate::stats::me::my_stats))
        .routes(routes!(crate::stats::everyone::patron_stats))
        .routes(routes!(crate::stats::taste::taste_stats))
        .routes(routes!(crate::stats::shelves::library_stats))
        .routes(routes!(crate::stats::settings::patch_stats_settings))
        .routes(routes!(crate::stats::settings::put_shared_goal))
        .routes(routes!(crate::playback::post_session))
        .routes(routes!(crate::playback::post_session_sync))
        .routes(routes!(crate::playback::post_session_close))
        .routes(routes!(crate::playback::get_session_track))
        .routes(routes!(crate::captions::get_session_track_captions))
        .routes(routes!(crate::playback::list_progress))
        .routes(routes!(
            crate::playback::put_progress,
            crate::playback::delete_progress
        ))
        .routes(routes!(
            crate::playback::list_edition_bookmarks,
            crate::playback::post_edition_bookmark
        ))
        .routes(routes!(
            crate::playback::put_bookmark,
            crate::playback::delete_bookmark
        ))
        .routes(routes!(crate::samples::get_edition_sample))
        .routes(routes!(crate::samples::get_store_sample))
        .routes(routes!(crate::samples::post_title_sample))
        // Uploads: the handlers resolve the patron who holds the books, and
        // the review list admits only an Administrator.
        .routes(routes!(
            crate::uploads::create_upload,
            crate::uploads::list_uploads
        ))
        .routes(routes!(crate::uploads::list_upload_review))
        .routes(routes!(
            crate::uploads::get_upload,
            crate::uploads::delete_upload
        ))
        .routes(routes!(crate::uploads::patch_upload_file))
        .routes(routes!(crate::uploads::commit_upload))
}
