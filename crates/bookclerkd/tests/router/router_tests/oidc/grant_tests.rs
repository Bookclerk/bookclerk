//! The life of an OpenID grant through the daemon's router: how the code
//! and refusal redirects are written, how refresh tokens rotate, and which
//! events end them.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookclerk_library::{LibraryStore, UserRole, UserStatus};
use serde_json::Value;
use tower::ServiceExt;

use super::tests::{json_body, oidc_test_state, test_dek};
use super::*;

/// The PKCE verifier every grant here uses (RFC 7636 appendix B).
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
/// The registered client's plain redirect URI.
const REDIRECT: &str = "https://player.example/callback";
/// A registered redirect URI that already has a query.
const REDIRECT_WITH_QUERY: &str = "https://player.example/callback?tenant=a%26b";

/// A router with one public client that gets refresh tokens, and a
/// signed-in member.
struct Grants {
    /// Keeps the test key that seals the signing key in place.
    _dek: tokio::sync::MutexGuard<'static, ()>,
    /// The daemon's router.
    app: axum::Router,
    /// The library behind it.
    library: LibraryStore,
    /// The member's `users.id`.
    user: i64,
    /// The member's local identity.
    identity: i64,
    /// The member's session cookie.
    cookie: String,
}

impl Grants {
    /// Builds the library, client and member.
    async fn new() -> Self {
        let dek = test_dek().await;
        let (state, library) = oidc_test_state().await;
        library
            .insert_oidc_client(
                "player",
                None,
                &[REDIRECT.to_string(), REDIRECT_WITH_QUERY.to_string()],
                None,
                true,
                &["openid".into(), "profile".into()],
                true,
                None,
            )
            .await
            .unwrap();
        let user = library
            .create_user_with_login(UserRole::Member, Some("Robin"), Some("robin"), None)
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user.id, Some("Robin"))
            .await
            .unwrap();
        let app = crate::api::router(state, None);
        let mut this = Self {
            _dek: dek,
            app,
            library,
            user: user.id,
            identity: identity.id,
            cookie: String::new(),
        };
        this.cookie = this.sign_in(this.identity).await;
        this
    }

    /// Signs the member in again through `identity` and returns the cookie.
    async fn sign_in(&self, identity: i64) -> String {
        let raw = Uuid::new_v4().to_string();
        self.library
            .insert_portal_session(
                &hash_token(&raw),
                identity,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
        format!("{PORTAL_SESSION_COOKIE}={raw}")
    }

    /// Sends an authorize request and returns where it redirects to.
    async fn authorize(&self, cookie: &str, redirect: &str, state: &str) -> url::Url {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", "player")
            .append_pair("redirect_uri", redirect)
            .append_pair("response_type", "code")
            .append_pair("code_challenge", &pkce_s256_challenge(VERIFIER))
            .append_pair("code_challenge_method", "S256")
            .append_pair("scope", "openid")
            .append_pair("state", state)
            .finish();
        let res = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/oidc/authorize?{query}"))
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
        let to = res.headers()[header::LOCATION].to_str().unwrap();
        url::Url::parse(to).unwrap()
    }

    /// Posts a form and returns the status and JSON body.
    async fn post(&self, uri: &str, pairs: &[(&str, &str)]) -> (StatusCode, Value) {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let res = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        (status, json_body(res).await)
    }

    /// Completes a sign-in from the session in `cookie` and returns the
    /// refresh token.
    async fn refresh_token(&self, cookie: &str) -> String {
        let to = self.authorize(cookie, REDIRECT, "s").await;
        let code = query(&to, "code");
        let (status, body) = self
            .post(
                "/oidc/token",
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("redirect_uri", REDIRECT),
                    ("client_id", "player"),
                    ("code_verifier", VERIFIER),
                ],
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["refresh_token"].as_str().unwrap().to_string()
    }

    /// Uses a refresh token; the new one, or the refusal's error code.
    async fn refresh(&self, token: &str) -> Result<String, String> {
        let (status, body) = self
            .post(
                "/oidc/token",
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", token),
                    ("client_id", "player"),
                ],
            )
            .await;
        if status == StatusCode::OK {
            Ok(body["refresh_token"].as_str().unwrap().to_string())
        } else {
            Err(body["error"].as_str().unwrap_or_default().to_string())
        }
    }

    /// Sends a JSON request with the session in `cookie`.
    async fn json(&self, method: &str, uri: &str, cookie: &str, body: Value) -> StatusCode {
        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }
}

