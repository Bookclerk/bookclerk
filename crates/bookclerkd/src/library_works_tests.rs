//! Tests of the library works routes, driven through their handlers.

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use bookclerk_library::{LibraryStore, NewBook, StoreGenres, WorkGenre};
use chrono::Utc;

use super::*;

/// Scans `title` (product `asin`) onto account `acct` and returns its work.
async fn scan(library: &LibraryStore, asin: &str, title: &str, author: &str) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", title);
    book.authors = Some(author.into());
    let saved = library.upsert_book(&book).await.expect("book");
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

#[tokio::test]
async fn conditional_pages_skip_unchanged_rows_and_recover_after_missed_refreshes() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, ids) = library_with_three_works(&files).await;
    let browse = |revision| WorksQuery {
        since: Some(revision),
        limit: Some(1),
        ..WorksQuery::default()
    };
    let first = list(&state, browse(String::new())).await;
    let revision = first.revision.unwrap();
    assert_eq!(first.works.len(), 1);
    let unchanged = list(&state, browse(revision.clone())).await;
    assert_eq!(unchanged.changed_ids, Some(Vec::new()));
    assert!(unchanged.works.is_empty());
    library.refresh_library_works(&ids[..1]).await.unwrap();
    let updated = list(&state, browse(revision)).await;
    assert_eq!(updated.changed_ids, Some(ids[..1].to_vec()));
    let latest = updated.revision.expect("updated revision");
    let (context, _) = latest.rsplit_once('.').unwrap();
    for token in [
        "other-store.1".to_string(),
        format!("{context}."),
        format!("{context}.-1"),
        format!("{context}.+1"),
        format!("{context}.01"),
        format!("{context}.{}", i64::MAX),
        format!("{context}.9223372036854775808"),
    ] {
        let replacement = list(&state, browse(token.clone())).await;
        assert_eq!(replacement.works.len(), 1, "{token}");
        assert_eq!(replacement.changed_ids, None, "{token}");
        assert_eq!(replacement.revision.as_deref(), Some(latest.as_str()));
    }

    // A second store advances the shared counter without recording that change
    // in this node's history. Its next local refresh cannot fill the gap.
    let other = LibraryStore::from_connection(library.db().clone());
    other.refresh_library_works(&ids[1..2]).await.unwrap();
    library.refresh_library_works(&ids[2..]).await.unwrap();
    let missed = list(&state, browse(latest.clone())).await;
    assert_eq!(missed.works.len(), 1);
    assert_eq!(missed.changed_ids, None);
    assert_ne!(missed.revision.as_deref(), Some(latest.as_str()));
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

tokio::task_local! {
    /// Pauses just this request after its first revision read.
    static BROWSE_READ: Arc<tokio::sync::Barrier>;
}

/// Lets a test commit a rename while a page is being assembled.
pub(super) async fn after_browse_revision_read() {
    if let Ok(gate) = BROWSE_READ.try_with(Arc::clone) {
        gate.wait().await;
        gate.wait().await;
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

/// Lists works with `query`, unwrapping a success.
async fn list(state: &Arc<AppState>, query: WorksQuery) -> WorksPage {
    list_works(State(state.clone()), HeaderMap::new(), Query(query))
        .await
        .map(|Json(page)| page)
        .map_err(|(status, Json(body))| (status, body.error))
        .expect("page")
}

#[tokio::test]
async fn a_work_with_a_stored_cover_lists_a_cover_path() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, ids) = library_with_three_works(&files).await;
    // A title's enrichment stores its cover on the work, after the link
    // that indexed it; the list shows it without another refresh.
    let work = bookclerk_library::entities::works::Entity::find_by_id(ids[1].clone())
        .one(library.db())
        .await
        .expect("read")
        .expect("work");
    let mut am: bookclerk_library::entities::works::ActiveModel = work.into();
    am.cover_url = Set(Some("https://img.example/dune.jpg".into()));
    am.update(library.db()).await.expect("cover");
    let page = list(&state, WorksQuery::default()).await;
    let dune = page.works.iter().find(|w| w.title == "Dune").expect("Dune");
    let path = dune
        .cover_path
        .as_deref()
        .expect("the work's cover is listed");
    assert!(path.starts_with("/api/covers/"), "{path}");
    let hobbit = page
        .works
        .iter()
        .find(|w| w.title == "The Hobbit")
        .expect("The Hobbit");
    assert!(hobbit.cover_path.is_none(), "no cover is known for it");
}

