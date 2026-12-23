//! Where a library card is accepted.
//!
//! A clerk signs in to this library as a person
//! (`crate::node_api::clerk`) and sends its session token as
//! `Authorization: Bookclerk-Clerk <token>`. The token is accepted only on
//! the route group a library session may use for the person's own books
//! (`Access::OperatorOrPortal`), never on administration, never on routes
//! that check a session themselves, and never as a cookie:
//!
//! 1. [`hold_clerk_token`] runs before routing, on every request. It takes
//!    a `Bookclerk-Clerk` value out of the headers, so no route sees it,
//!    and keeps a well-formed token as a [`HeldClerkToken`] extension.
//! 2. [`admit_clerk_token`] runs only in front of that one route group. It
//!    checks the node API transport policy (TLS except on loopback) and
//!    puts the header back, so the group's auth layer and its handlers
//!    resolve the session through [`clerk_token_from_headers`].
//!
//! Routes that take nothing but a card read the held token themselves: the
//! clerk socket, the sign-out, and the store sign-in routes behind
//! [`admit_store_card`]. Every other route sees a request with no
//! credential and refuses it as signed out.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use bookclerk_node_proto::{parse_clerk_authorization, CLERK_AUTH_SCHEME};
use zeroize::Zeroizing;

use crate::api::AppState;

/// A library card token taken out of a request's headers by
/// [`hold_clerk_token`], for [`admit_clerk_token`] to put back.
#[derive(Clone)]
#[doc(hidden)]
pub struct HeldClerkToken(Arc<Zeroizing<String>>);

impl HeldClerkToken {
    /// The held token, for a route that reads the card itself (the clerk
    /// socket, [`crate::node_api::clerk_socket`]).
    pub fn token(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for HeldClerkToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldClerkToken(..)")
    }
}

/// True when an `Authorization` value names the clerk scheme, whether or
/// not the token after it is well formed.
fn names_clerk_scheme(value: &[u8]) -> bool {
    let scheme = value.split(|b| *b == b' ').next().unwrap_or_default();
    scheme.eq_ignore_ascii_case(CLERK_AUTH_SCHEME.as_bytes())
}

/// Takes every `Authorization: Bookclerk-Clerk` value out of the request
/// and keeps the token, when there is exactly one and it is well formed,
/// as a [`HeldClerkToken`] extension. Other `Authorization` values (the
/// operator's `Bearer`) are left alone.
///
/// # Arguments
///
/// * `req` - The request, before routing.
/// * `next` - The rest of the stack.
///
/// # Returns
///
/// The response of the rest of the stack.
#[doc(hidden)]
pub async fn hold_clerk_token(mut req: Request, next: Next) -> Response {
    let headers = req.headers_mut();
    let values: Vec<HeaderValue> = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .cloned()
        .collect();
    if values.iter().any(|v| names_clerk_scheme(v.as_bytes())) {
        headers.remove(header::AUTHORIZATION);
        let mut held = None;
        let mut clerk_values = 0usize;
        for value in values {
            if names_clerk_scheme(value.as_bytes()) {
                clerk_values += 1;
                held = parse_clerk_authorization(value.as_bytes()).map(str::to_owned);
            } else {
                headers.append(header::AUTHORIZATION, value);
            }
        }
        if let (1, Some(token)) = (clerk_values, held) {
            req.extensions_mut()
                .insert(HeldClerkToken(Arc::new(Zeroizing::new(token))));
        }
    }
    next.run(req).await
}

/// Puts a held library card back as `Authorization: Bookclerk-Clerk` after
/// the node API transport policy passes. Layered only in front of the
/// route group a clerk may use.
///
/// # Arguments
///
/// * `state` - Shared daemon state, for the transport policy.
/// * `req` - The request, routed to that group.
/// * `next` - The group's auth layer and handler.
///
/// # Returns
///
/// The handler's response, or the transport refusal (404
/// `node_api_unmounted`, 403 `transport_insecure`).
#[doc(hidden)]
pub async fn admit_clerk_token(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(held) = req.extensions().get::<HeldClerkToken>().cloned() else {
        return next.run(req).await;
    };
    let (mut parts, body) = req.into_parts();
    if let Err(refused) = crate::node_api::check_transport(&state, &mut parts, "clerk_token").await
    {
        return transport_refusal(refused.status());
    }
    let value = format!("{CLERK_AUTH_SCHEME} {}", held.0.as_str());
    match HeaderValue::from_str(&value) {
        Ok(mut value) => {
            value.set_sensitive(true);
            parts.headers.insert(header::AUTHORIZATION, value);
        }
        // A held token is base64url, so this does not happen; the request
        // then goes on with no credential and is refused as signed out.
        Err(_) => tracing::warn!("a held library card could not be put back"),
    }
    next.run(Request::from_parts(parts, body)).await
}

