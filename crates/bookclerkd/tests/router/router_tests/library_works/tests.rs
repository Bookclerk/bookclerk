//! Router-driven tests of the library works routes ([`crate::library_works`]).

use axum::http::{header, StatusCode};
use bookclerk_library::{LibraryStore, NewBook};

use super::*;

/// Scans `title` (product `asin`) onto account `acct` and returns its work.
async fn scan(library: &LibraryStore, asin: &str, title: &str, author: &str) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", title);
    book.authors = Some(author.into());
    let saved = library.upsert_book(&book).await.expect("book");
    library
        .mark_holdings_seen(
            "audible",
            "acct",
            "scan",
            &[asin.to_owned()],
            bookclerk_library::Reporter::Library,
        )
        .await
        .expect("seen by the library's scan");
    library
        .work_of_holding(&saved.holding_id)
        .await
        .expect("work read")
        .expect("a scanned title has a work")
}

/// A daemon state whose library holds three indexed works.
async fn library_with_three_works(
    files: &tempfile::TempDir,
) -> (Arc<AppState>, LibraryStore, Vec<String>) {
    let (state, library) = crate::node_api::tests::test_state(files).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let ids = vec![
        scan(&library, "B001", "The Hobbit", "J. R. R. Tolkien").await,
        scan(&library, "B002", "Dune", "Frank Herbert").await,
        scan(&library, "B003", "Anathem", "Neal Stephenson").await,
    ];
    library.refresh_library_works(&ids).await.expect("refresh");
    (state, library, ids)
}

/// The ordered library behind the conditional HTTP route tests.
async fn indexed_browse_router() -> (axum::Router, LibraryStore, Vec<String>) {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-scope").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut ids = Vec::new();
    for (asin, title) in [
        ("B001", "Anathem"),
        ("B002", "Dune"),
        ("B003", "Foundation"),
    ] {
        ids.push(scan(&library, asin, title, "Author").await);
    }
    library.refresh_library_works(&ids).await.unwrap();
    (app, library, ids)
}

#[tokio::test]
async fn conditional_http_browse_validates_cursors_pages_and_history_expiration() {
    let (app, library, ids) = indexed_browse_router().await;
    let base = "/api/library/works?limit=1&since=";
    let (status, first) = get_json(&app, None, base).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["works"][0]["title"], "Anathem");
    let token = first["revision"].as_str().unwrap();
    let cursor = first["next_cursor"].as_str().unwrap();
    let continuation = format!("{base}{token}&cursor={cursor}");

    let (status, _) = get_json(&app, None, &format!("{base}{token}&cursor=invalid")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, second) = get_json(&app, None, &continuation).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["works"][0]["title"], "Dune");
    assert!(second["next_cursor"].is_string());
    assert_eq!(second["revision"], first["revision"]);
    assert!(second["changed_ids"].is_null());

    let original = library.browse_revision().await.unwrap();
    library.refresh_library_works(&ids[..1]).await.unwrap();
    let (status, changed) = get_json(&app, None, &continuation).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["works"][0]["title"], "Dune");
    assert_ne!(changed["revision"], first["revision"]);
    assert!(changed["changed_ids"].is_null());

    // Age a real issued token out of this node's 128-revision history.
    for _ in 0..128 {
        library.refresh_library_works(&ids[..1]).await.unwrap();
    }
    assert!(library.browse_revision().await.unwrap() - original > 128);
    let (status, expired) = get_json(&app, None, &format!("{base}{token}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(expired["works"][0]["title"], "Anathem");
    assert!(expired["next_cursor"].is_string());
    assert!(expired["revision"].is_string());
    assert_ne!(expired["revision"], first["revision"]);
    assert!(expired["changed_ids"].is_null());
}

#[tokio::test]
async fn conditional_browse_uses_the_effective_page_limit() {
    let (app, _, _) = indexed_browse_router().await;
    let base = "/api/library/works?since=";
    let (status, one) = get_json(&app, None, &format!("{base}&limit=1")).await;
    assert_eq!(status, StatusCode::OK);
    let token = one["revision"].as_str().unwrap();
    let (_, two) = get_json(&app, None, &format!("{base}{token}&limit=2")).await;
    assert_eq!(titles(&two), ["Anathem", "Dune"]);
    assert!(two["next_cursor"].is_string());
    assert!(two["changed_ids"].is_null());
    assert_ne!(two["revision"], one["revision"]);
    let (_, same) = get_json(&app, None, &format!("{base}{token}&limit=0")).await;
    assert_eq!(same["revision"], one["revision"]);
    assert_eq!(same["changed_ids"], serde_json::json!([]));

    // The default and both clamp boundaries have canonical page sizes.
    for (first, second) in [
        (String::new(), DEFAULT_LIMIT),
        (format!("&limit={}", MAX_LIMIT + 1), MAX_LIMIT),
    ] {
        let (_, page) = get_json(&app, None, &format!("{base}{first}")).await;
        let token = page["revision"].as_str().unwrap();
        let (_, same) = get_json(&app, None, &format!("{base}{token}&limit={second}")).await;
        assert_eq!(same["changed_ids"], serde_json::json!([]));
        assert_eq!(same["revision"], page["revision"]);
    }
}

/// Moves a work in the ordered materialized index through its normal refresh.
async fn rename_indexed_work(library: &LibraryStore, id: &str, title: &str) {
    use bookclerk_library::entities::works;
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};

    let work = works::Entity::find_by_id(id)
        .one(library.db())
        .await
        .unwrap()
        .unwrap();
    let mut edited: works::ActiveModel = work.into();
    edited.title = Set(title.to_owned());
    edited.update(library.db()).await.unwrap();
    library
        .refresh_library_works(&[id.to_owned()])
        .await
        .unwrap();
}

