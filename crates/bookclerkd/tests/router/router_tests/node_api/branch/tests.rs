//! Join a library with a sign-in, owner side: `info`, the consent API, the
//! `/oidc/authorize` hand-off, and `enroll/oauth` (idempotent retries, one
//! node under concurrency, and every refusal), plus the branch invite's
//! `no-store` answer and Settings → Branches.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use base64::Engine as _;
use bookclerk_control_plane::{
    list_nodes, load_node, set_branch_enrollment_enabled, ConfigActor, NodeKind,
};
use bookclerk_library::{UserRole, UserStatus};
use bookclerk_node_proto::{pkce_challenge, BRANCH_CLIENT_ID, BRANCH_SCOPE};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use crate::api::AppState;
use crate::auth::UserCaller;

/// Where the joining install wants the code.
const REDIRECT: &str = "http://127.0.0.1:41234/join/callback";

/// A loopback peer on a loopback listener.
pub(crate) const LOOPBACK: (&str, &str) = ("127.0.0.1:5000", "127.0.0.1:8787");

/// A LAN peer over plain HTTP.
const LAN: (&str, &str) = ("192.168.1.20:5000", "0.0.0.0:8787");

/// The branch routes as the daemon mounts them, for `caller` seen from
/// `peer` on a listener bound to `local`.
pub(crate) fn routes(
    state: &Arc<AppState>,
    caller: UserCaller,
    (peer, local): (&str, &str),
) -> axum::Router {
    let peer: std::net::SocketAddr = peer.parse().unwrap();
    let local: std::net::SocketAddr = local.parse().unwrap();
    axum::Router::new()
        .route("/api/node/v1/info", get(super::get_info))
        .route("/api/node/v1/enroll/oauth", post(super::post_enroll_oauth))
        .route(
            "/api/auth/branch-consent",
            get(super::get_branch_consent).post(super::post_branch_consent),
        )
        .route(
            "/api/config/branches",
            get(super::get_branches).put(super::put_branches),
        )
        .route(
            "/api/config/branches/titles/remove",
            post(super::post_remove_branch_titles),
        )
        .route(
            "/api/config/branches/members-books",
            axum::routing::put(super::put_branch_members_books),
        )
        .route(
            "/api/config/node-invites",
            post(super::super::post_node_invite),
        )
        .layer(axum::Extension(caller))
        .layer(axum::Extension(super::super::transport::LocalAddr(local)))
        .layer(axum::extract::connect_info::MockConnectInfo(peer))
        .with_state(Arc::clone(state))
}

/// Sends a JSON request; answers status, headers and body.
pub(crate) async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A base64url Ed25519 public key from a seed byte.
fn key(byte: u8) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(bookclerk_node_proto::sign_public_key(&[byte; 32]))
}

/// A base64url X25519 public key from a secret byte.
fn box_key(byte: u8) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(bookclerk_node_proto::box_public_key(&[byte; 32]))
}

/// A PKCE verifier (43+ unreserved characters).
fn verifier(tag: char) -> String {
    std::iter::repeat_n(tag, 48).collect()
}

/// The authorization request for `verifier`, as the consent page relays it.
fn params(verifier: &str) -> Value {
    json!({
        "client_id": BRANCH_CLIENT_ID,
        "redirect_uri": REDIRECT,
        "response_type": "code",
        "scope": BRANCH_SCOPE,
        "state": "state-1",
        "code_challenge": pkce_challenge(verifier),
        "code_challenge_method": "S256",
        "branch_name": "Den PC",
    })
}

/// The same request as a query string.
fn query(verifier: &str) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in params(verifier).as_object().unwrap() {
        out.append_pair(name, value.as_str().unwrap());
    }
    out.finish()
}

/// Approves the request for `verifier` as `app`'s user; answers the code.
async fn approve(app: &axum::Router, verifier: &str) -> String {
    let mut body = params(verifier);
    body["approve"] = json!(true);
    let (status, headers, answer) = call(app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let redirect = url::Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    assert!(redirect.as_str().starts_with(REDIRECT), "{redirect}");
    let pairs: std::collections::HashMap<_, _> = redirect.query_pairs().into_owned().collect();
    assert_eq!(pairs["state"], "state-1");
    pairs["code"].clone()
}

/// The `enroll/oauth` body for `code`.
fn redeem(code: &str, verifier: &str, keys: u8) -> Value {
    json!({
        "code": code,
        "code_verifier": verifier,
        "redirect_uri": REDIRECT,
        "sign_pk": key(keys),
        "box_pk": box_key(keys + 1),
        "branch_name": "Den PC",
        "software_version": "1.0.0",
    })
}

/// An owner library with one active member.
async fn owner(files: &tempfile::TempDir) -> (Arc<AppState>, bookclerk_library::LibraryStore, i64) {
    let (state, store) = super::super::tests::test_state(files).await;
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    (state, store, member.id)
}

#[tokio::test]
async fn info_describes_the_library_under_the_transport_policy() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let as_member = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let (status, _, info) = call(&as_member, "GET", "/api/node/v1/info", None).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    let library = bookclerk_control_plane::load_library_row(&store)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info["library_id"], library.library_id);
    assert_eq!(
        info["ancestry"],
        json!([library.library_id]),
        "a library that is nobody's branch is its own whole ancestry"
    );
    assert_eq!(info["transport"], "loopback");
    assert_eq!(info["enrollment"], true);
    assert!(info.get("spki_fingerprint").is_none_or(Value::is_null));
    assert_eq!(info["library_name"], "localhost");

    let lan = routes(&state, UserCaller::User { user_id: member }, LAN);
    let (status, _, refused) = call(&lan, "GET", "/api/node/v1/info", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "transport_insecure");
}

