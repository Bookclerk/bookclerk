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
/// The groups for node invites and credentials, branch and clerk consents,
/// branch settings and the public address.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(operator_only_routes(), Access::Operator),
        RouteGroup::new(user_scoped_routes(), Access::OperatorOrUser),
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
        // The library's public address: the operator (or an elevated Owner).
        .routes(routes!(
            crate::ingress::get_ingress,
            crate::ingress::post_ingress
        ))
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
// Branch enrollment links: any signed-in user acts for themselves; the
// library lets the operator or an Owner act for others.
#[inline(never)]
fn user_scoped_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(
            crate::node_api::get_node_invites,
            crate::node_api::post_node_invite
        ))
        .routes(routes!(crate::node_api::delete_node_invite))
        // A branch's sign-in consent ("Let <branch> join <library> as
        // yours?"): a signed-in user, never the operator alone.
        .routes(routes!(
            crate::node_api::branch::get_branch_consent,
            crate::node_api::branch::post_branch_consent
        ))
        // A shared branch consent's fresh passkey step (an Owner with a passkey).
        .routes(routes!(
            crate::node_api::branch::post_branch_consent_step_up
        ))
        // A clerk sign-in's consent ("Let <clerk> show your books from
        // <library>?"): a signed-in user, never the operator alone.
        .routes(routes!(
            crate::node_api::clerk::get_clerk_consent,
            crate::node_api::clerk::post_clerk_consent
        ))
        // Settings → Branches: the library's join settings (operator or
        // Owner; the handler checks).
        .routes(routes!(
            crate::node_api::branch::get_branches,
            crate::node_api::branch::put_branches
        ))
        .routes(routes!(crate::node_api::branch::post_remove_branch_titles))
        .routes(routes!(crate::node_api::branch::put_branch_members_books))
        // A promoted patron's own branch (or, for the operator, any); the
        // handler checks and asks for a second factor.
        .routes(routes!(crate::node_api::post_branch_confirm))
        // The library lets the operator or an Owner revoke any host and
        // anyone else only the hosts they own.
        .routes(routes!(crate::node_api::delete_node_credential))
        // Any user reads the switch; the handler lets only the operator or
        // an active Owner change it.
        .routes(routes!(
            crate::node_api::get_branch_enrollment,
            crate::node_api::put_branch_enrollment
        ))
}