/// Issues a real HTTP request and commits the rename between its revision and row reads.
async fn get_during_rename(
    app: &axum::Router,
    uri: &str,
    library: &LibraryStore,
    id: &str,
    title: &str,
) -> serde_json::Value {
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let get = BROWSE_READ.scope(gate.clone(), get_json(app, None, uri));
    let rename = async {
        gate.wait().await;
        rename_indexed_work(library, id, title).await;
        gate.wait().await;
    };
    let ((status, page), ()) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(get, rename)
    })
    .await
    .expect("request must reach the revision read");
    assert_eq!(status, StatusCode::OK);
    page
}

#[tokio::test]
async fn conditional_browse_omits_revisions_and_deltas_across_a_concurrent_rename() {
    let (app, library, ids) = indexed_browse_router().await;
    let base = "/api/library/works?limit=1&since=";
    let (_, first) = get_json(&app, None, base).await;
    assert_eq!(titles(&first), ["Anathem"]);
    let cursor = first["next_cursor"].as_str().unwrap();
    let token = first["revision"].as_str().unwrap();
    let append = get_during_rename(
        &app,
        &format!("{base}{token}&cursor={cursor}"),
        &library,
        &ids[1],
        "Aardvark",
    )
    .await;
    // The renamed work moved before the old cursor. A client can detect
    // that this continuation no longer belongs to the loaded first page.
    assert_eq!(titles(&append), ["Foundation"]);
    assert!(append["revision"].is_null());
    assert!(append["changed_ids"].is_null());
    let (_, fresh) = get_json(&app, None, base).await;
    assert_eq!(titles(&fresh), ["Aardvark"]);
    let token = fresh["revision"].as_str().unwrap();

    // A delta for the first change alone would omit the second rename.
    rename_indexed_work(&library, &ids[0], "Zebra").await;
    let raced =
        get_during_rename(&app, &format!("{base}{token}"), &library, &ids[2], "Aachen").await;
    assert_eq!(titles(&raced), ["Aachen"]);
    assert!(raced["changed_ids"].is_null());
    assert!(raced["revision"].is_null());
    let (_, settled) = get_json(&app, None, base).await;
    assert_eq!(titles(&settled), ["Aachen"]);
    assert!(settled["revision"].is_string());
}

