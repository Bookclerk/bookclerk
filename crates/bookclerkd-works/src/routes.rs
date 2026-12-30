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
/// The groups for works, Discover meaning and taste, series and people pages,
/// follows, overrides, tags and collections.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(user_scoped_routes(), Access::OperatorOrUser),
        RouteGroup::new(shared_routes(), Access::OperatorOrPortal),
    ]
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
        // Visits from recommendations: a patron's own choices and reports.
        .routes(routes!(
            crate::engagement_api::get_my_engagement,
            crate::engagement_api::put_my_engagement
        ))
        .routes(routes!(crate::engagement_api::post_shelf_visit))
        // The handlers admit only the operator, an Owner or an
        // Administrator.
        .routes(routes!(
            crate::engagement_api::get_engagement_settings,
            crate::engagement_api::put_engagement_settings
        ))
        .routes(routes!(crate::engagement_api::get_engagement_report))
        // How listings resolve: the handlers admit only the operator, an
        // Owner or an Administrator.
        .routes(routes!(
            crate::library_overrides::put_listing_pin,
            crate::library_overrides::delete_listing_pin
        ))
        .routes(routes!(crate::library_overrides::list_conflicts))
        .routes(routes!(crate::library_overrides::post_work_split))
        // This library's own biographies: the handlers admit only the
        // operator, an Owner or an Administrator who may fix the catalog.
        .routes(routes!(
            crate::entity_pages::put_person_biography,
            crate::entity_pages::delete_person_biography
        ))
        // Library tags: the handlers admit only the operator, an Owner or
        // an Administrator.
        .routes(routes!(
            crate::work_tags::get_work_tags,
            crate::work_tags::put_work_tags
        ))
        // Where stored copies came from: the handler admits only the
        // operator, an Owner or an Administrator.
        .routes(routes!(crate::work_copies::get_work_copies))
        .routes(routes!(
            crate::collections::get_collections,
            crate::collections::put_collections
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
        // A reading or listening app reports visits with its library card.
        .routes(routes!(crate::engagement_api::post_visit))
        .routes(routes!(crate::library_works::list_works))
        .routes(routes!(crate::library_meaning::get_meaning_status))
        .routes(routes!(crate::library_meaning::list_similar_works))
        .routes(routes!(crate::taste_radar::taste_radar))
        .routes(routes!(crate::taste_match::taste_matches))
        .routes(routes!(
            crate::my_taste::get_my_taste,
            crate::my_taste::patch_my_taste
        ))
        .routes(routes!(crate::my_taste::patch_taste_axis))
        .routes(routes!(
            crate::my_taste::put_taste_exclusion,
            crate::my_taste::delete_taste_exclusion
        ))
        .routes(routes!(crate::my_taste::reset_taste_choices))
        .routes(routes!(crate::library_works::get_work))
        .routes(routes!(crate::entity_pages::get_series_page))
        .routes(routes!(crate::similar_entities::get_similar_series))
        .routes(routes!(crate::follows::list_follows))
        .routes(routes!(
            crate::follows::put_follow,
            crate::follows::delete_follow
        ))
        .routes(routes!(crate::follows::wish_series))
        .routes(routes!(crate::entity_pages::get_person_page))
        .routes(routes!(crate::similar_entities::get_similar_people))
        .routes(routes!(crate::entity_pages::get_work_entities))
        .routes(routes!(crate::book_pages::get_work_card))
        .routes(routes!(crate::book_pages::get_store_book))
        .routes(routes!(crate::free_titles::take_title))
        .routes(routes!(crate::book_pages::title_ratings))
        .routes(routes!(crate::entity_pages::browse_library_series))
        .routes(routes!(crate::entity_pages::browse_library_authors))
        .routes(routes!(crate::entity_pages::browse_library_narrators))
        .routes(routes!(crate::library_works::put_work_state))
        .routes(routes!(crate::library_works::list_facet_values))
        .routes(routes!(crate::library_works::get_edition_cover))
}