/// The only value of `name` in the URL's query.
fn query(url: &url::Url, name: &str) -> String {
    let mut found = url.query_pairs().filter(|(key, _)| key == name);
    let value = found.next().expect("parameter").1.into_owned();
    assert!(found.next().is_none(), "{name} is repeated: {url}");
    value
}

/// The refusal every ended refresh token gets.
fn ended() -> Result<String, String> {
    Err("invalid_grant".to_string())
}

/// A `state` that spells its own parameters reaches the client as one
/// value, and a redirect URI with a query keeps it.
#[tokio::test]
async fn redirects_encode_the_client_state() {
    let grants = Grants::new().await;
    let hostile = "x&code=stolen&error=none#fragment";
    let to = grants.authorize(&grants.cookie, REDIRECT, hostile).await;
    assert_eq!(query(&to, "state"), hostile);
    assert_ne!(query(&to, "code"), "stolen");
    assert_eq!(to.fragment(), None);

    let to = grants
        .authorize(&grants.cookie, REDIRECT_WITH_QUERY, hostile)
        .await;
    assert_eq!(query(&to, "tenant"), "a&b");
    assert_eq!(query(&to, "state"), hostile);
    assert!(!query(&to, "code").is_empty());

    // A refusal is written the same way.
    let res = redirect_error(REDIRECT_WITH_QUERY, Some(hostile), "access_denied").unwrap();
    let to = url::Url::parse(res.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    assert_eq!(query(&to, "tenant"), "a&b");
    assert_eq!(query(&to, "error"), "access_denied");
    assert_eq!(query(&to, "state"), hostile);
}

/// Each use replaces the refresh token, and using a replaced one ends the
/// whole grant: either the client or a thief holds the newer token.
#[tokio::test]
async fn a_replayed_refresh_token_ends_its_grant() {
    let grants = Grants::new().await;
    let other = grants.refresh_token(&grants.cookie).await;
    let first = grants.refresh_token(&grants.cookie).await;
    let second = grants.refresh(&first).await.unwrap();
    let third = grants.refresh(&second).await.unwrap();
    assert_ne!(first, second);
    assert_ne!(second, third);

    assert_eq!(grants.refresh(&first).await, ended());
    assert_eq!(grants.refresh(&third).await, ended());
    assert!(grants.refresh(&other).await.is_ok(), "another grant ended");
}

/// Changing a password ends every refresh token of that user.
#[tokio::test]
async fn a_password_change_ends_refresh_tokens() {
    let grants = Grants::new().await;
    let token = grants.refresh_token(&grants.cookie).await;
    let password = Uuid::new_v4().to_string();
    let status = grants
        .json(
            "PUT",
            "/api/auth/password",
            &grants.cookie,
            serde_json::json!({ "password": password }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grants.refresh(&token).await, ended());
}

/// Disabling a user ends their refresh tokens for good, not only while the
/// account is disabled.
#[tokio::test]
async fn disabling_a_user_ends_refresh_tokens() {
    let grants = Grants::new().await;
    let token = grants.refresh_token(&grants.cookie).await;
    for status in [UserStatus::Disabled, UserStatus::Active] {
        grants
            .library
            .set_user_status(grants.user, status)
            .await
            .unwrap();
    }
    assert_eq!(grants.refresh(&token).await, ended());
}

/// Signing out, or ending a session from the session list, ends the
/// refresh tokens issued through that session and no other.
#[tokio::test]
async fn ending_a_session_ends_its_refresh_tokens() {
    let grants = Grants::new().await;
    let kept = grants.refresh_token(&grants.cookie).await;

    let browser = grants.sign_in(grants.identity).await;
    let token = grants.refresh_token(&browser).await;
    let status = grants
        .json("POST", "/api/auth/logout", &browser, serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grants.refresh(&token).await, ended());

    let listed = grants.sign_in(grants.identity).await;
    let token = grants.refresh_token(&listed).await;
    let id = grants
        .library
        .list_portal_sessions_for_identity(grants.identity)
        .await
        .unwrap()[0]
        .0;
    let status = grants
        .json(
            "DELETE",
            &format!("/api/auth/sessions/{id}"),
            &grants.cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grants.refresh(&token).await, ended());

    assert!(grants.refresh(&kept).await.is_ok());
}