/// Sends `PUT /api/library/works/{work}/state` with `body` and `cookie`
/// through the router; returns the status and decoded body.
async fn put_state(
    app: &axum::Router,
    cookie: Option<&str>,
    work: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/api/library/works/{work}/state"))
        .header(header::CONTENT_TYPE, "application/json");
    request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, "Bearer op-token-state"),
    };
    let response = app
        .clone()
        .oneshot(
            request
                .body(axum::body::Body::from(body.to_string()))
                .expect("request"),
        )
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

/// An address and a page from before a work was joined into another open
/// and edit the book it is now.
#[tokio::test]
async fn a_joined_works_old_address_opens_and_edits_the_survivor() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-state").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let kept = scan(&library, "B001", "Dune", "Frank Herbert").await;
    let joined = scan(&library, "B002", "Der Wüstenplanet", "Frank Herbert").await;
    for work in [&kept, &joined] {
        library
            .add_work_identifier(
                work,
                bookclerk_resolve::IdentifierScheme::OpenLibraryWork,
                "OL893415W",
            )
            .await
            .expect("identifier");
    }
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let (status, json) = put_state(&app, Some(&cookie), &joined, r#"{"is_finished": true}"#).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (status, detail) =
        get_json(&app, Some(&cookie), &format!("/api/library/works/{joined}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["id"], kept.as_str());
    assert_eq!(detail["state"]["is_finished"], true);
    assert_eq!(detail["editions"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn a_member_edits_their_own_work_state() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-state").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let work = scan(&library, "B001", "The Hobbit", "J. R. R. Tolkien").await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;

    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"is_finished": true, "rating_overall": 4.5, "tags": "  classic\treread "}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["is_finished"], true);
    assert_eq!(json["rating_overall"], 4.5);
    assert_eq!(json["tags"], "classic reread");
    let detail = {
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!("/api/library/works/{work}"))
                    .header(header::COOKIE, &cookie)
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        serde_json::from_slice::<serde_json::Value>(&bytes).expect("json")
    };
    assert_eq!(detail["can_edit_state"], true);
    assert_eq!(detail["state"]["tags"], "classic reread");

    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"rating_overall": null, "rating_story": 5}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["is_finished"], true, "left out, kept");
    assert!(json["rating_overall"].is_null(), "null clears");
    assert_eq!(json["rating_story"], 5.0);
    assert_eq!(json["tags"], "classic reread", "left out, kept");

    let (status, json) = put_state(&app, Some(&cookie), &work, r#"{"rating_story": 6}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        json["error"],
        "rating_story must be from 0.5 to 5 in half stars"
    );
    let (status, _) = put_state(&app, Some(&cookie), &work, r#"{"rating_story": 3.3}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a half star");
    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"started_on": "2026-02-30"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"], "started_on must be a date, YYYY-MM-DD");
    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"reading_status": "reading", "started_on": "2026-01-02"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["reading_status"], "reading");
    assert_eq!(json["started_on"], "2026-01-02");
    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"is_finished": true, "finished_on": "2026-02-03"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(
        json["reading_status"], "read",
        "finishing shelves it as read"
    );
    assert_eq!(json["finished_on"], "2026-02-03");
    let (status, json) = put_state(&app, Some(&cookie), &work, r#"{"reading_status": null}"#).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["reading_status"].is_null());
    assert_eq!(json["is_finished"], false, "off every shelf is off read");
    let many: Vec<String> = (0..33).map(|n| format!("t{n}")).collect();
    let (status, _) = put_state(
        &app,
        Some(&cookie),
        &work,
        &serde_json::json!({ "tags": many.join(" ") }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "33 tags are too many");
    let (status, _) = put_state(
        &app,
        Some(&cookie),
        &work,
        &serde_json::json!({ "tags": "x".repeat(65) }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a 65-byte tag is too long");

    let (status, json) = put_state(&app, Some(&cookie), "no-such-work", "{}").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["error"], "work no-such-work not found");

    let (status, json) = put_state(&app, None, &work, r#"{"is_finished": false}"#).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the operator token has no user"
    );
    assert_eq!(json["error"], "this session has no library user");
}

/// A member saves, edits and removes a review through the work-state
/// route, and the posting choice follows each save.
#[tokio::test]
async fn a_member_writes_edits_and_removes_their_review() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-review").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let work = scan(&library, "B002", "The Silmarillion", "J. R. R. Tolkien").await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;

    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"review": {"title": "  Dense  ", "text": " Worth it. ", "post_to_store": true}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["review"]["title"], "Dense");
    assert_eq!(json["review"]["text"], "Worth it.");
    assert_eq!(json["review"]["post_to_store"], true);
    let (_, detail) = get_json(&app, Some(&cookie), &format!("/api/library/works/{work}")).await;
    assert_eq!(detail["state"]["review"]["text"], "Worth it.");

    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"review": {"text": "Shorter."}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["review"]["title"].is_null());
    assert_eq!(json["review"]["post_to_store"], false, "left out, off");

    let (status, json) =
        put_state(&app, Some(&cookie), &work, r#"{"review": {"text": "  "}}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"], "review.text must be 1 to 8192 bytes");
    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        &serde_json::json!({ "review": { "title": "t".repeat(257), "text": "ok" } }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"], "review.title must be at most 256 bytes");

    let (status, json) = put_state(
        &app,
        Some(&cookie),
        &work,
        r#"{"rating_overall": 4, "review": {"text": "Both at once."}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["rating_overall"], 4.0, "{json}");
    assert_eq!(json["review"]["text"], "Both at once.");

    let (status, json) = put_state(&app, Some(&cookie), &work, r#"{"review": null}"#).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["review"].is_null(), "null removes it: {json}");
    assert_eq!(json["rating_overall"], 4.0, "the rating stays: {json}");
}

/// Sends `GET uri` with `cookie` (or the operator token) through the
/// router; returns the status and decoded body.
pub(crate) async fn get_json(
    app: &axum::Router,
    cookie: Option<&str>,
    uri: &str,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let request = axum::http::Request::builder().uri(uri);
    let request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, "Bearer op-token-scope"),
    };
    let response = app
        .clone()
        .oneshot(request.body(axum::body::Body::empty()).expect("request"))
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

/// The titles of a `GET /api/library/works` answer.
fn titles(page: &serde_json::Value) -> Vec<String> {
    page["works"]
        .as_array()
        .expect("works")
        .iter()
        .map(|w| w["title"].as_str().expect("title").to_string())
        .collect()
}

#[tokio::test]
async fn conditional_browse_follows_default_scope_and_account_link_revocation() {
    use bookclerk_control_plane::{
        revoke_account_link, set_default_patron_scope, ConfigActor, PatronScope, RuleEffect,
        ScopeField, ScopeRule,
    };
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-scope").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let first = scan(&library, "B001", "Dune", "Frank Herbert").await;
    let second = scan(&library, "B002", "Foundation", "Isaac Asimov").await;
    library
        .refresh_library_works(&[first.clone(), second])
        .await
        .unwrap();
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    set_default_patron_scope(
        &library,
        &ConfigActor::Operator { id: "test".into() },
        PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Another author".into(),
                effect: RuleEffect::Include,
            }],
            ..PatronScope::default()
        },
    )
    .await
    .unwrap();
    let page = async |since: &str| {
        let uri = format!("/api/library/works?limit=1&since={since}");
        let (status, page) = get_json(&app, Some(&cookie), &uri).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        page
    };
    let empty = page("").await;
    assert!(titles(&empty).is_empty());
    let old = empty["revision"].as_str().unwrap();
    assert_eq!(page(old).await["changed_ids"], serde_json::json!([]));
    library.refresh_library_works(&[first]).await.unwrap();
    let hidden_change = page(old).await;
    assert!(titles(&hidden_change).is_empty());
    assert!(hidden_change["changed_ids"].is_null());

    library
        .link_account(identity.id, "audible", "acct", "test")
        .await
        .unwrap();
    let granted = page(old).await;
    assert_eq!(titles(&granted), ["Dune"]);
    assert!(granted["changed_ids"].is_null());
    let granted_token = granted["revision"].as_str().unwrap();
    assert_ne!(old, granted_token);
    assert_eq!(
        page(granted_token).await["changed_ids"],
        serde_json::json!([])
    );
    library
        .unlink_account(identity.id, "audible", "acct")
        .await
        .unwrap();
    let removed = page(granted_token).await;
    assert!(titles(&removed).is_empty() && removed["changed_ids"].is_null());
    library
        .link_account(identity.id, "audible", "acct", "test")
        .await
        .unwrap();
    let relinked = page(old).await;
    assert_eq!(titles(&relinked), ["Dune"]);
    revoke_account_link(&library, identity.id, "audible", "acct")
        .await
        .unwrap();
    let revoked = page(relinked["revision"].as_str().unwrap()).await;
    assert!(titles(&revoked).is_empty() && revoked["changed_ids"].is_null());

    // More than 32 accounts: repeated conditional reads return one bounded
    // live page. They neither reuse an earlier token nor expose changed IDs.
    library
        .link_account(identity.id, "audible", "acct", "test")
        .await
        .unwrap();
    for n in 0..32 {
        let extra = format!("extra-{n}");
        library
            .upsert_account("audible", &extra, "us", None, true, "audible")
            .await
            .unwrap();
        library
            .link_account(identity.id, "audible", &extra, "test")
            .await
            .unwrap();
    }
    for since in [granted_token, ""] {
        let capped = page(since).await;
        assert_eq!(titles(&capped), ["Dune"]);
        assert!(capped["revision"].is_null() && capped["changed_ids"].is_null());
        assert!(capped["next_cursor"].is_string());
    }
}