/// Admits a library card, and nothing else, in front of the routes a clerk
/// starts its person's store sign-ins with
/// ([`bookclerk_integrations::clerk_store_routes`]): after the node API
/// transport policy, the held card is resolved as the clerk socket does
/// ([`crate::auth::resolve_card`]) and the person it is for travels on as a
/// [`bookclerk_integrations::CardIdentity`]. Cookies and other credentials
/// are dropped, and a patron link is not a card here.
///
/// # Arguments
///
/// * `state` - Shared daemon state.
/// * `req` - The request, routed to one of those routes.
/// * `next` - The handler.
///
/// # Returns
///
/// The handler's response, the transport refusal (404
/// `node_api_unmounted`, 403 `transport_insecure`), 401 `unauthorized`
/// without a live card, 403 `mfa_enrollment_required`, or 503
/// `session_check_unavailable`.
#[doc(hidden)]
pub async fn admit_store_card(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    use crate::auth::{portal_lookup_from_headers, CardLookup, PortalLookup};
    use axum::response::IntoResponse;
    let unauthorized = || {
        let body = axum::Json(crate::http_error::ErrorMessage::new("unauthorized"));
        (axum::http::StatusCode::UNAUTHORIZED, body).into_response()
    };
    let (mut parts, body) = req.into_parts();
    if let Err(refused) = crate::node_api::check_transport(&state, &mut parts, "clerk_stores").await
    {
        return refused;
    }
    let Some(held) = parts.extensions.get::<HeldClerkToken>().cloned() else {
        return unauthorized();
    };
    let path = parts.uri.path().to_owned();
    let library = state.library_snapshot().await;
    match crate::auth::resolve_card_in(&state, &library, held.token(), &path).await {
        CardLookup::Person(_, bookclerk_node_proto::ClerkScope::Member) => {}
        CardLookup::Person(_, bookclerk_node_proto::ClerkScope::PersonSync)
        | CardLookup::SignedOut => return unauthorized(),
        CardLookup::Unavailable => return crate::auth::session_check_unavailable(),
        CardLookup::Refused(denied) => return denied,
    }
    // The card's own identity, so the accounts are the ones the browser
    // session that approved the card sees on the library.
    let Ok(mut value) = HeaderValue::from_str(&format!("{CLERK_AUTH_SCHEME} {}", held.token()))
    else {
        return unauthorized();
    };
    value.set_sensitive(true);
    let mut card = HeaderMap::new();
    card.insert(header::AUTHORIZATION, value);
    let identity = match portal_lookup_from_headers(&library, &card).await {
        PortalLookup::SignedIn(identity) => identity,
        PortalLookup::SignedOut => return unauthorized(),
        PortalLookup::Unavailable => return crate::auth::session_check_unavailable(),
    };
    parts.headers.remove(header::COOKIE);
    parts.headers.remove(header::AUTHORIZATION);
    parts
        .extensions
        .insert(bookclerk_integrations::CardIdentity(identity.id));
    let mut response = next.run(Request::from_parts(parts, body)).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The refusal of a library card that failed the transport policy, in the
/// standard error body the routes it reaches already declare (`ErrorJson`),
/// rather than the node API's own shape.
///
/// # Arguments
///
/// * `status` - The status the node API check answered: 404 when the node
///   API is not mounted here, otherwise 403.
///
/// # Returns
///
/// A 403 `transport_insecure` when the connection is not TLS (or loopback),
/// or a 403 `clerk_sign_in_unavailable` when this daemon does not serve
/// remote installs.
fn transport_refusal(status: axum::http::StatusCode) -> Response {
    use axum::http::StatusCode;
    if status == StatusCode::NOT_FOUND {
        return crate::auth::json_auth_error(
            StatusCode::FORBIDDEN,
            CLERK_SIGN_IN_UNAVAILABLE,
            CLERK_SIGN_IN_UNAVAILABLE_MESSAGE,
        );
    }
    crate::auth::json_auth_error(
        StatusCode::FORBIDDEN,
        TRANSPORT_INSECURE,
        TRANSPORT_INSECURE_MESSAGE,
    )
}

/// The `error` of a library card refused by the transport policy.
#[doc(hidden)]
pub const TRANSPORT_INSECURE: &str = "transport_insecure";

/// The `message` of that refusal.
#[doc(hidden)]
pub const TRANSPORT_INSECURE_MESSAGE: &str =
    "A library card is only accepted over HTTPS, or on this machine.";

/// The `error` of a library card sent where the node API is not mounted.
#[doc(hidden)]
pub const CLERK_SIGN_IN_UNAVAILABLE: &str = "clerk_sign_in_unavailable";

/// The `message` of that refusal.
#[doc(hidden)]
pub const CLERK_SIGN_IN_UNAVAILABLE_MESSAGE: &str =
    "This library does not accept clerks on this address.";

/// The library card token in `headers`, when an admitted request carries
/// one.
///
/// # Arguments
///
/// * `headers` - Request headers.
///
/// # Returns
///
/// The token, or `None`.
#[doc(hidden)]
pub fn clerk_token_from_headers(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .find_map(|value| parse_clerk_authorization(value.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scheme_is_recognised_without_its_token() {
        assert!(names_clerk_scheme(b"Bookclerk-Clerk abc"));
        assert!(names_clerk_scheme(b"bookclerk-clerk"));
        assert!(!names_clerk_scheme(b"Bearer abc"));
        assert!(!names_clerk_scheme(b"Bookclerk-Clerks abc"));
    }
}