#[tokio::test]
async fn a_consented_code_enrolls_one_node_and_retries_replay() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    // The consent page's view of the request.
    let v = verifier('a');
    let (status, _, consent) = call(
        &app,
        "GET",
        &format!("/api/auth/branch-consent?{}", query(&v)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{consent}");
    assert_eq!(consent["branch_name"], "Den PC");
    assert_eq!(consent["library_name"], "localhost");
    assert_eq!(consent["redirect_origin"], "http://127.0.0.1:41234");
    assert_eq!(consent["user"]["id"], member);

    let code = approve(&app, &v).await;
    // The redeem body names the branch differently: the node is still
    // labelled with the name the user consented to.
    let mut renamed = redeem(&code, &v, 4);
    renamed["branch_name"] = json!("Not Den PC");
    let (status, _, enrolled) =
        call(&app, "POST", "/api/node/v1/enroll/oauth", Some(renamed)).await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();
    let node = load_node(&store, &node_id).await.unwrap();
    assert_eq!(node.kind, NodeKind::Branch);
    assert_eq!(node.owner_user_id, Some(member));
    {
        use bookclerk_library::entities::node_enrollment_links as links;
        use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
        let link = links::Entity::find()
            .filter(links::Column::RedeemedNodeId.eq(node_id.as_str()))
            .one(store.db())
            .await
            .unwrap()
            .expect("the redeemed link");
        assert_eq!(link.label, "Den PC");
    }

    // A retry of the same exchange (a lost answer) replays the same node.
    let (status, _, again) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 4)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["node_id"], node_id.as_str());
    // The used code with other keys, or another verifier, is refused.
    for body in [redeem(&code, &v, 9), redeem(&code, &verifier('b'), 4)] {
        let (status, _, refused) =
            call(&app, "POST", "/api/node/v1/enroll/oauth", Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "enrollment_refused");
    }

    // Concurrent redeems of one fresh code make one node.
    let v = verifier('c');
    let code = approve(&app, &v).await;
    let before = list_nodes(&store).await.unwrap().len();
    let attempts = (0..4).map(|_| {
        let app = app.clone();
        let body = redeem(&code, &v, 20);
        async move { call(&app, "POST", "/api/node/v1/enroll/oauth", Some(body)).await }
    });
    let answers = futures::future::join_all(attempts).await;
    let ids: std::collections::BTreeSet<_> = answers
        .iter()
        .map(|(status, _, body)| {
            assert_eq!(*status, StatusCode::OK, "{body}");
            body["node_id"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(ids.len(), 1, "one node: {ids:?}");
    assert_eq!(list_nodes(&store).await.unwrap().len(), before + 1);
}

#[tokio::test]
async fn a_revoked_branch_gets_no_connections_on_a_retry() {
    use crate::library_link::join::tests::{connect_account, stage_storefront};
    use bookclerk_control_plane::{revoke_node_credential, EnrollmentActor};
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let plugin_key = stage_storefront(&files, &state, "shareable");
    connect_account(&store, member, &plugin_key, "riley@example.com", b"token").await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    // The user approves and chooses to bring their connections.
    let v = verifier('r');
    let mut body = params(&v);
    body["approve"] = json!(true);
    body["bring_connections"] = json!(true);
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let redirect = url::Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    let pairs: std::collections::HashMap<_, _> = redirect.query_pairs().into_owned().collect();
    let code = pairs["code"].clone();

    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 30)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    assert!(
        enrolled["accounts"].is_string(),
        "the first answer brings them"
    );
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();

    // Once the branch is revoked, a retry of the same exchange carries none.
    revoke_node_credential(
        &store,
        &EnrollmentActor::Operator { id: "test".into() },
        &node_id,
    )
    .await
    .unwrap();
    let (_, _, again) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 30)),
    )
    .await;
    assert!(
        again.get("accounts").is_none_or(Value::is_null),
        "{again:?}"
    );
}

