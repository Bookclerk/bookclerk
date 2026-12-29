//! Joining as a shared branch, owner side: the consent page offers the choice only
//! to an Owner, shared branch needs a shareable database and a fresh second factor,
//! the code is bound to the connection type chosen, and the redeem answer's
//! bootstrap opens only with the node's box key.

use std::sync::Arc;

use axum::http::{header, StatusCode};
use axum::routing::{get, post};
use base64::Engine as _;
use bookclerk_control_plane::{
    authorized_enrollment_link, load_node, load_node_credential, record_authorized_enrollment_link,
    redeem_enrollment_link_as, NodeKind, RedeemProof, RedeemRequest,
};
use bookclerk_library::{LibraryStore, UserRole};
use bookclerk_node_proto::{
    open_shared_branch_bootstrap, pkce_challenge, SharedBranchDatabase, BRANCH_CLIENT_ID,
    BRANCH_SCOPE,
};
use serde_json::{json, Value};

use super::tests::{call, LOOPBACK};
use crate::api::AppState;
use crate::auth::UserCaller;

/// Where the joining install wants the code.
const REDIRECT: &str = "http://127.0.0.1:41234/join/callback";

/// The library's database: PostgreSQL, so a shared branch may share it.
pub(crate) const POSTGRES_CONFIG: &str =
    "[database]\nplugin = \"postgres\"\n\n[database.postgres]\nurl = \"postgres://lib:pg-secret@db.example/library\"\n";

/// The node's X25519 box secret in these tests.
const NODE_BOX_SECRET: [u8; 32] = [11u8; 32];

/// The consent and redeem routes for `caller` from `peer` on `local`.
fn routes(state: &Arc<AppState>, caller: UserCaller, (peer, local): (&str, &str)) -> axum::Router {
    let peer: std::net::SocketAddr = peer.parse().unwrap();
    let local: std::net::SocketAddr = local.parse().unwrap();
    axum::Router::new()
        .route("/api/node/v1/enroll/oauth", post(super::post_enroll_oauth))
        .route(
            "/api/auth/branch-consent",
            get(super::get_branch_consent).post(super::post_branch_consent),
        )
        .route(
            "/api/auth/branch-consent/step-up",
            post(super::post_branch_consent_step_up),
        )
        .layer(axum::Extension(caller))
        .layer(axum::Extension(super::super::transport::LocalAddr(local)))
        .layer(axum::extract::connect_info::MockConnectInfo(peer))
        .with_state(Arc::clone(state))
}

/// A PKCE verifier.
fn verifier(tag: char) -> String {
    std::iter::repeat_n(tag, 48).collect()
}

/// The authorization request, offering a shared branch when `offer`.
fn params(verifier: &str, offer: bool) -> Value {
    let mut body = json!({
        "client_id": BRANCH_CLIENT_ID,
        "redirect_uri": REDIRECT,
        "response_type": "code",
        "scope": BRANCH_SCOPE,
        "state": "state-1",
        "code_challenge": pkce_challenge(verifier),
        "code_challenge_method": "S256",
        "branch_name": "Spare NAS",
    });
    if offer {
        body["shared_branch_offer"] = json!("1");
    }
    body
}

/// The request as a query string.
fn query(verifier: &str, offer: bool) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in params(verifier, offer).as_object().unwrap() {
        out.append_pair(name, value.as_str().unwrap());
    }
    out.finish()
}

/// A consent answer; `connection` and `step_up` as given.
async fn consent(
    app: &axum::Router,
    verifier: &str,
    offer: bool,
    connection: Option<&str>,
    step_up: Option<Value>,
) -> (StatusCode, Value) {
    let mut body = params(verifier, offer);
    body["approve"] = json!(true);
    if let Some(connection) = connection {
        body["connection"] = json!(connection);
    }
    if let Some(step_up) = step_up {
        body["step_up"] = step_up;
    }
    let (status, _, answer) = call(app, "POST", "/api/auth/branch-consent", Some(body)).await;
    (status, answer)
}

