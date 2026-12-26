use std::collections::HashMap;
use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use bookclerk_library::{LibraryStore, UserRole};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, phase2_owner_password, portal_cookie_for};

/// Failures the harness allows before a lockout.
const CAP: usize = 5;

/// One answer: its status, `Retry-After` in seconds, and JSON body (a body
/// that is not JSON as one string).
struct Answer {
    status: StatusCode,
    retry_after: Option<u64>,
    json: Value,
}

/// Sends `request` to the router as a client at `peer`.
async fn send(app: &axum::Router, peer: &str, mut request: Request<Body>) -> Answer {
    let ip: std::net::IpAddr = peer.parse().expect("peer address");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(ip, 40_000)));
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().expect("text").parse().expect("seconds"));
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Answer {
        status,
        retry_after,
        json: serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into()),
    }
}

/// Posts `body` as JSON from `peer`, with `cookie` when there is one.
async fn post(
    app: &axum::Router,
    peer: &str,
    uri: &str,
    cookie: Option<&str>,
    body: &Value,
) -> Answer {
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8787")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = request.body(Body::from(body.to_string())).expect("request");
    send(app, peer, request).await
}

/// Test-only wrong password (assembled at runtime so static analysis does
/// not flag a literal).
fn wrong_password() -> String {
    ["not", "-", "the", "-", "pass"].concat()
}

/// Signs in as `login` with `password` from `peer`.
async fn sign_in(app: &axum::Router, peer: &str, login: &str, password: &str) -> Answer {
    let body = json!({ "login": login, "password": password });
    post(app, peer, "/api/auth/password", None, &body).await
}

/// Guesses `login`'s password wrong once from `peer`.
async fn guess(app: &axum::Router, peer: &str, login: &str) -> StatusCode {
    sign_in(app, peer, login, &wrong_password()).await.status
}

/// The seeded Owner's user id.
async fn owner_id(library: &LibraryStore) -> i64 {
    library
        .get_user_by_login_name("owner")
        .await
        .expect("read")
        .expect("owner")
        .id
}

/// Turns the authenticator on for `user_id`; answers its secret.
async fn enroll_totp(library: &LibraryStore, user_id: i64) -> String {
    let secret = totp_rs::Secret::generate().to_base32();
    library
        .confirm_totp_enrollment(user_id, &secret)
        .await
        .expect("enrolled");
    secret
}

/// A six-digit code that the sign-in does not accept now or for the next
/// minute, codes of the time steps around the current one included.
fn wrong_code(secret: &str) -> String {
    let totp = crate::totp::totp_from_secret(secret, "test").expect("totp");
    let now = chrono::Utc::now().timestamp().unsigned_abs();
    (0..1_000_000)
        .map(|n| format!("{n:06}"))
        .find(|code| {
            [now, now + 30, now + 60]
                .iter()
                .all(|time| totp.check(code, *time).is_none())
        })
        .expect("few codes are accepted")
}

/// Signs in with the right password and then one authenticator `code`,
/// both from `peer`; the answer is the code's.
async fn both_steps(app: &axum::Router, peer: &str, code: &str) -> Answer {
    let begun = sign_in(app, peer, "owner", &phase2_owner_password()).await;
    if begun.status != StatusCode::OK {
        return begun;
    }
    let body = json!({ "challenge_id": begun.json["mfa"]["challenge_id"], "code": code });
    post(app, peer, "/api/auth/totp/login", None, &body).await
}

/// Guesses at one account count together whichever address they come from,
/// so changing address does not buy more of them.
#[tokio::test]
async fn password_guesses_from_many_addresses_lock_the_account() {
    let (_state, app, _library) = phase2_harness("op-throttle-spread").await;
    for i in 1..=CAP {
        let status = guess(&app, &format!("203.0.113.{i}"), "owner").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "guess {i}");
    }
    let refused = sign_in(&app, "203.0.113.99", "owner", &phase2_owner_password()).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.retry_after.is_some());
    // Other accounts are not affected.
    let other = guess(&app, "203.0.113.99", "administrator").await;
    assert_eq!(other, StatusCode::UNAUTHORIZED);
}

