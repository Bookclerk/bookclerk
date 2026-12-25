//! Route tests for the series, person and Library browse pages, driven
//! through the router with the operator and with a scoped patron.

use axum::http::{header, StatusCode};
use bookclerk_library::{
    CatalogListing, LibraryStore, ListingDetail, ListingOffer, NewBook, OfferAudience,
};
use bookclerk_resolve as resolve;

/// Scans `title` onto `acct` by `author` and narrator, in the Audible
/// series "Dune" (`SDUNE`) at `position` when given; returns its work.
async fn scan(
    library: &LibraryStore,
    asin: &str,
    title: &str,
    author: &str,
    position: Option<&str>,
) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", title);
    book.authors = Some(author.into());
    book.narrators = Some("Scott Brick".into());
    if let Some(position) = position {
        book.series = Some("Dune".into());
        book.series_asin = Some("SDUNE".into());
        book.series_index = Some(position.into());
    }
    let saved = library.upsert_book(&book).await.expect("book");
    library
        .work_of_holding(&saved.holding_id)
        .await
        .expect("work read")
        .expect("a scanned title has a work")
}

/// Records book 3 of Dune as an Audible listing the library does not
/// hold, priced at $14.99.
async fn pool_book(library: &LibraryStore) {
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: "B003".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: "Children of Dune".into(),
        credits: vec![("Frank Herbert".into(), resolve::CreditRole::Author, None)],
        series: vec![("Dune".into(), Some("3".into()))],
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
                authors: Some("Frank Herbert".into()),
                series: Some("Dune".into()),
                series_index: Some("3".into()),
                ..ListingDetail::default()
            },
            offers: vec![ListingOffer {
                audience: OfferAudience::NonMember,
                price_cents: Some(1499),
                price_label: Some("$14.99".into()),
                currency: Some("USD".into()),
                observed_at: chrono::Utc::now(),
            }],
        }])
        .await
        .expect("pool listing");
}

/// GETs `uri` as the operator, or with `cookie`.
async fn get_json(
    app: &axum::Router,
    cookie: Option<&str>,
    uri: &str,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let request = axum::http::Request::builder().uri(uri);
    let request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, "Bearer op-token-pages"),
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