/// The callback query of a consent answer.
fn callback(answer: &Value) -> std::collections::HashMap<String, String> {
    url::Url::parse(answer["redirect"].as_str().unwrap())
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

/// The redeem body for `code` as `connection`, with the test node keys.
fn redeem(code: &str, verifier: &str, connection: Option<&str>) -> Value {
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let mut body = json!({
        "code": code,
        "code_verifier": verifier,
        "redirect_uri": REDIRECT,
        "sign_pk": b64(&bookclerk_node_proto::sign_public_key(&[10u8; 32])),
        "box_pk": b64(&bookclerk_node_proto::box_public_key(&NODE_BOX_SECRET)),
        "branch_name": "Spare NAS",
        "software_version": "1.0.0",
    });
    if let Some(connection) = connection {
        body["connection"] = json!(connection);
    }
    body
}

/// An Owner with a confirmed authenticator; answers the user id and secret.
pub(crate) async fn owner_with_totp(store: &LibraryStore) -> (i64, String) {
    let owner = store
        .create_user(UserRole::Owner, Some("Morgan"), None)
        .await
        .unwrap();
    let secret = totp_rs::Secret::generate().to_base32();
    store
        .confirm_totp_enrollment(owner.id, &secret)
        .await
        .unwrap();
    (owner.id, secret)
}

/// A TOTP step-up for `secret`.
pub(crate) fn totp(secret: &str) -> Value {
    json!({ "method": "totp", "code": crate::totp::current_test_code(secret) })
}

/// Lets `user` confirm with the authenticator code they last used, as they
/// could with the next one half a minute later.
pub(crate) async fn next_code(state: &Arc<AppState>, user: i64) {
    let now = chrono::Utc::now().timestamp().unsigned_abs() / 30;
    let library = state.library_snapshot().await;
    // The latest first: releasing one step uses the one before it up.
    for step in (now - 3..=now + 1).rev() {
        library
            .release_sign_in_code_step(user, step)
            .await
            .expect("released");
    }
}

/// Recent audit actions.
async fn audit_actions(store: &LibraryStore) -> Vec<String> {
    store
        .list_security_audit_events(50)
        .await
        .unwrap()
        .into_iter()
        .map(|event| event.action)
        .collect()
}

#[tokio::test]
async fn an_owner_with_a_fresh_second_factor_lets_a_shared_branch_join_with_a_sealed_bootstrap() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state_with(&files, POSTGRES_CONFIG).await;
    // The test state locks out after one failure; allow the one wrong code below.
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        "test-token".into(),
        1,
        false,
        5,
        60,
    ));
    let (owner, secret) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);

    // The consent page offers the choice to the Owner, branch by default.
    let v = verifier('a');
    let (status, _, view) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, true)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["connection"]["choice"], true);
    assert_eq!(view["connection"]["default"], "branch");
    assert_eq!(
        view["connection"]["shared_branch_available"], true,
        "{view}"
    );
    assert_eq!(view["connection"]["step_up"], json!(["totp"]));

    // Shared branch needs the step-up, and a code that verifies.
    let (status, answer) = consent(&app, &v, true, Some("shared_branch"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_required");
    let (status, answer) = consent(
        &app,
        &v,
        true,
        Some("shared_branch"),
        Some(json!({ "method": "totp", "code": "000000" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_failed");
    let (status, answer) =
        consent(&app, &v, true, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let pairs = callback(&answer);
    assert_eq!(pairs["connection"], "shared_branch");
    let code = pairs["code"].clone();

    let (status, headers, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, Some("shared_branch"))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(enrolled["connection"], "shared_branch");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();
    let library_id = enrolled["library_id"].as_str().unwrap().to_string();
    let sealed = enrolled["bootstrap"].as_str().unwrap().to_string();
    assert!(!sealed.contains("pg-secret"));
    assert!(!enrolled.to_string().contains("pg-secret"));

    // The library records a shared node, not a branch, with no socket key.
    let node = load_node(&store, &node_id).await.unwrap();
    assert_eq!(node.kind, NodeKind::Shared);
    assert_eq!(node.owner_user_id, Some(owner));
    assert!(load_node_credential(&store, &node_id)
        .await
        .unwrap()
        .is_none());

    // Only the node's box key opens the bootstrap: the database and the DEK.
    let opened =
        open_shared_branch_bootstrap(&NODE_BOX_SECRET, &library_id, &node_id, &sealed).unwrap();
    let SharedBranchDatabase::Postgres { url } = &opened.database;
    assert_eq!(url.expose(), b"postgres://lib:pg-secret@db.example/library");
    let dek = bookclerk_library::require_master_key(Some(files.path())).unwrap();
    assert_eq!(opened.dek.expose(), dek.as_bytes());
    assert!(open_shared_branch_bootstrap(&[12u8; 32], &library_id, &node_id, &sealed).is_err());

    // A lost answer: the retry replays the same node with a fresh box.
    let (status, _, again) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, Some("shared_branch"))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["node_id"], node_id.as_str());
    // ... but never as a branch.
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, None)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    let actions = audit_actions(&store).await;
    for action in [
        "shared_branch_authorize",
        "shared_branch_enrolled",
        "shared_branch_authorize_refused",
    ] {
        assert!(actions.iter().any(|a| a == action), "{action}: {actions:?}");
    }
}

/// An approval that could not be stored did not use the second factor up.
#[tokio::test]
async fn a_failed_approval_leaves_the_authenticator_code_usable() {
    use sea_orm::ConnectionTrait as _;
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state_with(&files, POSTGRES_CONFIG).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let v = verifier('f');
    let step_up = totp(&secret);
    let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
    store
        .db()
        .execute_unprepared(&rename("oidc_auth_codes", "oidc_auth_codes_gone"))
        .await
        .unwrap();
    let (status, answer) =
        consent(&app, &v, true, Some("shared_branch"), Some(step_up.clone())).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    store
        .db()
        .execute_unprepared(&rename("oidc_auth_codes_gone", "oidc_auth_codes"))
        .await
        .unwrap();
    let (status, answer) = consent(&app, &v, true, Some("shared_branch"), Some(step_up)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_code_is_bound_to_the_connection_type_chosen_at_consent() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state_with(&files, POSTGRES_CONFIG).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let refused = |(status, _, body): (StatusCode, axum::http::HeaderMap, Value)| {
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], "enrollment_refused");
        assert!(body.get("bootstrap").is_none());
    };

    // A branch approval redeemed as a shared branch: refused, and the code is spent.
    let v = verifier('b');
    let (status, answer) = consent(&app, &v, true, None, Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let pairs = callback(&answer);
    assert!(!pairs.contains_key("connection"));
    let branch_code = pairs["code"].clone();
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&branch_code, &v, Some("shared_branch"))),
        )
        .await,
    );
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&branch_code, &v, None)),
        )
        .await,
    );

    next_code(&state, owner).await;
    // A shared branch approval redeemed as a branch: refused too.
    let (status, answer) =
        consent(&app, &v, true, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let shared_branch_code = callback(&answer)["code"].clone();
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&shared_branch_code, &v, None)),
        )
        .await,
    );

    next_code(&state, owner).await;
    // A branch redeemed as a branch, then retried as a shared branch.
    let v = verifier('c');
    let (_, answer) = consent(&app, &v, true, Some("branch"), Some(totp(&secret))).await;
    let code = callback(&answer)["code"].clone();
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, None)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    assert!(enrolled.get("bootstrap").is_none());
    let node = load_node(&store, enrolled["node_id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(node.kind, NodeKind::Branch);
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&code, &v, Some("shared_branch"))),
        )
        .await,
    );
}