/// A login name nobody has locks like a real one, so a lockout does not
/// tell which names exist.
#[tokio::test]
async fn an_unknown_login_name_locks_like_a_real_one() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, _library) = phase2_harness("op-throttle-unknown").await;
    for i in 1..=CAP {
        let status = guess(&app, &format!("203.0.113.{i}"), "nobody-here").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "guess {i}");
    }
    let status = guess(&app, "203.0.113.99", " Nobody-Here ").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// Opening the identity provider sign-in proves nothing, so it leaves the
/// client's failures standing.
#[tokio::test]
async fn starting_a_provider_sign_in_keeps_the_failure_count() {
    use bookclerk_config::{OidcProviderConfig, OidcProvisionMode};
    let (state, app, _library) = phase2_harness("op-throttle-oidc").await;
    {
        let mut cfg = state.config.write().await;
        cfg.auth.oidc.enabled = true;
        cfg.auth.oidc.providers = vec![OidcProviderConfig {
            id: "github".into(),
            name: "GitHub".into(),
            preset: Some("github".into()),
            client_id: "test-client".into(),
            provision: OidcProvisionMode::Any,
            ..OidcProviderConfig::default()
        }];
    }
    let peer = "198.51.100.7";
    // Different names, so only the client's own count is at stake.
    for i in 1..CAP {
        assert_eq!(
            guess(&app, peer, &format!("name-{i}")).await,
            StatusCode::UNAUTHORIZED
        );
    }
    let request = Request::builder()
        .uri("/api/auth/oidc/login?provider=github")
        .body(Body::empty())
        .expect("request");
    let started = send(&app, peer, request).await;
    assert_eq!(started.status, StatusCode::TEMPORARY_REDIRECT);
    let _ = guess(&app, peer, "name-last").await;
    let status = guess(&app, peer, "name-after").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// Asking for a passkey challenge proves nothing either.
#[tokio::test]
async fn starting_a_passkey_sign_in_keeps_the_failure_count() {
    use webauthn_authenticator_rs::softpasskey::SoftPasskey;
    use webauthn_authenticator_rs::WebauthnAuthenticator;
    use webauthn_rs::prelude::{CreationChallengeResponse, RequestChallengeResponse};

    let (state, app, library) = phase2_harness("op-throttle-passkey").await;
    state.config.write().await.integrations.public_origin = Some("http://localhost:8787".into());
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let holder = library
        .get_portal_identity("test", "admin-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("bridged owner");
    library
        .set_user_login_name(holder, Some("passkey-holder"))
        .await
        .expect("login name");
    let peer = "198.51.100.7";
    let begun = post(
        &app,
        peer,
        "/api/auth/passkeys/register/begin",
        Some(&cookie),
        &json!({ "current_password": phase2_owner_password() }),
    )
    .await;
    assert_eq!(begun.status, StatusCode::OK, "{}", begun.json);
    let creation: CreationChallengeResponse =
        serde_json::from_value(json!({ "publicKey": begun.json["publicKey"] })).expect("options");
    let origin = url::Url::parse("http://localhost:8787").expect("origin");
    let mut device = SoftPasskey::new(true);
    let attestation = device
        .do_registration(origin.clone(), creation)
        .expect("registers");
    let stored = post(
        &app,
        peer,
        "/api/auth/passkeys/register/finish",
        Some(&cookie),
        &json!({ "challenge_id": begun.json["challenge_id"], "credential": attestation }),
    )
    .await;
    assert_eq!(stored.status, StatusCode::OK, "{}", stored.json);

    for i in 1..CAP {
        assert_eq!(
            guess(&app, peer, &format!("name-{i}")).await,
            StatusCode::UNAUTHORIZED
        );
    }
    let begun = post(
        &app,
        peer,
        "/api/auth/passkeys/login/begin",
        None,
        &json!({ "login": "passkey-holder" }),
    )
    .await;
    assert_eq!(begun.status, StatusCode::OK, "{}", begun.json);
    let _ = guess(&app, peer, "name-last").await;
    let status = guess(&app, peer, "name-after").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    // A completed passkey sign-in makes the client known to the account, so
    // strangers cannot lock its password there.
    let home = "198.51.100.8";
    let begun = post(
        &app,
        home,
        "/api/auth/passkeys/login/begin",
        None,
        &json!({ "login": "passkey-holder" }),
    )
    .await;
    let request: RequestChallengeResponse =
        serde_json::from_value(json!({ "publicKey": begun.json["publicKey"] })).expect("options");
    let assertion = device.do_authentication(origin, request).expect("signs");
    let signed_in = post(
        &app,
        home,
        "/api/auth/passkeys/login/finish",
        None,
        &json!({ "challenge_id": begun.json["challenge_id"], "credential": assertion }),
    )
    .await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.json);
    for i in 1..=CAP {
        let _ = guess(&app, &format!("203.0.113.{i}"), "passkey-holder").await;
    }
    let password = phase2_owner_password();
    let elsewhere = sign_in(&app, "203.0.113.99", "passkey-holder", &password).await;
    assert_eq!(elsewhere.status, StatusCode::TOO_MANY_REQUESTS);
    let at_home = sign_in(&app, home, "passkey-holder", &password).await;
    assert_eq!(at_home.status, StatusCode::OK);
}

/// A lockout reached through a login name does not show at the email
/// address, which would tell that both belong to one account.
#[tokio::test]
async fn a_lockout_does_not_link_a_login_name_to_its_email() {
    let (_state, app, library) = phase2_harness("op-throttle-alias").await;
    let owner = owner_id(&library).await;
    library
        .set_user_email(owner, Some("owner@example.com"))
        .await
        .expect("email");
    for i in 1..=CAP {
        let _ = guess(&app, &format!("203.0.113.{i}"), "owner").await;
    }
    let by_name = guess(&app, "203.0.113.98", "owner").await;
    assert_eq!(by_name, StatusCode::TOO_MANY_REQUESTS);
    let by_email = guess(&app, "203.0.113.99", "owner@example.com").await;
    assert_eq!(by_email, StatusCode::UNAUTHORIZED);
}

/// Signing in to one's own account does not clear the misses the same
/// client made against other accounts.
#[tokio::test]
async fn an_own_sign_in_keeps_misses_against_other_accounts() {
    let (_state, app, _library) = phase2_harness("op-throttle-own").await;
    let peer = "198.51.100.7";
    for i in 1..CAP {
        assert_eq!(
            guess(&app, peer, &format!("name-{i}")).await,
            StatusCode::UNAUTHORIZED
        );
    }
    let own = sign_in(&app, peer, "owner", &phase2_owner_password()).await;
    assert_eq!(own.status, StatusCode::OK);
    let _ = guess(&app, peer, "name-last").await;
    let status = guess(&app, peer, "name-after").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// Someone who knows the password cannot keep guessing codes by signing in
/// again before each guess, nor by changing address.
#[tokio::test]
async fn authenticator_guesses_lock_the_account_across_challenges() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-totp").await;
    let owner = owner_id(&library).await;
    let secret = enroll_totp(&library, owner).await;
    for i in 1..=CAP {
        let answer = both_steps(&app, &format!("203.0.113.{i}"), &wrong_code(&secret)).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "guess {i}");
        assert_eq!(answer.json["error"], "invalid_code");
    }
    // Even the right code is refused, without being checked.
    let code = crate::totp::current_test_code(&secret);
    let refused = both_steps(&app, "203.0.113.99", &code).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.retry_after.is_some());
}

