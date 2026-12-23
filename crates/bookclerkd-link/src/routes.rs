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
/// The groups for joining and leaving a library, library consents and jobs,
/// library cards, linked libraries, and branch and download requests.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(operator_only_routes(), Access::Operator),
        RouteGroup::new(user_scoped_routes(), Access::OperatorOrUser),
        RouteGroup::new(shared_routes(), Access::OperatorOrPortal),
    ]
}

/// Routes for the operator alone.
///
/// Kept out of line so the optimizer works on one group at a time: inlined
/// together, the whole route table is a single function that the
/// fat-LTO release build spends minutes optimizing.
///
/// # Returns
///
/// The group's routes, without auth layers (see [`route_groups`]).
#[inline(never)]
fn operator_only_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(crate::library_link::api::get_library_consents))
        .routes(routes!(crate::library_link::api::post_library_scan))
        .routes(routes!(crate::library_link::api::post_library_jobs))
        .routes(routes!(
            crate::library_link::api::post_library_consent_approve
        ))
        .routes(routes!(
            crate::library_link::api::post_library_consent_revoke
        ))
        // Join a library / Leave library (the welcome screen and wizard).
        .routes(routes!(crate::library_link::join::get_join_status))
        .routes(routes!(crate::library_link::join::post_join_inspect))
        .routes(routes!(crate::library_link::join::post_join_start))
        .routes(routes!(crate::library_link::join::post_join_callback))
        .routes(routes!(crate::library_link::join::post_join_invite))
        .routes(routes!(crate::library_link::join::post_join_leave))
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
        // Settings → Library's two sharing settings on a branch (operator
        // or Owner; the handler checks).
        .routes(routes!(
            crate::library_link::join::get_join_sharing,
            crate::library_link::join::post_join_sharing
        ))
        // The window view on a branch (operator or Owner; the handler
        // checks).
        .routes(routes!(crate::library_link::join::get_join_window))
        // Library cards: signing in to a library as a clerk (operator or
        // Owner; the handlers check).
        .routes(routes!(crate::clerk_link::api::get_clerk_cards))
        .routes(routes!(crate::clerk_link::api::post_clerk_inspect))
        .routes(routes!(crate::clerk_link::api::post_clerk_start))
        .routes(routes!(crate::clerk_link::api::post_clerk_callback))
        .routes(routes!(crate::clerk_link::api::post_clerk_sign_out))
        .routes(routes!(crate::clerk_link::requests::post_clerk_request))
        .routes(routes!(crate::clerk_link::stores::get_clerk_stores))
        .routes(routes!(crate::clerk_link::stores::post_clerk_store_sign_in))
        .routes(routes!(
            crate::clerk_link::stores::post_clerk_store_password
        ))
        // Linked libraries: a patron's own links to their accounts on the
        // libraries this branch joined (the signed-in patron; the
        // handlers check).
        .routes(routes!(crate::clerk_link::patrons::get_linked_libraries))
        .routes(routes!(
            crate::clerk_link::patrons::post_linked_library_start
        ))
        .routes(routes!(
            crate::clerk_link::patrons::post_linked_library_callback
        ))
        .routes(routes!(
            crate::clerk_link::patrons::post_linked_library_unlink
        ))
        // Store connections across linked libraries: the branch's person
        // only (the handler checks).
        .routes(routes!(
            crate::library_link::connections::post_join_connections
        ))
        .routes(routes!(
            crate::library_link::connections::post_join_connections_disconnect
        ))
        // Settings → Library's job cap on a branch (operator or Owner; the
        // handler checks).
        .routes(routes!(crate::library_link::join::post_join_capacity))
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
        .routes(routes!(crate::branch_requests::create_branch_request))
        .routes(routes!(crate::download_requests::create_download_request))
}
