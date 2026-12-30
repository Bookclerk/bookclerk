//! Tests for [`super`] and the recovery start route, driven through the
//! router.

use axum::http::{header, StatusCode};
use bookclerk_library::notifications::{parse_recovery_cancel, AccountMailKind};
use bookclerk_library::{LibraryStore, NotifyQueueLimits, UserRole};
use bookclerk_plugin_abi::notifications::{SentMessage, WholeState};
use chrono::{Duration, Utc};

/// The operator token of these tests.
const TOKEN: &str = "op-token-recovery";

/// Room for every message these tests queue.
const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
    max_pending: 1_000,
    max_attempts: 3,
};

/// A reply: status and the JSON body.
type Reply = (StatusCode, serde_json::Value);

/// Sends `method uri` with an optional JSON `body` and session `cookie`.
async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<&str>,
    cookie: Option<&str>,
) -> Reply {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder().method(method).uri(uri);
    if let Some(cookie) = cookie {
        // A signed-in browser's writes come from the library's own origin.
        request = request
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, "https://library.example");
    }
    let body = match body {
        Some(body) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            axum::body::Body::from(body.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// Sets account mail up with a delivered test, which turns self-service
/// reset on; answers the instance and the files directory to keep alive.
async fn turn_on(
    state: &crate::api::AppState,
    library: &LibraryStore,
) -> (String, tempfile::TempDir) {
    let (instance, files) = crate::account_mail::tests::install_mail_notifier(state, library).await;
    library
        .set_account_mail_instance(Some(&instance))
        .await
        .expect("chosen");
    state.config.write().await.integrations.public_origin = Some("https://library.example".into());
    let tester = library
        .create_user_with_profile(UserRole::Member, Some("Ops"), None, None, None)
        .await
        .expect("tester");
    let mail = library
        .queue_account_mail(
            AccountMailKind::Test,
            tester.id,
            "ops@example.com",
            &instance,
            LIMITS,
        )
        .await
        .expect("test mail");
    assert!(library
        .record_account_mail_sent(&mail, &SentMessage::whole(WholeState::Accepted), None)
        .await
        .expect("delivered")
        .is_some());
    (instance, files)
}

/// A user of `role` with `email` verified and a passkey; answers their id.
async fn patron(library: &LibraryStore, role: UserRole, email: &str) -> i64 {
    let user = library
        .create_user_with_profile(role, Some("Pat"), None, Some(email), None)
        .await
        .expect("user");
    assert!(library
        .verify_user_email_if(user.id, email)
        .await
        .expect("verified"));
    library
        .insert_webauthn_credential(user.id, &format!("cred-{}", user.id), "{}", None)
        .await
        .expect("passkey");
    user.id
}

/// A portal session cookie for `user_id`.
async fn cookie(library: &LibraryStore, user_id: i64) -> String {
    let identity = library
        .ensure_local_portal_identity(user_id, Some("Pat"))
        .await
        .expect("identity");
    let raw = uuid::Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &bookclerk_library::hash_token(&raw),
            identity.id,
            Utc::now() + Duration::hours(12),
        )
        .await
        .expect("session");
    format!("{}={raw}", crate::auth::PORTAL_SESSION_COOKIE)
}

/// A reset link for `user_id` at `email`; answers the raw token.
async fn link(library: &LibraryStore, user_id: i64, email: &str) -> String {
    library
        .mint_password_reset(user_id, email, None)
        .await
        .expect("mint")
        .expect("minted")
        .expose()
        .to_string()
}

/// Starts a recovery for `user_id` through the route; answers the body.
async fn start(app: &axum::Router, library: &LibraryStore, user_id: i64, email: &str) -> Reply {
    let token = link(library, user_id, email).await;
    send(
        app,
        "POST",
        "/api/auth/password-reset/recovery",
        Some(&format!(
            r#"{{"token":"{token}","password":"{}"}}"#,
            recovered_password()
        )),
        None,
    )
    .await
}

/// Whether a message of `kind` was queued for `user_id`.
async fn mailed(library: &LibraryStore, user_id: i64, kind: AccountMailKind) -> bool {
    library
        .last_account_mail_at(user_id, kind)
        .await
        .expect("read")
        .is_some()
}

#[tokio::test]
async fn a_member_starts_a_delayed_recovery_from_a_reset_link() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let user = patron(&library, UserRole::Member, "pat@example.com").await;
    let owner = patron(&library, UserRole::Owner, "own@example.com").await;
    let token = link(&library, user, "pat@example.com").await;
    let check = format!(r#"{{"token":"{token}"}}"#);
    let (status, json) = send(
        &app,
        "POST",
        "/api/auth/password-reset/check",
        Some(&check),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["second_factor"], "passkey");
    assert_eq!(json["recovery_code"], false);
    assert_eq!(json["recovery_delay_days"], 3);

    let before = Utc::now();
    let (status, json) = send(
        &app,
        "POST",
        "/api/auth/password-reset/recovery",
        Some(&format!(
            r#"{{"token":"{token}","password":"{}"}}"#,
            recovered_password()
        )),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{json}");
    let completes: chrono::DateTime<Utc> =
        serde_json::from_value(json["completes_at"].clone()).expect("a time");
    assert!(completes >= before + Duration::days(3) - Duration::seconds(5));
    // The link is used up, the account unchanged, and the patron told.
    let (status, json) = send(
        &app,
        "POST",
        "/api/auth/password-reset/check",
        Some(&check),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"], "invalid_link");
    assert_eq!(library.count_webauthn_credentials(user).await.unwrap(), 1);
    assert!(mailed(&library, user, AccountMailKind::RecoveryStarted).await);
    // A Member's recovery does not alert the Owners.
    assert!(!mailed(&library, owner, AccountMailKind::RecoveryAlert).await);

    // An account without a second factor finishes a plain reset instead.
    let plain = library
        .create_user_with_profile(UserRole::Member, None, None, Some("kim@example.com"), None)
        .await
        .expect("user")
        .id;
    assert!(library
        .verify_user_email_if(plain, "kim@example.com")
        .await
        .unwrap());
    let (status, json) = start(&app, &library, plain, "kim@example.com").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    assert_eq!(json["error"], "bad_request");
}

#[tokio::test]
async fn an_administrators_recovery_alerts_the_other_owners_and_waits_a_week() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let admin = patron(&library, UserRole::Administrator, "ada@example.com").await;
    let owner = patron(&library, UserRole::Owner, "own@example.com").await;
    let unverified = library
        .create_user_with_profile(UserRole::Owner, None, None, Some("uv@example.com"), None)
        .await
        .expect("owner")
        .id;
    let before = Utc::now();
    let (status, json) = start(&app, &library, admin, "ada@example.com").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{json}");
    let completes: chrono::DateTime<Utc> =
        serde_json::from_value(json["completes_at"].clone()).expect("a time");
    assert!(completes >= before + Duration::days(7) - Duration::seconds(5));
    assert!(mailed(&library, owner, AccountMailKind::RecoveryAlert).await);
    assert!(!mailed(&library, unverified, AccountMailKind::RecoveryAlert).await);
    assert!(!mailed(&library, admin, AccountMailKind::RecoveryAlert).await);
}

#[tokio::test]
async fn a_cancel_link_cancels_and_answers_alike() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let user = patron(&library, UserRole::Member, "pat@example.com").await;
    let (status, _) = start(&app, &library, user, "pat@example.com").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let raw = library
        .mint_recovery_cancel(user, "pat@example.com", None)
        .await
        .unwrap()
        .expect("minted");
    let uri = "/api/auth/recovery/cancel";

    let (status, json) = send(&app, "POST", uri, Some(r#"{"token":"short"}"#), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"], "bad_request");
    let unknown = format!(r#"{{"token":"{}"}}"#, "a".repeat(64));
    let (status, unknown_json) = send(&app, "POST", uri, Some(&unknown), None).await;
    assert_eq!(status, StatusCode::OK);
    let real = format!(r#"{{"token":"{}"}}"#, raw.expose());
    let (status, real_json) = send(&app, "POST", uri, Some(&real), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unknown_json, real_json, "the answer says nothing");
    assert!(library.recovery_request(user).await.unwrap().is_none());
    // Spent with its recovery.
    assert!(parse_recovery_cancel(real.as_bytes()).is_ok());
    assert_eq!(
        library
            .cancel_recovery_by_link(&parse_recovery_cancel(real.as_bytes()).unwrap())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn administrators_approve_and_refuse_under_the_provisioning_rules() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let member = patron(&library, UserRole::Member, "pat@example.com").await;
    let other_admin = patron(&library, UserRole::Administrator, "bo@example.com").await;
    let admin = patron(&library, UserRole::Administrator, "ada@example.com").await;
    let owner = patron(&library, UserRole::Owner, "own@example.com").await;
    let admin_cookie = cookie(&library, admin).await;
    let owner_cookie = cookie(&library, owner).await;
    let member_cookie = cookie(&library, member).await;

    let any_time = "?started_at=2026-11-26T09:30:00Z";
    let (status, json) = send(
        &app,
        "POST",
        &format!("/api/users/{member}/recovery/approve{any_time}"),
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["error"], "no_recovery");

    for (user, email) in [(member, "pat@example.com"), (other_admin, "bo@example.com")] {
        let (status, _) = start(&app, &library, user, email).await;
        assert_eq!(status, StatusCode::ACCEPTED);
    }

    // The list shows both; an Administrator may act only on the Member.
    let (status, json) = send(
        &app,
        "GET",
        "/api/users/recoveries",
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let page = json["recoveries"].as_array().expect("page").clone();
    let find = |id: i64| {
        page.iter()
            .find(|r| r["user_id"] == id)
            .cloned()
            .expect("listed")
    };
    assert_eq!(find(member)["actionable"], true);
    assert_eq!(find(other_admin)["actionable"], false);
    // The approve and refuse routes name the recovery reviewed by the
    // `started_at` the list showed.
    let reviewed = |id: i64| {
        format!(
            "?started_at={}",
            find(id)["started_at"].as_str().expect("a time")
        )
    };
    let (member_q, other_q) = (reviewed(member), reviewed(other_admin));
    let (status, _) = send(
        &app,
        "GET",
        "/api/users/recoveries",
        None,
        Some(&member_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/users/{other_admin}/recovery/approve{other_q}"),
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Another recovery than the one reviewed is left alone.
    let (status, json) = send(
        &app,
        "POST",
        &format!("/api/users/{member}/recovery/approve{any_time}"),
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"], "recovery_changed");
    let (status, json) = send(
        &app,
        "DELETE",
        &format!("/api/users/{member}/recovery{any_time}"),
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert!(library.recovery_request(member).await.unwrap().is_some());
    let (status, json) = send(
        &app,
        "POST",
        &format!("/api/users/{member}/recovery/approve{member_q}"),
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(library.count_webauthn_credentials(member).await.unwrap(), 0);
    assert!(library
        .get_user_password_hash(member)
        .await
        .unwrap()
        .is_some_and(
            |hash| bookclerk_library::verify_password(&recovered_password(), &hash).unwrap()
        ));
    assert!(mailed(&library, member, AccountMailKind::RecoveryCompleted).await);

    // An Owner refuses the Administrator's; nothing about it changes.
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/users/{other_admin}/recovery{other_q}"),
        None,
        Some(&owner_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(library
        .recovery_request(other_admin)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        library
            .count_webauthn_credentials(other_admin)
            .await
            .unwrap(),
        1
    );
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/users/{other_admin}/recovery{other_q}"),
        None,
        Some(&owner_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // With member management off, an Administrator still sees the list
    // but may act on nothing in it.
    let second = patron(&library, UserRole::Member, "lou@example.com").await;
    let (status, _) = start(&app, &library, second, "lou@example.com").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    bookclerk_control_plane::set_admin_control_overrides(
        &library,
        admin,
        bookclerk_control_plane::AdminControlOverrides {
            manage_members: Some(false),
            ..Default::default()
        },
    )
    .await
    .expect("switch off");
    let (status, json) = send(
        &app,
        "GET",
        "/api/users/recoveries",
        None,
        Some(&admin_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["recoveries"][0]["user_id"], second);
    assert_eq!(json["recoveries"][0]["actionable"], false);
}

#[tokio::test]
async fn owners_set_the_policy_and_a_switched_off_wait_needs_an_approval() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let owner = patron(&library, UserRole::Owner, "own@example.com").await;
    let admin = patron(&library, UserRole::Administrator, "ada@example.com").await;
    let member = patron(&library, UserRole::Member, "pat@example.com").await;
    let owner_cookie = cookie(&library, owner).await;
    let admin_cookie = cookie(&library, admin).await;
    let uri = "/api/auth/recovery-policy";

    let (status, json) = send(&app, "GET", uri, None, Some(&owner_cookie)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(
        json,
        serde_json::json!({"member_delay_days": 3, "administrator_delay_days": 7})
    );
    let off = r#"{"member_delay_days":0,"administrator_delay_days":14}"#;
    let (status, _) = send(&app, "PUT", uri, Some(off), Some(&admin_cookie)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, json) = send(
        &app,
        "PUT",
        uri,
        Some(r#"{"member_delay_days":91,"administrator_delay_days":7}"#),
        Some(&owner_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    let (status, json) = send(&app, "PUT", uri, Some(off), Some(&owner_cookie)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["administrator_delay_days"], 14);

    let token = link(&library, member, "pat@example.com").await;
    let (_, json) = send(
        &app,
        "POST",
        "/api/auth/password-reset/check",
        Some(&format!(r#"{{"token":"{token}"}}"#)),
        None,
    )
    .await;
    assert!(json["recovery_delay_days"].is_null(), "{json}");
    let (status, json) = start(&app, &library, member, "pat@example.com").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(json["completes_at"].is_null(), "{json}");
    // However long it waits, the sweep does not complete it.
    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    assert!(library.recovery_request(member).await.unwrap().is_some());
}

#[tokio::test]
async fn the_sweep_completes_due_recoveries_and_a_sign_in_cancels_one() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let due = patron(&library, UserRole::Member, "pat@example.com").await;
    let signer = patron(&library, UserRole::Member, "sig@example.com").await;
    let past = Utc::now() - Duration::minutes(1);
    for (user, email) in [(due, "pat@example.com"), (signer, "sig@example.com")] {
        let token = link(&library, user, email).await;
        let token = bookclerk_library::notifications::parse_password_reset_link(
            format!(r#"{{"token":"{token}"}}"#).as_bytes(),
        )
        .unwrap();
        let hash = bookclerk_library::hash_password(&recovered_password()).unwrap();
        assert!(library
            .start_recovery(&token, user, UserRole::Member, &hash, Some(past), past)
            .await
            .unwrap());
    }

    // Signing in cancels the second one before the sweep runs.
    let signer_user = library.get_user(signer).await.unwrap().unwrap();
    let response = crate::auth::issue_portal_session(
        &state,
        &library,
        &signer_user,
        &axum::http::HeaderMap::new(),
        "passkey_login",
    )
    .await
    .expect("signed in");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(library.recovery_request(signer).await.unwrap().is_none());

    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    assert!(library.recovery_request(due).await.unwrap().is_none());
    assert_eq!(library.count_webauthn_credentials(due).await.unwrap(), 0);
    assert!(mailed(&library, due, AccountMailKind::RecoveryCompleted).await);
    assert_eq!(library.count_webauthn_credentials(signer).await.unwrap(), 1);
    assert!(!mailed(&library, signer, AccountMailKind::RecoveryCompleted).await);
    let _ = app;
}

/// A completed recovery whose notice was never queued (the process
/// stopped, or the queue failed, after the completion committed) still
/// gets its notice: the completion recorded it as owed, and the sweep
/// sends it once.
#[tokio::test]
async fn the_sweep_sends_a_completed_notice_left_owed() {
    let (state, _app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let user = patron(&library, UserRole::Member, "pat@example.com").await;
    let token = link(&library, user, "pat@example.com").await;
    let token = bookclerk_library::notifications::parse_password_reset_link(
        format!(r#"{{"token":"{token}"}}"#).as_bytes(),
    )
    .unwrap();
    let past = Utc::now() - Duration::minutes(1);
    let hash = bookclerk_library::hash_password(&recovered_password()).unwrap();
    assert!(library
        .start_recovery(&token, user, UserRole::Member, &hash, Some(past), past)
        .await
        .unwrap());
    // Completed outside the sweep and the route, so nothing queued the
    // notice.
    let done = library
        .complete_recovery(
            user,
            &bookclerk_library::RecoveryCompletion::Delay,
            Utc::now(),
        )
        .await
        .unwrap()
        .expect("completed");
    assert!(!mailed(&library, user, AccountMailKind::RecoveryCompleted).await);
    assert_eq!(
        library.owed_recovery_notices(Utc::now(), 10).await.unwrap(),
        vec![done.notice]
    );

    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    assert!(mailed(&library, user, AccountMailKind::RecoveryCompleted).await);
    assert!(library
        .owed_recovery_notices(Utc::now(), 10)
        .await
        .unwrap()
        .is_empty());
    let sent = library
        .last_account_mail_at(user, AccountMailKind::RecoveryCompleted)
        .await
        .unwrap();
    // Sent once: the next sweep finds nothing owed.
    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    assert_eq!(
        library
            .last_account_mail_at(user, AccountMailKind::RecoveryCompleted)
            .await
            .unwrap(),
        sent
    );
}

#[tokio::test]
async fn the_sweep_mails_a_notice_a_day() {
    let (state, _app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (_instance, _files) = turn_on(&state, &library).await;
    let user = patron(&library, UserRole::Member, "pat@example.com").await;
    let token = link(&library, user, "pat@example.com").await;
    let token = bookclerk_library::notifications::parse_password_reset_link(
        format!(r#"{{"token":"{token}"}}"#).as_bytes(),
    )
    .unwrap();
    let now = Utc::now();
    assert!(library
        .start_recovery(
            &token,
            user,
            UserRole::Member,
            "hash",
            Some(now + Duration::days(3)),
            now
        )
        .await
        .unwrap());
    // Started outside the route, so no notice went yet: the sweep sends
    // the first, and not a second the same day.
    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    let first = library
        .last_account_mail_at(user, AccountMailKind::RecoveryStarted)
        .await
        .unwrap()
        .expect("a notice");
    crate::recovery::sweep_once(&state, &library, 100)
        .await
        .expect("swept");
    assert_eq!(
        library
            .last_account_mail_at(user, AccountMailKind::RecoveryStarted)
            .await
            .unwrap(),
        Some(first)
    );
    assert!(library
        .recoveries_due_a_notice(now + Duration::hours(25), 10)
        .await
        .unwrap()
        .iter()
        .any(|request| request.user_id == user));
}

/// The password every recovery in this file sets: random per test run and
/// fixed within it, so the tests carry no fixed credential.
fn recovered_password() -> String {
    static PASSWORD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PASSWORD
        .get_or_init(|| uuid::Uuid::new_v4().to_string())
        .clone()
}