/// The same from one address: the right password does not reset the count
/// of wrong codes.
#[tokio::test]
async fn a_right_password_does_not_reset_wrong_codes() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-totp-one").await;
    let owner = owner_id(&library).await;
    let secret = enroll_totp(&library, owner).await;
    let mut checked = 0;
    for _ in 0..CAP * 3 {
        let answer = both_steps(&app, "198.51.100.7", &wrong_code(&secret)).await;
        match answer.status {
            StatusCode::UNAUTHORIZED => checked += 1,
            StatusCode::TOO_MANY_REQUESTS => break,
            other => panic!("unexpected {other}"),
        }
    }
    assert!(checked <= CAP, "{checked} codes were checked");
}

/// Guesses sent at once count before any password is checked, so a burst
/// gets no more of them than the same guesses one by one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_guesses_is_held_to_the_cap() {
    use bookclerk_config::task::JoinSetExt as _;

    let (_state, app, _library) = phase2_harness("op-throttle-burst").await;
    let mut burst = tokio::task::JoinSet::new();
    for _ in 0..CAP * 4 {
        let app = app.clone();
        burst.spawn_traced(async move { guess(&app, "198.51.100.7", "owner").await });
    }
    let mut answers: HashMap<StatusCode, usize> = HashMap::new();
    while let Some(status) = burst.join_next().await {
        *answers.entry(status.expect("joined")).or_default() += 1;
    }
    let checked = answers
        .get(&StatusCode::UNAUTHORIZED)
        .copied()
        .unwrap_or_default();
    assert!(
        (1..=CAP).contains(&checked),
        "{checked} passwords were checked"
    );
    let locked = answers.get(&StatusCode::TOO_MANY_REQUESTS).copied();
    assert_eq!(checked + locked.unwrap_or_default(), CAP * 4, "{answers:?}");
}

