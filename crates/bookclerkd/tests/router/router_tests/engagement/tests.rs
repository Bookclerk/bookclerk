//! Tests of the engagement routes and the open image, driven through the
//! router.

use axum::http::{header, HeaderMap, StatusCode};
use bookclerk_library::engagement::{
    mint_open_token, weekly_run, Attribution, EngagementConsent, EngagementSettings, OpenImageKey,
};
use bookclerk_library::{DiscoverSubject, LibraryStore, SeedScope, UserRole};
use chrono::Utc;
use sea_orm::ConnectionTrait as _;

/// The operator token of these tests.
const TOKEN: &str = "op-token-engagement";

/// The book the tests are about.
const WORK: &str = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f";

/// Everything a patron can allow.
const ALL: EngagementConsent = EngagementConsent {
    visits: true,
    taste: true,
    opens: true,
};

/// Sends `method uri` with `body`, with `cookie` or nobody's.
async fn call(
    app: &axum::Router,
    cookie: Option<&str>,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder().method(method).uri(uri);
    if let Some(cookie) = cookie {
        request = request
            .header(header::COOKIE, cookie)
            .header(header::HOST, "library.example")
            .header(header::ORIGIN, "http://library.example");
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
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    (parts.status, parts.headers, bytes.to_vec())
}

/// [`call`], answering the JSON body.
async fn json(
    app: &axum::Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let (status, _, bytes) = call(app, Some(cookie), method, uri, body).await;
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// The harness user `external`: their id and session cookie.
async fn user(library: &LibraryStore, external: &str) -> (i64, String) {
    let id = library
        .get_portal_identity("test", external)
        .await
        .expect("identity read")
        .and_then(|identity| identity.user_id)
        .expect("a seeded user");
    let cookie = crate::auth::tests::portal_cookie_for(library, "test", external).await;
    (id, cookie)
}

/// Records that `patron` was sent an email about [`WORK`] this week, and
/// answers the report of a visit to it.
async fn shown(library: &LibraryStore, patron: i64) -> serde_json::Value {
    let now = Utc::now();
    let run = weekly_run(now);
    for sql in [
        format!(
            "INSERT INTO engagement_exposures (id, user_id, surface, campaign, run, placement, \
             landing, created_at) VALUES ('x{patron}', {patron}, 'email', 'follow_new_title', \
             '{run}', 'book-{WORK}', '/books/{WORK}', '{}')",
            now.to_rfc3339()
        ),
        format!(
            "INSERT INTO engagement_exposure_works (exposure_id, work_id) \
             VALUES ('x{patron}', '{WORK}')"
        ),
    ] {
        library.db().execute_unprepared(&sql).await.expect("shown");
    }
    let at = Attribution::new("follow_new_title", &run, &format!("book-{WORK}")).unwrap();
    library
        .record_engagement_shown(patron, &at, now)
        .await
        .unwrap();
    serde_json::json!({
        "campaign": "follow_new_title",
        "run": run,
        "placement": format!("book-{WORK}"),
        "path": format!("/books/{WORK}"),
    })
}

/// Confirmed visits over every run.
async fn visits(library: &LibraryStore) -> i64 {
    let totals = library.engagement_totals(100).await.unwrap();
    totals.iter().map(|run| run.visits).sum()
}

/// A cookie of an operator acting as `patron`.
async fn acting_as(
    state: &std::sync::Arc<crate::api::AppState>,
    library: &LibraryStore,
    patron: i64,
) -> String {
    let cookie = crate::auth::operator_session_cookie(state).await;
    let raw = cookie.split_once('=').unwrap().1;
    library
        .set_operator_session_impersonating(&bookclerk_library::hash_token(raw), Some(patron))
        .await
        .unwrap();
    cookie
}

#[tokio::test]
async fn only_the_patron_it_was_sent_to_visits_and_once() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, cookie) = user(&library, "member-ext").await;
    let (admin, other) = user(&library, "administrator-ext").await;
    for patron in [member, admin] {
        library.set_engagement_consent(patron, ALL).await.unwrap();
    }
    let visit = shown(&library, member).await;
    let uri = "/api/me/engagement/visits";
    let post = |cookie: String, body: serde_json::Value| {
        let app = app.clone();
        async move { call(&app, Some(&cookie), "POST", uri, Some(body)).await.0 }
    };

    // Nobody signed in, as a mail scanner is.
    let (status, _, _) = call(&app, None, "POST", uri, Some(visit.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // The link forwarded to somebody else, and an operator acting as them.
    assert_eq!(
        post(other.clone(), visit.clone()).await,
        StatusCode::NO_CONTENT
    );
    let acting = acting_as(&state, &library, member).await;
    assert_eq!(post(acting, visit.clone()).await, StatusCode::NO_CONTENT);
    // Parts nobody was sent, and pages no message leads to.
    for (part, value) in [
        ("campaign", "digest"),
        ("run", "2020-w01"),
        ("placement", "book-other"),
        ("placement", "not a part"),
        ("path", "/books/other"),
        ("path", "/login"),
    ] {
        let mut forged = visit.clone();
        forged[part] = value.into();
        assert_eq!(
            post(cookie.clone(), forged).await,
            StatusCode::NO_CONTENT,
            "{part}={value}"
        );
    }
    assert_eq!(visits(&library).await, 0);

    // The patron themselves, and again.
    for _ in 0..2 {
        assert_eq!(
            post(cookie.clone(), visit.clone()).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(visits(&library).await, 1);
    }
}

#[tokio::test]
async fn an_app_reports_a_visit_with_its_library_card() {
    use tower::ServiceExt;

    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, _) = user(&library, "member-ext").await;
    library.set_engagement_consent(member, ALL).await.unwrap();
    let visit = shown(&library, member).await;
    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let card = "Zm9vYmFyYmF6cXV4cXV1eGNvcmdlZ3JhdWx0Z2FycGx";
    library
        .insert_clerk_session(
            &bookclerk_library::hash_token(card),
            identity.id,
            Utc::now() + chrono::Duration::days(1),
            "Riley's phone",
            bookclerk_node_proto::ClerkScope::Member,
        )
        .await
        .unwrap();
    let loopback: std::net::SocketAddr = "127.0.0.1:8787".parse().unwrap();
    let response = app
        .layer(axum::Extension(crate::node_api::transport::LocalAddr(
            loopback,
        )))
        .layer(axum::extract::connect_info::MockConnectInfo(loopback))
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/me/engagement/visits")
                .header(header::AUTHORIZATION, format!("Bookclerk-Clerk {card}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(visit.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(visits(&library).await, 1);
}

#[tokio::test]
async fn a_book_hidden_since_is_not_visited() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, cookie) = user(&library, "member-ext").await;
    library.set_engagement_consent(member, ALL).await.unwrap();
    let visit = shown(&library, member).await;
    let (_, admin) = user(&library, "administrator-ext").await;
    let scope = format!("/api/users/{member}/scope");
    let (_, body) = json(&app, &admin, "GET", &scope, None).await;
    let kids = serde_json::json!({
        "expected_version": body["version"],
        "scope": {"rules": [{"field": "genre", "value": "Kids", "effect": "include"}]},
    });
    let (status, body) = json(&app, &admin, "PUT", &scope, Some(kids)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let uri = "/api/me/engagement/visits";
    let (status, _) = json(&app, &cookie, "POST", uri, Some(visit)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(visits(&library).await, 0);
}

#[tokio::test]
async fn a_patron_agrees_and_withdraws_for_themselves() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, cookie) = user(&library, "member-ext").await;
    let uri = "/api/me/engagement";
    let (status, mine) = json(&app, &cookie, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        mine,
        serde_json::json!({
            "visits": false, "taste": false, "opens": false,
            "visits_offered": true, "opens_offered": false,
        })
    );
    // Taste without visits is saved as off.
    let taste = serde_json::json!({"visits": false, "taste": true, "opens": false});
    let (_, mine) = json(&app, &cookie, "PUT", uri, Some(taste)).await;
    assert_eq!(mine["taste"], false);
    let every = serde_json::json!({"visits": true, "taste": true, "opens": true});
    let (status, mine) = json(&app, &cookie, "PUT", uri, Some(every.clone())).await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    assert_eq!(mine["taste"], true);
    let visit = shown(&library, member).await;
    let _ = json(
        &app,
        &cookie,
        "POST",
        "/api/me/engagement/visits",
        Some(visit),
    )
    .await;
    assert_eq!(
        library.engagement_taste_visits(member).await.unwrap(),
        [WORK]
    );

    // Nobody agrees for them.
    let acting = acting_as(&state, &library, member).await;
    let (status, _) = json(&app, &acting, "PUT", uri, Some(every)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Withdrawing forgets them and keeps the totals.
    let none = serde_json::json!({"visits": false, "taste": false, "opens": false});
    let (status, _) = json(&app, &cookie, "PUT", uri, Some(none)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        library.engagement_taste_visits(member).await.unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(visits(&library).await, 1);
}

#[tokio::test]
async fn a_shelf_visit_needs_the_book_on_the_patrons_own_shelf() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, cookie) = user(&library, "member-ext").await;
    library.set_engagement_consent(member, ALL).await.unwrap();
    let mut card = serde_json::to_value(bookclerk_discover::Recommendation::default()).unwrap();
    card["work_id"] = WORK.into();
    let feed = serde_json::json!({
        "format": bookclerk_discover::STORED_FEED_FORMAT,
        "feed": {"shelves": [{
            "id": "author:le-guin",
            "title": "More from Ursula K. Le Guin",
            "refs": [0],
        }]},
        "cards": [card],
    });
    library
        .put_discover_feed(
            &DiscoverSubject::User(member),
            &feed.to_string(),
            SeedScope::Own,
            Some(Utc::now()),
        )
        .await
        .unwrap();
    let uri = "/api/me/engagement/shelf-visits";
    for (shelf, work, counted) in [
        ("author:other", WORK, 0),
        ("author:le-guin", "another", 0),
        ("author:le-guin", WORK, 1),
        ("author:le-guin", WORK, 1),
    ] {
        let body = serde_json::json!({"shelf": shelf, "work_id": work});
        let (status, _) = json(&app, &cookie, "POST", uri, Some(body)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(visits(&library).await, counted, "{shelf} {work}");
    }
}

#[tokio::test]
async fn administrators_switch_it_and_read_totals_of_enough_patrons() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (member, cookie) = user(&library, "member-ext").await;
    let (admin_id, admin) = user(&library, "administrator-ext").await;
    let (settings, report) = ("/api/engagement/settings", "/api/engagement/report");
    for uri in [settings, report] {
        let (status, _) = json(&app, &cookie, "GET", uri, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    let on = serde_json::json!({"visits": true, "opens": true});
    let (status, _) = json(&app, &cookie, "PUT", settings, Some(on.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = json(&app, &admin, "PUT", settings, Some(on.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(json(&app, &admin, "GET", settings, None).await.1, on);

    for patron in [member, admin_id] {
        library.set_engagement_consent(patron, ALL).await.unwrap();
        let _ = shown(&library, patron).await;
    }
    let (status, few) = json(&app, &admin, "GET", report, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(few["runs"][0]["patrons"], 2);
    assert_eq!(few["runs"][0]["visits"], serde_json::Value::Null);
    assert_eq!(few["runs"][0]["shown"], serde_json::Value::Null);
    let third = library
        .create_user(UserRole::Member, Some("Cy"), None)
        .await
        .unwrap()
        .id;
    library.set_engagement_consent(third, ALL).await.unwrap();
    let _ = shown(&library, third).await;
    let (_, enough) = json(&app, &admin, "GET", report, None).await;
    assert_eq!(enough["runs"][0]["visits"]["visits"], 0);
    assert_eq!(enough["runs"][0]["shown"], 3);
}

#[tokio::test]
async fn the_open_image_is_the_same_for_every_token_and_counts_once() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .set_engagement_settings(EngagementSettings {
            visits: true,
            opens: true,
        })
        .await
        .unwrap();
    let dek = bookclerk_library::require_master_key(None).unwrap();
    let key = OpenImageKey::from_master(&dek);
    let now = Utc::now();
    let at = Attribution::new("follow_new_title", &weekly_run(now), "book-w").unwrap();
    let expires_at = now + chrono::Duration::days(30);
    let token = |nonce: [u8; 16], expires: chrono::DateTime<Utc>| {
        mint_open_token(
            &key,
            &at,
            nonce,
            u64::try_from(expires.timestamp()).unwrap(),
        )
        .unwrap()
    };
    let (member, _) = user(&library, "member-ext").await;
    library.set_engagement_consent(member, ALL).await.unwrap();
    let (first, second): ([u8; 16], [u8; 16]) = rand::random();
    for nonce in [first, second] {
        library
            .record_open_image(member, &at, &nonce, expires_at, now)
            .await
            .unwrap();
    }
    let opens = || async { library.engagement_totals(1).await.unwrap()[0].opens };
    let good = format!("/m/{}.gif", token(first, expires_at));
    let mut pictures = Vec::new();
    for (method, uri, counted) in [
        ("HEAD", good.clone(), 0),
        ("GET", "/m/forged.gif".to_owned(), 0),
        ("GET", good.trim_end_matches(".gif").to_owned(), 0),
        (
            "GET",
            format!("/m/{}.gif", token(second, now - chrono::Duration::days(1))),
            0,
        ),
        ("GET", good.clone(), 1),
        ("GET", good, 1),
    ] {
        let (status, headers, body) = call(&app, None, method, &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(headers[header::CONTENT_TYPE], "image/gif");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers["cross-origin-resource-policy"], "cross-origin");
        assert!(headers.get(header::SET_COOKIE).is_none());
        assert_eq!(opens().await, counted, "{method} {uri}");
        if method == "GET" {
            pictures.push(body);
        }
    }
    assert!(pictures.iter().all(|p| *p == pictures[0]));
    assert!(pictures[0].starts_with(b"GIF89a"));
}
