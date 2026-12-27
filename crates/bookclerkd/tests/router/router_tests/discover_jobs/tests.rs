//! Router-driven tests of Discover's routes and wish intake
//! ([`crate::discover_jobs`]).

use super::*;

/// Answers one GET on the daemon's router as JSON.
async fn get(app: &axum::Router, uri: &str) -> (axum::http::StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// Sends an empty JSON `POST` to `uri` and decodes the JSON answer.
async fn post(app: &axum::Router, uri: &str) -> (axum::http::StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(uri)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from("{}"))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// Sends a JSON `POST` of `body` to `uri` and decodes the JSON answer.
async fn post_json(
    app: &axum::Router,
    uri: &str,
    body: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(uri)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// The uuid of the one library title stored.
async fn book_uuid(library: &bookclerk_library::LibraryStore) -> String {
    library
        .all_acquire_titles(None)
        .await
        .unwrap()
        .remove(0)
        .holding_id
}

/// Pending Discover jobs as `(kind, subject)` pairs.
async fn queued(library: &bookclerk_library::LibraryStore) -> Vec<(JobKind, String)> {
    let mut jobs: Vec<(JobKind, String)> = library
        .list_jobs(100)
        .await
        .unwrap()
        .into_iter()
        .filter(|j| matches!(j.kind, JobKind::DiscoverCandidates | JobKind::DiscoverFeed))
        .filter(|j| j.state == bookclerk_library::JobState::Pending)
        .map(|j| (j.kind, j.payload.subject.unwrap_or_default()))
        .collect();
    jobs.sort_by_key(|(kind, subject)| (kind.as_str().to_string(), subject.clone()));
    jobs
}

/// A wish records the library work it resolves to, and a sequel of an
/// owned book gets a catalog work of its own.
#[tokio::test]
async fn a_wish_stores_the_work_it_resolves_to() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    library
        .upsert_account("libro", "reader@example.com", "us", None, true, "libro")
        .await
        .unwrap();
    let mut book = bookclerk_library::NewBook::minimal("p1", "reader@example.com", "us", "Dune");
    book.source = "libro".into();
    book.plugin_key = "libro".into();
    book.authors = Some("Frank Herbert".into());
    library.upsert_book(&book).await.unwrap();
    let app = crate::api::router(std::sync::Arc::clone(&state), None);

    let wish = |title: &str| serde_json::json!({ "title": title, "authors": "Frank Herbert" });
    let (status, owned) = post_json(&app, "/api/wishlist", wish("Dune")).await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{owned}");
    let dune_work = library.work_of_holding(&book_uuid(&library).await).await;
    assert_eq!(
        owned["work_id"].as_str(),
        dune_work.unwrap().as_deref(),
        "{owned}"
    );
    let (status, sequel) = post_json(&app, "/api/wishlist", wish("Dune Messiah")).await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{sequel}");
    assert!(sequel["work_id"].is_string(), "{sequel}");
    assert_ne!(sequel["work_id"], owned["work_id"], "{sequel}");

    // Each wish waits in the intake for one drain job, which asks the
    // stores later and empties the intake.
    assert_eq!(library.catalog_intake_page(64).await.unwrap().len(), 2);
    let drains: Vec<_> = library
        .list_jobs(100)
        .await
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::IntakeDrain)
        .collect();
    assert_eq!(drains.len(), 1, "the two wishes share one drain");
    assert!(crate::wish_intake::sweep_intake(&state).await.unwrap());
    let summary = crate::wish_intake::run_intake_drain(&state, None)
        .await
        .unwrap();
    assert_eq!(summary, "drained 2 intake item(s)");
    assert!(library.catalog_intake_page(64).await.unwrap().is_empty());
    assert!(!crate::wish_intake::sweep_intake(&state).await.unwrap());
    let kept = library
        .get_title_request_by_uuid(owned["uuid"].as_str().unwrap())
        .await
        .unwrap()
        .expect("wish kept");
    assert_eq!(kept.status, bookclerk_library::RequestStatus::Open);
    assert_eq!(Some(kept.work_id.as_str()), owned["work_id"].as_str());
}

