use super::*;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use bookclerk_config::Paths;
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, portal_cookie_for};

/// 1×1 PNG so decode tests do not depend on an image crate.
fn tiny_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x05, 0xfe, 0xd4, 0xef, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

#[test]
fn sniff_avatar_recognizes_png_magic() {
    let png = tiny_png();
    assert_eq!(sniff_avatar(&png).map(|k| k.ext), Some("png"));
    assert!(sniff_avatar(b"not-an-image").is_none());
}

/// Outside target bytes must survive remove + atomic replace of a leaf symlink.
#[cfg(unix)]
#[test]
fn remove_and_replace_leave_outside_symlink_target_intact() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let files = tmp.path();
    let avatars = files.join("avatars");
    std::fs::create_dir_all(&avatars).expect("avatars");
    let outside = tmp.path().join("outside.png");
    std::fs::write(&outside, b"victim-bytes").expect("outside");
    let link = avatars.join("7.png");
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");

    remove_avatar(files, 7);
    assert!(
        !link
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink()),
        "remove_avatar must unlink the leaf entry"
    );
    assert_eq!(
        std::fs::read(&outside).expect("outside after remove"),
        b"victim-bytes"
    );

    // Re-plant the escape and prove atomic replace does not truncate outside.
    std::os::unix::fs::symlink(&outside, &link).expect("re-symlink");
    let dir = avatars.canonicalize().expect("avatars canon");
    let dest = dir.join("7.png");
    let png = tiny_png();
    write_avatar_atomic(&dir, &dest, &png).expect("atomic write");
    assert_eq!(
        std::fs::read(&outside).expect("outside after write"),
        b"victim-bytes",
        "write must not follow the leaf symlink"
    );
    assert!(dest.is_file(), "dest must be a regular file after replace");
    assert!(!dest
        .symlink_metadata()
        .expect("dest meta")
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read(&dest).expect("new avatar"), png);
}

/// Dangling outside link: remove/replace must not create the missing target.
#[cfg(unix)]
#[test]
fn remove_and_replace_refuse_dangling_outside_link() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let files = tmp.path();
    let avatars = files.join("avatars");
    std::fs::create_dir_all(&avatars).expect("avatars");
    let missing = tmp.path().join("missing-outside.png");
    let link = avatars.join("7.png");
    std::os::unix::fs::symlink(&missing, &link).expect("dangling symlink");

    remove_avatar(files, 7);
    assert!(!link.exists() && link.symlink_metadata().is_err());
    assert!(!missing.exists(), "remove must not create dangling target");

    std::os::unix::fs::symlink(&missing, &link).expect("re-symlink");
    let dir = avatars.canonicalize().expect("avatars canon");
    let dest = dir.join("7.png");
    let png = tiny_png();
    write_avatar_atomic(&dir, &dest, &png).expect("atomic write");
    assert!(!missing.exists(), "write must not create dangling target");
    assert_eq!(std::fs::read(&dest).expect("new avatar"), png);
}

/// Cross-user link: deleting/replacing user 7 must not delete user 8's bytes.
#[cfg(unix)]
#[test]
fn remove_and_replace_leave_peer_avatar_intact() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let files = tmp.path();
    let avatars = files.join("avatars");
    std::fs::create_dir_all(&avatars).expect("avatars");
    let peer = avatars.join("8.png");
    std::fs::write(&peer, b"user-8-bytes").expect("peer");
    let link = avatars.join("7.png");
    std::os::unix::fs::symlink(&peer, &link).expect("cross-user symlink");

    remove_avatar(files, 7);
    assert!(link.symlink_metadata().is_err(), "user 7 link removed");
    assert_eq!(
        std::fs::read(&peer).expect("peer after remove"),
        b"user-8-bytes"
    );

    std::os::unix::fs::symlink(&peer, &link).expect("re-symlink");
    let dir = avatars.canonicalize().expect("avatars canon");
    let dest = dir.join("7.png");
    let png = tiny_png();
    write_avatar_atomic(&dir, &dest, &png).expect("atomic write");
    assert_eq!(
        std::fs::read(&peer).expect("peer after write"),
        b"user-8-bytes"
    );
    assert_eq!(std::fs::read(&dest).expect("user 7 avatar"), png);
}