#[tokio::test]
async fn a_scoped_member_sees_only_their_scope_on_every_library_screen() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-scope").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let ids = vec![
        scan(&library, "B001", "The Hobbit", "J. R. R. Tolkien").await,
        scan(&library, "B002", "Dune", "Frank Herbert").await,
        scan(&library, "B003", "Anathem", "Neal Stephenson").await,
    ];
    library.refresh_library_works(&ids).await.expect("refresh");
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .expect("identity");
    let member = identity.user_id.expect("a member user");
    let dune = &ids[1];
    let (_, detail) = get_json(&app, None, &format!("/api/library/works/{dune}")).await;
    let dune_edition = detail["editions"][0]["id"]
        .as_str()
        .expect("an edition")
        .to_string();

    // Out of the box nothing is hidden.
    let (status, page) = get_json(&app, Some(&cookie), "/api/library/works").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(titles(&page).len(), 3);

    set_patron_scope(
        &library,
        member,
        Some(PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "J. R. R. Tolkien".into(),
                effect: RuleEffect::Include,
            }],
            ..PatronScope::default()
        }),
    )
    .await
    .expect("scope");

    let (_, page) = get_json(&app, Some(&cookie), "/api/library/works").await;
    assert_eq!(titles(&page), ["The Hobbit"], "list");
    let (_, page) = get_json(&app, None, "/api/library/works").await;
    assert_eq!(titles(&page).len(), 3, "the operator is never scoped");
    let (status, body) = get_json(&app, Some(&cookie), &format!("/api/library/works/{dune}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "work page: {body}");
    assert_eq!(body["error"], format!("work {dune} not found"));
    let (status, body) = get_json(
        &app,
        Some(&cookie),
        &format!("/api/library/editions/{dune_edition}/cover"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "cover");
    // The scope's answer, not "has no cover on this node".
    assert_eq!(body["error"], format!("edition {dune_edition} not found"));
    let (status, body) = get_json(
        &app,
        Some(&cookie),
        "/api/library/works/facets/author?limit=50",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let authors: Vec<&str> = body["values"]
        .as_array()
        .expect("values")
        .iter()
        .filter_map(|v| v["value"].as_str())
        .collect();
    assert_eq!(authors, ["J. R. R. Tolkien"], "facet values");

    // The works most like one keep to the scope too. Another node's
    // model embedded the library; this one compares the stored vectors.
    let space = bookclerk_library::VectorSpace {
        model: "@embedder/tiny".into(),
        revision: "r1".into(),
        packs: String::new(),
    };
    let vector = bookclerk_discover::vector_to_bytes(&[1.0, 0.0]);
    let vectors: Vec<bookclerk_library::NewVector<'_>> = ids
        .iter()
        .map(|id| bookclerk_library::NewVector {
            target_id: id,
            vector: &vector,
            text_hash: "h",
        })
        .collect();
    library
        .put_vectors(bookclerk_library::VECTOR_KIND_WORK, &space, 2, &vectors)
        .await
        .expect("vectors");
    let hobbit = &ids[0];
    let similar = format!("/api/library/works/{hobbit}/similar");
    let (status, body) = get_json(&app, None, &similar).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "ready");
    assert_eq!(titles(&body).len(), 2, "the operator sees both others");
    let (status, body) = get_json(&app, Some(&cookie), &similar).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "ready");
    assert!(titles(&body).is_empty(), "nothing else is in the scope");
    let (status, body) = get_json(
        &app,
        Some(&cookie),
        &format!("/api/library/works/{dune}/similar"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "similar: {body}");
    assert_eq!(body["error"], format!("work {dune} not found"));
    let (status, body) = get_json(&app, Some(&cookie), "/api/library/works/meaning").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["search"], "no_model");
    assert_eq!(body["similar"], "ready");

    // Books on the member's own store account always pass.
    library
        .link_account(identity.id, "audible", "acct", "audible")
        .await
        .expect("link");
    let (_, page) = get_json(&app, Some(&cookie), "/api/library/works").await;
    assert_eq!(titles(&page).len(), 3, "own books");
    let (status, _) = get_json(&app, Some(&cookie), &format!("/api/library/works/{dune}")).await;
    assert_eq!(status, StatusCode::OK, "own book's page");
}

/// Enrichment publishes the work cover before the edition's provenance. A
/// partial failure and the successful retry each invalidate an open tab.
#[tokio::test]
async fn a_conditional_library_get_observes_each_committed_enrichment_cover() {
    use bookclerk_library::EditionEnrichment;
    use sea_orm::ConnectionTrait;

    let (state, app, library) = crate::auth::tests::phase2_harness("op-token-scope").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let work = scan(&library, "B001", "Dune", "Frank Herbert").await;
    library
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let (status, initial) = get_json(&app, None, "/api/library/works?since=").await;
    assert_eq!(status, StatusCode::OK);
    let edition = initial["works"][0]["cover_edition_id"].as_str().unwrap();
    assert!(initial["works"][0]["cover_path"].is_null());
    let conditional = |page: &serde_json::Value| {
        format!(
            "/api/library/works?since={}",
            page["revision"].as_str().unwrap()
        )
    };

    let fill = |url: &str| EditionEnrichment {
        cover_url: Some(url.into()),
        source: "metadata:test".into(),
        ..Default::default()
    };
    let work_url = "https://img.example/work.jpg";
    let edition_url = "https://img.example/edition.jpg";
    library.db().execute_unprepared("CREATE TRIGGER fail_edition_enrichment BEFORE UPDATE ON editions BEGIN SELECT RAISE(FAIL, 'forced edition write failure'); END").await.unwrap();
    assert!(library
        .enrich_edition(edition, &fill(work_url))
        .await
        .is_err());
    let (status, partial) = get_json(&app, None, &conditional(&initial)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        partial["works"][0]["cover_path"].as_str(),
        state.covers.path_for(work_url).as_deref()
    );
    assert_ne!(partial["revision"], initial["revision"]);

    library
        .db()
        .execute_unprepared("DROP TRIGGER fail_edition_enrichment")
        .await
        .unwrap();
    library
        .enrich_edition(edition, &fill(edition_url))
        .await
        .unwrap();
    let (status, completed) = get_json(&app, None, &conditional(&partial)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        completed["works"][0]["cover_path"].as_str(),
        state.covers.path_for(edition_url).as_deref()
    );
    assert_ne!(completed["revision"], partial["revision"]);

    let (_, unchanged) = get_json(&app, None, &conditional(&completed)).await;
    assert_eq!(unchanged["changed_ids"], serde_json::json!([]));
    assert_eq!(unchanged["works"], serde_json::json!([]));
}

#[tokio::test]
async fn title_meta_takes_the_stored_cover_and_keeps_a_found_one() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, ids) = library_with_three_works(&files).await;
    let meta = |asin: &str, cover: &str| -> bookclerk_discover::TitleMeta {
        serde_json::from_value(serde_json::json!({
            "asin": asin,
            "title": "Dune",
            "cover_url": cover,
        }))
        .expect("meta")
    };
    let query = |product: &str| -> bookclerk_discover::TitleMetaQuery {
        serde_json::from_value(serde_json::json!({
            "title": "Dune",
            "store_editions": [{"source": "audible", "product_id": product}],
        }))
        .expect("query")
    };

    // No stored cover: a found cover for another product is not kept, and
    // the answer keeps its own cover.
    let mut other = meta("B0OTHER001", "https://img.example/other.jpg");
    crate::api::settle_title_meta_cover(&state, &query("B002"), &mut other).await;
    assert_eq!(
        other.cover_url.as_deref(),
        Some("https://img.example/other.jpg")
    );
    assert_eq!(
        library
            .stored_cover_of_products(&[("audible".into(), "B002".into())])
            .await
            .expect("read"),
        None
    );

    // The answer for this product: its cover is kept on the listing.
    let mut found = meta("B002", "https://img.example/dune.jpg");
    crate::api::settle_title_meta_cover(&state, &query("B002"), &mut found).await;
    assert_eq!(
        library
            .stored_cover_of_products(&[("audible".into(), "B002".into())])
            .await
            .expect("read")
            .as_deref(),
        Some("https://img.example/dune.jpg")
    );

    // From then on the stored cover is the answer's, whatever a lookup found.
    let mut later = meta("B002", "https://img.example/later.jpg");
    later.cover_path = Some("/api/covers/stale".into());
    crate::api::settle_title_meta_cover(&state, &query("B002"), &mut later).await;
    assert_eq!(
        later.cover_url.as_deref(),
        Some("https://img.example/dune.jpg")
    );
    assert_eq!(
        later.cover_path, None,
        "the caller signs the stored cover again"
    );

    // A query naming no store edition is left as it is.
    let mut bare = meta("B002", "https://img.example/bare.jpg");
    let none: bookclerk_discover::TitleMetaQuery =
        serde_json::from_value(serde_json::json!({"title": "Dune"})).expect("query");
    crate::api::settle_title_meta_cover(&state, &none, &mut bare).await;
    assert_eq!(
        bare.cover_url.as_deref(),
        Some("https://img.example/bare.jpg")
    );
    assert_eq!(ids.len(), 3);
}