/// The `name` of every element of `list`.
fn names(list: &serde_json::Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn pages_show_held_books_then_store_cards_and_respect_a_scope() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-pages").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let ids = vec![
        scan(&library, "B001", "Dune", "Frank Herbert", Some("1")).await,
        scan(&library, "B002", "Dune Messiah", "Frank Herbert", Some("2")).await,
        scan(&library, "B009", "Piranesi", "Susanna Clarke", None).await,
    ];
    library.refresh_library_works(&ids).await.expect("refresh");
    pool_book(&library).await;

    // The Library's series list: one tile, two held books.
    let (status, list) = get_json(&app, None, "/api/library/series").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list["items"]), ["Dune"]);
    assert_eq!(list["items"][0]["works"], 2);
    let series_id = list["items"][0]["id"].as_str().expect("id").to_string();

    // The series page: two held entries, then the store's book 3 with its
    // price, and the sum of what is missing.
    let (status, page) = get_json(&app, None, &format!("/api/series/{series_id}")).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["name"], "Dune");
    assert_eq!(page["held"], 2);
    // As with the authors: no store id joins the two scanned works' people.
    assert_eq!(
        names(&page["narrators"]),
        ["Scott Brick", "Scott Brick"],
        "{page}"
    );
    let entries = page["entries"].as_array().expect("entries");
    let positions: Vec<_> = entries.iter().map(|e| e["position"].clone()).collect();
    assert_eq!(positions, ["1", "2", "3"], "{page}");
    assert!(entries[0]["held"].is_object());
    assert!(entries[2]["card"].is_object());
    assert_eq!(entries[2]["card"]["title"], "Children of Dune");
    assert_eq!(entries[2]["wished"], false);
    assert_eq!(page["missing"]["total_cents"], 1499, "{page}");
    assert_eq!(page["missing"]["source"], "audible");
    // The series' Audible id has never been listed, but no listing store
    // runs here, so nothing is queued.
    assert_eq!(page["store"]["filling"], false);

    // The names of a work link to the pages.
    let dune = &ids[0];
    let (status, names_of) = get_json(&app, None, &format!("/api/works/{dune}/entities")).await;
    assert_eq!(status, StatusCode::OK, "{names_of}");
    assert_eq!(names(&names_of["series"]), ["Dune"]);
    assert_eq!(names(&names_of["authors"]), ["Frank Herbert"]);
    assert_eq!(names(&names_of["narrators"]), ["Scott Brick"]);
    let author = names_of["authors"][0]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // The author page: their held book and their series; the narrator page
    // of the same work lists it too.
    let (status, person) = get_json(&app, None, &format!("/api/contributors/{author}")).await;
    assert_eq!(status, StatusCode::OK, "{person}");
    assert_eq!(person["role"], "author");
    assert_eq!(person["held"].as_array().map(Vec::len), Some(1));
    assert_eq!(names(&person["series"]), ["Dune"]);
    assert_eq!(names(&person["collaborators"]), ["Scott Brick"]);
    let narrator = names_of["narrators"][0]["id"].as_str().expect("id");
    let (status, person) = get_json(
        &app,
        None,
        &format!("/api/contributors/{narrator}?role=narrator"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{person}");
    assert_eq!(person["held"].as_array().map(Vec::len), Some(1));
    assert_eq!(names(&person["collaborators"]), ["Frank Herbert"]);
    let (status, _) = get_json(
        &app,
        None,
        &format!("/api/contributors/{narrator}?role=editor"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get_json(&app, None, "/api/series/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get_json(&app, None, "/api/contributors/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Authors page by page: Frank Herbert twice (no store id joins the
    // two scanned works), then Susanna Clarke.
    let (status, first) = get_json(&app, None, "/api/library/authors?limit=2").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(names(&first["items"]), ["Frank Herbert", "Frank Herbert"]);
    let cursor = first["next_cursor"].as_str().expect("a next page");
    let (_, second) = get_json(
        &app,
        None,
        &format!("/api/library/authors?limit=2&cursor={cursor}"),
    )
    .await;
    assert_eq!(names(&second["items"]), ["Susanna Clarke"]);
    assert!(second["next_cursor"].is_null());
    let (status, _) = get_json(&app, None, "/api/library/narrators?cursor=nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A patron whose scope hides Frank Herbert finds neither his series
    // nor his page, and no tile names them.
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .expect("identity")
        .user_id
        .expect("a member user");
    set_patron_scope(
        &library,
        member,
        Some(PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Frank Herbert".into(),
                effect: RuleEffect::Exclude,
            }],
            ..PatronScope::default()
        }),
    )
    .await
    .expect("scope");
    let (status, _) = get_json(&app, Some(&cookie), &format!("/api/series/{series_id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get_json(&app, Some(&cookie), &format!("/api/contributors/{author}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = get_json(&app, Some(&cookie), "/api/library/series").await;
    assert_eq!(names(&list["items"]), Vec::<String>::new());
    let (_, list) = get_json(&app, Some(&cookie), "/api/library/authors").await;
    assert_eq!(names(&list["items"]), ["Susanna Clarke"]);
    let (status, names_of) =
        get_json(&app, Some(&cookie), &format!("/api/works/{dune}/entities")).await;
    assert_eq!(status, StatusCode::OK);
    // The work itself is hidden, so its narrator, whom no rule names, is
    // not listed either.
    assert_eq!(names_of["authors"], serde_json::json!([]), "{names_of}");
    assert_eq!(names_of["narrators"], serde_json::json!([]), "{names_of}");
    assert_eq!(names_of["series"], serde_json::json!([]), "{names_of}");
    // A work the scope admits still lists its names.
    let piranesi = &ids[2];
    let (_, names_of) = get_json(
        &app,
        Some(&cookie),
        &format!("/api/works/{piranesi}/entities"),
    )
    .await;
    assert_eq!(names(&names_of["authors"]), ["Susanna Clarke"]);
    assert_eq!(names(&names_of["narrators"]), ["Scott Brick"]);
}

#[tokio::test]
async fn a_series_page_splits_its_recordings_into_tracks() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-pages").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let ids = vec![
        scan(&library, "B001", "Dune", "Frank Herbert", Some("1")).await,
        scan(&library, "B002", "Dune Messiah", "Frank Herbert", Some("2")).await,
    ];
    library.refresh_library_works(&ids).await.expect("refresh");
    pool_book(&library).await;
    // A full-cast dramatisation of book 1, sold in the same series.
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: "B0D1".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Dramatisation),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: "Dune (Dramatized Adaptation)".into(),
        credits: vec![("Frank Herbert".into(), resolve::CreditRole::Author, None)],
        series: vec![("Dune".into(), Some("1".into()))],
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
                authors: Some("Frank Herbert".into()),
                series: Some("Dune".into()),
                series_index: Some("1".into()),
                ..ListingDetail::default()
            },
            offers: Vec::new(),
        }])
        .await
        .expect("dramatisation listing");

    let (_, list) = get_json(&app, None, "/api/library/series").await;
    let series_id = list["items"][0]["id"].as_str().expect("id").to_string();

    // By default the page shows the track the library holds most of.
    let (status, page) = get_json(&app, None, &format!("/api/series/{series_id}")).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["track"], "narration:full:en", "{page}");
    let tracks = page["tracks"].as_array().expect("tracks");
    let keys: Vec<_> = tracks.iter().map(|t| t["key"].clone()).collect();
    assert_eq!(
        keys,
        ["dramatisation:full:en", "narration:full:en"],
        "{page}"
    );
    assert_eq!(tracks[0]["entries"], 1);
    assert_eq!(tracks[0]["held"], 0);
    assert_eq!(tracks[0]["recording"]["kind"], "dramatisation");
    assert_eq!(tracks[1]["entries"], 3);
    assert_eq!(tracks[1]["held"], 2);
    assert_eq!(page["held"], 2);
    let titles: Vec<_> = page["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["position"].clone())
        .collect();
    assert_eq!(titles, ["1", "2", "3"], "{page}");

    // The dramatised track: book 1 is not held there, so it is a card.
    let (status, page) = get_json(
        &app,
        None,
        &format!("/api/series/{series_id}?track=dramatisation:full:en"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["track"], "dramatisation:full:en");
    assert_eq!(page["held"], 0, "{page}");
    let entries = page["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 1, "{page}");
    assert!(entries[0]["held"].is_null(), "{page}");
    assert_eq!(entries[0]["card"]["title"], "Dune (Dramatized Adaptation)");

    // An unknown track falls back to the default one.
    let (status, page) = get_json(&app, None, &format!("/api/series/{series_id}?track=nope")).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["track"], "narration:full:en");
}

/// Sends `method uri` with `body` as the caller `auth` names (a header and
/// its value), and answers the status and the error message, if any.
async fn send(
    app: &axum::Router,
    auth: (header::HeaderName, &str),
    method: &str,
    uri: &str,
    body: &str,
) -> (StatusCode, String) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .header(auth.0, auth.1)
                .header(header::CONTENT_TYPE, "application/json")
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
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    (
        status,
        json["error"].as_str().unwrap_or_default().to_string(),
    )
}