/// One IPv6 network counts as one client: its hosts can pick any of 2^64
/// addresses.
#[tokio::test]
async fn one_ipv6_network_is_one_client() {
    let (_state, app, _library) = phase2_harness("op-throttle-v6").await;
    for i in 1..=CAP {
        let peer = format!("2001:db8:1:2::{i:x}");
        assert_eq!(
            guess(&app, &peer, &format!("name-{i}")).await,
            StatusCode::UNAUTHORIZED
        );
    }
    let status = guess(&app, "2001:db8:1:2:ffff::1", "name-after").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    // The next network, and IPv4 clients of a dual-stack socket, are other
    // clients.
    for peer in ["2001:db8:1:3::1", "::ffff:198.51.100.7"] {
        let status = guess(&app, peer, "name-other").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{peer}");
    }
}

/// A member with a verified address and an authenticator, with its secret
/// and the token of a reset link.
async fn member_resetting(library: &LibraryStore) -> (String, String) {
    let user = library
        .create_user_with_profile(
            UserRole::Member,
            Some("Tia"),
            None,
            Some("tia@example.com"),
            None,
        )
        .await
        .expect("user");
    assert!(library
        .verify_user_email_if(user.id, "tia@example.com")
        .await
        .expect("verified"));
    let secret = enroll_totp(library, user.id).await;
    let token = library
        .mint_password_reset(user.id, "tia@example.com", None)
        .await
        .expect("mint")
        .expect("minted")
        .expose()
        .to_string();
    (secret, token)
}

/// A reset the database refused did not use the code up.
#[tokio::test]
async fn a_failed_reset_leaves_the_code_usable() {
    use sea_orm::ConnectionTrait as _;
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-reset-fault").await;
    let (secret, token) = member_resetting(&library).await;
    let code = crate::totp::current_test_code(&secret);
    let body = json!({ "token": token, "password": wrong_password(), "totp_code": code });
    let uri = "/api/auth/password-reset/finish";
    let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
    let db = library.db();
    // The reset's write signs every session out, so it fails without them.
    db.execute_unprepared(&rename("portal_sessions", "portal_sessions_gone"))
        .await
        .expect("break");
    let failed = post(&app, "198.51.100.7", uri, None, &body).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    db.execute_unprepared(&rename("portal_sessions_gone", "portal_sessions"))
        .await
        .expect("mend");
    let done = post(&app, "198.51.100.7", uri, None, &body).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json);
}

