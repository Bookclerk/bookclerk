//! My Taste: a patron's own view of their taste profile, and what they
//! say about it.
//!
//! `GET /api/discover/taste` shows the axes of the caller's stored taste
//! profile ([`bookclerk_discover::SemanticProfile`]) with the works that
//! make each one, how much each weighs, and the patron's choices. The
//! other routes change those choices, which are kept apart from the
//! derived profile ([`bookclerk_library::TasteChoices`]):
//!
//! - `PATCH /api/discover/taste/axes/{axis_id}` renames an axis or sets
//!   how much it should count;
//! - `PUT` / `DELETE /api/discover/taste/exclusions/{work_id}` leaves a
//!   work out of the taste or takes it back;
//! - `PATCH /api/discover/taste` sets whether the library's shelves may
//!   stand in while the patron has few books of their own;
//! - `DELETE /api/discover/taste/choices` forgets every choice.
//!
//! A name is applied when the profile is read, here and on the radar. A
//! change to what the taste is built from queues the caller's candidate
//! fetch, which builds the profile again. Like the radar, the page names
//! only works the caller may see. See `docs/internals/discovery.md`,
//! *My Taste*.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_discover::{Evidence, ProfileMember, SemanticProfile};
use bookclerk_library::{
    AxisChoiceBody, DiscoverSubject, JobTrigger, LibraryError, LibraryPrior, LibraryStore,
    TasteAxisId, TasteChoices, TasteImportance, TasteSettingsBody, TasteWorkId, WorkScope,
};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_meaning::{MeaningState, Standing};
use crate::library_works::{caller_scope, read_failed};
use crate::taste_radar::{
    admit_visited, group_name, hidden_members, hidden_works, is_own_wish, provenance,
    shows_only_visible, AxisProvenance, RadarState, UNNAMED_AXIS,
};

/// The route these errors are logged under.
const ROUTE: &str = "/api/discover/taste";

/// Most works an axis lists on the page, heaviest first. The count of
/// all of them is given beside.
const AXIS_WORKS: usize = 24;

/// How long a change to what the taste is built from waits before the
/// fetch that builds it again, so several changes in a row fold into
/// one.
const REBUILD_DELAY: Duration = Duration::from_secs(5);

/// What the page calls a work the caller may no longer see.
const UNSEEN_WORK: &str = "A book you can no longer see";

/// One work on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct TasteWork {
    /// The work.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    work_id: String,
    /// Its display title.
    #[schema(example = "The Dispossessed")]
    title: String,
    /// Why the work is part of the caller's taste. `household` alone
    /// marks a work that is the library's and not the caller's own.
    evidence: Vec<Evidence>,
}

/// One axis of the caller's taste, with their choices for it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct MyTasteAxis {
    /// What identifies the axis, across revisions of the profile while the
    /// work at its middle stays. Choices are kept by this id.
    #[schema(example = "ax_3f9c1d2e4a")]
    id: String,
    /// What the axis is called: the caller's name for it when they gave
    /// one, otherwise [`Self::profile_name`].
    #[schema(example = "Cosy mysteries")]
    name: String,
    /// What the profile calls the axis. A caller who may not see the work
    /// it is named after gets a name that does not carry its title.
    #[schema(example = "Mystery")]
    profile_name: String,
    /// Whether [`Self::name`] is the caller's own.
    #[schema(example = false)]
    renamed: bool,
    /// How much the caller wants the axis to count.
    importance: TasteImportance,
    /// [`Self::importance`] as the factor a ranking applies: 0.5 for
    /// less, 1 for usual, 1.5 for more.
    #[schema(example = 1.5)]
    importance_factor: f32,
    /// What a ranking multiplies a book's fit on this axis by: half, and
    /// half of [`Self::strength`], times [`Self::importance_factor`], so
    /// from above 0.25 to 1.5. A book ranks by the axis where its fit
    /// times this is largest.
    #[schema(example = 1.35)]
    pull: f32,
    /// How much the axis weighs in the caller's taste when shelves are
    /// ranked, 0 to 1: 1 for the axis whose works weigh most. It says how
    /// strong the interest is, not how well any book fits it.
    #[schema(example = 0.82)]
    strength: f32,
    /// How much of the caller's taste the axis carries, 0 to 1: 1 for the
    /// heaviest axis, and for the others the square root of their weight
    /// (all their works' weights together) over its. It grows with the
    /// axis's books, where [`Self::strength`] is how much each weighs on
    /// average; the page's weight bar shows it.
    #[schema(example = 0.71)]
    share: f32,
    /// How far the axis can be trusted as a lasting interest, 0 to below
    /// 1: two equally weighted works give 0.5 and eight give 0.8.
    #[schema(example = 0.8)]
    confidence: f32,
    /// How many books and wishes make the axis.
    #[schema(example = 9)]
    books: usize,
    /// Whose works make the axis.
    provenance: AxisProvenance,
    /// Whether the axis is a new interest: all of its works first showed
    /// up among the caller's newest, and the profile built before did not
    /// already hold most of them. The page marks it "new" until newer
    /// works push it back.
    #[schema(example = false)]
    new: bool,
    /// Up to 24 of its works the caller may see, heaviest first.
    works: Vec<TasteWork>,
}