#[tokio::test]
async fn codes_are_refused_unless_every_check_passes() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let refused = |answer: (StatusCode, HeaderMap, Value)| {
        assert_eq!(answer.0, StatusCode::FORBIDDEN, "{}", answer.2);
        assert_eq!(answer.2["error"], "enrollment_refused");
    };

    // A wrong verifier burns the code: the right one is refused after.
    let v = verifier('a');
    let code = approve(&app, &v).await;
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&code, &verifier('z'), 4)),
        )
        .await,
    );
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&code, &v, 4)),
        )
        .await,
    );

    // Another redirect URI than the one consented to.
    let code = approve(&app, &v).await;
    let mut body = redeem(&code, &v, 4);
    body["redirect_uri"] = json!("http://127.0.0.1:9/join/callback");
    refused(call(&app, "POST", "/api/node/v1/enroll/oauth", Some(body)).await);

    // An unknown code.
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem("made-up", &v, 4)),
        )
        .await,
    );

    // A code issued before enrollment was turned off.
    let code = approve(&app, &v).await;
    let operator = ConfigActor::Operator { id: "test".into() };
    set_branch_enrollment_enabled(&store, &operator, false)
        .await
        .unwrap();
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&code, &v, 4)),
        )
        .await,
    );
    // ... and no new code while it is off.
    let mut body = params(&v);
    body["approve"] = json!(true);
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "enrollment_disabled");
    set_branch_enrollment_enabled(&store, &operator, true)
        .await
        .unwrap();

    // A code whose user is disabled before it is redeemed; a disabled
    // user cannot consent either.
    let code = approve(&app, &v).await;
    store
        .set_user_status(member, UserStatus::Disabled)
        .await
        .unwrap();
    refused(
        call(
            &app,
            "POST",
            "/api/node/v1/enroll/oauth",
            Some(redeem(&code, &v, 4)),
        )
        .await,
    );
    let mut body = params(&v);
    body["approve"] = json!(true);
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "user_inactive");
    store
        .set_user_status(member, UserStatus::Active)
        .await
        .unwrap();

    // Plain HTTP from the LAN: neither consent nor redeem.
    let code = approve(&app, &v).await;
    let lan = routes(&state, UserCaller::User { user_id: member }, LAN);
    let (status, _, answer) = call(
        &lan,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 4)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "transport_insecure");
    let mut body = params(&v);
    body["approve"] = json!(true);
    let (status, _, answer) = call(&lan, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "transport_insecure");
    // The code refused from the LAN is still good on loopback.
    let (status, _, answer) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 4)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // Malformed requests: a redirect that is neither loopback nor https,
    // plain PKCE, another scope, another client, no branch name.
    for (field, value) in [
        ("redirect_uri", json!("http://evil.example/join/callback")),
        ("code_challenge_method", json!("plain")),
        ("scope", json!("openid")),
        ("client_id", json!("someone-else")),
        ("branch_name", json!("")),
    ] {
        let mut body = params(&v);
        body[field] = value;
        body["approve"] = json!(true);
        let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        assert_eq!(answer["error"], "invalid_request");
    }

    // The operator owns no node: a user must consent.
    let operator_app = routes(&state, UserCaller::Operator, LOOPBACK);
    let mut body = params(&v);
    body["approve"] = json!(true);
    let (status, _, answer) = call(
        &operator_app,
        "POST",
        "/api/auth/branch-consent",
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "user_required");

    // Deny sends the browser back with access_denied and no code.
    let mut body = params(&v);
    body["approve"] = json!(false);
    let (status, _, answer) = call(&app, "POST", "/api/auth/branch-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let redirect = answer["redirect"].as_str().unwrap();
    assert!(redirect.contains("error=access_denied"), "{redirect}");
    assert!(!redirect.contains("code="), "{redirect}");
}

