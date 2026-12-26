use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{delete, get};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::auth::UserCaller;

/// The enroll route as the daemon mounts it, seen from `peer` on a
/// listener bound to `local`.
fn enroll_route(state: &Arc<crate::api::AppState>, peer: &str, local: &str) -> axum::Router {
    let peer: std::net::SocketAddr = peer.parse().unwrap();
    let local: std::net::SocketAddr = local.parse().unwrap();
    axum::Router::new()
        .route(
            "/api/node/v1/enroll",
            axum::routing::post(super::post_enroll),
        )
        .layer(axum::Extension(super::transport::LocalAddr(local)))
        .layer(axum::extract::connect_info::MockConnectInfo(peer))
        .with_state(Arc::clone(state))
}

/// A valid base64url Ed25519 public key from a seed byte.
fn key(byte: u8) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(bookclerk_node_proto::sign_public_key(&[byte; 32]))
}

/// A valid base64url X25519 public key from a secret byte.
fn box_key(byte: u8) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(bookclerk_node_proto::box_public_key(&[byte; 32]))
}

/// The signature of `minted`'s secret over the keys of [`key`] and
/// [`box_key`] for `sign` and `boxed`.
fn invite_sig(
    minted: &bookclerk_control_plane::MintedLink,
    sign: u8,
    boxed: u8,
    software_version: &str,
) -> String {
    bookclerk_node_proto::sign_invite(
        minted.secret.expose(),
        &bookclerk_node_proto::InviteContext {
            library_key: &minted.library_key,
            link_id: &minted.link.link_id,
            sign_public_key: &super::decode_key(&key(sign)).unwrap(),
            box_public_key: &super::decode_key(&box_key(boxed)).unwrap(),
            software_version,
        },
    )
}