#[tokio::test]
async fn works_page_by_cursor_in_title_order() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, _ids) = library_with_three_works(&files).await;
    let mut titles = Vec::new();
    let mut cursor = None;
    loop {
        let page = list(
            &state,
            WorksQuery {
                limit: Some(2),
                cursor: cursor.take(),
                ..WorksQuery::default()
            },
        )
        .await;
        titles.extend(page.works.iter().map(|w| w.title.clone()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(titles, ["Anathem", "Dune", "The Hobbit"]);

    let page = list(
        &state,
        WorksQuery {
            sort: Some(WorkSortParam::Author),
            media_kind: Some(MediaKindJson::Audio),
            kind: Some(WorkKindJson::Book),
            status: Some(AcquireStatus::NotAcquired),
            account: Some("acct".into()),
            ..WorksQuery::default()
        },
    )
    .await;
    let first = &page.works[0];
    assert_eq!(first.title, "Dune", "Herbert sorts before Stephenson");
    assert_eq!(first.kind, WorkKindJson::Book);
    assert_eq!(first.media_kinds, [MediaKindJson::Audio]);
    assert_eq!(first.holding_count, 1);
    assert!(first.cover_path.is_none(), "a scanned edition has no cover");
    assert!(page.next_cursor.is_none());

    let none = list(
        &state,
        WorksQuery {
            kind: Some(WorkKindJson::Podcast),
            ..WorksQuery::default()
        },
    )
    .await;
    assert!(none.works.is_empty());
}

#[tokio::test]
async fn a_bad_cursor_or_one_of_another_order_is_a_400() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, _ids) = library_with_three_works(&files).await;
    let refused = list_works(
        State(state.clone()),
        HeaderMap::new(),
        Query(WorksQuery {
            cursor: Some("not a cursor".into()),
            ..WorksQuery::default()
        }),
    )
    .await
    .err()
    .map(|(status, Json(body))| (status, body.error));
    assert_eq!(
        refused,
        Some((StatusCode::BAD_REQUEST, "invalid page cursor".into()))
    );

    let title_cursor = list(
        &state,
        WorksQuery {
            limit: Some(1),
            ..WorksQuery::default()
        },
    )
    .await
    .next_cursor
    .expect("more pages");
    let status = list_works(
        State(state.clone()),
        HeaderMap::new(),
        Query(WorksQuery {
            sort: Some(WorkSortParam::Added),
            cursor: Some(title_cursor),
            ..WorksQuery::default()
        }),
    )
    .await
    .err()
    .map(|(status, _)| status);
    assert_eq!(status, Some(StatusCode::BAD_REQUEST));
}

/// Builds the works search index for `library` under `state`'s files.
async fn index_works(state: &Arc<AppState>, library: &LibraryStore) {
    let dir = state.config.read().await.paths().search_index_dir.clone();
    let index = WorkSearchIndex::open(&dir).expect("works index");
    index.rebuild(library).await.expect("rebuild");
}

/// Lists works with `query`, unwrapping a refusal into its status and message.
async fn refused(state: &Arc<AppState>, query: WorksQuery) -> Option<(StatusCode, String)> {
    list_works(State(state.clone()), HeaderMap::new(), Query(query))
        .await
        .err()
        .map(|(status, Json(body))| (status, body.error))
}

