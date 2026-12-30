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
/// The groups for sign-in, users, sessions, notifications, account mail,
/// profiles and admin controls.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn route_groups() -> Vec<RouteGroup> {
    vec![
        RouteGroup::new(public_routes(), Access::Public),
        RouteGroup::new(operator_only_routes(), Access::Operator),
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
/// The OIDC provider and relying party, passkeys, TOTP, password reset,
/// recovery codes, account recovery and the library key's recovery copy.
// Out of line so it is optimized apart from the daemon's route table.
#[inline(never)]
pub fn module_route_groups() -> Vec<RouteGroup> {
    [
        crate::oidc::route_groups(),
        crate::oidc_rp::route_groups(),
        crate::passkeys::route_groups(),
        crate::totp::route_groups(),
        crate::password_reset::route_groups(),
        crate::recovery_codes::route_groups(),
        crate::recovery::route_groups(),
        crate::master_key_recovery::route_groups(),
    ]
    .into_iter()
    .flatten()
    .collect()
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
// `/api/auth/me` stays public so the SPA bootstrap can probe session state
// without a bare middleware 401 (which some browsers render as an error
// document). The handler itself reports operator / portal / anonymous.
#[inline(never)]
fn public_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(crate::auth::login))
        .routes(routes!(crate::auth::signin_methods))
        .routes(routes!(crate::auth::tray_handoff_prepare))
        .routes(routes!(crate::auth::tray_handoff))
        // Direct loopback only; answers a proof, never a secret.
        .routes(routes!(crate::local_identity::post_local_identity))
        // Direct loopback and the operator Bearer only; checked in the handler.
        .routes(routes!(crate::local_wake::post_local_wake))
        .routes(routes!(crate::auth::me))
        .routes(routes!(crate::auth::elevate))
        .routes(routes!(crate::auth::bootstrap))
        .routes(routes!(
            crate::auth::password_login,
            crate::auth::set_password
        ))
        // The link's token is the proof; no sign-in is needed.
        .routes(routes!(crate::account_mail::post_verify_email))
        // One-click unsubscribe: the token is the proof (RFC 8058).
        .routes(routes!(
            crate::unsubscribe::get_unsubscribe,
            crate::unsubscribe::post_unsubscribe
        ))
        // The open image in a message: one pixel for anyone who asks.
        .routes(routes!(
            crate::open_image::get_open_image,
            crate::open_image::head_open_image
        ))
        .routes(routes!(crate::auth::list_users, crate::auth::create_user))
        .routes(routes!(crate::auth::patch_user, crate::auth::delete_user))
        .routes(routes!(
            crate::admin_controls::get_default_admin_controls,
            crate::admin_controls::patch_default_admin_controls
        ))
        .routes(routes!(
            crate::admin_controls::get_user_admin_controls,
            crate::admin_controls::patch_user_admin_controls
        ))
        .routes(routes!(crate::auth::create_user_claim_ticket))
        .routes(routes!(crate::auth::post_user_invite_email))
        .routes(routes!(crate::auth::reset_user_password))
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
        .routes(routes!(
            crate::auth::impersonate,
            crate::auth::impersonate_end
        ))
        .routes(routes!(crate::auth::elevate_end))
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
        // Notifications: what is sent where, and the delivery log. The
        // handlers admit only the operator, an Owner or an Administrator.
        .routes(routes!(crate::notifications_api::get_catalog))
        .routes(routes!(
            crate::notifications_api::list_channels,
            crate::notifications_api::post_channel
        ))
        .routes(routes!(
            crate::notifications_api::patch_channel,
            crate::notifications_api::delete_channel
        ))
        .routes(routes!(crate::notifications_api::post_channel_resume))
        .routes(routes!(crate::notifications_api::post_channel_test))
        .routes(routes!(
            crate::notifications_api::post_notifier_deliverability
        ))
        .routes(routes!(crate::notifications_api::get_routes))
        .routes(routes!(crate::notifications_api::put_routes))
        .routes(routes!(crate::notifications_api::get_offers))
        .routes(routes!(crate::notifications_api::put_offers))
        .routes(routes!(crate::notifications_api::list_deliveries))
        .routes(routes!(
            crate::account_mail::get_account_mail,
            crate::account_mail::put_account_mail
        ))
        .routes(routes!(crate::account_mail::list_account_mail))
        .routes(routes!(crate::account_mail::post_account_mail_test))
        .routes(routes!(crate::account_mail::post_my_email_verification))
        // A user's own notification settings and inbox.
        .routes(routes!(crate::notifications_api::get_my_settings))
        .routes(routes!(
            crate::notifications_api::put_my_choice,
            crate::notifications_api::delete_my_choice
        ))
        .routes(routes!(crate::notifications_api::post_my_destination))
        .routes(routes!(crate::notifications_api::delete_my_destination))
        .routes(routes!(
            crate::notifications_api::post_my_destination_resume
        ))
        .routes(routes!(crate::notifications_api::get_my_inbox))
        .routes(routes!(crate::notifications_api::post_my_inbox_read))
        // Outside accounts a user linked to themselves for a plugin.
        .routes(routes!(crate::connected_services::get_connected_services))
        .routes(routes!(crate::connected_services::post_pending_link))
        .routes(routes!(crate::connected_services::post_confirm_link))
        .routes(routes!(crate::connected_services::post_remove_link))
        .routes(routes!(crate::connected_services::post_link_code))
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
        .routes(routes!(crate::auth::logout))
        .routes(routes!(crate::auth::list_sessions))
        .routes(routes!(crate::auth::revoke_session))
        .routes(routes!(crate::profile::patch_profile))
        .routes(routes!(
            crate::profile::get_catalog_listing,
            crate::profile::put_catalog_listing
        ))
        .routes(routes!(
            crate::profile::put_avatar,
            crate::profile::delete_avatar
        ))
        .routes(routes!(crate::profile::get_avatar))
}