/// One broad group of the caller's interests: what the taste radar draws
/// as one axis.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct MyTasteGroup {
    /// What identifies the group: the radar's axis id for it.
    #[schema(example = "gr_8a1f0c2d3e")]
    id: String,
    /// What the profile calls the group. A caller who may not see the
    /// work it is named after gets a name that does not carry its title.
    #[schema(example = "Fantasy")]
    name: String,
    /// The ids of its interests in [`MyTaste::axes`], heaviest first.
    #[schema(example = json!(["ax_3f9c1d2e4a", "ax_7b2e9f0c1d"]))]
    axes: Vec<String>,
    /// How much of the caller's taste the group carries, 0 to 1, as the
    /// radar says it: 1 for the heaviest group, and for the others the
    /// square root of their weight over its.
    #[schema(example = 0.71)]
    share: f32,
}

/// Answer of the My Taste routes.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct MyTaste {
    /// `ready` when `axes` holds the caller's taste; otherwise why it is
    /// empty. Never `embedding` for a work: the page asks about no book.
    state: RadarState,
    /// The revision of the profile shown; absent unless `state` is `ready`.
    #[schema(example = "9f2c4e6a8b0d1f35")]
    profile_revision: Option<String>,
    /// When the taste shown was built (RFC 3339); absent with no taste.
    #[schema(example = "2026-11-29T02:40:00Z")]
    built_at: Option<String>,
    /// `false` while a change to what the taste is built from (a work
    /// left out or taken back, the library setting, a reset) is newer
    /// than the taste shown: the next fetch builds it again.
    #[schema(example = true)]
    up_to_date: bool,
    /// Whether the library's shelves may stand in while the caller has
    /// few books of their own.
    library_prior: LibraryPrior,
    /// Whether any of the taste shown comes from the library's shelves
    /// rather than the caller's own books and wishes.
    #[schema(example = false)]
    uses_library: bool,
    /// The axes, the one that weighs most first: the caller's fine
    /// interests, each of which a ranking reads.
    axes: Vec<MyTasteAxis>,
    /// The broad groups the axes are joined into, the heaviest first, as
    /// the taste radar draws them. A taste of no more axes than a radar
    /// draws has each axis a group of its own.
    groups: Vec<MyTasteGroup>,
    /// How many of the caller's works are on no axis yet: they show no
    /// leaning so far.
    #[schema(example = 2)]
    unplaced: usize,
    /// The works the caller left out, by title.
    excluded: Vec<TasteWork>,
}

/// The caller's subject and the scope their library reads are made in.
struct Caller {
    /// Whose taste it is.
    subject: DiscoverSubject,
    /// What they may see; `None` sees everything.
    scope: Option<WorkScope>,
}

/// Identifies the caller.
///
/// # Errors
///
/// A 401 when they are signed out; a 500 when they cannot be identified.
async fn caller(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
) -> Result<Caller, Response> {
    let scope = caller_scope(state, library, headers, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    let (subject_key, _) = crate::auth::prefs_subject_for_caller(state, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    Ok(Caller {
        subject: crate::auth::discover_subject(&subject_key)
            .map_err(IntoResponse::into_response)?,
        scope,
    })
}

/// A 500 for a failed read or write of the taste.
fn failed(err: &LibraryError) -> Response {
    read_failed(ROUTE, err).into_response()
}

/// A 400 for a choice the library refused, or a 500 for any other error.
fn refused(err: &LibraryError) -> Response {
    match err {
        LibraryError::Invalid(message) => {
            (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message))).into_response()
        }
        other => failed(other),
    }
}