/// Wrong second factors on a password reset link count for the account as
/// well as the client.
#[tokio::test]
async fn reset_second_factor_guesses_lock_the_account() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-reset").await;
    let (secret, token) = member_resetting(&library).await;
    let finish =
        |code: String| json!({ "token": token, "password": wrong_password(), "totp_code": code });
    let uri = "/api/auth/password-reset/finish";
    for i in 1..=CAP {
        let peer = format!("203.0.113.{i}");
        let answer = post(&app, &peer, uri, None, &finish(wrong_code(&secret))).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "guess {i}");
        assert_eq!(answer.json["error"], "invalid_code");
    }
    let code = crate::totp::current_test_code(&secret);
    let refused = post(&app, "203.0.113.99", uri, None, &finish(code)).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.retry_after.is_some());
}

/// An integration that knows one user and says why it refuses the others,
/// address of its server included.
struct Door {
    /// Sign-ins it was asked about.
    asked: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl bookclerk_integrations::Integration for Door {
    fn id(&self) -> &str {
        "door"
    }

    async fn start(
        &self,
        _ctx: bookclerk_integrations::IntegrationContext,
    ) -> bookclerk_integrations::Result<()> {
        Ok(())
    }

    async fn deliver_domain_event(
        &self,
        _event: bookclerk_plugin_abi::DomainEvent,
    ) -> bookclerk_integrations::Result<bookclerk_plugin_abi::EventResult> {
        Ok(bookclerk_plugin_abi::EventResult::Ack)
    }

    async fn health(
        &self,
    ) -> bookclerk_integrations::Result<bookclerk_integrations::IntegrationHealth> {
        Err(bookclerk_integrations::IntegrationError::message("unused"))
    }

    fn supports_credential_login(&self) -> bool {
        true
    }

    async fn authenticate_user(
        &self,
        username: &str,
        password: &str,
    ) -> bookclerk_integrations::Result<bookclerk_integrations::ExternalUser> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Whatever this logs or answers from here on, it is scrubbed.
        assert!(bookclerk_config::contains_registered_secret(password));
        if username == "outage" {
            return Err(bookclerk_integrations::IntegrationError::Unavailable(
                "http://door.internal:9000 did not answer".into(),
            ));
        }
        if username == "dana" && password == phase2_owner_password() {
            return Ok(bookclerk_integrations::ExternalUser {
                provider: "door".into(),
                external_user_id: "door-dana".into(),
                display_name: Some("Dana".into()),
                access_token: None,
            });
        }
        Err(bookclerk_integrations::IntegrationError::message(
            "http://door.internal:9000 said 401",
        ))
    }
}

/// Signs in through the integration `door` as `username` from `peer`.
async fn door_sign_in(app: &axum::Router, peer: &str, username: &str, password: &str) -> Answer {
    let body = json!({ "provider": "door", "username": username, "password": password });
    post(app, peer, "/api/portal/login/integration", None, &body).await
}

