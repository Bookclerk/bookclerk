//! Route and job tests for follows: following a series, wishing for its
//! track, and the check that notifies about new titles and wishes for new
//! entries.

use axum::http::{header, Method, StatusCode};
use bookclerk_library::{CatalogListing, LibraryStore, ListingDetail, NewBook, RequestStatus};
use bookclerk_resolve as resolve;

/// The operator token the harness accepts.
const TOKEN: &str = "op-token-follows";

/// Scans Dune book `position` onto the operator's Audible account.
async fn scan(library: &LibraryStore, asin: &str, title: &str, position: &str) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", title);
    book.authors = Some("Frank Herbert".into());
    book.series = Some("Dune".into());
    book.series_asin = Some("SDUNE".into());
    book.series_index = Some(position.into());
    let saved = library.upsert_book(&book).await.expect("book");
    library
        .work_of_holding(&saved.holding_id)
        .await
        .expect("work read")
        .expect("a scanned title has a work")
}

/// Records Dune book `position` as a narrated Audible listing nobody holds,
/// its ASIN `product`.
async fn pool_book(library: &LibraryStore, product: &str, title: &str, position: &str) {
    pool_book_by(library, product, title, position, "Frank Herbert").await;
}

/// As [`pool_book`], written by `author`.
async fn pool_book_by(
    library: &LibraryStore,
    product: &str,
    title: &str,
    position: &str,
    author: &str,
) {
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: title.into(),
        credits: vec![(author.into(), resolve::CreditRole::Author, None)],
        series: vec![("Dune".into(), Some(position.into()))],
        identifiers: vec![(
            resolve::IdentifierScheme::Asin,
            product.into(),
            Some("us".into()),
        )],
        store_ids: vec![resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Series),
            name: "Dune".into(),
            value: "SDUNE".into(),
        }],
        ..resolve::ListingDraft::default()
    };
    library
        .record_catalog_listings(&[CatalogListing {
            draft,
            detail: ListingDetail {
                authors: Some(author.into()),
                series: Some("Dune".into()),
                series_index: Some(position.into()),
                ..ListingDetail::default()
            },
            offers: Vec::new(),
        }])
        .await
        .expect("pool listing");
}

/// Sends `method uri` with an optional JSON body, as the operator or with
/// `cookie`.
async fn call(
    app: &axum::Router,
    cookie: Option<&str>,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let request = axum::http::Request::builder().method(method).uri(uri);
    let request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string())),
        None => request.body(axum::body::Body::empty()),
    }
    .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// The Dune series' id, from the Library's series list.