/// The caller's stored profile with when it was built, and why there is
/// none when there is none to show.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn shown_profile(
    state: &AppState,
    library: &LibraryStore,
    caller: &Caller,
) -> Result<(Option<DateTime<Utc>>, Result<SemanticProfile, RadarState>), Response> {
    let subject = &caller.subject;
    let Some(stored) = bookclerk_discover::stored_profile(library, subject)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, route = ROUTE, "could not read the stored taste");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
                .into_response()
        })?
    else {
        return Ok((None, Err(RadarState::NoTaste)));
    };
    let built = Some(stored.computed_at);
    let seeded = stored.seeded;
    let standing = Standing::read(state, library, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    let stored_profile = |space: &bookclerk_library::VectorSpace| {
        stored
            .profile
            .clone()
            .filter(|profile| profile.serves(space))
    };
    let shown = match standing.similar() {
        MeaningState::NoModel => Err(RadarState::NoModel),
        // Works the model has not read yet (a candidate fetch just wrote
        // the stores' listings) cost its space the cover, but a profile
        // already built in that space is as true as it was: it is shown,
        // not hidden until the new works have vectors.
        MeaningState::Embedding => standing
            .model
            .as_ref()
            .and_then(|model| stored_profile(model.vector_space()))
            .filter(|profile| !profile.axes.is_empty())
            .ok_or(RadarState::Embedding),
        MeaningState::Ready => match stored_profile(&standing.reading) {
            // Nothing to build a profile from is no taste, not one on
            // its way.
            None if !seeded => Err(RadarState::NoTaste),
            None => Err(RadarState::Rebuilding),
            Some(profile) if profile.axes.is_empty() => Err(RadarState::NoTaste),
            Some(profile) => Ok(profile),
        },
    };
    // A profile holding a work the caller may not see is not shown at
    // all; the taste is built again from what they may see.
    let shown = match shown {
        Ok(profile) if !shows_only_visible(library, caller.scope.as_ref(), &profile).await? => {
            rebuild(state, subject).await;
            Err(RadarState::Rebuilding)
        }
        other => other,
    };
    // A profile grouped by an earlier release is still shown, and built
    // again by this one's grouping.
    if let Ok(profile) = &shown {
        if !profile.is_current_grouping() {
            rebuild(state, subject).await;
        }
    }
    Ok((built, shown))
}