/// A first redeem that fails after the owner has recorded the branch link
/// and spent the code never lets a retry redeem that link as a shared branch: the
/// link's secret binds the kind approved at consent.
#[tokio::test]
async fn a_spent_branch_code_never_redeems_as_a_shared_branch() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state_with(&files, POSTGRES_CONFIG).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let v = verifier('d');
    let (status, answer) = consent(&app, &v, true, None, Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let code = callback(&answer)["code"].clone();

    // A malformed redeem is refused before the code is spent.
    let mut malformed = redeem(&code, &v, None);
    malformed["sign_pk"] = json!("AAAA");
    let (status, _, body) = call(&app, "POST", "/api/node/v1/enroll/oauth", Some(malformed)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(store
        .peek_oidc_auth_code(&bookclerk_library::hash_token(&code))
        .await
        .unwrap()
        .is_some());

    // As if a first branch redeem failed after the owner recorded its link
    // and spent the code.
    let (link_id, link_secret) = authorized_enrollment_link(&code, &v, NodeKind::Branch);
    record_authorized_enrollment_link(
        &store,
        &link_id,
        &link_secret,
        owner,
        "Spare NAS",
        false,
        true,
    )
    .await
    .unwrap();
    store
        .consume_oidc_auth_code(&bookclerk_library::hash_token(&code))
        .await
        .unwrap();
    let (status, _, body) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, Some("shared_branch"))),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.get("bootstrap").is_none());

    // The same exchange as a branch still redeems, as a branch node.
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, None)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node = load_node(&store, enrolled["node_id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(node.kind, NodeKind::Branch);
}

#[tokio::test]
async fn shared_branch_is_refused_to_non_owners_without_a_shareable_database_or_second_factor() {
    let _dek = crate::auth::tests::process_dek_lock().await;

    // SQLite: shown disabled with the reason, and refused.
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state(&files).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let v = verifier('d');
    let (_, _, view) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, true)),
        None,
    )
    .await;
    assert_eq!(view["connection"]["choice"], true);
    assert_eq!(view["connection"]["shared_branch_available"], false);
    assert!(
        view["connection"]["shared_branch_reason"]
            .as_str()
            .unwrap()
            .contains("SQLite"),
        "{view}"
    );
    let (status, answer) =
        consent(&app, &v, true, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "database_not_shareable");

    // PostgreSQL from here on.
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state_with(&files, POSTGRES_CONFIG).await;
    let (owner, secret) = owner_with_totp(&store).await;

    // Anyone but an Owner gets branch only: no choice, and shared branch refused.
    let member = store
        .create_user(UserRole::Administrator, Some("Riley"), None)
        .await
        .unwrap();
    let as_member = routes(&state, UserCaller::User { user_id: member.id }, LOOPBACK);
    let (_, _, view) = call(
        &as_member,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, true)),
        None,
    )
    .await;
    assert_eq!(view["connection"]["choice"], false, "{view}");
    let (status, answer) = consent(
        &as_member,
        &v,
        true,
        Some("shared_branch"),
        Some(totp(&secret)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "owner_required");
    let (status, _, answer) =
        call(&as_member, "POST", "/api/auth/branch-consent/step-up", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["error"], "no_passkey");

    // The joining install did not offer a shared branch (it is not empty).
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let (_, _, view) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, false)),
        None,
    )
    .await;
    assert_eq!(
        view["connection"]["shared_branch_available"], false,
        "{view}"
    );
    let (status, answer) =
        consent(&app, &v, false, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"], "shared_branch_not_offered");

    // Plain HTTP from the LAN: no shared branch consent.
    let lan = routes(
        &state,
        UserCaller::User { user_id: owner },
        ("192.168.1.20:5000", "0.0.0.0:8787"),
    );
    let (status, answer) =
        consent(&lan, &v, true, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "transport_insecure");

    // An Owner with neither an authenticator nor a passkey.
    let bare = store
        .create_user(UserRole::Owner, Some("Sam"), None)
        .await
        .unwrap();
    let as_bare = routes(&state, UserCaller::User { user_id: bare.id }, LOOPBACK);
    let (_, _, view) = call(
        &as_bare,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, true)),
        None,
    )
    .await;
    assert_eq!(view["connection"]["shared_branch_available"], false);
    assert!(view["connection"]["shared_branch_reason"]
        .as_str()
        .unwrap()
        .contains("second factor"));
    let (status, answer) = consent(&as_bare, &v, true, Some("shared_branch"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_unavailable");
    let (status, _, answer) =
        call(&as_bare, "POST", "/api/auth/branch-consent/step-up", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["error"], "no_passkey");

    // An Owner demoted between consent and redeem: refused at redeem.
    let (status, answer) =
        consent(&app, &v, true, Some("shared_branch"), Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let code = callback(&answer)["code"].clone();
    store
        .set_user_role(owner, UserRole::Administrator)
        .await
        .unwrap();
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, Some("shared_branch"))),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert!(refused.get("bootstrap").is_none());
}