#[tokio::test]
async fn a_search_pages_its_matches_and_applies_the_filters() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, ids) = library_with_three_works(&files).await;
    index_works(&state, &library).await;

    let page = list(
        &state,
        WorksQuery {
            q: Some("dune".into()),
            ..WorksQuery::default()
        },
    )
    .await;
    assert_eq!(page.works.len(), 1);
    assert_eq!(page.works[0].id, ids[1]);
    assert!(page.next_cursor.is_none());

    // Every title has an author, so an author-or-title query matches all
    // three; paging one at a time walks each exactly once.
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = list(
            &state,
            WorksQuery {
                q: Some("tolkien OR herbert OR stephenson".into()),
                limit: Some(1),
                cursor: cursor.take(),
                ..WorksQuery::default()
            },
        )
        .await;
        seen.extend(page.works.iter().map(|w| w.id.clone()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    seen.sort();
    let mut all = ids.clone();
    all.sort();
    assert_eq!(seen, all);

    let filtered = list(
        &state,
        WorksQuery {
            q: Some("dune".into()),
            kind: Some(WorkKindJson::Podcast),
            ..WorksQuery::default()
        },
    )
    .await;
    assert!(filtered.works.is_empty(), "the filters apply to matches");

    // The title search's shortcuts are plain words here, and store ids
    // match whatever their case.
    for q in [
        "dune finished",
        "dune -acquired",
        "productid:B002",
        "asin:b002",
    ] {
        let page = list(
            &state,
            WorksQuery {
                q: Some(q.into()),
                ..WorksQuery::default()
            },
        )
        .await;
        assert_eq!(page.works.len(), 1, "{q}");
        assert_eq!(page.works[0].id, ids[1], "{q}");
    }
}

#[tokio::test]
async fn a_filtered_search_skips_matches_the_filters_drop() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, _ids) = library_with_three_works(&files).await;
    library
        .upsert_account("audible", "other", "us", None, true, "audible")
        .await
        .expect("account");
    let mut book = NewBook::minimal("B004", "other", "us", "Neuromancer");
    book.authors = Some("William Gibson".into());
    let saved = library.upsert_book(&book).await.expect("book");
    let other = library
        .work_of_holding(&saved.holding_id)
        .await
        .expect("work read")
        .expect("a work");
    library
        .refresh_library_works(std::slice::from_ref(&other))
        .await
        .expect("refresh");
    index_works(&state, &library).await;

    // All four match; only one is held on the other account, wherever it
    // ranks. Paging one at a time finds it exactly once.
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = list(
            &state,
            WorksQuery {
                q: Some("tolkien OR herbert OR stephenson OR gibson".into()),
                account: Some("other".into()),
                limit: Some(1),
                cursor: cursor.take(),
                ..WorksQuery::default()
            },
        )
        .await;
        seen.extend(page.works.iter().map(|w| w.id.clone()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(seen, [other]);
}

#[tokio::test]
async fn a_search_refuses_a_bad_query_or_another_querys_cursor() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, _ids) = library_with_three_works(&files).await;
    index_works(&state, &library).await;

    let bad = refused(
        &state,
        WorksQuery {
            q: Some("title:(".into()),
            ..WorksQuery::default()
        },
    )
    .await;
    assert!(
        matches!(&bad, Some((StatusCode::BAD_REQUEST, m)) if m.starts_with("invalid search query")),
        "{bad:?}"
    );

    let cursor = list(
        &state,
        WorksQuery {
            q: Some("tolkien OR herbert".into()),
            limit: Some(1),
            ..WorksQuery::default()
        },
    )
    .await
    .next_cursor
    .expect("more matches");
    assert_eq!(
        refused(
            &state,
            WorksQuery {
                q: Some("tolkien OR herbert".into()),
                account: Some("acct".into()),
                cursor: Some(cursor.clone()),
                ..WorksQuery::default()
            },
        )
        .await,
        Some((
            StatusCode::BAD_REQUEST,
            "page cursor belongs to another query or other filters".into()
        )),
        "a cursor is bound to its filters"
    );
    assert_eq!(
        refused(
            &state,
            WorksQuery {
                q: Some("dune".into()),
                cursor: Some(cursor),
                ..WorksQuery::default()
            },
        )
        .await,
        Some((
            StatusCode::BAD_REQUEST,
            "page cursor belongs to another query or other filters".into()
        ))
    );
    assert_eq!(
        refused(
            &state,
            WorksQuery {
                q: Some("dune".into()),
                cursor: Some("not a cursor".into()),
                ..WorksQuery::default()
            },
        )
        .await,
        Some((StatusCode::BAD_REQUEST, "invalid page cursor".into()))
    );
}

#[tokio::test]
async fn a_search_before_the_works_index_is_built_is_a_503() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, _ids) = library_with_three_works(&files).await;
    let status = refused(
        &state,
        WorksQuery {
            q: Some("dune".into()),
            ..WorksQuery::default()
        },
    )
    .await
    .map(|(status, _)| status);
    assert_eq!(status, Some(StatusCode::SERVICE_UNAVAILABLE));
}