/// Installs the shipped `local` plugin under `files` as the platform
/// package it is, or answers false when its guest is not built.
fn install_local_destination(files: &std::path::Path) -> bool {
    const CRATE: &str = "bookclerk-plugin-destination-local";
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| workspace.join("target"), std::path::PathBuf::from);
    let guest = target
        .join("debug")
        .join(format!("{CRATE}{}", std::env::consts::EXE_SUFFIX));
    if !guest.is_file() {
        return false;
    }
    let key = bookclerk_plugin_catalog::PluginKey::platform(CRATE, "local").expect("key");
    let root = files.join("plugins").join(key.fs_id());
    std::fs::create_dir_all(&root).expect("install dir");
    let manifest = workspace.join("crates/bookclerk-plugins/platform/destination-local");
    let manifest = std::fs::read_to_string(manifest.join("plugin.toml"))
        .expect("manifest")
        .replace("logo = \"assets/logo.svg\"\n", "")
        .replace(&format!("./{CRATE}"), "./guest");
    std::fs::write(root.join("plugin.toml"), &manifest).expect("manifest copy");
    std::fs::copy(&guest, root.join("guest")).expect("guest copy");
    let manifest = bookclerk_plugin_manifest::parse(&manifest).expect("a valid manifest");
    bookclerk_plugin_catalog::stamp_platform_receipt(&root, files, CRATE, &manifest, "0.1.0")
        .expect("receipt");
    true
}

