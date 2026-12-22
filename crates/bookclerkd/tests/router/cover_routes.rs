//! The cover, image, Gravatar and store icon routes answer through the router.
//!
//! Each feature crate registers its own routes (`routes::route_groups`);
//! these requests check that `bookclerkd-core`'s cover routes are mounted
//! behind their auth layer and reach their handlers: refused without a
//! caller by the auth layer (which runs only on a matched route), then
//! answered by the handler.

use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;

/// The operator token the harness accepts.
const TOKEN: &str = "op-token-covers";

/// Sends `GET uri`, as the operator when `operator` is true.
///
/// # Returns
///
/// The answer's status.
async fn get(app: &axum::Router, uri: &str, operator: bool) -> StatusCode {
    let request = Request::builder().uri(uri);
    let request = if operator {
        request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
    } else {
        request
    };
    let request = request.body(axum::body::Body::empty()).expect("request");
    app.clone()
        .oneshot(request)
        .await
        .expect("response")
        .status()
}

#[tokio::test]
async fn cover_routes_are_guarded_and_reach_their_handlers() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    for uri in [
        "/api/covers/not-a-token/small",
        "/api/images/not-a-token",
        "/api/avatars/gravatar/not-a-hash",
        "/api/stores/no-such-store/icon",
    ] {
        assert_eq!(
            get(&app, uri, false).await,
            StatusCode::UNAUTHORIZED,
            "{uri}"
        );
        // Past the auth layer, each handler refuses the made-up token, hash
        // or store itself.
        assert_eq!(get(&app, uri, true).await, StatusCode::NOT_FOUND, "{uri}");
    }
}