/// Fills a page from `window` with chunks of `chunk`, keeping the ids in
/// `kept` as the filters would, and counts the lookups.
async fn fill(
    window: &[&str],
    kept: &[&str],
    limit: usize,
    chunk: usize,
) -> (Vec<String>, usize, usize) {
    let window: Vec<String> = window.iter().map(|s| (*s).to_string()).collect();
    let mut lookups = 0;
    let (rows, used) = fill_search_page(
        &window,
        limit,
        chunk,
        |id: &String| id.as_str(),
        |part| {
            lookups += 1;
            let found: Vec<String> = part
                .into_iter()
                .filter(|id| kept.contains(&id.as_str()))
                .collect();
            async move { Ok::<_, std::convert::Infallible>(found) }
        },
    )
    .await
    .expect("infallible");
    (rows, used, lookups)
}

#[tokio::test]
async fn a_search_page_fills_across_chunks_and_stops_past_its_last_match() {
    let window = ["a", "b", "c", "d", "e", "f", "g"];
    // The filters drop a, b and d: the page of two fills in the second
    // chunk, at e, so the next page starts at f.
    assert_eq!(
        fill(&window, &["c", "e", "f", "g"], 2, 3).await,
        (vec!["c".into(), "e".into()], 5, 2)
    );
    // Nothing passes: the whole window is used, one lookup per chunk, and
    // the page is empty (the route then puts its cursor past the window).
    assert_eq!(fill(&window, &[], 2, 3).await, (Vec::new(), 7, 3));
    // Too few pass to fill the page: a short page over the whole window.
    assert_eq!(fill(&window, &["g"], 2, 3).await, (vec!["g".into()], 7, 3));
    // The page fills exactly at a chunk's end.
    assert_eq!(
        fill(&window, &["a", "b", "c"], 3, 3).await,
        (vec!["a".into(), "b".into(), "c".into()], 3, 1)
    );
}

#[tokio::test]
async fn a_work_reads_with_its_editions_or_is_a_404() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, ids) = library_with_three_works(&files).await;
    let Json(detail) = get_work(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(ids[0].clone()),
    )
    .await
    .map_err(|(status, _)| status)
    .expect("detail");
    assert_eq!(detail.title, "The Hobbit");
    assert_eq!(detail.authors, ["J. R. R. Tolkien"]);
    assert!(detail.state.is_none(), "the operator has no own state");
    let edition = &detail.editions[0];
    assert_eq!(edition.media_kind, MediaKindJson::Audio);
    assert_eq!(edition.listings[0].product_id, "B001");
    assert!(matches!(
        &edition.listings[0].holdings[0].holder,
        HolderJson::Account { account_id, .. } if account_id == "acct"
    ));

    let missing = get_work(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath("no-such-work".into()),
    )
    .await
    .err()
    .map(|(status, Json(body))| (status, body.error));
    assert_eq!(
        missing,
        Some((StatusCode::NOT_FOUND, "work no-such-work not found".into()))
    );
}

/// The cover route's refusal for `edition`, as status and message.
async fn cover_refusal(state: &Arc<AppState>, edition: &str) -> (StatusCode, String) {
    match get_edition_cover(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(edition.to_string()),
    )
    .await
    {
        Ok(res) => panic!("expected a refusal, got {}", res.status()),
        Err((status, Json(body))) => (status, body.error),
    }
}

#[tokio::test]
async fn an_edition_cover_is_a_404_unless_this_node_holds_one() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library, _) = library_with_three_works(&files).await;
    assert_eq!(
        cover_refusal(&state, "no-such-edition").await,
        (
            StatusCode::NOT_FOUND,
            "edition no-such-edition not found".into()
        )
    );
    let edition = library
        .held_title("B001", "acct")
        .await
        .expect("read")
        .expect("the scanned title")
        .edition_id;
    let no_cover = (
        StatusCode::NOT_FOUND,
        format!("edition {edition} has no cover on this node"),
    );
    // Never acquired, then acquired on a node with no local destination.
    assert_eq!(cover_refusal(&state, &edition).await, no_cover);
    library
        .set_acquire_status(
            "B001",
            "acct",
            AcquireStatus::Acquired,
            Some("Tolkien/The Hobbit.m4b"),
            None,
        )
        .await
        .expect("acquired");
    assert!(state.destinations.read().await.destinations().is_empty());
    assert_eq!(cover_refusal(&state, &edition).await, no_cover);
}