/// A cover too large for a small-object read (#2190) is served as it was
/// written, from the destination plugin an acquire writes to. One over the
/// largest image Bookclerk takes is refused without a partial answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cover_over_the_small_object_limit_is_served_from_a_destination_plugin() {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, app, library) = crate::auth::tests::phase2_harness("op-token-scope").await;
    let files = tempfile::tempdir().expect("tempdir");
    if !install_local_destination(files.path()) {
        assert!(
            std::env::var_os("BOOKCLERK_REQUIRE_TEST_GUESTS").is_none(),
            "the local destination plugin is not built"
        );
        eprintln!("skipping: the local destination plugin is not built");
        return;
    }
    std::fs::write(files.path().join("config.toml"), "").expect("config.toml");
    let mut config = bookclerk_config::Config::load(
        Some(files.path().to_path_buf()),
        Some(files.path().join("config.toml")),
    )
    .expect("config");
    config.plugins.isolation = bookclerk_config::Isolation::Off;
    let host = bookclerk_plugin_host::open_host_control_plane_with_store(
        &config,
        bookclerk_plugin_host::DatabaseRegistry::default(),
        library.clone(),
    )
    .await
    .expect("host");
    let deployed = host.load_destinations().await.expect("destinations");
    let destination = deployed.destinations().pop().expect("one destination");
    *state.destinations.write().await = deployed;

    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    scan(&library, "B001", "The Hobbit", "J. R. R. Tolkien").await;
    library
        .set_acquire_status(
            "B001",
            "acct",
            bookclerk_library::AcquireStatus::Acquired,
            Some("Tolkien/The Hobbit.m4b"),
            None,
        )
        .await
        .expect("acquired");
    let edition = library
        .held_title("B001", "acct")
        .await
        .expect("read")
        .expect("the scanned title")
        .edition_id;

    let get = || async {
        let request = axum::http::Request::builder()
            .uri(format!("/api/library/editions/{edition}/cover"))
            .header(header::AUTHORIZATION, "Bearer op-token-scope")
            .body(axum::body::Body::empty())
            .expect("request");
        let response = app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let body = response.into_body().collect().await.expect("body");
        (status, body.to_bytes())
    };
    assert_eq!(get().await.0, StatusCode::NOT_FOUND, "no cover yet");

    let small = usize::try_from(bookclerk_storage::MAX_SCALAR_OBJECT_BYTES).expect("small");
    let largest = usize::try_from(bookclerk_plugin_abi::MAX_IMAGE_BYTES).expect("largest");
    for (len, expected) in [
        (small, StatusCode::OK),
        (small + 1, StatusCode::OK),
        (largest, StatusCode::OK),
        (largest + 1, StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        // Written the way the acquire writes one.
        let cover: Vec<u8> = (0..=250u8).cycle().take(len).collect();
        let file = files.path().join("cover.jpg");
        std::fs::write(&file, &cover).expect("cover file");
        destination
            .backend
            .put_file("Tolkien/The Hobbit.jpg", &file, Default::default())
            .await
            .expect("cover stored");
        let (status, body) = get().await;
        assert_eq!(status, expected, "{len} bytes");
        if expected == StatusCode::OK {
            assert!(body == cover, "{len} bytes come back as written");
        } else {
            let error: serde_json::Value = serde_json::from_slice(&body).expect("json");
            assert_eq!(error["error"], "the cover could not be read");
        }
    }
}