#[tokio::test]
async fn enroll_redeems_over_loopback_and_refuses_plain_lan() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = test_state(&files).await;
    let member = store
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let minted = bookclerk_control_plane::mint_enrollment_link(
        &store,
        &bookclerk_control_plane::EnrollmentActor::User { user_id: member.id },
        member.id,
        "",
        None,
    )
    .await
    .unwrap();
    let body = json!({
        "link_id": minted.link.link_id,
        "sig": invite_sig(&minted, 4, 5, "1.0.0"),
        "sign_pk": key(4),
        "box_pk": box_key(5),
        "software_version": "1.0.0",
    });

    // A LAN peer over plain HTTP is refused before the link is read.
    let lan = enroll_route(&state, "192.168.1.20:5000", "0.0.0.0:8787");
    let (status, refused) = send(&lan, "POST", "/api/node/v1/enroll", body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "transport_insecure");
    assert_eq!(refused["reason"], "plain_http");
    // Spoofed forwarding headers from that peer change nothing.
    let request = Request::builder()
        .method("POST")
        .uri("/api/node/v1/enroll")
        .header("content-type", "application/json")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-for", "127.0.0.1")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = lan.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let local = enroll_route(&state, "127.0.0.1:5000", "127.0.0.1:8787");
    let (status, enrolled) = send(&local, "POST", "/api/node/v1/enroll", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let node_id = enrolled["node_id"].as_str().unwrap();
    let node = bookclerk_control_plane::load_node(&store, node_id)
        .await
        .unwrap();
    assert_eq!(node.kind, bookclerk_control_plane::NodeKind::Branch);
    assert_eq!(node.owner_user_id, Some(member.id));

    // Single use: different keys are refused with one generic answer.
    let mut reuse = body.clone();
    reuse["sign_pk"] = json!(key(9));
    reuse["sig"] = json!(invite_sig(&minted, 9, 5, "1.0.0"));
    let (status, again) = send(&local, "POST", "/api/node/v1/enroll", reuse).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{again}");
    assert_eq!(again["error"], "enrollment_refused");
    let (status, _) = send(
        &local,
        "POST",
        "/api/node/v1/enroll",
        json!({ "link_id": "x", "sig": "y", "sign_pk": "z", "box_pk": "w", "extra": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

pub(super) async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Invite routes for one caller, as the daemon mounts them.
pub(super) fn invite_routes(state: &Arc<crate::api::AppState>, caller: UserCaller) -> axum::Router {
    axum::Router::new()
        .route(
            "/api/config/node-invites",
            get(super::get_node_invites).post(super::post_node_invite),
        )
        .route(
            "/api/config/node-invites/{id}",
            delete(super::delete_node_invite),
        )
        .route(
            "/api/config/node-credentials/{node_id}",
            delete(super::delete_node_credential),
        )
        .route(
            "/api/config/branches/confirm",
            axum::routing::post(super::post_branch_confirm),
        )
        .layer(axum::Extension(caller))
        .with_state(Arc::clone(state))
}

/// A bootstrapped single-node library and its daemon state, with this
/// daemon's hooks ([`bookclerkd_core::test_support::test_state`]).
pub(crate) async fn test_state(
    files: &tempfile::TempDir,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    test_state_with(files, "").await
}

/// [`test_state`] with `config_toml` as the daemon's `config.toml`.
pub(crate) async fn test_state_with(
    files: &tempfile::TempDir,
    config_toml: &str,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    let (state, store) = bookclerkd_core::test_support::test_state_with(files, config_toml).await;
    crate::daemon_hooks::install(&state);
    (state, store)
}

#[tokio::test]
async fn a_member_mints_invites_for_themselves_only() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = test_state(&files).await;
    let member = store
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let other = store
        .create_user(bookclerk_library::UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let as_member = invite_routes(&state, UserCaller::User { user_id: member.id });
    let operator = invite_routes(&state, UserCaller::Operator);

    let (status, minted) = send(
        &as_member,
        "POST",
        "/api/config/node-invites",
        json!({ "label": "desk" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    assert_eq!(minted["link"]["for_user_id"], member.id);
    let url = minted["url"].as_str().unwrap().to_string();
    let link_id = minted["link"]["link_id"].as_str().unwrap().to_string();
    assert!(
        url.contains(&format!("/enroll#bcn1.{link_id}.")),
        "secret travels in the fragment: {url}"
    );
    assert!(minted["link"].get("token_hash").is_none());

    let (status, refused) = send(
        &as_member,
        "POST",
        "/api/config/node-invites",
        json!({ "user_id": other.id }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let (status, _) = send(&operator, "POST", "/api/config/node-invites", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, for_other) = send(
        &operator,
        "POST",
        "/api/config/node-invites",
        json!({ "user_id": other.id, "ttl_secs": 3600 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{for_other}");

    // Each user lists only their own links; listings never carry the secret.
    let secret = &url[url.rfind('.').unwrap() + 1..];
    let (_, listed) = send(&as_member, "GET", "/api/config/node-invites", Value::Null).await;
    assert_eq!(listed["links"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains(secret));
    let (_, all) = send(&operator, "GET", "/api/config/node-invites", Value::Null).await;
    assert_eq!(all["links"].as_array().unwrap().len(), 2);
    // `?mine=true` narrows to the caller's own (none for the operator).
    let (_, own) = send(
        &as_member,
        "GET",
        "/api/config/node-invites?mine=true",
        Value::Null,
    )
    .await;
    assert_eq!(own["links"].as_array().unwrap().len(), 1);
    let (_, none) = send(
        &operator,
        "GET",
        "/api/config/node-invites?mine=true",
        Value::Null,
    )
    .await;
    assert_eq!(none["links"].as_array().unwrap().len(), 0);

    let other_id = for_other["link"]["link_id"].as_str().unwrap();
    let (status, _) = send(
        &as_member,
        "DELETE",
        &format!("/api/config/node-invites/{other_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, revoked) = send(
        &as_member,
        "DELETE",
        &format!("/api/config/node-invites/{link_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{revoked}");
    assert_eq!(revoked["link"]["state"], "revoked");
}

#[tokio::test]
async fn self_signed_invites_refuse_to_mint_without_a_pin() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = test_state_with(
        &files,
        "[integrations]\npublic_origin = \"https://owner.example:8443\"\n\n[daemon.node_api]\nmode = \"self_signed\"\ntls_listen = \"127.0.0.1:0\"\n",
    )
    .await;
    let member = store
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let operator = invite_routes(&state, UserCaller::Operator);

    // No certificate yet: refused, and no unpinned link is left behind.
    let (status, refused) = send(
        &operator,
        "POST",
        "/api/config/node-invites",
        json!({ "user_id": member.id }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "node_api_pin_unavailable");
    let (_, listed) = send(&operator, "GET", "/api/config/node-invites", Value::Null).await;
    assert!(listed["links"].as_array().unwrap().is_empty(), "{listed}");

    // Once the pin exists, every link carries it.
    let dir = files
        .path()
        .join(bookclerk_config::NODE_API_SELF_SIGNED_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let pin = "A".repeat(43);
    std::fs::write(dir.join(bookclerk_config::NODE_API_SPKI_PIN_FILE), &pin).unwrap();
    let (status, minted) = send(
        &operator,
        "POST",
        "/api/config/node-invites",
        json!({ "user_id": member.id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    assert!(
        minted["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!(".{pin}")),
        "{minted}"
    );
}

#[tokio::test]
async fn a_user_revokes_only_the_hosts_they_own() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = test_state(&files).await;
    let member = store
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let other = store
        .create_user(bookclerk_library::UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let minted = bookclerk_control_plane::mint_enrollment_link(
        &store,
        &bookclerk_control_plane::EnrollmentActor::User { user_id: member.id },
        member.id,
        "",
        None,
    )
    .await
    .unwrap();
    let local = enroll_route(&state, "127.0.0.1:5000", "127.0.0.1:8787");
    let (status, enrolled) = send(
        &local,
        "POST",
        "/api/node/v1/enroll",
        json!({
            "link_id": minted.link.link_id,
            "sig": invite_sig(&minted, 4, 5, ""),
            "sign_pk": key(4),
            "box_pk": box_key(5),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enrolled}");
    let uri = format!(
        "/api/config/node-credentials/{}",
        enrolled["node_id"].as_str().unwrap()
    );

    let as_other = invite_routes(&state, UserCaller::User { user_id: other.id });
    let (status, _) = send(&as_other, "DELETE", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let as_member = invite_routes(&state, UserCaller::User { user_id: member.id });
    let (status, revoked) = send(&as_member, "DELETE", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{revoked}");
    assert!(revoked["credential"]["revoked_at"].is_string(), "{revoked}");
    assert!(revoked["credential"].get("sign_public_key").is_none());
}

#[tokio::test]
async fn only_the_operator_or_an_owner_toggles_branch_enrollment() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = test_state(&files).await;
    let owner = store
        .create_user(bookclerk_library::UserRole::Owner, Some("Avery"), None)
        .await
        .unwrap();
    let member = store
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    let routes = |caller| {
        axum::Router::new()
            .route(
                "/api/config/branch-enrollment",
                get(super::get_branch_enrollment).put(super::put_branch_enrollment),
            )
            .layer(axum::Extension(caller))
            .with_state(Arc::clone(&state))
    };
    let as_owner = routes(UserCaller::User { user_id: owner.id });
    let as_member = routes(UserCaller::User { user_id: member.id });
    let operator = routes(UserCaller::Operator);
    let uri = "/api/config/branch-enrollment";

    let (status, read) = send(&as_member, "GET", uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read, json!({ "enabled": true, "revision": null }));

    let (status, refused) = send(&as_member, "PUT", uri, json!({ "enabled": false })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    let (status, off) = send(&as_owner, "PUT", uri, json!({ "enabled": false })).await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert_eq!(off["enabled"], false);
    let (_, read) = send(&as_member, "GET", uri, Value::Null).await;
    assert_eq!(read["enabled"], false);

    // The switch now refuses new links.
    let invites = invite_routes(&state, UserCaller::User { user_id: member.id });
    let (status, _) = send(&invites, "POST", "/api/config/node-invites", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, on) = send(&operator, "PUT", uri, json!({ "enabled": true })).await;
    assert_eq!(status, StatusCode::OK, "{on}");
    assert_eq!(on["enabled"], true);
}