#[tokio::test]
async fn the_detail_carries_the_callers_state_and_every_holder() {
    let files = tempfile::tempdir().expect("tempdir");
    let (app, _library) = crate::node_api::tests::test_state(&files).await;
    let detail = WorkDetail {
        id: "w".into(),
        kind: WorkKind::Podcast,
        title: "Show".into(),
        description: None,
        authors: vec!["Host".into()],
        series: None,
        series_position: None,
        editions: vec![EditionDetail {
            id: "e".into(),
            work_id: "episode".into(),
            expression_id: "x".into(),
            expression_kind: ExpressionKind::OriginalAudio,
            language: Some("en".into()),
            abridgement: Abridgement::Unknown,
            media_kind: MediaKind::Audio,
            title: "Episode 1".into(),
            subtitle: None,
            published_at: None,
            duration_minutes: Some(42),
            cover_url: Some("http://insecure.example/c.jpg".into()),
            acquire_status: AcquireStatus::Acquired,
            listings: vec![EditionListing {
                id: "l".into(),
                plugin_key: "podcasts".into(),
                marketplace: String::new(),
                product_id: "ep-1".into(),
                url: None,
                holdings: vec![ListingHolding {
                    id: "h".into(),
                    holder: HoldingHolder::Node {
                        node_id: "n1".into(),
                    },
                    entitlement: Entitlement::Free,
                    purchased_at: None,
                    added_at: "2026-11-14T00:00:00Z".into(),
                }],
            }],
            identifiers: vec![EditionIdentifier {
                scheme: IdentifierScheme::Asin,
                value: "1004032994".into(),
                marketplace: Some("us".into()),
            }],
        }],
        genres: vec![WorkGenre {
            id: "epic-fantasy".into(),
            label: "Epic Fantasy".into(),
            facet: "genre",
        }],
        store_genres: vec![StoreGenres {
            plugin_key: Some("path:file:///opt/pk-audible".into()),
            labels: vec!["Science Fiction & Fantasy > Fantasy > Epic".into()],
        }],
    };
    let state = UserTitleState {
        user_id: 7,
        work_id: "w".into(),
        is_finished: true,
        rating_overall: Some(4.5),
        rating_performance: None,
        rating_story: None,
        tags: None,
        updated_at: Utc::now(),
    };
    let json = serde_json::to_value(detail_json(
        detail,
        Some(state),
        true,
        &app.covers,
        &StoreIds::from([
            (
                "path:file:///opt/pk-audible".to_string(),
                "audible".to_string(),
            ),
            ("podcasts".to_string(), "podcasts".to_string()),
        ]),
    ))
    .expect("json");
    assert_eq!(json["kind"], "podcast");
    assert_eq!(json["state"]["is_finished"], true);
    assert_eq!(json["state"]["rating_overall"], 4.5);
    assert_eq!(json["can_edit_state"], true);
    let edition = &json["editions"][0];
    assert_eq!(edition["expression_kind"], "original_audio");
    assert_eq!(edition["abridgement"], "unknown");
    assert_eq!(edition["acquire_status"], "acquired");
    assert!(
        edition["cover_path"].is_null(),
        "only https covers are proxied"
    );
    let holding = &edition["listings"][0]["holdings"][0];
    assert_eq!(holding["holder"]["kind"], "node");
    assert_eq!(holding["holder"]["node_id"], "n1");
    assert_eq!(holding["entitlement"], "free");
    assert_eq!(json["genres"][0]["id"], "epic-fantasy");
    assert_eq!(json["genres"][0]["facet"], "genre");
    // A path-installed plugin's key is not its id; the wire names both.
    assert_eq!(
        json["store_genres"][0]["plugin_key"],
        "path:file:///opt/pk-audible"
    );
    assert_eq!(json["store_genres"][0]["store"], "audible");
    assert_eq!(edition["listings"][0]["store"], "podcasts");
    // An all-digit ASIN is named as an ASIN, not guessed from its shape.
    assert_eq!(edition["identifiers"][0]["scheme"], "asin");
    assert_eq!(edition["identifiers"][0]["value"], "1004032994");
    assert_eq!(edition["identifiers"][0]["marketplace"], "us");
}