/// The caller's taste as the page shows it.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn my_taste(
    state: &AppState,
    library: &LibraryStore,
    caller: &Caller,
) -> Result<MyTaste, Response> {
    let choices = library
        .taste_choices(&caller.subject)
        .await
        .map_err(|err| failed(&err))?;
    let (built, shown) = shown_profile(state, library, caller).await?;
    let up_to_date = match (built, choices.changed_at) {
        (Some(built), Some(changed)) => changed <= built,
        // With no taste stored there is nothing to be behind.
        _ => true,
    };
    let mut taste = MyTaste {
        state: RadarState::Ready,
        profile_revision: None,
        built_at: built.map(|at| at.to_rfc3339()),
        up_to_date,
        library_prior: choices.library_prior,
        uses_library: false,
        axes: Vec::new(),
        groups: Vec::new(),
        unplaced: 0,
        excluded: Vec::new(),
    };
    let profile = match shown {
        Ok(profile) => Some(profile),
        Err(state) => {
            taste.state = state;
            None
        }
    };
    // The works the page may name: each axis's heaviest, the works named
    // after, and the ones left out.
    let listed: Vec<Vec<&ProfileMember>> = profile.as_ref().map_or_else(Vec::new, |profile| {
        profile
            .axes
            .iter()
            .map(|axis| {
                let mut members: Vec<&ProfileMember> = axis.members.iter().collect();
                members.sort_by(|a, b| {
                    b.weight
                        .total_cmp(&a.weight)
                        .then_with(|| a.work_id.cmp(&b.work_id))
                });
                members.truncate(AXIS_WORKS);
                members
            })
            .collect()
    });
    let mut ids: Vec<String> = listed
        .iter()
        .flatten()
        .map(|member| member.work_id.clone())
        .chain(profile.iter().flat_map(|profile| {
            profile
                .axes
                .iter()
                .filter_map(|axis| axis.named_after.clone())
                .chain(
                    profile
                        .groups
                        .iter()
                        .filter_map(|group| group.named_after.clone()),
                )
        }))
        .chain(choices.excluded.iter().cloned())
        .collect();
    ids.sort();
    ids.dedup();
    let titles: HashMap<String, String> = library
        .works_by_ids(&ids)
        .await
        .map_err(|err| failed(&err))?
        .into_iter()
        .map(|(id, work)| (id, work.title))
        .collect();
    let hidden = match &caller.scope {
        None => HashSet::new(),
        Some(scope) => {
            let mut hidden = hidden_works(library, scope, ids).await?;
            let members: Vec<&ProfileMember> = profile
                .iter()
                .flat_map(|profile| profile.axes.iter())
                .flat_map(|axis| axis.members.iter())
                .collect();
            admit_visited(library, scope, &members, &mut hidden).await?;
            hidden
        }
    };
    let may_see = |member: &ProfileMember| is_own_wish(member) || !hidden.contains(&member.work_id);
    let shown_work = |member: &ProfileMember| -> Option<TasteWork> {
        if !may_see(member) {
            return None;
        }
        Some(TasteWork {
            work_id: member.work_id.clone(),
            title: titles.get(&member.work_id)?.clone(),
            evidence: member.evidence.clone(),
        })
    };
    if let Some(profile) = &profile {
        taste.profile_revision = Some(profile.revision.clone());
        taste.unplaced = profile.unplaced.len();
        taste.uses_library = profile
            .axes
            .iter()
            .flat_map(|axis| axis.members.iter())
            .chain(profile.unplaced.iter())
            .any(|member| member.evidence.contains(&Evidence::Household));
        let groups = profile.broad_groups();
        let group_shares = profile.group_shares(&groups);
        taste.groups = groups
            .iter()
            .zip(group_shares)
            .map(|(group, share)| MyTasteGroup {
                id: group.id.clone(),
                name: group_name(profile, group, &hidden),
                axes: group
                    .axes
                    .iter()
                    .filter_map(|at| profile.axes.get(*at))
                    .map(|axis| axis.id.clone())
                    .collect(),
                share,
            })
            .collect();
        // The profile as the caller's shelves read it.
        let weighed = profile.clone().weighing_choices(&choices);
        let shares = profile.axis_shares();
        taste.axes = profile
            .axes
            .iter()
            .zip(&listed)
            .zip(&weighed.axes)
            .zip(shares)
            .map(|(((axis, listed), weighed), share)| {
                let named_after_hidden = axis.named_after.as_ref().is_some_and(|work| {
                    axis.members
                        .iter()
                        .find(|member| &member.work_id == work)
                        .map_or(hidden.contains(work), |member| !may_see(member))
                });
                let profile_name = if named_after_hidden {
                    UNNAMED_AXIS.to_string()
                } else {
                    axis.name.clone()
                };
                let choice = choices.axis(&axis.id);
                let own_name = choice.and_then(|choice| choice.name.clone());
                MyTasteAxis {
                    id: axis.id.clone(),
                    renamed: own_name.is_some(),
                    name: own_name.unwrap_or_else(|| profile_name.clone()),
                    profile_name,
                    importance: choice.map_or(TasteImportance::Usual, |choice| choice.importance),
                    importance_factor: weighed.importance,
                    pull: weighed.pull(),
                    strength: axis.strength,
                    share,
                    confidence: axis.confidence(),
                    books: axis.support(),
                    provenance: provenance(axis),
                    new: axis.new,
                    works: listed
                        .iter()
                        .filter_map(|member| shown_work(member))
                        .collect(),
                }
            })
            .collect();
    }
    taste.excluded = choices
        .excluded
        .iter()
        .map(|work_id| TasteWork {
            work_id: work_id.clone(),
            title: titles
                .get(work_id)
                .filter(|_| !hidden.contains(work_id))
                .cloned()
                .unwrap_or_else(|| UNSEEN_WORK.to_string()),
            evidence: Vec::new(),
        })
        .collect();
    Ok(taste)
}