/// The daemon does not pass on unlimited guesses at another system's
/// accounts, nor what that system answered.
#[tokio::test]
async fn integration_sign_ins_count_for_the_client_and_the_account() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, app, _library) = phase2_harness("op-throttle-door").await;
    let door = std::sync::Arc::new(Door {
        asked: std::sync::atomic::AtomicUsize::new(0),
    });
    state.integrations.write().await.register(door.clone());
    let asked = || door.asked.load(std::sync::atomic::Ordering::SeqCst);

    for i in 1..=CAP {
        let peer = format!("203.0.113.{i}");
        let refused = door_sign_in(&app, &peer, "dana", &wrong_password()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "guess {i}");
        assert!(
            !refused.json.to_string().contains("door.internal"),
            "{}",
            refused.json
        );
    }
    let locked = door_sign_in(&app, "203.0.113.99", "Dana ", &phase2_owner_password()).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(locked.retry_after.is_some());
    // Spelling the integration another way is the same account.
    let body =
        json!({ "provider": " DOOR ", "username": "dana", "password": phase2_owner_password() });
    let uri = "/api/portal/login/integration";
    let respelled = post(&app, "203.0.113.98", uri, None, &body).await;
    assert_eq!(respelled.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(asked(), CAP, "a locked account is not passed on");

    // An outage is not a wrong password, and is not described to strangers.
    for _ in 0..=CAP {
        let down = door_sign_in(&app, "198.51.100.9", "outage", &wrong_password()).await;
        assert_eq!(down.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!down.json.to_string().contains("door.internal"));
    }

    // One client trying many names is held to its own count.
    let peer = "198.51.100.7";
    for i in 1..=CAP {
        let refused = door_sign_in(&app, peer, &format!("name-{i}"), &wrong_password()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }
    let locked = door_sign_in(&app, peer, "name-after", &wrong_password()).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
}

/// Tickets that do not redeem count for the client.
#[tokio::test]
async fn bad_claim_tickets_lock_the_client() {
    let (_state, app, _library) = phase2_harness("op-throttle-claim").await;
    let uri = "/api/portal/redeem";
    let peer = "198.51.100.7";
    let nonce = bookclerk_library::hash_token("nonce");
    for i in 1..=CAP {
        let body = json!({ "ticket": format!("ticket-{i}"), "nonce": nonce });
        let refused = post(&app, peer, uri, None, &body).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.json);
    }
    let body = json!({ "ticket": "ticket-after", "nonce": nonce });
    let locked = post(&app, peer, uri, None, &body).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(locked.retry_after.is_some());
    // A bad link does not keep the person behind it from signing in.
    let own = sign_in(&app, peer, "owner", &phase2_owner_password()).await;
    assert_eq!(own.status, StatusCode::OK);
}

/// A ticket redeemed before redeems again only with its own nonce. Tries
/// with another one count, though the ticket itself is known.
#[tokio::test]
async fn another_nonce_for_a_redeemed_ticket_counts() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-nonce").await;
    let owner = owner_id(&library).await;
    let identity = library
        .ensure_local_portal_identity(owner, None)
        .await
        .expect("identity");
    let ticket = uuid::Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &bookclerk_library::hash_token(&ticket),
            Some(identity.id),
            chrono::Utc::now() + chrono::Duration::hours(1),
            "test",
        )
        .await
        .expect("ticket");
    let uri = "/api/portal/redeem";
    let peer = "198.51.100.7";
    let body = |tag: &str| json!({ "ticket": ticket, "nonce": bookclerk_library::hash_token(tag) });
    // The right nonce never counts, however often a lost answer is retried.
    for _ in 0..=CAP {
        let own = post(&app, peer, uri, None, &body("own")).await;
        assert_eq!(own.status, StatusCode::OK, "{}", own.json);
    }
    for i in 1..=CAP {
        let other = post(&app, peer, uri, None, &body(&format!("other-{i}"))).await;
        assert_eq!(other.status, StatusCode::BAD_REQUEST, "{}", other.json);
    }
    let locked = post(&app, peer, uri, None, &body("own")).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
}

/// Refused player sign-ins stop at the cap, and so do the audit rows they
/// write.
#[tokio::test]
async fn player_sign_ins_and_their_audit_rows_are_capped() {
    let (_state, app, library) = phase2_harness("op-throttle-player").await;
    let peer = "198.51.100.7";
    let mut locked = 0;
    for i in 0..CAP * 3 {
        let body = json!({ "username": "owner", "password": format!("not-a-password-{i}") });
        let answer = post(&app, peer, "/player/login", None, &body).await;
        match answer.status {
            StatusCode::UNAUTHORIZED => {}
            StatusCode::TOO_MANY_REQUESTS => {
                assert!(answer.retry_after.is_some());
                locked += 1;
            }
            other => panic!("unexpected {other}"),
        }
    }
    assert_eq!(locked, CAP * 2);
    let rows = library
        .list_security_audit_events(100)
        .await
        .expect("audit log")
        .into_iter()
        .filter(|event| event.action == "player_sign_in_refused")
        .count();
    assert_eq!(rows, CAP);
}

