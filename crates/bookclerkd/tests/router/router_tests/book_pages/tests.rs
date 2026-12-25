//! Route tests for a book's store card, by work and by store product, and
//! for patrons' reviews, with the operator and with a scoped patron.

use axum::http::{header, StatusCode};
use bookclerk_control_plane::{
    change_patron_sharing, set_patron_scope, ConfigActor, PatchPatronSharing, PatronScope,
    RuleEffect, ScopeField, ScopeRule,
};
use bookclerk_library::{
    CatalogListing, FieldEdit, LibraryStore, ListingDetail, ListingOffer, NewBook, OfferAudience,
    PatronShare, Review, UserStateEdit,
};
use bookclerk_resolve as resolve;

/// Records an Audible listing of "Emma" the library does not hold: the
/// narration at $14.99 or, as `dramatised`, another recording at $19.99.
async fn pool(library: &LibraryStore, product: &str, dramatised: bool) {
    let cents = if dramatised { 1999 } else { 1499 };
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(if dramatised {
            resolve::ExpressionKind::Dramatisation
        } else {
            resolve::ExpressionKind::Narration
        }),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: "Emma".into(),
        credits: vec![("Jane Austen".into(), resolve::CreditRole::Author, None)],
        ..resolve::ListingDraft::default()
    };
    library
        .record_catalog_listings(&[CatalogListing {
            draft,
            detail: ListingDetail {
                authors: Some("Jane Austen".into()),
                ..ListingDetail::default()
            },
            offers: vec![ListingOffer {
                audience: OfferAudience::NonMember,
                price_cents: Some(cents),
                price_label: Some(format!("${}.99", cents / 100)),
                currency: Some("USD".into()),
                observed_at: chrono::Utc::now(),
            }],
        }])
        .await
        .expect("pool listing");
}

/// Sends `body` (a GET without one) as the operator, or with `cookie`.
async fn ask(
    app: &axum::Router,
    cookie: Option<&str>,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let request = axum::http::Request::builder().uri(uri);
    let request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, "Bearer op-token-book"),
    };
    let request = match body {
        Some(body) => request
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string())),
        None => request.body(axum::body::Body::empty()),
    };
    let response = app
        .clone()
        .oneshot(request.expect("request"))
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