#[test]
fn wire_enums_round_trip_every_stored_value() {
    for kind in WorkKind::ALL {
        assert_eq!(WorkKind::from(WorkKindJson::from(*kind)), *kind);
    }
    for kind in MediaKind::ALL {
        assert_eq!(MediaKind::from(MediaKindJson::from(*kind)), *kind);
    }
    for kind in ExpressionKind::ALL {
        let json = serde_json::to_value(ExpressionKindJson::from(*kind)).expect("json");
        assert_eq!(json, kind.as_str());
    }
    for value in Abridgement::ALL {
        let json = serde_json::to_value(AbridgementJson::from(*value)).expect("json");
        assert_eq!(json, value.as_str());
    }
    for value in Entitlement::ALL {
        let json = serde_json::to_value(EntitlementJson::from(*value)).expect("json");
        assert_eq!(json, value.as_str());
    }
}

#[test]
fn a_facet_and_value_make_one_filter() {
    let refusal = |facet, value| {
        work_filter(Some(facet), value, Some(7))
            .err()
            .map(|(status, Json(body))| (status, body.error))
    };
    assert_eq!(work_filter(None, Some("x"), None).ok(), Some(None));
    assert_eq!(
        refusal(WorkFacetParam::Genre, Some("  ")),
        Some((StatusCode::BAD_REQUEST, "`facet` needs a `value`".into()))
    );
    assert_eq!(
        refusal(WorkFacetParam::Progress, Some("halfway")).map(|(status, _)| status),
        Some(StatusCode::BAD_REQUEST)
    );
    assert_eq!(
        work_filter(Some(WorkFacetParam::Series), None, None).ok(),
        Some(Some(WorkFilter::Facet {
            facet: WorkFacet::Series,
            value: String::new(),
        })),
        "an empty series is works in no series"
    );
    assert_eq!(
        work_filter(Some(WorkFacetParam::Tag), Some(" reread "), Some(7)).ok(),
        Some(Some(WorkFilter::Tag {
            user_id: Some(7),
            tag: "reread".into(),
        }))
    );
    assert_eq!(
        work_filter(
            Some(WorkFacetParam::Progress),
            Some("not_finished"),
            Some(7)
        )
        .ok(),
        Some(Some(WorkFilter::Finished {
            user_id: Some(7),
            finished: false,
        }))
    );
    for (param, facet) in [
        (WorkFacetParam::Author, WorkFacet::Author),
        (WorkFacetParam::Narrator, WorkFacet::Narrator),
        (WorkFacetParam::Genre, WorkFacet::Genre),
        (WorkFacetParam::Publisher, WorkFacet::Publisher),
        (WorkFacetParam::Source, WorkFacet::Source),
    ] {
        assert_eq!(param.indexed(), Some(facet));
    }
    assert_eq!(WorkFacetParam::Tag.indexed(), None);
}

#[tokio::test]
async fn works_filter_by_a_facet_value() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, _ids) = library_with_three_works(&files).await;
    let titles = |page: WorksPage| page.works.into_iter().map(|w| w.title).collect::<Vec<_>>();
    let by_author = list(
        &state,
        WorksQuery {
            facet: Some(WorkFacetParam::Author),
            value: Some("frank herbert".into()),
            ..WorksQuery::default()
        },
    )
    .await;
    assert_eq!(titles(by_author), ["Dune"]);
    // The operator has no own state: nothing is finished, everything is not.
    let finished = list(
        &state,
        WorksQuery {
            facet: Some(WorkFacetParam::Progress),
            value: Some("finished".into()),
            ..WorksQuery::default()
        },
    )
    .await;
    assert!(finished.works.is_empty());
    let unfinished = list(
        &state,
        WorksQuery {
            facet: Some(WorkFacetParam::Progress),
            value: Some("not_finished".into()),
            sort: Some(WorkSortParam::Length),
            ..WorksQuery::default()
        },
    )
    .await;
    assert_eq!(unfinished.works.len(), 3);
    assert_eq!(
        refused(
            &state,
            WorksQuery {
                facet: Some(WorkFacetParam::Tag),
                ..WorksQuery::default()
            },
        )
        .await
        .map(|(status, _)| status),
        Some(StatusCode::BAD_REQUEST)
    );
}