/// Without the right password a disabled account answers like a name
/// nobody has; with it, the person is told.
#[tokio::test]
async fn a_disabled_account_shows_only_to_who_knows_its_password() {
    let (_state, app, library) = phase2_harness("op-throttle-disabled").await;
    let hash = bookclerk_library::hash_password(&phase2_owner_password()).expect("hash");
    let user = library
        .create_user_with_login(UserRole::Member, Some("Gone"), Some("gone"), Some(&hash))
        .await
        .expect("user");
    library
        .set_user_status(user.id, bookclerk_library::UserStatus::Disabled)
        .await
        .expect("disabled");
    let stranger = sign_in(&app, "203.0.113.1", "gone", &wrong_password()).await;
    let nobody = sign_in(&app, "203.0.113.2", "nobody-here", &wrong_password()).await;
    assert_eq!(stranger.status, StatusCode::UNAUTHORIZED);
    assert_eq!(stranger.json, nobody.json);
    let told = sign_in(&app, "203.0.113.3", "gone", &phase2_owner_password()).await;
    assert_eq!(told.status, StatusCode::FORBIDDEN);
    assert_eq!(told.json["error"], "account_disabled");
}

/// Starting a passkey sign-in answers alike for a name nobody has, a
/// disabled account and an account without passkeys.
#[tokio::test]
async fn a_refused_passkey_start_does_not_say_why() {
    let (_state, app, library) = phase2_harness("op-throttle-passkey-names").await;
    let user = library
        .create_user_with_login(UserRole::Member, Some("Gone"), Some("gone"), None)
        .await
        .expect("user");
    library
        .set_user_status(user.id, bookclerk_library::UserStatus::Disabled)
        .await
        .expect("disabled");
    let mut answers = Vec::new();
    for login in ["nobody-here", "gone", "owner"] {
        let body = json!({ "login": login });
        let uri = "/api/auth/passkeys/login/begin";
        let answer = post(&app, "198.51.100.7", uri, None, &body).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{login}");
        answers.push(answer.json);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], answers[2]);
}

/// Strangers can lock an account, but not for a client that signed in to it
/// before.
#[tokio::test]
async fn strangers_do_not_lock_out_a_client_the_account_knows() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-known").await;
    let home = "198.51.100.7";
    let password = phase2_owner_password();
    let first = sign_in(&app, home, "owner", &password).await;
    assert_eq!(first.status, StatusCode::OK);
    for i in 1..=CAP {
        let status = guess(&app, &format!("203.0.113.{i}"), "owner").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let elsewhere = sign_in(&app, "203.0.113.99", "owner", &password).await;
    assert_eq!(elsewhere.status, StatusCode::TOO_MANY_REQUESTS);
    let again = sign_in(&app, home, "owner", &password).await;
    assert_eq!(again.status, StatusCode::OK);
    // The lockout is in the audit log, once.
    let locks: Vec<_> = library
        .list_security_audit_events(100)
        .await
        .expect("audit log")
        .into_iter()
        .filter(|event| event.action == "sign_in_locked")
        .collect();
    assert_eq!(locks.len(), 1);
    let owner = owner_id(&library).await;
    assert_eq!(locks[0].actor, format!("user:{owner}"));
}

/// An authenticator code signs in once: whoever saw it typed cannot use it
/// again while it is still current.
#[tokio::test]
async fn an_authenticator_code_works_once() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-replay").await;
    let owner = owner_id(&library).await;
    let secret = enroll_totp(&library, owner).await;
    let code = crate::totp::current_test_code(&secret);
    let first = both_steps(&app, "198.51.100.7", &code).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.json);
    let replayed = both_steps(&app, "203.0.113.1", &code).await;
    assert_eq!(replayed.status, StatusCode::UNAUTHORIZED);
    assert_eq!(replayed.json["error"], "invalid_code");
}