/// A storefront double that knows one edition and prices another.
#[derive(Default)]
struct EditionStore {
    /// SQL to run on the library while a wish's prices are looked up.
    meanwhile: Option<(bookclerk_library::LibraryStore, String)>,
    /// A title whose prices are answered only once a wish has been
    /// cancelled in the library.
    after_a_fold: Option<(bookclerk_library::LibraryStore, &'static str)>,
}

#[async_trait::async_trait]
impl bookclerk_source::ContentSource for EditionStore {
    fn id(&self) -> &str {
        "edstore"
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Password
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "edstore",
            name: "Edition store",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CatalogHit>> {
        Ok(Some(bookclerk_source::CatalogHit {
            product_id: product_id.to_string(),
            title: "Children of Time".into(),
            credits: vec![bookclerk_source::records::Credit {
                name: "Adrian Tchaikovsky".into(),
                role: bookclerk_source::records::CreditRole::Author,
                ..Default::default()
            }],
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..bookclerk_source::CatalogHit::default()
        }))
    }

    async fn purchase_hint(
        &self,
        opts: &bookclerk_source::PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<bookclerk_source::SourcePurchaseHint>> {
        if let Some((library, title)) = &self.after_a_fold {
            while opts.title.as_deref() == Some(*title)
                && library.list_wishlist(None).await.unwrap().len() > 1
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        if let Some((library, sql)) = &self.meanwhile {
            use sea_orm::ConnectionTrait as _;
            library.db().execute_unprepared(sql).await.unwrap();
        }
        Ok(Some(bookclerk_source::SourcePurchaseHint {
            product_id: "ED-PRICED".into(),
            title: Some("Children of Time".into()),
            price_cents: Some(1499),
            currency: Some("USD".into()),
            ..bookclerk_source::SourcePurchaseHint::default()
        }))
    }
}

/// Draining a wish asks the stores about the edition it names, pools
/// their answers, and keeps the wish open with the stores' rows.
#[tokio::test]
async fn a_drained_wish_pools_the_editions_its_stores_answer() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(EditionStore::default()));
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let (status, wish) = post_json(
        &app,
        "/api/wishlist",
        serde_json::json!({
            "title": "Children of Time",
            "authors": "Adrian Tchaikovsky",
            "store_editions": [{ "source": "edstore", "product_id": "ED-NAMED" }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
    let summary = crate::wish_intake::run_intake_drain(&state, None)
        .await
        .unwrap();
    assert_eq!(summary, "drained 1 intake item(s)");
    let row = library
        .get_title_request_by_uuid(wish["uuid"].as_str().unwrap())
        .await
        .unwrap()
        .expect("wish kept");
    assert_eq!(row.status, bookclerk_library::RequestStatus::Open);
    let sources = library.list_title_request_sources(row.id).await.unwrap();
    let products: Vec<&str> = sources.iter().map(|s| s.product_id.as_str()).collect();
    assert!(products.contains(&"ED-NAMED"), "{products:?}");
    // The price lookup found a further edition, which gains a row too.
    assert!(products.contains(&"ED-PRICED"), "{products:?}");
    let pooled = library
        .pooled_products(&[bookclerk_library::ListedProduct::new(
            "edstore", "us", "ED-NAMED",
        )])
        .await
        .unwrap();
    assert_eq!(pooled.len(), 1);
}

/// A wish the person changed while its store lookups ran keeps their
/// change, and gains none of the rows looked up for the wish as it was.
#[tokio::test]
async fn a_wish_changed_during_its_lookups_drops_what_they_found() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let other = library
        .upsert_book(&bookclerk_library::NewBook::minimal(
            "B0OTHER",
            "acct",
            "us",
            "Children of Ruin",
        ))
        .await
        .unwrap();
    let other = library
        .work_of_holding(&other.holding_id)
        .await
        .unwrap()
        .expect("a work");
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(EditionStore {
            meanwhile: Some((
                library.clone(),
                format!("UPDATE title_requests SET work_id = '{other}'"),
            )),
            ..EditionStore::default()
        }));
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let (status, wish) = post_json(
        &app,
        "/api/wishlist",
        serde_json::json!({
            "title": "Children of Time",
            "authors": "Adrian Tchaikovsky",
            // Its own second edition keeps the process-wide price cache of
            // other tests from answering.
            "store_editions": [
                { "source": "edstore", "product_id": "ED-NAMED" },
                { "source": "edstore", "product_id": "ED-CHANGED" },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
    crate::wish_intake::run_intake_drain(&state, None)
        .await
        .unwrap();
    let row = library
        .get_title_request_by_uuid(wish["uuid"].as_str().unwrap())
        .await
        .unwrap()
        .expect("wish kept");
    assert_eq!(row.work_id, other, "the person's change stands");
    let sources = library.list_title_request_sources(row.id).await.unwrap();
    assert!(
        sources.iter().all(|s| s.product_id != "ED-PRICED"),
        "{sources:?}"
    );
}

/// A wish another one folded into while its own lookups ran takes that
/// one's track and still gains the rows its lookups found.
#[tokio::test]
async fn a_wish_folded_into_during_its_lookups_keeps_what_they_found() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(EditionStore {
            after_a_fold: Some((library.clone(), "Children of Time")),
            ..EditionStore::default()
        }));
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let mut uuids = Vec::new();
    for body in [
        serde_json::json!({ "title": "Children of Time", "authors": "Adrian Tchaikovsky" }),
        serde_json::json!({
            "title": "Kinder der Zeit",
            "store_editions": [{ "source": "edstore", "product_id": "ED-NAMED" }],
        }),
    ] {
        let (status, wish) = post_json(&app, "/api/wishlist", body).await;
        assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
        uuids.push(wish["uuid"].as_str().unwrap().to_owned());
    }
    crate::wish_intake::run_intake_drain(&state, None)
        .await
        .unwrap();
    let kept = library
        .get_title_request_by_uuid(&uuids[0])
        .await
        .unwrap()
        .expect("wish kept");
    assert_eq!(kept.status, bookclerk_library::RequestStatus::Open);
    assert!(kept.edition_id.is_some(), "it took the folded wish's track");
    let sources = library.list_title_request_sources(kept.id).await.unwrap();
    // Only its own lookup wrote this row for the title it names.
    assert!(
        sources.iter().any(|s| s.product_id == "ED-PRICED"),
        "{sources:?}"
    );
}

/// A wish whose stores place it on a work the wisher already wishes for
/// folds into that wish, and the editions it brought move there.
#[tokio::test]
async fn a_folded_wish_moves_its_editions_to_the_surviving_wish() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(EditionStore::default()));
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    // Both wishes queue before either drains, so the second is not
    // matched at the door; the drain then finds both name one work.
    let mut uuids = Vec::new();
    for (title, own) in [
        ("Children of Time", "ED-FIRST"),
        ("Kinder der Zeit", "ED-SECOND"),
    ] {
        let (status, wish) = post_json(
            &app,
            "/api/wishlist",
            serde_json::json!({
                "title": title,
                "store_editions": [
                    { "source": "edstore", "product_id": "ED-NAMED" },
                    { "source": "edstore", "product_id": own },
                ],
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
        uuids.push(wish["uuid"].as_str().unwrap().to_owned());
    }
    assert_ne!(uuids[0], uuids[1]);
    crate::wish_intake::run_intake_drain(&state, None)
        .await
        .unwrap();
    let mut open = Vec::new();
    for uuid in &uuids {
        let row = library
            .get_title_request_by_uuid(uuid)
            .await
            .unwrap()
            .expect("wish row");
        if row.status == bookclerk_library::RequestStatus::Open {
            open.push(row);
        } else {
            assert_eq!(row.status, bookclerk_library::RequestStatus::Cancelled);
        }
    }
    assert_eq!(open.len(), 1, "one wish survives the fold");
    let products: Vec<String> = library
        .list_title_request_sources(open[0].id)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.product_id)
        .collect();
    for wanted in ["ED-FIRST", "ED-SECOND"] {
        assert!(products.iter().any(|p| p == wanted), "{products:?}");
    }
}

/// A wish whose title is over the listing limits names no work, so it is a
/// bad request.
#[tokio::test]
async fn an_overlong_wish_title_is_a_bad_request() {
    let files = tempfile::tempdir().unwrap();
    let (state, _library) = crate::node_api::tests::test_state(&files).await;
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let long = "x".repeat(10_000);
    let (status, body) =
        post_json(&app, "/api/wishlist", serde_json::json!({ "title": long })).await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn the_page_reads_stored_shelves_and_queues_what_is_stale() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state_with(
        &files,
        "[discovery]\nembeddings_enabled = false\n",
    )
    .await;
    let app = crate::api::router(std::sync::Arc::clone(&state), None);

    // An empty library answers at once and queues nothing.
    let (status, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{feed}");
    assert_eq!(feed["state"], "ready");
    assert!(queued(&library).await.is_empty());
    // A shelf the stored feed does not hold is not found, and a page
    // asked with a sort the route does not know is a bad request.
    let (status, _) = get(&app, "/api/discover/shelves/from_libro?limit=5").await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
    let (status, _) = get(&app, "/api/discover/shelves/from_libro?sort=rating").await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);

    library
        .upsert_account("libro", "reader@example.com", "us", None, true, "libro")
        .await
        .unwrap();
    let mut book = bookclerk_library::NewBook::minimal("p1", "reader@example.com", "us", "Dune");
    book.source = "libro".into();
    book.plugin_key = "libro".into();
    library.upsert_book(&book).await.unwrap();

    // No feed yet: placeholders, and the fetch is queued once.
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "preparing");
    assert!(feed["shelves"].as_array().unwrap().is_empty());
    get(&app, "/api/discover/recommendations").await;
    assert_eq!(
        queued(&library).await,
        vec![(JobKind::DiscoverCandidates, String::from("operator"))]
    );

    // The fetch runs (no stores deployed) and admits the ranking.
    let payload = JobPayload {
        subject: Some(String::from("operator")),
        ..JobPayload::default()
    };
    let summary = run_discover_candidates(&state, &payload, None)
        .await
        .unwrap();
    assert!(summary.starts_with("subject=operator"), "{summary}");
    assert!(queued(&library)
        .await
        .contains(&(JobKind::DiscoverFeed, String::from("operator"))));
    let summary = run_discover_feed(&state, &payload, None).await.unwrap();
    assert!(summary.contains("scope=household"), "{summary}");
    assert!(
        summary.ends_with("passes=1 vectors=local-hash-v1"),
        "{summary}"
    );

    // The handlers ran here, not under the worker, so their rows are
    // still pending: the page reports the rebuild as in progress.
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "refreshing");
    let (_, report) = get(&app, "/api/discover/status").await;
    assert_eq!(report["updating"], true);
    {
        use sea_orm::ConnectionTrait;
        library
            .db()
            .execute_unprepared(
                "UPDATE jobs SET state = 'succeeded' \
                 WHERE kind IN ('discover_candidates', 'discover_feed')",
            )
            .await
            .unwrap();
    }

    // A fetch that found nothing still counts as fresh: the feed is ready
    // and nothing more is queued.
    let jobs_before = queued(&library).await;
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "ready");
    assert!(feed["computed_at"].is_string());
    assert_eq!(queued(&library).await, jobs_before);

    let (status, report) = get(&app, "/api/discover/status").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{report}");
    assert_eq!(report["subject"], "operator");
    assert_eq!(report["ready"], true);
    assert_eq!(report["scope"], "household");
    assert!(report["candidates_fetched_at"].is_string());
    assert_eq!(report["updating"], false);

    // A choice made since the ranking, whose event never arrived: the
    // read sees the feed was ranked before it, still shows it, and
    // queues a ranking.
    let succeed = || async {
        use sea_orm::ConnectionTrait;
        library
            .db()
            .execute_unprepared("UPDATE jobs SET state = 'succeeded'")
            .await
            .unwrap();
    };
    library
        .set_taste_exclusion(
            &DiscoverSubject::Operator,
            &bookclerk_library::TasteWorkId::parse("w1").unwrap(),
            true,
        )
        .await
        .unwrap();
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "refreshing");
    assert!(feed["computed_at"].is_string());
    assert_eq!(
        queued(&library).await,
        vec![(JobKind::DiscoverFeed, String::from("operator"))]
    );
    run_discover_feed(&state, &payload, None).await.unwrap();
    succeed().await;
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "ready");
    assert!(queued(&library).await.is_empty());