#[tokio::test]
async fn oidc_authorize_hands_branch_requests_to_the_consent_page() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, _store, member) = owner(&files).await;
    let app = crate::api::router(Arc::clone(&state), None);
    let v = verifier('a');

    // The token endpoint never takes (or burns) a branch code.
    let consent = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let code = approve(&consent, &v).await;
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", &code)
        .append_pair("redirect_uri", REDIRECT)
        .append_pair("client_id", BRANCH_CLIENT_ID)
        .append_pair("code_verifier", &v)
        .finish();
    let request = Request::builder()
        .method("POST")
        .uri("/oidc/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert!(response.status().is_client_error(), "{}", response.status());
    let (status, _, enrolled) = call(
        &consent,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 4)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");

    let raw = query(&v);
    let (status, headers, _) = call(&app, "GET", &format!("/oidc/authorize?{raw}"), None).await;
    assert!(status.is_redirection(), "{status}");
    assert_eq!(
        headers[header::LOCATION].to_str().unwrap(),
        format!("/join/approve?{raw}")
    );
    // A malformed branch request is answered here and never redirected.
    let bad = raw.replace("http%3A%2F%2F127.0.0.1", "http%3A%2F%2Fevil.example");
    assert_ne!(bad, raw);
    let (status, headers, _) = call(&app, "GET", &format!("/oidc/authorize?{bad}"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(headers.get(header::LOCATION).is_none());
    // The built-in client id cannot be registered.
    assert!(crate::oidc::validate_client_id(BRANCH_CLIENT_ID).is_err());
    assert!(crate::oidc::validate_client_id(&format!(" {BRANCH_CLIENT_ID} ")).is_err());
}

#[tokio::test]
async fn branch_invites_are_never_cached_and_settings_need_an_admin() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, _store, member) = owner(&files).await;
    let as_member = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let (status, headers, minted) = call(
        &as_member,
        "POST",
        "/api/config/node-invites",
        Some(json!({ "label": "den" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(minted["url"].as_str().unwrap().contains("#bcn1."));

    // Settings → Branches: the operator (or an Owner), never a member.
    let (status, _, _) = call(&as_member, "GET", "/api/config/branches", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let operator = routes(&state, UserCaller::Operator, LOOPBACK);
    let (status, _, branches) = call(&operator, "GET", "/api/config/branches", None).await;
    assert_eq!(status, StatusCode::OK, "{branches}");
    assert_eq!(branches["enrollment"], true);
    let (status, _, put) = call(
        &operator,
        "PUT",
        "/api/config/branches",
        Some(json!({ "enrollment": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    let (_, _, info) = call(&operator, "GET", "/api/node/v1/info", None).await;
    assert_eq!(info["enrollment"], false);
}

/// Settings → Branches lists each branch with its owner, its sharing
/// settings as it reported them, and counts of the titles it shared; once
/// it stops sharing (or leaves), the owner removes those entries in bulk.
#[tokio::test]
async fn branches_show_their_sharing_and_the_owner_removes_what_a_branch_left() {
    use bookclerk_control_plane::{
        accept_catalog_batch, begin_catalog, record_node_left, CatalogAccept, CatalogBegin,
    };
    use bookclerk_node_proto::{CatalogFile, CatalogMetadata, CatalogTitle};

    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let v = verifier('s');
    let code = approve(&app, &v).await;
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 6)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();

    let operator = routes(&state, UserCaller::Operator, LOOPBACK);
    let (_, _, view) = call(&operator, "GET", "/api/config/branches", None).await;
    let branch = &view["branches"][0];
    assert_eq!(branch["node_id"], node_id.as_str());
    assert_eq!(branch["owner_name"], "Riley");
    assert_eq!(branch["joined"], true);
    assert!(branch["share_books"].is_null(), "not reported yet");
    // It joined and has not reported since: when it joined is the last
    // anybody heard of it.
    assert_eq!(branch["live"], false);
    let joined_at = branch["last_heard_at"].as_str().unwrap().to_string();
    assert!(chrono::DateTime::parse_from_rfc3339(&joined_at).is_ok());
    let report = bookclerk_control_plane::NodeSampler::new(files.path()).sample();
    bookclerk_control_plane::record_node_heartbeat(&store, &node_id, &report)
        .await
        .unwrap();
    let (_, _, view) = call(&operator, "GET", "/api/config/branches", None).await;
    assert_eq!(view["branches"][0]["live"], true);
    assert!(view["branches"][0]["last_heard_at"].as_str().unwrap() >= joined_at.as_str());

    let CatalogBegin::Opened(session) = begin_catalog(&store, &node_id, true, false).await.unwrap()
    else {
        panic!("a branch opens a catalog session");
    };
    let title = CatalogTitle {
        store: "libro".into(),
        product_id: "p1".into(),
        marketplace: "us".into(),
        metadata: CatalogMetadata {
            title: "Title".into(),
            ..CatalogMetadata::default()
        },
        primary_key: "A/p1.m4b".into(),
        pdf_key: None,
        files: vec![CatalogFile {
            key: "A/p1.m4b".into(),
            size: 1,
            content_type: None,
            version: None,
        }],
    };
    assert!(matches!(
        accept_catalog_batch(&store, &node_id, session.fence, "c", true, &[title])
            .await
            .unwrap(),
        CatalogAccept::Accepted { upserted: 1, .. }
    ));
    let (_, _, view) = call(&operator, "GET", "/api/config/branches", None).await;
    let branch = &view["branches"][0];
    assert_eq!(branch["share_books"], true);
    assert_eq!(branch["include_branches"], false);
    assert_eq!(
        branch["titles"],
        json!({ "shared": 1, "delivered": 0, "detached": 0 })
    );
    assert_eq!(branch["acquire_members_books"], false);

    // "Acquire all of this branch's members' books": the operator (or an
    // Owner) sets it per branch, never a member; the branch's catalog
    // session then carries it.
    let ask = json!({ "node_id": node_id, "acquire": true });
    let (status, _, _) = call(
        &app,
        "PUT",
        "/api/config/branches/members-books",
        Some(ask.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, set) = call(
        &operator,
        "PUT",
        "/api/config/branches/members-books",
        Some(ask),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        set,
        json!({ "node_id": node_id, "acquire_members_books": true })
    );
    let (_, _, view) = call(&operator, "GET", "/api/config/branches", None).await;
    assert_eq!(view["branches"][0]["acquire_members_books"], true);
    let CatalogBegin::Opened(again) = begin_catalog(&store, &node_id, true, false).await.unwrap()
    else {
        panic!("a branch opens a catalog session");
    };
    assert!(again.members_books);
    assert_eq!(again.cursor, "", "the pass restarts from the start");
    let (status, _, missing) = call(
        &operator,
        "PUT",
        "/api/config/branches/members-books",
        Some(json!({ "node_id": "no-such-node", "acquire": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    let (status, _, _) = call(
        &operator,
        "PUT",
        "/api/config/branches/members-books",
        Some(json!({ "node_id": node_id, "acquire": true, "extra": 1 })),
    )
    .await;
    assert!(status.is_client_error(), "unknown fields are refused");

    // A member cannot remove entries; nothing is removed while shared.
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/config/branches/titles/remove",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, _, removed) = call(
        &operator,
        "POST",
        "/api/config/branches/titles/remove",
        Some(json!({ "node_id": node_id })),
    )
    .await;
    assert_eq!(removed["removed"], 0);

    assert!(record_node_left(&store, &node_id).await.unwrap());
    let (_, _, view) = call(&operator, "GET", "/api/config/branches", None).await;
    let branch = &view["branches"][0];
    assert_eq!(branch["joined"], false);
    // Its holding went with it; no files had arrived, so it left nothing
    // behind to forget.
    assert_eq!(
        branch["titles"],
        json!({ "shared": 0, "delivered": 0, "detached": 0 })
    );
    let (status, _, removed) = call(
        &operator,
        "POST",
        "/api/config/branches/titles/remove",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{removed}");
    assert_eq!(removed["removed"], 0);
}

/// A host context for the branch `node_id` whose owner box secret is
/// `[3; 32]`, as its newest live connection.
async fn branch_context(state: &Arc<AppState>, node_id: &str) -> super::super::work::HostContext {
    let cfg = state.config.read().await;
    super::super::work::HostContext {
        node_id: node_id.into(),
        incarnation: "inc-1".into(),
        box_public_key: bookclerk_node_proto::box_public_key(&[4; 32]).to_vec(),
        owner_box_secret: zeroize::Zeroizing::new([3; 32]),
        settings: bookclerk_control_plane::RemoteClaimSettings {
            lease_secs: cfg.jobs.lease_seconds,
            limits: bookclerk_control_plane::JobClaimLimits {
                class: cfg.jobs.concurrency.network.max(1),
                plugin_instance: cfg.jobs.concurrency.plugin_instance.max(1),
            },
            node_bound: None,
        },
        shared_node_id: "shared-node".into(),
        state: Arc::clone(state),
        serial: super::super::ws::go_live_for_test(node_id),
    }
}

/// One account of `plugin_key` with one secret, for an offer.
fn offered(plugin_key: &str, account_id: &str) -> bookclerk_node_proto::CarriedAccount {
    use bookclerk_node_proto::{CarriedAccount, CarriedSecret, SecretValue};
    CarriedAccount {
        plugin_key: plugin_key.into(),
        account_id: account_id.into(),
        source: "libro".into(),
        marketplace: "us".into(),
        label: None,
        secrets: vec![CarriedSecret {
            kind: "source_auth".into(),
            name: format!("{account_id}.libro"),
            value: SecretValue::new(b"{\"token\":\"offered\"}".to_vec()),
        }],
    }
}

#[tokio::test]
async fn a_branch_adds_and_withdraws_its_persons_connections() {
    use crate::library_link::join::tests::{connect_account, stage_storefront};
    use bookclerk_control_plane::{
        load_library_row, set_member_control_overrides, ControlOverrides,
    };
    let allow_linking = |allowed: bool| ControlOverrides {
        link_accounts: Some(allowed),
        ..ControlOverrides::default()
    };
    use bookclerk_node_proto::{seal_account_offer, AccountBundle, Body, ACCOUNT_BUNDLE_VERSION};
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let plugin_key = stage_storefront(&files, &state, "shareable");
    connect_account(&store, member, &plugin_key, "riley@example.com", b"token").await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let v = verifier('o');
    let code = approve(&app, &v).await;
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 31)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();
    let library_id = load_library_row(&store).await.unwrap().unwrap().library_id;
    let host = branch_context(&state, &node_id).await;
    let owner_key = bookclerk_node_proto::box_public_key(&[3; 32]);
    let offer = |node: &str, accounts| {
        seal_account_offer(
            &owner_key,
            &[7; 32],
            &AccountBundle {
                v: ACCOUNT_BUNDLE_VERSION,
                library_id: library_id.clone(),
                node_id: node.into(),
                accounts,
            },
        )
        .unwrap()
    };

    // A new shareable account is kept for the branch's person; one of a
    // storefront that isn't installed here is not.
    let sealed = offer(
        &node_id,
        vec![
            offered(&plugin_key, "new@example.com"),
            offered("platform:other/other#other", "elsewhere@example.com"),
        ],
    );
    let answer = super::super::host_accounts::add(&store, &host, "a1".into(), &sealed)
        .await
        .unwrap();
    assert_eq!(
        answer.body,
        Body::AccountsAdded {
            added: 1,
            already_here: 0,
            taken: 0,
            failed: 1,
            not_allowed: false,
        }
    );
    let identity = store
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap();
    let links = store.list_account_links(identity.id).await.unwrap();
    assert!(links
        .iter()
        .any(|link| link.account_id == "new@example.com"));

    // An offer bound to another node does not open on this connection.
    let answer = super::super::host_accounts::add(
        &store,
        &host,
        "a2".into(),
        &offer("other-node", vec![offered(&plugin_key, "x@example.com")]),
    )
    .await
    .unwrap();
    assert!(
        matches!(&answer.body, Body::Error { code, message } if code == "refused" && message == "sealed_value_invalid"),
        "{answer:?}"
    );

    // With the person's rule off, nothing more is kept.
    set_member_control_overrides(&store, member, allow_linking(false))
        .await
        .unwrap();
    let answer = super::super::host_accounts::add(
        &store,
        &host,
        "a3".into(),
        &offer(&node_id, vec![offered(&plugin_key, "later@example.com")]),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            answer.body,
            Body::AccountsAdded {
                added: 0,
                not_allowed: true,
                ..
            }
        ),
        "{answer:?}"
    );

    // Disconnect everywhere: the person's link goes and the account with it.
    let answer = super::super::host_accounts::remove(
        &store,
        &host,
        "r1".into(),
        &plugin_key,
        "new@example.com",
    )
    .await
    .unwrap();
    assert_eq!(answer.body, Body::Accepted {});
    let links = store.list_account_links(identity.id).await.unwrap();
    assert!(!links
        .iter()
        .any(|link| link.account_id == "new@example.com"));
    let account = store
        .get_account(&plugin_key, "new@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.connection_status, "revoked");
    // A malformed account id is refused before anything is read.
    let answer = super::super::host_accounts::remove(&store, &host, "r2".into(), &plugin_key, "")
        .await
        .unwrap();
    assert!(matches!(answer.body, Body::Error { .. }), "{answer:?}");

    // The branch reconnected (it may have given up on an offer and then
    // disconnected the account over the new connection): an offer still
    // arriving on the old connection is refused, and one on the new
    // connection is answered.
    set_member_control_overrides(&store, member, allow_linking(true))
        .await
        .unwrap();
    let current = branch_context(&state, &node_id).await;
    let stale = offer(&node_id, vec![offered(&plugin_key, "stale@example.com")]);
    let answer = super::super::host_accounts::add(&store, &host, "a4".into(), &stale)
        .await
        .unwrap();
    assert!(
        matches!(&answer.body, Body::Error { code, message } if code == "refused" && message == "superseded"),
        "{answer:?}"
    );
    assert!(store
        .get_account(&plugin_key, "stale@example.com")
        .await
        .unwrap()
        .is_none());
    let answer = super::super::host_accounts::add(&store, &current, "a5".into(), &stale)
        .await
        .unwrap();
    assert!(
        matches!(answer.body, Body::AccountsAdded { added: 1, .. }),
        "{answer:?}"
    );
    // The branch disconnects that account over the new connection, which
    // then ends too. The offer still held by the old connection arrives
    // last: it is refused, and the account stays revoked.
    let answer = super::super::host_accounts::remove(
        &store,
        &current,
        "r3".into(),
        &plugin_key,
        "stale@example.com",
    )
    .await
    .unwrap();
    assert_eq!(answer.body, Body::Accepted {});
    // A removal still held by an old connection is refused the same way.
    let answer = super::super::host_accounts::remove(
        &store,
        &host,
        "r4".into(),
        &plugin_key,
        "stale@example.com",
    )
    .await
    .unwrap();
    assert!(
        matches!(&answer.body, Body::Error { code, message } if code == "refused" && message == "superseded"),
        "{answer:?}"
    );
    super::super::ws::unregister_for_test(&node_id, current.serial);
    let answer = super::super::host_accounts::add(&store, &host, "a6".into(), &stale)
        .await
        .unwrap();
    assert!(
        matches!(&answer.body, Body::Error { code, message } if code == "refused" && message == "superseded"),
        "{answer:?}"
    );
    let account = store
        .get_account(&plugin_key, "stale@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.connection_status, "revoked");
    let links = store.list_account_links(identity.id).await.unwrap();
    assert!(!links
        .iter()
        .any(|link| link.account_id == "stale@example.com"));
}

/// One account of `plugin_key` whose one secret holds `value`, for an offer
/// or a pushed sign-in.
fn offered_with(
    plugin_key: &str,
    account_id: &str,
    value: &[u8],
) -> bookclerk_node_proto::CarriedAccount {
    let mut account = offered(plugin_key, account_id);
    account.secrets[0].value = bookclerk_node_proto::SecretValue::new(value.to_vec());
    account
}

/// A single-keeper account travels to one branch only; that branch's newer
/// sign-ins replace the library's copy and older or repeated ones do not;
/// a push for an account the branch does not keep changes nothing; and a
/// job's write-back of a branch-kept sign-in is refused.
#[tokio::test]
async fn a_keeping_branch_pushes_newer_sign_ins_to_the_library() {
    use crate::library_link::join::tests::{connect_account, stage_storefront};
    use bookclerk_control_plane::{keeping_branch, load_library_row};
    use bookclerk_library::secrets::{get_secret, secret_account_type, secret_kind, unseal_secret};
    use bookclerk_node_proto::{
        seal_account_offer, seal_secret_update, AccountBundle, Body, Frame, KeeperOutcome,
        SecretRef, ACCOUNT_BUNDLE_VERSION,
    };
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let plugin_key = stage_storefront(&files, &state, "single_keeper");
    connect_account(&store, member, &plugin_key, "here@example.com", b"token").await;
    // Before any branch keeps it, the account may travel to a new one.
    let travelling = super::travelling_accounts(&state, &store, member, None).await;
    assert!(travelling.contains(&(plugin_key.clone(), "here@example.com".into())));

    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let v = verifier('k');
    let code = approve(&app, &v).await;
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 41)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();
    let library_id = load_library_row(&store).await.unwrap().unwrap().library_id;
    let host = branch_context(&state, &node_id).await;
    let owner_key = bookclerk_node_proto::box_public_key(&[3; 32]);
    let seal = |accounts| {
        seal_account_offer(
            &owner_key,
            &[8; 32],
            &AccountBundle {
                v: ACCOUNT_BUNDLE_VERSION,
                library_id: library_id.clone(),
                node_id: node_id.clone(),
                accounts,
            },
        )
        .unwrap()
    };

    // The branch brings a single-keeper account: it is kept here, and the
    // branch keeps it fresh.
    let kept = "kept@example.com";
    let answer = super::super::host_accounts::add(
        &store,
        &host,
        "a1".into(),
        &seal(vec![offered_with(&plugin_key, kept, b"first")]),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            answer.body,
            Body::AccountsAdded {
                added: 1,
                failed: 0,
                ..
            }
        ),
        "{answer:?}"
    );
    assert_eq!(
        keeping_branch(&store, &plugin_key, kept).await.unwrap(),
        Some(node_id.clone())
    );
    // It travels back to its keeper only, never to a second branch.
    let key = (plugin_key.clone(), kept.to_string());
    assert!(
        super::travelling_accounts(&state, &store, member, Some(&node_id))
            .await
            .contains(&key)
    );
    let elsewhere = super::travelling_accounts(&state, &store, member, Some("other-node")).await;
    assert!(!elsewhere.contains(&key));
    assert!(elsewhere.contains(&(plugin_key.clone(), "here@example.com".into())));
    assert!(!super::travelling_accounts(&state, &store, member, None)
        .await
        .contains(&key));

    let stored = || async {
        let record = get_secret(
            store.db(),
            secret_kind::SOURCE_AUTH,
            Some(&plugin_key),
            secret_account_type::INTEGRATION,
            Some(kept),
            &format!("{kept}.libro"),
        )
        .await
        .unwrap()
        .unwrap();
        unseal_secret(&record).unwrap()
    };
    let update = |id: &str, accounts, revision| {
        let sealed = seal(accounts);
        let host = &host;
        let store = &store;
        let id = id.to_string();
        async move {
            super::super::host_accounts::update(store, host, id, &sealed, revision, false)
                .await
                .unwrap()
                .body
        }
    };

    // A revision that is not a time is refused before anything opens.
    assert!(matches!(
        update("u0", vec![offered_with(&plugin_key, kept, b"x")], 0).await,
        Body::Error { message, .. } if message == "invalid_revision"
    ));
    // A newer sign-in is applied.
    assert_eq!(
        update("u1", vec![offered_with(&plugin_key, kept, b"second")], 10).await,
        Body::AccountsUpdated {
            outcome: KeeperOutcome::Applied,
            sealed: None,
        }
    );
    assert_eq!(stored().await, b"second");
    // The same revision again, or an older one, changes nothing.
    for (id, revision) in [("u2", 10), ("u3", 5)] {
        assert_eq!(
            update(
                id,
                vec![offered_with(&plugin_key, kept, b"older")],
                revision
            )
            .await,
            Body::AccountsUpdated {
                outcome: KeeperOutcome::Stale,
                sealed: None,
            }
        );
    }
    assert_eq!(stored().await, b"second");
    // An account this branch does not keep is not taken from it.
    assert_eq!(
        update(
            "u4",
            vec![offered_with(&plugin_key, "here@example.com", b"stolen")],
            20
        )
        .await,
        Body::AccountsUpdated {
            outcome: KeeperOutcome::NotShared,
            sealed: None,
        }
    );
    // Nor is a storefront that is not installed here.
    assert_eq!(
        update(
            "u5",
            vec![offered_with("platform:other/other#other", kept, b"other")],
            20
        )
        .await,
        Body::AccountsUpdated {
            outcome: KeeperOutcome::NotShared,
            sealed: None,
        }
    );
    // A push holds exactly one account.
    assert!(matches!(
        update(
            "u6",
            vec![
                offered_with(&plugin_key, kept, b"a"),
                offered_with(&plugin_key, "here@example.com", b"b"),
            ],
            30
        )
        .await,
        Body::Error { message, .. } if message == "one_account"
    ));

    // A job's write-back of the kept sign-in would overwrite the keeper's
    // newer one: it is refused.
    let secret = SecretRef {
        kind: secret_kind::SOURCE_AUTH.into(),
        provider: plugin_key.clone(),
        account_id: kept.into(),
        name: format!("{kept}.libro"),
    };
    let frame = Frame::new(
        "w1",
        Body::SecretUpdate {
            job_id: "job-1".into(),
            fence: 1,
            secret_ref: secret.clone(),
            sealed_value: seal_secret_update(
                &owner_key,
                &[9; 32],
                &node_id,
                "job-1",
                1,
                &secret,
                b"from-a-job",
            )
            .unwrap(),
        },
    );
    let answer = super::super::work::answer(&store, &host, frame).await;
    assert!(
        matches!(&answer.body, Body::Error { code, message } if code == "refused" && message == "kept_by_branch"),
        "{answer:?}"
    );
    assert_eq!(stored().await, b"second");

    // A job handed to another host is told the kept sign-in is not its to
    // refresh; the keeper itself refreshes it, and the library's own
    // account is no branch's.
    let job_ref = |account: &str| bookclerk_control_plane::JobSecretRef {
        kind: secret_kind::SOURCE_AUTH.into(),
        provider: plugin_key.clone(),
        account_id: account.into(),
        name: format!("{account}.libro"),
    };
    let handed = [job_ref(kept), job_ref("here@example.com")];
    // A secret handed twice is flagged once.
    let twice = [job_ref(kept), job_ref(kept)];
    assert_eq!(
        super::super::work::kept_elsewhere(&store, &state, "other-node", &twice).await,
        [job_ref(kept)]
    );
    let flagged = super::super::work::kept_elsewhere(&store, &state, "other-node", &handed).await;
    assert_eq!(flagged, [job_ref(kept)]);
    assert!(
        super::super::work::kept_elsewhere(&store, &state, &node_id, &handed)
            .await
            .is_empty()
    );

    // A host's guest refused it as expired: the library asks the keeper.
    // A `fail` for a job handed nothing here marks nothing.
    let failed = super::super::work::answer(
        &store,
        &host,
        Frame::new(
            "f1",
            Body::Fail {
                job_id: "job-1".into(),
                fence: 1,
                error_kind: bookclerk_node_proto::REFRESH_KEPT_ELSEWHERE.into(),
                message: "expired".into(),
                account_permission: None,
            },
        ),
    )
    .await;
    assert!(!matches!(failed.body, Body::Accepted {}), "{failed:?}");
    let wanted = || async {
        bookclerk_control_plane::refreshes_wanted_from(&store, &node_id)
            .await
            .unwrap()
            .into_iter()
            .map(|wanted| wanted.account_id)
            .collect::<Vec<_>>()
    };
    assert!(wanted().await.is_empty());
    super::super::work::ask_keepers_for(&store, &state, "other-node", &handed).await;
    assert_eq!(wanted().await, [kept]);

    // A host's guest needed an outside service: the library asks the
    // account's owner, and names the service to hosts once they allow it.
    use super::super::work::{account_permissions, ask_account_permission};
    assert!(account_permissions(&store, &handed).await.is_empty());
    let needs = |account: &str, service: &str| bookclerk_node_proto::AccountPermissionGrant {
        account_id: account.into(),
        permission: "device".into(),
        service: service.into(),
    };
    // Nobody is asked about an account the host was not handed, or about a
    // service that is not a plain name.
    for refused in [
        needs("other@example.com", "one.example"),
        needs("here@example.com", "https://one.example/?key=1"),
    ] {
        ask_account_permission(&store, &handed, &refused).await;
    }
    let questions = || async {
        store
            .account_permissions(&plugin_key, "here@example.com")
            .await
            .unwrap()
    };
    assert!(questions().await.is_empty());
    let needed = needs("here@example.com", "one.example");
    ask_account_permission(&store, &handed, &needed).await;
    assert!(account_permissions(&store, &handed).await.is_empty());
    let asked = questions().await.remove(0);
    let identity = store
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap()
        .id;
    assert!(store
        .answer_account_permission(
            identity,
            &plugin_key,
            "here@example.com",
            &asked.about.permission,
            &asked.id,
            true
        )
        .await
        .unwrap());
    assert_eq!(account_permissions(&store, &handed).await, [needed]);
}

/// A keeper branch's first push from the copy it was sent is answered with
/// the library's newer refresh, sealed to the branch; pushed back, or
/// pushed as the branch's own on purpose, it applies.
#[tokio::test]
async fn a_first_push_over_a_newer_library_refresh_is_answered_with_it() {
    use crate::library_link::join::tests::{connect_account, stage_storefront};
    use bookclerk_control_plane::{load_library_row, record_accounts_sent};
    use bookclerk_library::secrets::{
        build_sealed_record, secret_account_type, secret_kind, upsert_secret,
    };
    use bookclerk_node_proto::{
        open_account_reconcile, seal_account_offer, AccountBundle, Body, KeeperOutcome,
        ACCOUNT_BUNDLE_VERSION,
    };
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = owner(&files).await;
    let plugin_key = stage_storefront(&files, &state, "single_keeper");
    let account = "here@example.com";
    connect_account(&store, member, &plugin_key, account, b"token").await;

    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let v = verifier('r');
    let code = approve(&app, &v).await;
    let (status, _, enrolled) = call(
        &app,
        "POST",
        "/api/node/v1/enroll/oauth",
        Some(redeem(&code, &v, 51)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap().to_string();
    let library_id = load_library_row(&store).await.unwrap().unwrap().library_id;
    let host = branch_context(&state, &node_id).await;
    let owner_key = bookclerk_node_proto::box_public_key(&[3; 32]);
    let push = |id: &str, value: &[u8], revision, keeps_own| {
        let sealed = seal_account_offer(
            &owner_key,
            &[8; 32],
            &AccountBundle {
                v: ACCOUNT_BUNDLE_VERSION,
                library_id: library_id.clone(),
                node_id: node_id.clone(),
                accounts: vec![offered_with(&plugin_key, account, value)],
            },
        )
        .unwrap();
        let (host, store, id) = (&host, &store, id.to_string());
        async move {
            super::super::host_accounts::update(store, host, id, &sealed, revision, keeps_own)
                .await
                .unwrap()
                .body
        }
    };

    // The library sends the account to the branch, then refreshes it.
    let sent = bookclerk_control_plane::accounts_to_carry(&store, member, &|_| true)
        .await
        .unwrap();
    record_accounts_sent(&store, &node_id, &sent).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let record = build_sealed_record(
        b"refreshed",
        secret_kind::SOURCE_AUTH,
        &plugin_key,
        secret_account_type::INTEGRATION,
        account,
        "auth",
    )
    .unwrap();
    upsert_secret(store.db(), &record).await.unwrap();

    // The branch's first push, from the copy it was sent, is answered with
    // the refresh, which only the branch can open (its box key in
    // `branch_context`).
    let Body::AccountsUpdated {
        outcome: KeeperOutcome::Reconcile,
        sealed: Some(sealed),
    } = push("r1", b"token", 10, false).await
    else {
        panic!("expected a reconcile answer");
    };
    let bundle = open_account_reconcile(&[4; 32], &library_id, &node_id, &sealed).unwrap();
    assert_eq!(bundle.accounts.len(), 1);
    assert_eq!(bundle.accounts[0].account_id, account);
    assert_eq!(bundle.accounts[0].secrets[0].value.expose(), b"refreshed");
    assert!(open_account_reconcile(&[5; 32], &library_id, &node_id, &sealed).is_err());

    // The branch says it keeps its own: applied.
    assert_eq!(
        push("r2", b"branch-own", 11, true).await,
        Body::AccountsUpdated {
            outcome: KeeperOutcome::Applied,
            sealed: None,
        }
    );
    // Once a push applied, later ones are never answered with the library's.
    assert_eq!(
        push("r3", b"branch-newer", 12, false).await,
        Body::AccountsUpdated {
            outcome: KeeperOutcome::Applied,
            sealed: None,
        }
    );
}