/// Lists `facet`'s values, unwrapping the answer into status or page.
async fn facet_values(
    state: &Arc<AppState>,
    facet: WorkFacetParam,
    query: FacetValuesQuery,
) -> Result<FacetValuesJson, (StatusCode, String)> {
    list_facet_values(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(facet),
        Query(query),
    )
    .await
    .map(|Json(page)| page)
    .map_err(|(status, Json(body))| (status, body.error))
}

#[tokio::test]
async fn facet_values_page_by_cursor() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, _library, _ids) = library_with_three_works(&files).await;
    let mut authors = Vec::new();
    let mut cursor = None;
    loop {
        let page = facet_values(
            &state,
            WorkFacetParam::Author,
            FacetValuesQuery {
                cursor: cursor.take(),
                limit: Some(1),
            },
        )
        .await
        .expect("values");
        authors.extend(page.values.into_iter().map(|v| (v.value, v.works)));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(
        authors,
        [
            ("Frank Herbert".to_string(), 1),
            ("J. R. R. Tolkien".to_string(), 1),
            ("Neal Stephenson".to_string(), 1),
        ]
    );
    let sources = facet_values(&state, WorkFacetParam::Source, FacetValuesQuery::default())
        .await
        .expect("values");
    assert_eq!(sources.values.len(), 1);
    assert_eq!(sources.values[0].works, 3);

    let tags = facet_values(&state, WorkFacetParam::Tag, FacetValuesQuery::default())
        .await
        .expect("values");
    assert!(tags.values.is_empty(), "the operator has no tags");
    assert_eq!(
        facet_values(
            &state,
            WorkFacetParam::Progress,
            FacetValuesQuery::default()
        )
        .await
        .err()
        .map(|(status, _)| status),
        Some(StatusCode::BAD_REQUEST)
    );
    assert_eq!(
        facet_values(
            &state,
            WorkFacetParam::Genre,
            FacetValuesQuery {
                cursor: Some("not a cursor!".into()),
                limit: None,
            },
        )
        .await
        .err(),
        Some((StatusCode::BAD_REQUEST, "invalid page cursor".into()))
    );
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
    assert_eq!(json["error"], "rating_story must be from 0 to 5");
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

#[test]
fn tags_collapse_whitespace_and_clear_when_empty() {
    use bookclerk_library::FieldEdit;
    assert_eq!(tags_edit(None).expect("keep"), FieldEdit::Keep);
    assert_eq!(tags_edit(Some(None)).expect("null"), FieldEdit::Clear);
    assert_eq!(
        tags_edit(Some(Some(" \t ".into()))).expect("blank"),
        FieldEdit::Clear
    );
    assert_eq!(
        tags_edit(Some(Some("a  b\nA".into()))).expect("set"),
        FieldEdit::Set("a b A".into())
    );
    assert!(tags_edit(Some(Some("bad\u{7}tag".into()))).is_err());
    assert!(tags_edit(Some(Some("y".repeat(1025)))).is_err());
    assert_eq!(rating_edit("r", None).expect("keep"), FieldEdit::Keep);
    assert!(rating_edit("r", Some(Some(f64::NAN))).is_err());
    assert!(rating_edit("r", Some(Some(-0.5))).is_err());
}

/// Sends `GET uri` with `cookie` (or the operator token) through the
/// router; returns the status and decoded body.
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
    use bookclerk_library::control_plane::{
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
    use bookclerk_library::control_plane::{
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

#[test]
fn every_identifier_scheme_has_its_wire_name() {
    for (scheme, wire) in [
        (IdentifierScheme::Isbn, "isbn"),
        (IdentifierScheme::Asin, "asin"),
        (IdentifierScheme::OpenLibraryEdition, "openlibrary_edition"),
        (IdentifierScheme::OpenLibraryWork, "openlibrary_work"),
    ] {
        let json = serde_json::to_value(EditionIdentifierJson::from(EditionIdentifier {
            scheme,
            value: "v".into(),
            marketplace: None,
        }))
        .expect("json");
        assert_eq!(json["scheme"], wire);
        // The wire name is the stored one.
        assert_eq!(scheme.as_str(), wire);
        assert!(json["marketplace"].is_null());
    }
}