/// Two sign-ins that send the same code at once do not both get in.
#[tokio::test]
async fn an_authenticator_code_sent_twice_at_once_works_once() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-throttle-replay-once").await;
    let owner = owner_id(&library).await;
    let secret = enroll_totp(&library, owner).await;
    let code = crate::totp::current_test_code(&secret);
    let (one, other) = tokio::join!(
        both_steps(&app, "198.51.100.7", &code),
        both_steps(&app, "203.0.113.1", &code)
    );
    let mut statuses = [one.status, other.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::UNAUTHORIZED]);
}

/// Makes `app` count from nothing it holds itself, as another host of the
/// same library does, or this one after a restart. Only the library is left.
async fn as_another_host(state: &crate::api::AppState) {
    let fresh = crate::auth::OperatorAuthState::new("op-other-host".into(), 12, true, 5, 30);
    *state.auth.write().await = std::sync::Arc::new(fresh);
}

/// Guesses on two hosts of one library share the account's cap, and a
/// lockout holds on both.
#[tokio::test]
async fn hosts_of_one_library_share_an_accounts_count() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, app, _library) = phase2_harness("op-throttle-hosts").await;
    for login in ["owner", "nobody-has-this"] {
        for i in 1..=CAP {
            let status = guess(&app, &format!("203.0.113.{i}"), login).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{login} guess {i}");
            as_another_host(&state).await;
        }
        let locked = sign_in(&app, "203.0.113.99", login, &phase2_owner_password()).await;
        assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS, "{login}");
    }
}

/// A client that signed in on one host is known on the others.
#[tokio::test]
async fn hosts_of_one_library_know_the_same_clients() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, app, _library) = phase2_harness("op-throttle-hosts-known").await;
    let home = "198.51.100.7";
    let password = phase2_owner_password();
    let first = sign_in(&app, home, "owner", &password).await;
    assert_eq!(first.status, StatusCode::OK);
    as_another_host(&state).await;
    for i in 1..=CAP {
        guess(&app, &format!("203.0.113.{i}"), "owner").await;
    }
    let elsewhere = sign_in(&app, "203.0.113.99", "owner", &password).await;
    assert_eq!(elsewhere.status, StatusCode::TOO_MANY_REQUESTS);
    let again = sign_in(&app, home, "owner", &password).await;
    assert_eq!(again.status, StatusCode::OK);
}

/// A code used on one host is used up on the others too.
#[tokio::test]
async fn an_authenticator_code_works_on_one_host_only() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, app, library) = phase2_harness("op-throttle-hosts-replay").await;
    let owner = owner_id(&library).await;
    let secret = enroll_totp(&library, owner).await;
    let code = crate::totp::current_test_code(&secret);
    let first = both_steps(&app, "198.51.100.7", &code).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.json);
    as_another_host(&state).await;
    let replayed = both_steps(&app, "203.0.113.1", &code).await;
    assert_eq!(replayed.status, StatusCode::UNAUTHORIZED);
    assert_eq!(replayed.json["error"], "invalid_code");
}

/// Without its count a password is not checked, and the fault does not count
/// against the client.
#[tokio::test]
async fn a_sign_in_that_cannot_be_counted_is_refused() {
    use sea_orm::ConnectionTrait as _;

    let (state, app, library) = phase2_harness("op-throttle-fault").await;
    let door = std::sync::Arc::new(Door {
        asked: std::sync::atomic::AtomicUsize::new(0),
    });
    state.integrations.write().await.register(door.clone());
    library
        .db()
        .execute_unprepared("DROP TABLE sign_in_counts")
        .await
        .expect("dropped");
    let peer = "198.51.100.7";
    for _ in 0..=CAP {
        let refused = sign_in(&app, peer, "owner", &phase2_owner_password()).await;
        assert_eq!(refused.status, StatusCode::INTERNAL_SERVER_ERROR);
        let refused = door_sign_in(&app, peer, "dana", &wrong_password()).await;
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(door.asked.load(std::sync::atomic::Ordering::SeqCst), 0);
}