#[tokio::test]
async fn a_person_page_credits_its_biography_and_an_administrator_may_write_one() {
    use bookclerk_library::PersonProfile;
    use bookclerk_plugin_abi::{PersonBiography, PersonPicture};

    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-pages").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let work = scan(&library, "B001", "Dune", "Frank Herbert", None).await;
    library.refresh_library_works(&[work]).await.expect("index");
    let now = chrono::Utc::now();
    for person in library
        .people_due_for_lookup(&["wikipedia".to_string()], now, 10)
        .await
        .expect("due")
    {
        library
            .record_person_lookup(
                &person.contributor_id,
                &[PersonProfile {
                    provider: "wikipedia".into(),
                    biography: Some(PersonBiography {
                        language: "en".into(),
                        text: "From Wikipedia.".into(),
                        source_name: "Wikipedia".into(),
                        source_url: Some("https://en.wikipedia.org/w/index.php?oldid=1".into()),
                        revision: Some("1".into()),
                        licence: Some("CC-BY-SA-4.0".into()),
                    }),
                    picture: Some(PersonPicture {
                        image_url: "https://upload.wikimedia.org/a.jpg".into(),
                        source_name: "Wikimedia Commons".into(),
                        source_url: None,
                        credit: Some("A. Photographer".into()),
                        licence: Some("CC BY-SA 4.0".into()),
                    }),
                }],
                &[],
                now,
            )
            .await
            .expect("record");
    }

    // The list shows the picture, and a series has none.
    let (_, list) = get_json(&app, None, "/api/library/narrators").await;
    let tile = &list["items"][0];
    assert_eq!(tile["name"], "Scott Brick");
    assert!(
        tile["picture_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/api/covers/")),
        "{tile}"
    );
    let id = tile["id"].as_str().expect("id");
    let page_uri = format!("/api/contributors/{id}?role=narrator");
    let (_, page) = get_json(&app, None, &page_uri).await;
    let about = &page["about"];
    assert_eq!(about["biography"]["text"], "From Wikipedia.");
    assert_eq!(
        about["biography"]["source"],
        serde_json::json!({
            "provider": "wikipedia",
            "name": "Wikipedia",
            "url": "https://en.wikipedia.org/w/index.php?oldid=1",
            "licence": "CC-BY-SA-4.0"
        })
    );
    assert_eq!(about["picture"]["source"]["credit"], "A. Photographer");
    assert_eq!(about["filling"], false);
    assert_eq!(about["editable"], true);

    // A Member reads it and may not write one; an Administrator may.
    let member = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let admin = crate::auth::tests::portal_cookie_for(&library, "test", "administrator-ext").await;
    let (_, page) = get_json(&app, Some(&member), &page_uri).await;
    assert_eq!(page["about"]["editable"], false);
    let uri = format!("/api/contributors/{id}/biography");
    let written = r#"{"text":" Written here.\r\n\r\nTwice. "}"#;
    let (status, error) = send(&app, (header::COOKIE, &member), "PUT", &uri, written).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    let (status, error) = send(
        &app,
        (header::COOKIE, &admin),
        "PUT",
        &uri,
        r#"{"text":"  "}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error, "a biography needs some text");
    let (status, _) = send(
        &app,
        (header::COOKIE, &admin),
        "PUT",
        "/api/contributors/nope/biography",
        written,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, error) = send(&app, (header::COOKIE, &admin), "PUT", &uri, written).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{error}");
    let (_, page) = get_json(&app, Some(&member), &page_uri).await;
    assert_eq!(
        page["about"]["biography"],
        serde_json::json!({"text": "Written here.\n\nTwice."}),
        "the library's own comes first and carries no source"
    );
    // The picture still comes from its source.
    assert_eq!(page["about"]["picture"]["source"]["provider"], "wikipedia");

    let (status, _) = send(&app, (header::COOKIE, &member), "DELETE", &uri, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&app, (header::COOKIE, &admin), "DELETE", &uri, "").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, page) = get_json(&app, Some(&member), &page_uri).await;
    assert_eq!(page["about"]["biography"]["text"], "From Wikipedia.");
}