    // What a patron may see changed while the feed was stored: it is
    // not shown, to anyone, until it is ranked again.
    let patron = library
        .create_user(bookclerk_library::UserRole::Member, Some("Patron"), None)
        .await
        .unwrap();
    bookclerk_control_plane::set_patron_scope(
        &library,
        patron.id,
        Some(bookclerk_control_plane::PatronScope {
            rules: vec![bookclerk_control_plane::ScopeRule {
                field: bookclerk_control_plane::ScopeField::Genre,
                value: "Fantasy".into(),
                effect: bookclerk_control_plane::RuleEffect::Exclude,
            }],
            explicit: Default::default(),
        }),
    )
    .await
    .unwrap();
    let (_, report) = get(&app, "/api/discover/status").await;
    assert_eq!(report["ready"], false);
    assert!(report["feed_computed_at"].is_null());
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "preparing");
    assert_eq!(feed["shelves"], serde_json::json!([]));
    assert!(feed["computed_at"].is_null());
    assert_eq!(
        queued(&library).await,
        vec![(JobKind::DiscoverFeed, String::from("operator"))]
    );
    run_discover_feed(&state, &payload, None).await.unwrap();
    succeed().await;
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "ready");
    let (_, report) = get(&app, "/api/discover/status").await;
    assert_eq!(report["ready"], true);

    // The Refresh button queues a fetch now and reports it.
    let (status, report) = post(&app, "/api/discover/refresh").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{report}");
    assert_eq!(report["updating"], true);
    assert_eq!(
        queued(&library).await,
        vec![(JobKind::DiscoverCandidates, String::from("operator"))]
    );
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "refreshing");
    // A second press finds the fetch waiting, which counts as queued.
    let (status, report) = post(&app, "/api/discover/refresh").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{report}");
    assert_eq!(queued(&library).await.len(), 1);
    {
        use sea_orm::ConnectionTrait;
        library
            .db()
            .execute_unprepared("UPDATE jobs SET state = 'succeeded'")
            .await
            .unwrap();
    }
    // A full job queue is reported, not answered as queued.
    let max_pending = std::mem::replace(&mut state.config.write().await.jobs.max_pending, 0);
    let (status, _) = post(&app, "/api/discover/refresh").await;
    assert_eq!(status, axum::http::StatusCode::TOO_MANY_REQUESTS);
    assert!(queued(&library).await.is_empty());
    state.config.write().await.jobs.max_pending = max_pending;

    // A feed another release wrote, which does not decode, counts as
    // missing, so the page shows placeholders until a ranking replaces it.
    library
        .put_discover_feed(
            &DiscoverSubject::Operator,
            "not a feed",
            SeedScope::Household,
            Some(Utc::now()),
        )
        .await
        .unwrap();
    let (_, report) = get(&app, "/api/discover/status").await;
    assert_eq!(report["ready"], false);
    let (_, feed) = get(&app, "/api/discover/recommendations").await;
    assert_eq!(feed["state"], "preparing");

    // A job without a subject fails instead of guessing one.
    assert!(run_discover_feed(&state, &JobPayload::default(), None)
        .await
        .is_err());
    assert!(
        run_discover_candidates(&state, &JobPayload::default(), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_job_list_names_the_book_its_error_and_how_to_try_again() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use bookclerk_library::{EnqueueJobSpec, EnqueueOutcome, JobPayload};

    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    library
        .upsert_book(&bookclerk_library::NewBook::minimal(
            "B0HOUND001",
            "acct",
            "us",
            "The Hound",
        ))
        .await
        .unwrap();
    let queued = library
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                title: Some("B0HOUND001".into()),
                account: Some("acct".into()),
                force: true,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 10,
            run_after: None,
        })
        .await
        .unwrap();
    let EnqueueOutcome::Created { id } = queued else {
        panic!("not queued: {queued:?}");
    };
    let claimed = library
        .claim_next_job(
            bookclerk_library::JobResourceClass::Network,
            &bookclerk_control_plane::local_lease_owner("node-den", "network-0"),
            60,
        )
        .await
        .unwrap()
        .expect("the job");
    let fence = claimed.fence().unwrap();
    library
        .set_job_progress(&fence, "1/1 acquiring The Hound")
        .await
        .unwrap();
    let (_, jobs) = get(&app, "/api/jobs").await;
    assert_eq!(jobs[0]["node_id"], "node-den");
    library
        .fail_job_without_retry(&fence, "store", "the store stopped answering")
        .await
        .unwrap();

    let (status, jobs) = get(&app, "/api/jobs").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let job = &jobs[0];
    assert_eq!(job["id"], id.as_str());
    assert_eq!(job["error"], "the store stopped answering");
    assert!(
        job.get("node_id").is_none(),
        "a finished job runs nowhere: {job}"
    );
    assert_eq!(job["book"]["title"], "The Hound");
    assert_eq!(job["title_id"], "B0HOUND001");
    assert_eq!(job["superseded"], false);
    assert_eq!(
        job["retry"],
        serde_json::json!({
            "action": "acquire",
            "account": "acct",
            "titles": ["B0HOUND001"],
            "force": true,
            "pdf_only": false,
        })
    );

    // The top bar's dot counts it until it is asked for again.
    let (_, report) = get(&app, "/api/status").await;
    assert_eq!(report["failed_jobs"], 1);
    library
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: claimed.payload.clone(),
            priority: 0,
            max_attempts: 3,
            max_pending: 10,
            run_after: None,
        })
        .await
        .unwrap();
    let (_, report) = get(&app, "/api/status").await;
    assert_eq!(report["failed_jobs"], 0);
    assert_eq!(report["active_scans"], 0);
    library
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 1,
            max_pending: 10,
            run_after: None,
        })
        .await
        .unwrap();
    let (_, report) = get(&app, "/api/status").await;
    assert_eq!(report["active_scans"], 1);

    let (status, open) = get(&app, "/api/events/deliveries?open=true").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(open, serde_json::json!([]));
}