/// Queues the caller's candidate fetch, which builds their taste again
/// from the choices just changed, or from what they may see now. A fetch already waiting absorbs it; a
/// full queue leaves the change to the next daily fetch.
pub(crate) async fn rebuild(state: &AppState, subject: &DiscoverSubject) {
    if let Err(err) = crate::discover_jobs::enqueue_discover_candidates(
        state,
        subject,
        JobTrigger::Api,
        REBUILD_DELAY,
    )
    .await
    {
        tracing::warn!(subject = %subject.key(), error = %err, "could not queue the taste rebuild");
    }
}

/// Shows the caller's taste: the axes of their taste profile with the
/// works that make each, how much each weighs, and their choices for
/// it.
#[utoipa::path(
    get,
    path = "/api/discover/taste",
    responses(
        (status = 200, description = "The caller's taste, or why there is none to show.", body = MyTaste),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_my_taste(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<MyTaste>, Response> {
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// Sets whether the library's shelves may stand in for the caller's taste
/// while they have few books of their own. A change builds the taste
/// again.
#[utoipa::path(
    patch,
    path = "/api/discover/taste",
    request_body = TasteSettingsBody,
    responses(
        (status = 200, description = "The caller's taste after the change.", body = MyTaste),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 415, description = "The request did not declare a JSON body.", body = String, content_type = "text/plain", example = json!("Expected request with `Content-Type: application/json`")),
        (status = 422, description = "The JSON does not fit the body.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: library_prior: unknown variant `maybe`, expected `on` or `off` at line 1 column 25")),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn patch_my_taste(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TasteSettingsBody>,
) -> Result<Json<MyTaste>, Response> {
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    if library
        .set_taste_library_prior(&caller.subject, body.library_prior())
        .await
        .map_err(|err| failed(&err))?
    {
        rebuild(&state, &caller.subject).await;
    }
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// Renames one axis of the caller's taste or sets how much it should
/// count. The axis must be on the caller's current profile. A name is
/// shown at once; how much an axis counts reaches the shelves at their
/// next ranking.
#[utoipa::path(
    patch,
    path = "/api/discover/taste/axes/{axis_id}",
    params(("axis_id" = String, Path, description = "The axis's id.", example = "ax_3f9c1d2e4a")),
    request_body = AxisChoiceBody,
    responses(
        (status = 200, description = "The caller's taste after the change.", body = MyTaste),
        (status = 400, description = "The name is empty, too long or holds control characters.", body = ErrorMessage, example = json!({"error": "an axis name has at most 60 characters"})),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 404, description = "No such axis on the caller's taste.", body = ErrorMessage, example = json!({"error": "no such axis on your taste"})),
        (status = 415, description = "The request did not declare a JSON body.", body = String, content_type = "text/plain", example = json!("Expected request with `Content-Type: application/json`")),
        (status = 422, description = "The JSON does not fit the body.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: importance: unknown variant `lots`, expected one of `less`, `usual`, `more` at line 1 column 21")),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn patch_taste_axis(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(axis_id): Path<String>,
    Json(body): Json<AxisChoiceBody>,
) -> Result<Json<MyTaste>, Response> {
    let not_found = || {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new("no such axis on your taste")),
        )
            .into_response()
    };
    let axis_id = TasteAxisId::parse(&axis_id).ok_or_else(not_found)?;
    // The same check the fuzz target drives (`parse_taste_axis_request`).
    let change = body.validate().map_err(|err| refused(&err))?;
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    let current: Vec<TasteAxisId> = bookclerk_discover::stored_profile(&library, &caller.subject)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, route = ROUTE, "could not read the stored taste");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
                .into_response()
        })?
        .and_then(|stored| stored.profile)
        .map(|profile| {
            profile
                .axes
                .iter()
                .filter_map(|axis| TasteAxisId::parse(&axis.id))
                .collect()
        })
        .unwrap_or_default();
    if !current.contains(&axis_id) {
        return Err(not_found());
    }
    library
        .set_taste_axis_choice(&caller.subject, &axis_id, change, &current)
        .await
        .map_err(|err| refused(&err))?;
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// Leaves one work out of the caller's taste. The work must be on their
/// current profile and one they may see. The taste is built again
/// without it.
#[utoipa::path(
    put,
    path = "/api/discover/taste/exclusions/{work_id}",
    params(("work_id" = String, Path, description = "The work to leave out.", example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")),
    responses(
        (status = 200, description = "The caller's taste after the change.", body = MyTaste),
        (status = 400, description = "The caller already leaves out as many works as a taste may.", body = ErrorMessage, example = json!({"error": "a taste leaves out at most 500 works"})),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 404, description = "No such work on the caller's taste.", body = ErrorMessage, example = json!({"error": "no such work on your taste"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn put_taste_exclusion(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(work_id): Path<String>,
) -> Result<Json<MyTaste>, Response> {
    let not_found = || {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new("no such work on your taste")),
        )
            .into_response()
    };
    let work_id = TasteWorkId::parse(&work_id).ok_or_else(not_found)?;
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    let member = bookclerk_discover::stored_profile(&library, &caller.subject)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, route = ROUTE, "could not read the stored taste");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
                .into_response()
        })?
        .and_then(|stored| stored.profile)
        .and_then(|profile| {
            profile
                .axes
                .iter()
                .flat_map(|axis| axis.members.iter())
                .chain(profile.unplaced.iter())
                .find(|member| member.work_id == work_id.as_str())
                .cloned()
        })
        .ok_or_else(not_found)?;
    // A work the caller's scope hides is not theirs to name, even when it
    // stands in their taste from the library's shelves.
    if let Some(scope) = &caller.scope {
        if hidden_members(&library, scope, [&member])
            .await?
            .contains(&member.work_id)
        {
            return Err(not_found());
        }
    }
    if library
        .set_taste_exclusion(&caller.subject, &work_id, true)
        .await
        .map_err(|err| refused(&err))?
    {
        rebuild(&state, &caller.subject).await;
    }
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// Takes a work the caller left out back into their taste. Taking back a
/// work that was not left out changes nothing.
#[utoipa::path(
    delete,
    path = "/api/discover/taste/exclusions/{work_id}",
    params(("work_id" = String, Path, description = "The work to take back.", example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")),
    responses(
        (status = 200, description = "The caller's taste after the change.", body = MyTaste),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 404, description = "The id is not a work id.", body = ErrorMessage, example = json!({"error": "no such work on your taste"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn delete_taste_exclusion(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(work_id): Path<String>,
) -> Result<Json<MyTaste>, Response> {
    let work_id = TasteWorkId::parse(&work_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new("no such work on your taste")),
        )
            .into_response()
    })?;
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    if library
        .set_taste_exclusion(&caller.subject, &work_id, false)
        .await
        .map_err(|err| failed(&err))?
    {
        rebuild(&state, &caller.subject).await;
    }
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// Forgets every choice the caller made about their taste: names,
/// weights, works left out and the library setting. The taste is built
/// again when that changes what it is built from.
#[utoipa::path(
    delete,
    path = "/api/discover/taste/choices",
    responses(
        (status = 200, description = "The caller's taste after the reset.", body = MyTaste),
        (status = 401, description = "The caller has no portal identity (plain text), or their session ended since the request was admitted (the standard error body).", content(
            (String = "text/plain", example = json!("Unauthorized")),
            (ErrorMessage = "application/json", example = json!({"error": "sign in again"})),
        )),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn reset_taste_choices(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<MyTaste>, Response> {
    let library = state.library_snapshot().await;
    let caller = caller(&state, &library, &headers).await?;
    if library
        .reset_taste_choices(&caller.subject)
        .await
        .map_err(|err| failed(&err))?
    {
        rebuild(&state, &caller.subject).await;
    }
    Ok(Json(my_taste(&state, &library, &caller).await?))
}

/// The caller's names for their axes, by axis id, for the radar.
pub(crate) fn names(choices: &TasteChoices) -> HashMap<&str, &str> {
    choices
        .axes
        .iter()
        .filter_map(|choice| Some((choice.axis_id.as_str(), choice.name.as_deref()?)))
        .collect()
}

#[cfg(test)]
#[path = "my_taste_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "taste_visibility_tests.rs"]
mod visibility_tests;