/// A store's plugin key may be a folder on the server, so its credit and its
/// link name the store.
#[tokio::test]
async fn a_person_page_calls_a_store_by_its_name() {
    use bookclerk_library::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
    use bookclerk_source::ContentSource;

    let (state, app, library) = crate::auth::tests::phase2_harness("op-token-pages").await;
    let store = super::super::store_connect::tests::PasswordStore;
    let store_key = store.plugin_key().to_string();
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(store));
    let draft = resolve::ListingDraft {
        plugin_key: store_key.clone(),
        marketplace: Some("us".into()),
        product_id: "P1".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: "Artemis".into(),
        credits: vec![("Andy Weir".into(), resolve::CreditRole::Author, None)],
        store_ids: vec![resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Contributor),
            name: "Andy Weir".into(),
            value: "WEIR".into(),
        }],
        ..resolve::ListingDraft::default()
    };
    let recorded = library
        .record_catalog_listings(&[CatalogListing {
            draft,
            detail: ListingDetail::default(),
            offers: Vec::new(),
        }])
        .await
        .expect("pool listing");
    let listing = recorded.ids[0].clone().expect("a valid listing");
    let work = library
        .works_of_listings(&[listing])
        .await
        .expect("works")
        .remove(0);
    let now = chrono::Utc::now();
    library
        .want_store_entities_for_works(std::slice::from_ref(&work), now)
        .await
        .expect("wanted");
    let key = StoreEntityKey {
        kind: StoreEntityKindKey::Contributor,
        scheme: store_key.clone(),
        marketplace: "us".into(),
        value: "WEIR".into(),
    };
    let profile = StoreEntityProfile {
        found: true,
        description: Some("Writes about Mars.".into()),
        image_url: Some("https://img.example/weir.jpg".into()),
        page_url: Some("https://store.example/weir".into()),
        ..StoreEntityProfile::default()
    };
    library
        .record_store_entity_fill(&key, &profile, now)
        .await
        .expect("filled");

    let (_, names_of) = get_json(&app, None, &format!("/api/works/{work}/entities")).await;
    let id = names_of["authors"][0]["id"].as_str().expect("id");
    let uri = format!("/api/contributors/{id}?role=author");
    let (_, page) = get_json(&app, None, &uri).await;
    let credit = serde_json::json!({
        "provider": store_key,
        "name": "Password store",
        "url": "https://store.example/weir"
    });
    assert_eq!(page["about"]["biography"]["source"], credit, "{page}");
    assert_eq!(page["about"]["picture"]["source"], credit, "{page}");
    assert_eq!(page["store"]["source"], "pwstore", "{page}");
}