async fn dune_id(app: &axum::Router) -> String {
    let (status, list) = call(app, None, Method::GET, "/api/library/series", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["items"][0]["id"].as_str().expect("id").to_string()
}

#[tokio::test]
async fn a_series_is_followed_wished_for_and_unfollowed() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let held = scan(&library, "B001", "Dune", "1").await;
    library
        .refresh_library_works(&[held])
        .await
        .expect("refresh");
    pool_book(&library, "B002", "Dune Messiah", "2").await;
    let series = dune_id(&app).await;

    let (status, follow) = call(
        &app,
        None,
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{follow}");
    assert_eq!(follow["name"], "Dune");
    assert_eq!(follow["notify"], true, "notifications are on by default");
    let (_, page) = call(
        &app,
        None,
        Method::GET,
        &format!("/api/series/{series}"),
        None,
    )
    .await;
    assert_eq!(page["follow"]["kind"], "series", "{page}");
    let (_, list) = call(&app, None, Method::GET, "/api/follows", None).await;
    assert_eq!(list["follows"].as_array().map(Vec::len), Some(1), "{list}");

    // Wishing for the series wishes for the book the library lacks, in
    // the narrated track, and keeps the follow.
    let (status, wish) = call(
        &app,
        None,
        Method::POST,
        &format!("/api/series/{series}/wish"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{wish}");
    assert_eq!(wish["wished"], 1, "{wish}");
    assert_eq!(wish["follow"]["wish_track"], "narration:full:en");
    let wishes = library.list_wishlist(None).await.expect("wishes");
    assert_eq!(wishes.len(), 1);
    assert_eq!(wishes[0].title, "Dune Messiah");
    let (status, _) = call(
        &app,
        None,
        Method::POST,
        &format!("/api/series/{series}/wish"),
        Some(serde_json::json!({ "track": "dramatisation:full:en" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A wish dropped since stays dropped when the follow changes without
    // changing its track.
    library
        .update_title_request_status(
            &wishes[0].uuid,
            RequestStatus::Cancelled,
            None,
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .expect("cancel");
    let (status, follow) = call(
        &app,
        None,
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({ "notify": false, "wish_track": "narration:full:en" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{follow}");
    assert_eq!(follow["notify"], false);
    assert!(
        library
            .list_wishlist(None)
            .await
            .expect("wishes")
            .is_empty(),
        "the backlog is not wished for again"
    );

    // Asking again with no body keeps the follow's notification choice.
    let (status, again) = call(
        &app,
        None,
        Method::POST,
        &format!("/api/series/{series}/wish"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["follow"]["notify"], false, "{again}");
    // A track the series does not have is refused before it is saved.
    let (status, _) = call(
        &app,
        None,
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({ "wish_track": "narration:full:zz" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, list) = call(&app, None, Method::GET, "/api/follows", None).await;
    assert_eq!(
        list["follows"][0]["wish_track"], "narration:full:en",
        "{list}"
    );

    let (status, _) = call(
        &app,
        None,
        Method::PUT,
        "/api/follows/series/nope",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        None,
        Method::DELETE,
        &format!("/api/follows/series/{series}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &app,
        None,
        Method::DELETE,
        &format!("/api/follows/series/{series}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, page) = call(
        &app,
        None,
        Method::GET,
        &format!("/api/series/{series}"),
        None,
    )
    .await;
    assert!(page["follow"].is_null(), "{page}");
}

#[tokio::test]
async fn the_check_notifies_a_follower_and_wishes_for_new_entries() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let held = scan(&library, "B001", "Dune", "1").await;
    library
        .refresh_library_works(&[held])
        .await
        .expect("refresh");
    let series = dune_id(&app).await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .expect("identity");
    let member = identity.user_id.expect("a member user");
    pool_book(&library, "B002", "Dune Messiah", "2").await;

    // The member follows the series and keeps wishing in its narration:
    // the book listed already is wished for at once.
    let (status, follow) = call(
        &app,
        Some(&cookie),
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({ "wish_track": "narration:full:en" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{follow}");
    assert_eq!(
        library
            .list_wishlist(Some(identity.id))
            .await
            .expect("wishes")
            .len(),
        1
    );
    // Nothing is new yet.
    let summary = crate::follows::run_follow_check(&state, None)
        .await
        .expect("check");
    assert!(summary.contains("sent 0"), "{summary}");

    // A store lists book 3: the check tells the member and wishes for it.
    pool_book(&library, "B003", "Children of Dune", "3").await;
    let summary = crate::follows::run_follow_check(&state, None)
        .await
        .expect("check");
    assert!(summary.contains("sent 1"), "{summary}");
    assert!(summary.contains("made 1"), "{summary}");
    let inbox = library.inbox(member, None, 10).await.expect("inbox");
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(
        inbox.items[0].notification.notification.title,
        "New from Dune: Children of Dune"
    );
    let wishes = library
        .list_wishlist(Some(identity.id))
        .await
        .expect("wishes");
    assert_eq!(wishes.len(), 2);
    assert!(wishes.iter().any(|w| w.title == "Children of Dune"));

    // Checked again, book 2 is no longer new.
    let summary = crate::follows::run_follow_check(&state, None)
        .await
        .expect("check");
    assert!(summary.contains("sent 0"), "{summary}");
    assert_eq!(
        library
            .inbox(member, None, 10)
            .await
            .expect("inbox")
            .items
            .len(),
        1
    );
}

#[tokio::test]
async fn a_scoped_member_wishes_for_and_hears_of_only_what_they_may_see() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let held = scan(&library, "B001", "Dune", "1").await;
    library
        .refresh_library_works(&[held])
        .await
        .expect("refresh");
    pool_book(&library, "B002", "Dune Messiah", "2").await;
    pool_book_by(&library, "B003", "Dune Apocrypha", "3", "Someone Else").await;
    let series = dune_id(&app).await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .expect("identity");
    let member = identity.user_id.expect("a member user");
    set_patron_scope(
        &library,
        member,
        Some(PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Someone Else".into(),
                effect: RuleEffect::Exclude,
            }],
            ..PatronScope::default()
        }),
    )
    .await
    .expect("scope");

    // The series wish leaves out the book the scope hides.
    let (status, wish) = call(
        &app,
        Some(&cookie),
        Method::POST,
        &format!("/api/series/{series}/wish"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{wish}");
    assert_eq!(wish["wished"], 1, "{wish}");
    let titles = |wishes: Vec<bookclerk_library::TitleRequestRecord>| -> Vec<String> {
        wishes.into_iter().map(|w| w.title).collect()
    };
    assert_eq!(
        titles(
            library
                .list_wishlist(Some(identity.id))
                .await
                .expect("wishes")
        ),
        ["Dune Messiah"]
    );

    // A hidden new title is neither wished for nor named.
    pool_book_by(&library, "B004", "Dune Heresy", "4", "Someone Else").await;
    let summary = crate::follows::run_follow_check(&state, None)
        .await
        .expect("check");
    assert!(summary.contains("sent 0"), "{summary}");
    assert!(summary.contains("made 0"), "{summary}");
    assert!(library
        .inbox(member, None, 10)
        .await
        .expect("inbox")
        .items
        .is_empty());

    // Every entry hidden: the series answers as missing.
    set_patron_scope(
        &library,
        member,
        Some(PatronScope {
            rules: ["Frank Herbert", "Someone Else"]
                .into_iter()
                .map(|author| ScopeRule {
                    field: ScopeField::Author,
                    value: author.into(),
                    effect: RuleEffect::Exclude,
                })
                .collect(),
            ..PatronScope::default()
        }),
    )
    .await
    .expect("scope");
    let (status, _) = call(
        &app,
        Some(&cookie),
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_linked_follower_hears_of_a_title_once_across_libraries() {
    use bookclerk_library::FollowKind;
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let held = scan(&library, "B001", "Dune", "1").await;
    library
        .refresh_library_works(&[held])
        .await
        .expect("refresh");
    let series = dune_id(&app).await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .expect("identity")
        .user_id
        .expect("a member user");
    let (status, follow) = call(
        &app,
        Some(&cookie),
        Method::PUT,
        &format!("/api/follows/series/{series}"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{follow}");
    // The member's state follows them to another library.
    assert!(library
        .bind_person_link("node:n1", member)
        .await
        .expect("bind"));
    let works = |library: LibraryStore| {
        let series = series.clone();
        async move {
            library
                .followed_works(FollowKind::Series, &series)
                .await
                .expect("works")
                .expect("followed")
                .work_ids
        }
    };
    let before = works(library.clone()).await;

    // A store lists book 2: the check waits for another library's notice.
    pool_book(&library, "B002", "Dune Messiah", "2").await;
    let now = chrono::Utc::now();
    let summary = crate::follows::run_follow_check_at(&state, None, now)
        .await
        .expect("check");
    assert!(summary.contains("sent 0"), "{summary}");
    // Past the wait, none came: this library tells the member, and says
    // so to their other libraries.
    let later = now + chrono::Duration::minutes(11);
    let summary = crate::follows::run_follow_check_at(&state, None, later)
        .await
        .expect("check");
    assert!(summary.contains("sent 1"), "{summary}");
    let messiah: Vec<String> = works(library.clone())
        .await
        .into_iter()
        .filter(|w| !before.contains(w))
        .collect();
    assert_eq!(messiah.len(), 1);
    assert_eq!(
        library
            .notified_works(member, &messiah)
            .await
            .expect("notified")
            .len(),
        1
    );
    library
        .materialize_person_changes("lib-a", 1_000_000)
        .await
        .expect("materialize");
    let page = library
        .person_outbox_page("node:n1", 0)
        .await
        .expect("outbox");
    assert!(page
        .records
        .iter()
        .any(|r| r.record.kind() == bookclerk_node_proto::PersonKind::Notified));

    // Book 3 arrives, and another library already told the member.
    let known = works(library.clone()).await;
    pool_book(&library, "B003", "Children of Dune", "3").await;
    let children: Vec<String> = works(library.clone())
        .await
        .into_iter()
        .filter(|w| !known.contains(w))
        .collect();
    library
        .record_follow_notices(member, &children)
        .await
        .expect("notice");
    let summary =
        crate::follows::run_follow_check_at(&state, None, later + chrono::Duration::minutes(11))
            .await
            .expect("check");
    assert!(summary.contains("sent 0"), "{summary}");
    assert_eq!(
        library
            .inbox(member, None, 10)
            .await
            .expect("inbox")
            .items
            .len(),
        1
    );
}

/// A young title's delayed check does not hold back a prompt one: the
/// waiting check comes forward, and a later admission never pushes it back.
#[tokio::test]
async fn a_prompt_check_brings_a_delayed_one_forward() {
    use bookclerk_library::JobTrigger;

    use crate::jobs::AdmitJob;

    let (state, _app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let delayed =
        crate::follows::enqueue_follow_check(&state, JobTrigger::Api, crate::follows::NOTICE_WAIT)
            .await
            .expect("admit");
    let AdmitJob::Created(id) = delayed else {
        panic!("expected a new check: {delayed:?}");
    };
    let waiting = library.get_job(&id).await.expect("read").expect("job");
    assert!(waiting.run_after > chrono::Utc::now() + chrono::Duration::minutes(9));

    let prompt = crate::follows::enqueue_follow_check(
        &state,
        JobTrigger::Api,
        crate::follows::CHECK_DEBOUNCE,
    )
    .await
    .expect("admit");
    assert!(
        matches!(&prompt, AdmitJob::Duplicate(dup) if *dup == id),
        "{prompt:?}"
    );
    let moved = library.get_job(&id).await.expect("read").expect("job");
    assert!(moved.run_after < chrono::Utc::now() + chrono::Duration::minutes(2));

    crate::follows::enqueue_follow_check(&state, JobTrigger::Api, crate::follows::NOTICE_WAIT)
        .await
        .expect("admit");
    let kept = library.get_job(&id).await.expect("read").expect("job");
    assert_eq!(kept.run_after, moved.run_after);
}

/// A follow whose first wishes stop part way answers an error and stays
/// saved; asking again, or the next check, finishes them without the entry
/// dropped in between.
#[tokio::test]
async fn an_interrupted_follow_finishes_its_wishes_on_a_retry_or_a_check() {
    use sea_orm::ConnectionTrait as _;
    for retry_with_a_check in [false, true] {
        let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let held = scan(&library, "B001", "Dune", "1").await;
        library
            .refresh_library_works(&[held])
            .await
            .expect("refresh");
        pool_book(&library, "B002", "Dune Messiah", "2").await;
        pool_book(&library, "B003", "Children of Dune", "3").await;
        let uri = format!("/api/follows/series/{}", dune_id(&app).await);
        let follow = || {
            call(
                &app,
                None,
                Method::PUT,
                &uri,
                Some(serde_json::json!({ "wish_track": "narration:full:en" })),
            )
        };
        library
            .db()
            .execute_unprepared(
                "CREATE TRIGGER one_wish BEFORE INSERT ON title_requests \
                 WHEN (SELECT COUNT(*) FROM title_requests) >= 1 \
                 BEGIN SELECT RAISE(ABORT, 'injected wish fault'); END",
            )
            .await
            .expect("trigger");
        let (status, body) = follow().await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        library
            .db()
            .execute_unprepared("DROP TRIGGER one_wish")
            .await
            .expect("drop trigger");
        let first = library.list_wishlist(None).await.expect("wishes");
        assert_eq!(first.len(), 1);
        library
            .update_title_request_status(
                &first[0].uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .expect("cancel");

        if retry_with_a_check {
            let summary = crate::follows::run_follow_check(&state, None)
                .await
                .expect("check");
            assert!(summary.contains("made 1"), "{summary}");
        } else {
            let (status, body) = follow().await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        let wishes = library.list_wishlist(None).await.expect("wishes");
        assert_eq!(wishes.len(), 1);
        assert_ne!(wishes[0].title, first[0].title);

        // Done: neither a change nor a check wishes for them again.
        library
            .update_title_request_status(
                &wishes[0].uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .expect("cancel");
        let (status, _) = follow().await;
        assert_eq!(status, StatusCode::OK);
        crate::follows::run_follow_check(&state, None)
            .await
            .expect("check");
        assert!(library
            .list_wishlist(None)
            .await
            .expect("wishes")
            .is_empty());
    }
}