/// Only PostgreSQL is offered to shared branches; a SQLite library is told
/// why it can't be shared.
#[test]
fn only_a_postgres_library_is_offered_to_shared_branches() {
    let sqlite =
        bookclerk_config::Config::from_toml_str("[database]\nplugin = \"sqlite\"\n", "test")
            .unwrap();
    let refused = super::shared_database(&sqlite).unwrap_err();
    assert!(refused.contains("PostgreSQL"), "{refused}");
}

/// The page's view of a branch request, and the answers to approving it
/// with no proof, for a user of `role`.
async fn unconfirmed(state: &Arc<AppState>, user_id: i64) -> (Value, StatusCode, Value) {
    let app = routes(state, UserCaller::User { user_id }, LOOPBACK);
    let v = verifier('p');
    let (status, _, view) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v, false)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, answer) = consent(&app, &v, false, None, None).await;
    (view, status, answer)
}

/// An Owner's or Administrator's branch is trusted with every patron's
/// work, so approving one takes a fresh proof; a Member's runs only their
/// own and does not.
#[tokio::test]
async fn a_privileged_branch_needs_a_fresh_confirmation() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state(&files).await;
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        "test-token".into(),
        1,
        false,
        3,
        60,
    ));
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let (view, status, answer) = unconfirmed(&state, member.id).await;
    assert_eq!(view["branch_step_up"], Value::Null);
    assert_eq!(view["redirect_loopback"], true);
    assert_eq!(status, StatusCode::OK, "{answer}");

    // An Administrator with an authenticator app confirms with it.
    let admin = store
        .create_user(UserRole::Administrator, Some("Alex"), None)
        .await
        .unwrap();
    let secret = totp_rs::Secret::generate().to_base32();
    store
        .confirm_totp_enrollment(admin.id, &secret)
        .await
        .unwrap();
    let (view, status, answer) = unconfirmed(&state, admin.id).await;
    assert_eq!(view["branch_step_up"], json!(["totp"]));
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_required");
    let as_admin = routes(&state, UserCaller::User { user_id: admin.id }, LOOPBACK);
    let v = verifier('p');
    let (status, answer) = consent(&as_admin, &v, false, None, Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // Wrong codes lock the confirmation.
    let wrong = || Some(json!({ "method": "totp", "code": "000000x" }));
    for _ in 0..3 {
        let (status, answer) = consent(&as_admin, &v, false, None, wrong()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "step_up_failed");
    }
    let (status, answer) = consent(&as_admin, &v, false, None, Some(totp(&secret))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert_eq!(answer["error"], "step_up_locked");
    assert!(audit_actions(&store)
        .await
        .contains(&"branch_authorize_refused".to_string()));

    // An Owner with no second factor sets one up first.
    let owner = store
        .create_user(UserRole::Owner, Some("Morgan"), None)
        .await
        .unwrap();
    let (view, status, answer) = unconfirmed(&state, owner.id).await;
    assert_eq!(view["branch_step_up"], json!([]));
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_unavailable");
}

/// Denying asks for nothing, and the page says when the answer leaves the
/// person's own computer.
#[tokio::test]
async fn a_denial_needs_no_confirmation_and_a_remote_address_is_marked() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state(&files).await;
    let (owner, _) = owner_with_totp(&store).await;
    let app = routes(&state, UserCaller::User { user_id: owner }, LOOPBACK);
    let v = verifier('q');
    let mut body = params(&v, false);
    body["approve"] = json!(false);
    body["redirect_uri"] = json!("https://nas.example.net/join/callback");
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let remote = query(&v, false).replace(
        "http%3A%2F%2F127.0.0.1%3A41234",
        "https%3A%2F%2Fnas.example.net",
    );
    let (_, _, view) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{remote}"),
        None,
    )
    .await;
    assert_eq!(view["redirect_origin"], "https://nas.example.net");
    assert_eq!(view["redirect_loopback"], false);

    // A Member's branch is asked for nothing, and is told so.
    let member = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let app = routes(&state, UserCaller::User { user_id: member.id }, LOOPBACK);
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent/step-up", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "step_up_not_needed");
}