#[tokio::test]
async fn a_books_page_reads_its_card_and_reviews_within_the_scope() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-book").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let mut held = NewBook::minimal("B001", "acct", "us", "Dune");
    held.authors = Some("Frank Herbert".into());
    let holding = library.upsert_book(&held).await.expect("book").holding_id;
    let dune = library
        .work_of_holding(&holding)
        .await
        .expect("read")
        .expect("a work");
    library
        .refresh_library_works(std::slice::from_ref(&dune))
        .await
        .expect("refresh");
    pool(&library, "B00E", false).await;
    pool(&library, "B0DE", true).await;

    // A store product: its card, and its work's id to open it by.
    let (status, book) = ask(&app, None, "/api/store-books/audible/B00E", None).await;
    assert_eq!(status, StatusCode::OK, "{book}");
    assert_eq!(book["held"], false);
    assert_eq!(book["card"]["title"], "Emma");
    assert_eq!(book["card"]["candidate_product_id"], "B00E");
    assert_eq!(book["card"]["purchase_hints"][0]["price_cents"], 1499);
    let emma = book["card"]["work_id"].as_str().expect("work").to_string();
    // The other recording's page shows that recording and its price.
    let (_, drama) = ask(&app, None, "/api/store-books/audible/B0DE", None).await;
    assert_eq!(drama["card"]["candidate_product_id"], "B0DE", "{drama}");
    assert_eq!(drama["card"]["purchase_hints"][0]["price_cents"], 1999);
    // A held book says so, by its product or its work.
    let (_, book) = ask(&app, None, "/api/store-books/audible/B001", None).await;
    assert_eq!(book["held"], true, "{book}");
    assert_eq!(book["recording_held"], true, "{book}");
    assert_eq!(book["card"]["work_id"], dune.as_str());
    let (status, book) = ask(&app, None, &format!("/api/works/{emma}/card"), None).await;
    assert_eq!(status, StatusCode::OK, "{book}");
    assert_eq!(book["card"]["title"], "Emma");
    let long = format!("/api/store-books/audible/{}", "x".repeat(300));
    for missing in [
        "/api/store-books/audible/NOPE",
        "/api/store-books/audible/%20",
        long.as_str(),
        "/api/works/nope/card",
    ] {
        let (status, _) = ask(&app, None, missing, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }

    // Two patrons review Dune; each reads the other's review, not their own.
    let mut patrons = Vec::new();
    for who in ["member-ext", "administrator-ext"] {
        let cookie = crate::auth::tests::portal_cookie_for(&library, "test", who).await;
        let user = library
            .get_portal_identity("test", who)
            .await
            .expect("read")
            .expect("identity")
            .user_id
            .expect("user");
        let review = Review {
            title: None,
            text: format!("{who} liked it"),
        };
        library
            .edit_title_state_and_review(
                user,
                &dune,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(4.0),
                    ..UserStateEdit::default()
                },
                Some((Some(&review), None)),
            )
            .await
            .expect("review");
        patrons.push((cookie, user));
    }
    let reviews = format!("/api/works/{dune}/reviews");
    let (status, page) = ask(&app, Some(&patrons[0].0), &reviews, None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 1);
    assert_eq!(page["reviews"][0]["text"], "administrator-ext liked it");
    assert_eq!(page["reviews"][0]["author"]["user_id"], patrons[1].1);
    assert_eq!(page["reviews"][0]["rating_overall"], 4.0);
    assert!(page["rating"]["overall"].is_null(), "one patron's stars");
    let (_, page) = ask(&app, None, &reviews, None).await;
    assert_eq!(page["total"], 2, "the operator reads both: {page}");

    // One who hides their reviews reads nobody's and is read by nobody; the
    // operator reads what is shared.
    let hide = |shares| [(PatronShare::Reviews, shares)];
    library
        .set_shares(patrons[0].1, &hide(false))
        .await
        .expect("hide");
    for (who, sharing, total) in [
        (Some(&patrons[0].0), false, 0),
        (Some(&patrons[1].0), true, 0),
        (None, true, 1),
    ] {
        let (_, page) = ask(&app, who.map(String::as_str), &reviews, None).await;
        assert_eq!(page["enabled"], true, "{page}");
        assert_eq!(page["sharing"], sharing, "{page}");
        assert_eq!(page["total"], total, "{page}");
    }
    library
        .set_shares(patrons[0].1, &hide(true))
        .await
        .expect("show");
    // The library's switch hides everybody's, whatever each patron chose.
    let switch = |reviews| PatchPatronSharing {
        places: None,
        stats: None,
        reviews: Some(reviews),
    };
    let actor = ConfigActor::Operator {
        id: "operator".into(),
    };
    change_patron_sharing(&library, &actor, switch(false))
        .await
        .expect("off");
    for who in [Some(patrons[0].0.as_str()), None] {
        let (_, page) = ask(&app, who, &reviews, None).await;
        assert_eq!(
            (&page["enabled"], &page["total"]),
            (&false.into(), &0.into())
        );
    }
    change_patron_sharing(&library, &actor, switch(true))
        .await
        .expect("on");

    // A patron who may see neither author finds no card and no review.
    let rule = |name: &str| ScopeRule {
        field: ScopeField::Author,
        value: name.into(),
        effect: RuleEffect::Exclude,
    };
    set_patron_scope(
        &library,
        patrons[0].1,
        Some(PatronScope {
            rules: vec![rule("Frank Herbert"), rule("Jane Austen")],
            ..PatronScope::default()
        }),
    )
    .await
    .expect("scope");
    let cookie = Some(patrons[0].0.as_str());
    for hidden in [
        "/api/store-books/audible/B00E",
        "/api/store-books/audible/B001",
        &format!("/api/works/{emma}/card"),
    ] {
        let (status, _) = ask(&app, cookie, hidden, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    }
    let (status, page) = ask(&app, cookie, &reviews, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 0, "{page}");

    // A narration in the library leaves the dramatised edition to wish for.
    let mut narrated = NewBook::minimal("B00E", "acct", "us", "Emma");
    narrated.authors = Some("Jane Austen".into());
    library.upsert_book(&narrated).await.expect("book");
    library
        .refresh_library_works(std::slice::from_ref(&emma))
        .await
        .expect("refresh");
    for (product, recording_held) in [("B00E", true), ("B0DE", false)] {
        let uri = format!("/api/store-books/audible/{product}");
        let (_, book) = ask(&app, None, &uri, None).await;
        assert_eq!(book["card"]["work_id"], emma.as_str(), "{book}");
        assert_eq!(book["held"], true, "{book}");
        assert_eq!(book["recording_held"], recording_held, "{book}");
    }
}

#[tokio::test]
async fn ratings_need_a_title_to_look_up() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness("op-token-book").await;
    let route = "/api/discover/title-ratings";
    let (status, _) = ask(&app, None, route, Some(serde_json::json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // No store or provider runs here, and the title names no id to ask by.
    let query = serde_json::json!({"title": "Emma"});
    let (status, found) = ask(&app, None, route, Some(query)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found, serde_json::json!({"sources": []}));
}
