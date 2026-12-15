use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, phase2_owner_password};

/// Sends `method uri` with the session `cookie` and a JSON `body`;
/// answers the status and the JSON body.
async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn codes_are_made_anew_only_with_a_second_factor_and_go_with_the_last_one() {
    let (_state, app, library) = phase2_harness("op-token-recovery").await;
    let password = phase2_owner_password();
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"owner","password":"{password}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let owner = library
        .get_user_by_login_name("owner")
        .await
        .unwrap()
        .unwrap();
    let uri = "/api/auth/recovery-codes";

    // Without a second factor there is nothing to recover.
    let (status, json) = call(&app, "GET", uri, &cookie, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["remaining"], 0);
    let (status, _) = call(&app, "POST", uri, &cookie, "{}").await;
    assert_eq!(status, StatusCode::CONFLICT);

    library
        .insert_webauthn_credential(owner.id, "cred-owner", "{}", Some("Laptop"))
        .await
        .unwrap();
    let (status, json) = call(&app, "POST", uri, &cookie, "{}").await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let first: Vec<String> = serde_json::from_value(json["codes"].clone()).unwrap();
    assert_eq!(first.len(), 10);
    let (status, json) = call(&app, "POST", uri, &cookie, "{}").await;
    assert_eq!(status, StatusCode::OK);
    let second: Vec<String> = serde_json::from_value(json["codes"].clone()).unwrap();
    assert!(first.iter().all(|code| !second.contains(code)));
    let (_, json) = call(&app, "GET", uri, &cookie, "").await;
    assert_eq!(json["remaining"], 10);

    // Removing the only passkey takes the codes with it.
    let passkey = library.list_webauthn_credentials(owner.id).await.unwrap()[0].id;
    let (status, _) = call(
        &app,
        "DELETE",
        &format!("/api/auth/passkeys/{passkey}"),
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, json) = call(&app, "GET", uri, &cookie, "").await;
    assert_eq!(json["remaining"], 0);

    // Signed out, neither route answers.
    let (status, _) = call(&app, "GET", uri, "bookclerk_portal=nope", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