/// An invite lets a branch in just as an approval does, so an Owner or
/// Administrator confirms making one; the operator and Members do not.
#[tokio::test]
async fn a_privileged_invite_needs_a_fresh_confirmation() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state(&files).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let bare = store
        .create_user(UserRole::Administrator, Some("Riley"), None)
        .await
        .unwrap();
    let member = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let mint = |caller: UserCaller, body: Value| {
        let app = super::super::tests::invite_routes(&state, caller);
        async move { super::super::tests::send(&app, "POST", "/api/config/node-invites", body).await }
    };
    let offered = |caller: UserCaller| {
        let app = super::super::tests::invite_routes(&state, caller);
        async move {
            super::super::tests::send(&app, "GET", "/api/config/node-invites", Value::Null)
                .await
                .1
        }
    };
    let as_owner = UserCaller::User { user_id: owner };
    let as_bare = UserCaller::User { user_id: bare.id };
    let as_member = UserCaller::User { user_id: member.id };

    assert_eq!(offered(as_owner).await["step_up"], json!(["totp"]));
    assert_eq!(offered(as_bare).await["step_up"], json!([]));
    assert_eq!(offered(as_member).await["step_up"], Value::Null);

    for (caller, body, error) in [
        (as_owner, json!({}), "step_up_required"),
        // Also for someone else, whose role may change later.
        (
            as_owner,
            json!({ "user_id": member.id }),
            "step_up_required",
        ),
        (as_bare, json!({}), "step_up_unavailable"),
    ] {
        let (status, refused) = mint(caller, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], error);
    }
    let listed = offered(UserCaller::Operator).await;
    assert!(listed["links"].as_array().unwrap().is_empty(), "{listed}");

    let (status, minted) = mint(as_owner, json!({ "step_up": totp(&secret) })).await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let (status, minted) = mint(as_member, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let (status, minted) = mint(UserCaller::Operator, json!({ "user_id": owner })).await;
    assert_eq!(status, StatusCode::OK, "{minted}");

    // A wrong code is refused, and the next try has to wait.
    for (code, status, error) in [
        ("000000x", StatusCode::FORBIDDEN, "step_up_failed"),
        ("000000x", StatusCode::TOO_MANY_REQUESTS, "step_up_locked"),
    ] {
        let body = json!({ "step_up": { "method": "totp", "code": code } });
        let (refused, answer) = mint(as_owner, body).await;
        assert_eq!(refused, status, "{answer}");
        assert_eq!(answer["error"], error);
    }
}