#[tokio::test]
async fn member_can_patch_own_profile() {
    let (_state, app, library) = phase2_harness("op-token-profile").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(
                    r#"{"display_name":"Alex","email":"alex@example.com"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("Alex"));
    assert!(body.contains("alex@example.com"));
    assert!(body.contains("6db61e6dcbcf2390e4a46af426f26a133a3bee45021422fc7ae86e9136f14110"));
    assert!(!body.contains("User #"));
}

#[tokio::test]
async fn profile_patch_omits_email_and_gravatar_when_unset() {
    let (_state, app, library) = phase2_harness("op-token-profile-no-email").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"avatar_source":"monogram"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    // The user object matches `/me`: unset fields are omitted, not `null`.
    assert!(!body.contains("\"email\""), "{body}");
    assert!(!body.contains("gravatar_hash"), "{body}");
    assert!(body.contains("\"avatar_source\":\"monogram\""));
}

#[tokio::test]
async fn member_can_set_avatar_source() {
    let (_state, app, library) = phase2_harness("op-token-profile-avatar-src").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"avatar_source":"monogram"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("\"avatar_source\":\"monogram\""));
}

#[tokio::test]
async fn incomplete_email_is_rejected() {
    let (_state, app, library) = phase2_harness("op-token-profile-bad-email").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"email":"alex.doe@gmail"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn duplicate_email_is_conflict() {
    let (_state, app, library) = phase2_harness("op-token-profile-email").await;
    let owner = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap();
    library
        .set_user_email(owner.user_id.unwrap(), Some("taken@example.com"))
        .await
        .unwrap();
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"email":"taken@example.com"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn impersonation_cannot_patch_profile() {
    let (state, app, library) = phase2_harness("op-token-profile-imp").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let user_id = member.user_id.expect("bridged");
    let op_cookie = crate::auth::operator_session_cookie(&state).await;
    let imp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/impersonate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(format!(r#"{{"user_id":{user_id}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(imp.status(), StatusCode::OK);
    let denied = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(r#"{"display_name":"Nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn operator_only_cannot_patch_profile() {
    let (state, app, _library) = phase2_harness("op-token-profile-op").await;
    let op_cookie = crate::auth::operator_session_cookie(&state).await;
    let denied = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/auth/profile")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(r#"{"display_name":"Nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn avatar_put_get_delete() {
    let (state, app, library) = phase2_harness("op-token-profile-av").await;
    let tmp = tempfile::tempdir().expect("tmp");
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(tmp.path().to_path_buf()));
    }
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let user_id = member.user_id.expect("bridged");

    let put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/profile/avatar")
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::COOKIE, &cookie)
                .body(Body::from(tiny_png()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put.status(), StatusCode::OK,);

    let get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/users/{user_id}/avatar"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    assert_eq!(
        get.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    let png = get.into_body().collect().await.unwrap().to_bytes();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

    let del = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/auth/profile/avatar")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::OK);

    let missing = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/users/{user_id}/avatar"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

/// Sends `method` to the catalog-listing route with `cookie` and
/// returns the status and body.
async fn catalog_listing(
    app: &axum::Router,
    method: &str,
    cookie: Option<&str>,
    body: &str,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri("/api/auth/profile/catalog-listing")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let res = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn a_member_can_keep_their_books_out_of_catalog_answers() {
    let (_state, app, library) = phase2_harness("op-token-catalog-listing").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    assert_eq!(
        catalog_listing(&app, "GET", None, "").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        catalog_listing(&app, "GET", Some(&cookie), "").await,
        (
            StatusCode::OK,
            r#"{"listed":true,"libraries":0,"always_listed":false}"#.to_string()
        ),
        "listed by default"
    );
    assert_eq!(
        catalog_listing(&app, "PUT", Some(&cookie), r#"{"listed":false}"#).await,
        (
            StatusCode::OK,
            r#"{"listed":false,"libraries":0,"always_listed":false}"#.to_string()
        )
    );
    assert_eq!(
        catalog_listing(&app, "GET", Some(&cookie), "").await,
        (
            StatusCode::OK,
            r#"{"listed":false,"libraries":0,"always_listed":false}"#.to_string()
        )
    );
    assert_eq!(
        catalog_listing(&app, "PUT", Some(&cookie), r#"{"listed":true}"#).await,
        (
            StatusCode::OK,
            r#"{"listed":true,"libraries":0,"always_listed":false}"#.to_string()
        )
    );
    assert_eq!(
        catalog_listing(&app, "GET", Some(&cookie), "").await.1,
        r#"{"listed":true,"libraries":0,"always_listed":false}"#
    );

    // An Owner's books are always listed, whatever the stored choice.
    let user_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    library
        .set_user_role(user_id, bookclerk_library::UserRole::Owner)
        .await
        .unwrap();
    assert_eq!(
        catalog_listing(&app, "GET", Some(&cookie), "").await.1,
        r#"{"listed":true,"libraries":0,"always_listed":true}"#
    );
}