/// Pools a listing of "All Systems Red" as a `kind` recording and returns
/// its work and edition.
async fn pool_recording(
    library: &bookclerk_library::LibraryStore,
    product: &str,
    kind: bookclerk_resolve::ExpressionKind,
) -> bookclerk_library::WishWork {
    use bookclerk_resolve as resolve;
    library
        .record_catalog_listings(&[bookclerk_library::CatalogListing {
            draft: resolve::ListingDraft {
                plugin_key: "audible".into(),
                marketplace: Some("us".into()),
                product_id: product.into(),
                work_kind: Some(resolve::WorkKind::Book),
                expression_kind: Some(kind),
                media_kind: Some(resolve::MediaKind::Audio),
                language: Some("en".into()),
                title: "All Systems Red".into(),
                credits: vec![("Martha Wells".into(), resolve::CreditRole::Author, None)],
                ..resolve::ListingDraft::default()
            },
            detail: bookclerk_library::ListingDetail::default(),
            offers: Vec::new(),
        }])
        .await
        .unwrap();
    let product = bookclerk_library::ListedProduct::new("audible", "us", product);
    let record = library
        .pooled_products(std::slice::from_ref(&product))
        .await
        .unwrap()
        .remove(&product)
        .expect("pooled");
    bookclerk_library::WishWork {
        work_id: record.work_id.expect("a work"),
        edition_id: Some(record.edition_id),
    }
}