/// A branch that joined while its owner was a Member is confirmed by that
/// owner with a second factor once promoted, or by the operator; nobody else
/// learns of it.
#[tokio::test]
async fn a_promoted_patrons_branch_needs_a_fresh_confirmation() {
    use sea_orm::ConnectionTrait as _;
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = super::super::tests::test_state(&files).await;
    let (owner, secret) = owner_with_totp(&store).await;
    let other = store
        .create_user(UserRole::Administrator, Some("Riley"), None)
        .await
        .unwrap();
    // As the sign-in of someone who was a Member records it.
    let enroll = |tag: u8| {
        let store = store.clone();
        async move {
            let (link_id, link_secret) = authorized_enrollment_link(
                &format!("code-{tag}"),
                &verifier('v'),
                NodeKind::Branch,
            );
            record_authorized_enrollment_link(
                &store,
                &link_id,
                &link_secret,
                owner,
                "Den PC",
                false,
                false,
            )
            .await
            .unwrap();
            let keys = bookclerk_control_plane::LibraryLinkKeys::generate();
            let request = RedeemRequest {
                link_id,
                proof: RedeemProof::SignIn {
                    secret: link_secret,
                },
                sign_public_key: keys.sign_public_key().to_vec(),
                box_public_key: keys.box_public_key().to_vec(),
                software_version: "1.0.0".into(),
            };
            redeem_enrollment_link_as(&store, &request, NodeKind::Branch)
                .await
                .unwrap()
                .node_id
        }
    };
    let (first, second) = (enroll(1).await, enroll(2).await);
    let confirm = |caller: UserCaller, body: Value| {
        let app = super::super::tests::invite_routes(&state, caller);
        async move {
            super::super::tests::send(&app, "POST", "/api/config/branches/confirm", body).await
        }
    };
    let as_owner = UserCaller::User { user_id: owner };
    let as_other = UserCaller::User { user_id: other.id };

    let (status, refused) = confirm(as_owner, json!({ "node_id": first })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "step_up_required");
    let (status, theirs) = confirm(as_other, json!({ "node_id": first })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{theirs}");
    assert_eq!(
        theirs["error"],
        format!("node {first} is not owned by this user")
    );
    assert!(!load_node(&store, &first).await.unwrap().owner_confirmed);

    // A node that cannot be confirmed is refused before a code is spent.
    let body = json!({ "node_id": first, "step_up": totp(&secret) });
    let set_kind =
        |kind: &str| format!("UPDATE nodes SET kind = '{kind}' WHERE node_id = '{first}'");
    let db = store.db();
    db.execute_unprepared(&set_kind("shared")).await.unwrap();
    let (status, refused) = confirm(as_owner, body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    db.execute_unprepared(&set_kind("branch")).await.unwrap();
    let (status, done) = confirm(as_owner, body).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert!(load_node(&store, &first).await.unwrap().owner_confirmed);
    assert!(!load_node(&store, &second).await.unwrap().owner_confirmed);

    let (status, done) = confirm(UserCaller::Operator, json!({ "node_id": second })).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert!(load_node(&store, &second).await.unwrap().owner_confirmed);
}
