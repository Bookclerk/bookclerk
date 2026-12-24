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
/// The groups for covers, images, samples of stored books, the live socket,
/// media capabilities and patron scopes.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(public_routes(), Access::Public),
        RouteGroup::new(operator_or_admin_routes(), Access::OperatorOrAdministrator),
        RouteGroup::new(shared_routes(), Access::OperatorOrPortal),
    ]
}

/// Routes with no auth layer; each handler checks what it needs.
///
/// Kept out of line so the optimizer works on one group at a time: inlined
/// together, the whole route table is a single function that the
/// fat-LTO release build spends minutes optimizing.
///
/// # Returns
///
/// The group's routes, without auth layers (see [`route_groups`]).
#[inline(never)]
fn public_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        // The SPA's live socket checks Origin and the caller itself.
        .routes(routes!(crate::live::get_live))
        .routes(routes!(
            crate::patron_scopes::get_default_scope,
            crate::patron_scopes::put_default_scope
        ))
        .routes(routes!(
            crate::patron_scopes::get_user_scope,
            crate::patron_scopes::put_user_scope
        ))
        .routes(routes!(
            crate::patron_scopes::get_default_controls,
            crate::patron_scopes::patch_default_controls
        ))
        .routes(routes!(crate::patron_sharing::patch_library_sharing))
        .routes(routes!(
            crate::patron_scopes::get_user_controls,
            crate::patron_scopes::patch_user_controls
        ))
}

/// Routes for the operator or an Administrator.
///
/// Kept out of line so the optimizer works on one group at a time: inlined
/// together, the whole route table is a single function that the
/// fat-LTO release build spends minutes optimizing.
///
/// # Returns
///
/// The group's routes, without auth layers (see [`route_groups`]).
#[inline(never)]
fn operator_or_admin_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new().routes(routes!(crate::media_capabilities::media_capabilities))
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
        .routes(routes!(crate::covers::get_cover))
        .routes(routes!(crate::covers::get_image))
        .routes(routes!(crate::covers::get_gravatar))
        .routes(routes!(crate::covers::get_store_icon))
}