/// Saves the wish a follow makes for `patron`: a work and an edition, with
/// no ASIN, ISBN or store edition.
async fn follow_made_wish(
    library: &bookclerk_library::LibraryStore,
    patron: &str,
    work: &bookclerk_library::WishWork,
) {
    let identity = library
        .upsert_portal_identity("test", patron, Some(patron))
        .await
        .unwrap();
    library
        .create_title_request_for(
            &bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: Some(identity.id),
                title: "All Systems Red".into(),
                authors: Some("Martha Wells".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: bookclerk_library::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            },
            Some(work),
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .unwrap();
}

/// The open wish an accepted `POST /api/wishlist` answer names, as stored.
async fn stored_wish(
    library: &bookclerk_library::LibraryStore,
    answer: &serde_json::Value,
) -> bookclerk_library::TitleRequestRecord {
    library
        .get_title_request_by_uuid(answer["uuid"].as_str().expect("uuid"))
        .await
        .unwrap()
        .expect("wish kept")
}

/// Joining a queue entry wishes for its very recording, though the card
/// has no identifier to find it by, and the drain leaves the wish there.
/// The entry of a wish for any recording stays apart from both.
#[tokio::test]
async fn joining_a_queue_entry_keeps_its_recording() {
    use bookclerk_resolve::ExpressionKind;
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(EditionStore::default()));
    let narrated = pool_recording(&library, "B0NARRATED", ExpressionKind::Narration).await;
    let dramatised = pool_recording(&library, "B0DRAMATIC", ExpressionKind::Dramatisation).await;
    assert_eq!(narrated.work_id, dramatised.work_id, "one work");
    follow_made_wish(&library, "ada", &narrated).await;
    follow_made_wish(&library, "ben", &dramatised).await;
    let anything = bookclerk_library::WishWork {
        work_id: narrated.work_id.clone(),
        edition_id: None,
    };
    follow_made_wish(&library, "cleo", &anything).await;

    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let queue = library.list_global_request_queue().await.unwrap();
    assert_eq!(queue.len(), 3, "{queue:?}");
    for entry in &queue {
        let (status, wish) = post_json(
            &app,
            "/api/wishlist",
            serde_json::json!({
                "title": entry.title,
                "authors": entry.authors,
                // A store edition of another book the card also carried.
                "store_editions": [{ "source": "edstore", "product_id": "ED-NAMED" }],
                "queue_entry": { "work_id": entry.work_id, "recording": entry.recording },
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
        let saved = stored_wish(&library, &wish).await;
        assert_eq!(saved.work_id, entry.work_id);
        assert_eq!(saved.edition_id, entry.edition_id, "{entry:?}");
        assert_eq!(saved.recording, entry.recording);

        crate::wish_intake::run_intake_drain(&state, None)
            .await
            .unwrap();
        let drained = stored_wish(&library, &wish).await;
        assert_eq!(drained.status, bookclerk_library::RequestStatus::Open);
        assert_eq!(drained.work_id, entry.work_id);
        assert_eq!(drained.edition_id, entry.edition_id, "{entry:?}");
        // Its own wish out of the way, the next entry is joined afresh.
        library
            .update_title_request_status(
                &drained.uuid,
                bookclerk_library::RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
    }
}

/// A named entry the queue does not show is not joined: the wish is placed
/// from its card, as one naming no entry is. An entry sent out of shape is
/// refused.
#[tokio::test]
async fn an_entry_the_queue_does_not_show_is_not_joined() {
    use bookclerk_resolve::ExpressionKind;
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let dramatised = pool_recording(&library, "B0DRAMATIC", ExpressionKind::Dramatisation).await;
    let app = crate::api::router(std::sync::Arc::clone(&state), None);
    let named = serde_json::json!({
        "work_id": dramatised.work_id,
        "recording": { "kind": "dramatisation", "abridged": false, "language": "en" },
    });
    let join = |entry: serde_json::Value| serde_json::json!({ "title": "Artificial Condition", "queue_entry": entry });

    // Nobody wishes for it, although the library knows the work.
    let (status, wish) = post_json(&app, "/api/wishlist", join(named.clone())).await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{wish}");
    assert_ne!(
        stored_wish(&library, &wish).await.work_id,
        dramatised.work_id
    );

    // Wished for, but the ranking found it in the library: hidden.
    follow_made_wish(&library, "ada", &dramatised).await;
    let key = library
        .request_queue_for_works(std::slice::from_ref(&dramatised.work_id))
        .await
        .unwrap()[0]
        .entry_key();
    let rank = |owned| bookclerk_library::QueueRank {
        entry_key: key.clone(),
        owned,
        taste_score: 0.0,
        reasons: Vec::new(),
    };
    library
        .replace_request_queue_ranks(&[rank(true)])
        .await
        .unwrap();
    let (_, wish) = post_json(&app, "/api/wishlist", join(named.clone())).await;
    assert_ne!(
        stored_wish(&library, &wish).await.work_id,
        dramatised.work_id
    );

    // Another recording than the one wished for.
    library
        .replace_request_queue_ranks(&[rank(false)])
        .await
        .unwrap();
    let mut narration = named.clone();
    narration["recording"]["kind"] = "narration".into();
    let (_, wish) = post_json(&app, "/api/wishlist", join(narration)).await;
    assert_ne!(
        stored_wish(&library, &wish).await.work_id,
        dramatised.work_id
    );

    // Shown: joined.
    let (_, wish) = post_json(&app, "/api/wishlist", join(named)).await;
    let saved = stored_wish(&library, &wish).await;
    assert_eq!(saved.work_id, dramatised.work_id);
    assert_eq!(saved.edition_id, dramatised.edition_id);

    for refused in [
        serde_json::json!({ "work_id": " " }),
        serde_json::json!({ "work_id": "w\u{0}" }),
        serde_json::json!({ "work_id": "w".repeat(257) }),
        serde_json::json!({ "work_id": "w", "edition_id": "e" }),
        serde_json::json!(["w"]),
    ] {
        let (status, _) = post_json(&app, "/api/wishlist", join(refused.clone())).await;
        assert_eq!(
            status,
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "{refused}"
        );
    }
}
