//! Tests of the taste match on each surface: the Library's list, order and
//! filter, store results, the entity pages and the matches route.

use axum::extract::{Path as AxumPath, Query};
use bookclerk_library::NewBook;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::*;
use crate::embedding::tests::FakeModel;
use crate::taste_radar::caller_profile;
use crate::taste_radar::tests::{embed, library, store_taste, store_taste_of, work};

/// The query `text` holds, as the route reads it from a request.
fn query<T: DeserializeOwned>(text: &str) -> Query<T> {
    let uri = format!("/?{text}").parse().expect("uri");
    Query::try_from_uri(&uri).expect("query")
}

/// `value` as a client reads it.
fn read(value: impl Serialize) -> Value {
    serde_json::to_value(value).expect("json")
}

/// The Library's list for `text`, or the status it was refused with.
async fn works(state: &Arc<AppState>, text: &str) -> Result<Value, StatusCode> {
    crate::library_works::list_works(State(state.clone()), HeaderMap::new(), query(text))
        .await
        .map(|Json(page)| read(page))
        .map_err(|(status, _)| status)
}

/// The titles of `page`, in its order.
fn titles(page: &Value) -> Vec<String> {
    page["works"]
        .as_array()
        .expect("works")
        .iter()
        .map(|work| work["title"].as_str().expect("title").to_string())
        .collect()
}

/// The `match` filter for at least `floor`, as the address carries it.
fn at_least(floor: &str) -> String {
    format!("filters=%7B%22match%22%3A%5B%22{floor}%22%5D%7D")
}

/// The operator's kept taste.
async fn taste(state: &Arc<AppState>, library: &LibraryStore) -> Arc<KeptProfile> {
    caller_profile(state, library, &HeaderMap::new())
        .await
        .expect("a taste")
}

/// A store result titled `title`, as a search answers it.
fn hit(title: &str) -> CatalogSearchHit {
    serde_json::from_value(json!({
        "work_key": format!("soft:{title}"),
        "title": title,
        "authors": "A. Writer",
        "narrators": null,
        "series": null,
        "asin": null,
        "isbn": null,
        "store_editions": [],
        "sources": ["libro"],
        "genres": "Fantasy",
    }))
    .expect("hit")
}

/// The matches the route gives for `books`.
async fn matches(state: &Arc<AppState>, books: Value) -> Value {
    let request = serde_json::from_value(json!({ "books": books })).expect("request");
    let Json(answer) = taste_matches(State(state.clone()), HeaderMap::new(), Json(request))
        .await
        .expect("matches");
    read(answer)
}

/// Puts `works` in the series, and by the author, of the first of them.
async fn one_series_and_author(library: &LibraryStore, works: &[String]) {
    use bookclerk_library::entities::{credits, series_entries};
    use sea_orm::sea_query::Expr;
    use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
    let first = series_entries::Entity::find()
        .filter(series_entries::Column::WorkId.eq(works[0].clone()))
        .one(library.db())
        .await
        .unwrap()
        .unwrap();
    series_entries::Entity::update_many()
        .col_expr(
            series_entries::Column::SeriesId,
            Expr::value(first.series_id),
        )
        .filter(series_entries::Column::WorkId.is_in(works.to_vec()))
        .exec(library.db())
        .await
        .unwrap();
    let author = credits::Entity::find()
        .filter(credits::Column::TargetId.eq(works[0].clone()))
        .one(library.db())
        .await
        .unwrap()
        .unwrap();
    credits::Entity::update_many()
        .col_expr(
            credits::Column::ContributorId,
            Expr::value(author.contributor_id),
        )
        .filter(credits::Column::TargetId.is_in(works.to_vec()))
        .exec(library.db())
        .await
        .unwrap();
}

#[test]
fn an_average_needs_two_known_matches() {
    let percent = |fit| Some(match_percent(fit));
    assert_eq!(average([]), None);
    assert_eq!(average([percent(0.5), None]), None, "one book says little");
    assert_eq!(
        average([percent(0.5), None, percent(0.7)]).map(MatchPercent::get),
        Some(70)
    );
    assert_eq!(
        average([percent(0.5), percent(0.5), percent(0.7)]).map(MatchPercent::get),
        Some(67),
        "to the nearest percent"
    );
}

#[test]
fn a_filter_reads_the_percent_a_book_is_shown_as() {
    assert!(passes(Some(0.5), MatchFloor::Good));
    // 59.6 %, which is shown as 60 %.
    assert!(passes(Some(0.4967), MatchFloor::Good));
    assert!(!passes(Some(0.49), MatchFloor::Good));
    assert!(passes(Some(0.7), MatchFloor::Strong));
    assert!(!passes(Some(0.69), MatchFloor::Strong));
    assert!(!passes(None, MatchFloor::Good), "not known");
}

#[test]
fn unknown_matches_follow_the_known_in_the_order_they_came() {
    let mut items = [
        ("a", None),
        ("b", Some(0.2)),
        ("c", None),
        ("d", Some(0.9)),
        ("e", Some(0.2)),
    ];
    best_first(&mut items, |(_, fit)| *fit);
    assert_eq!(items.map(|(name, _)| name), ["d", "b", "e", "a", "c"]);
}

#[tokio::test]
async fn the_library_lists_orders_and_filters_by_the_match() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let taste = taste(&state, &library).await;

    // Each row shows its own fit, in percent.
    let page = works(&state, "").await.unwrap();
    let by_title = titles(&page);
    assert_eq!(by_title.len(), 7);
    let mut fits: Vec<(String, f32)> = Vec::new();
    for row in page["works"].as_array().unwrap() {
        let fit = taste.work_fit(row["id"].as_str().unwrap()).expect("a fit");
        assert_eq!(row["taste_match"], match_percent(fit).get());
        fits.push((row["title"].as_str().unwrap().into(), fit));
    }
    assert!(
        fits.iter().any(|(_, fit)| *fit != fits[0].1),
        "the books differ: {fits:?}"
    );

    // The order, one row at a time as well as whole; ties by title.
    let mut expected = fits.clone();
    expected.sort_by(|a, b| b.1.total_cmp(&a.1));
    let expected: Vec<String> = expected.into_iter().map(|(title, _)| title).collect();
    let whole = works(&state, "sort=for_you").await.unwrap();
    assert_eq!(titles(&whole), expected);
    assert_eq!(whole["total"], 7);
    assert!(whole.get("revision").is_none_or(Value::is_null));
    let mut paged = Vec::new();
    let mut next = String::new();
    let mut first_cursor = None;
    loop {
        let page = works(&state, &format!("sort=for_you&limit=2{next}"))
            .await
            .unwrap();
        paged.extend(titles(&page));
        let Some(cursor) = page["next_cursor"].as_str() else {
            break;
        };
        first_cursor.get_or_insert_with(|| cursor.to_string());
        next = format!("&cursor={cursor}");
    }
    assert_eq!(paged, expected);

    // A cursor belongs to one order and one filter, and is checked.
    let cursor = first_cursor.unwrap();
    for refused in [
        format!("sort=for_you&{}&cursor={cursor}", at_least("60")),
        format!("sort=for_you&format=podcast&cursor={cursor}"),
        "sort=for_you&cursor=nonsense".to_string(),
        format!(
            "sort=for_you&cursor={}",
            bookclerk_library::EntityBrowseCursor::after("no position", "x").encode()
        ),
        format!(
            "sort=for_you&cursor={}",
            bookclerk_library::EntityBrowseCursor::after("-1:key", "x").encode()
        ),
    ] {
        assert_eq!(
            works(&state, &refused).await.unwrap_err(),
            StatusCode::BAD_REQUEST,
            "{refused}"
        );
    }

    // The filter, in the page's own order and in the match's.
    for floor in MatchFloor::ALL {
        let passing: Vec<String> = fits
            .iter()
            .filter(|(_, fit)| passes(Some(*fit), floor))
            .map(|(title, _)| title.clone())
            .collect();
        let page = works(&state, &at_least(floor.as_str())).await.unwrap();
        assert_eq!(titles(&page), passing, "{floor:?}");
        assert_eq!(page["total"], passing.len());
    }

    // The detail shows the same number.
    let song = work(&library, "Dragon Song").await.work_id.unwrap();
    let Json(detail) = crate::library_works::get_work(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(song.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        read(detail)["taste_match"],
        match_percent(taste.work_fit(&song).unwrap()).get()
    );
}

#[tokio::test]
async fn without_a_taste_no_match_is_shown_and_the_order_is_by_title() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = library(&files, None).await;
    let by_title = titles(&works(&state, "").await.unwrap());
    let page = works(&state, "sort=for_you").await.unwrap();
    assert_eq!(titles(&page), by_title);
    assert!(page["works"][0].get("taste_match").is_none());
    let filtered = works(&state, &at_least("60")).await.unwrap();
    assert!(titles(&filtered).is_empty());
    assert_eq!(filtered["total"], 0);
    // A taste whose space no model here reads measures nothing either.
    store_taste(&state, &library).await;
    let page = works(&state, "sort=for_you").await.unwrap();
    assert_eq!(titles(&page), by_title);
    let answer = matches(&state, json!([{ "title": "Dragon Flight" }])).await;
    assert_eq!(answer, json!({ "matches": [null], "pending": false }));
}

#[tokio::test]
async fn the_matches_route_embeds_what_no_list_measured() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let taste = taste(&state, &library).await;
    let song = work(&library, "Dragon Song").await.work_id.unwrap();
    let expected = match_percent(taste.work_fit(&song).unwrap()).get();
    let embedded = model.texts_embedded();
    let ask = || {
        json!([
            { "title": "Dragon Flight", "genres": "Fantasy" },
            { "work_id": song },
            {},
            { "title": "Dragon Flight", "genres": "Fantasy" },
        ])
    };
    let answer = matches(&state, ask()).await;
    let got = answer["matches"].as_array().unwrap();
    assert!(got[0].is_u64(), "{answer}");
    assert_eq!(got[1], expected, "a library work keeps its own number");
    assert!(got[2].is_null(), "it names no book");
    assert_eq!(got[3], got[0]);
    assert_eq!(answer["pending"], false);
    assert_eq!(
        model.texts_embedded(),
        embedded + 2,
        "one text and its genre line, once"
    );
    assert_eq!(matches(&state, ask()).await, answer);
    assert_eq!(model.texts_embedded(), embedded + 2, "kept in memory");

    let many = vec![json!({ "title": "x" }); bookclerk_library::MAX_MATCH_BOOKS + 1];
    let request = serde_json::from_value(json!({ "books": many })).unwrap();
    let refused = taste_matches(State(state.clone()), HeaderMap::new(), Json(request))
        .await
        .unwrap_err();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_store_page_is_ordered_and_filtered_by_the_match() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let taste = taste(&state, &library).await;
    let embedded = model.texts_embedded();
    let page = || vec![hit("Plain Words"), hit("Dragon Flight"), hit("Starship Up")];
    let names = |hits: &[CatalogSearchHit]| -> Vec<String> {
        hits.iter().map(|hit| hit.title.clone()).collect()
    };
    let budget = Duration::from_secs(10);

    // An ordinary page shows what is known and asks no model.
    let mut hits = page();
    let by = ByTaste::default();
    match_hits(&state, &library, Some(&taste), None, &mut hits, by, budget).await;
    assert_eq!(names(&hits), names(&page()));
    assert!(hits.iter().all(|hit| hit.taste_match.is_none()));
    assert_eq!(model.texts_embedded(), embedded);

    // With no time left nothing is asked either, and the order stays.
    let by = ByTaste {
        order: true,
        floor: None,
    };
    let mut hits = page();
    match_hits(
        &state,
        &library,
        Some(&taste),
        None,
        &mut hits,
        by,
        Duration::ZERO,
    )
    .await;
    assert_eq!(names(&hits), names(&page()));
    assert_eq!(model.texts_embedded(), embedded);

    // Ordered by the match, every result is measured first.
    match_hits(&state, &library, Some(&taste), None, &mut hits, by, budget).await;
    // Their texts and the genre line they share.
    assert_eq!(model.texts_embedded(), embedded + 4);
    let shown: Vec<u8> = hits
        .iter()
        .map(|hit| hit.taste_match.expect("a match").get())
        .collect();
    assert!(shown.is_sorted_by(|a, b| a >= b), "{shown:?}");

    // A floor leaves out what is below it, in the stores' order.
    let by = ByTaste {
        order: false,
        floor: Some(MatchFloor::Good),
    };
    let mut filtered = page();
    match_hits(
        &state,
        &library,
        Some(&taste),
        None,
        &mut filtered,
        by,
        budget,
    )
    .await;
    let expected: Vec<String> = names(&page())
        .into_iter()
        .filter(|title| {
            hits.iter()
                .any(|hit| hit.title == *title && hit.taste_match.is_some_and(|m| m.get() >= 60))
        })
        .collect();
    assert_eq!(names(&filtered), expected);

    // Without a taste a floor leaves nothing.
    let mut none = page();
    match_hits(&state, &library, None, None, &mut none, by, budget).await;
    assert!(none.is_empty());
}

#[tokio::test]
async fn a_series_and_a_person_show_the_average_of_their_books() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    let mut ids = Vec::new();
    for (n, title) in ["Dragon Dawn", "Starship Dusk"].into_iter().enumerate() {
        let mut book = NewBook::minimal(format!("W{n:06}"), "acct", "us", title);
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        book.authors = Some("Ann Drake".into());
        book.series = Some("Wings".into());
        book.series_index = Some((n + 1).to_string());
        let saved = library.upsert_book(&book).await.unwrap();
        ids.push(
            library
                .work_of_holding(&saved.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    // Two scans of a bare name are two series and two people until a store's
    // own id joins them; join them here.
    one_series_and_author(&library, &ids).await;
    library.refresh_library_works(&ids).await.unwrap();
    embed(&state, &library).await;
    let taste = taste(&state, &library).await;
    let expected = average(ids.iter().map(|id| shown(taste.work_fit(id)))).expect("two matches");

    let Json(series) = crate::entity_pages::browse_library_series(
        State(state.clone()),
        HeaderMap::new(),
        query(""),
    )
    .await
    .unwrap();
    let series = read(series);
    let tile = &series["items"][0];
    assert_eq!(tile["name"], "Wings", "{series}");
    assert_eq!(tile["taste_match"], expected.get(), "{series}");
    let Json(page) = crate::entity_pages::get_series_page(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(tile["id"].as_str().unwrap().into()),
        query(""),
    )
    .await
    .unwrap();
    assert_eq!(read(page)["taste_match"], expected.get());

    let Json(authors) = crate::entity_pages::browse_library_authors(
        State(state.clone()),
        HeaderMap::new(),
        query(""),
    )
    .await
    .unwrap();
    let authors = read(authors);
    let tile = &authors["items"][0];
    assert_eq!(tile["name"], "Ann Drake", "{authors}");
    assert_eq!(tile["taste_match"], expected.get());
    let Json(page) = crate::entity_pages::get_person_page(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(tile["id"].as_str().unwrap().into()),
    )
    .await
    .unwrap();
    assert_eq!(read(page)["taste_match"], expected.get());
}

#[tokio::test]
async fn a_result_of_a_hidden_work_is_measured_by_its_text() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let taste = taste(&state, &library).await;
    let song = work(&library, "Dragon Song").await.work_id.unwrap();
    let own = shown(taste.work_fit(&song));
    assert!(own.is_some());
    let result = || {
        let mut hit = hit("Dragon Song");
        hit.library_work_id = Some(song.clone());
        hit.description = Some("A text no list was read from.".into());
        vec![hit]
    };
    let budget = Duration::from_secs(10);
    let by = ByTaste::default();

    // One who may see the work reads its own vector.
    let mut seen = result();
    match_hits(&state, &library, Some(&taste), None, &mut seen, by, budget).await;
    assert_eq!(seen[0].taste_match, own);

    // One it is hidden from gets what any unknown title gets: nothing
    // until its text is read, then the match of the text.
    let hides = WorkScope {
        exclude: vec![(
            bookclerk_library::WorkFacet::Genre,
            bookclerk_library::facet_key("Poetry"),
        )],
        ..WorkScope::default()
    };
    let hides = Some(&hides);
    let mut hidden = result();
    match_hits(
        &state,
        &library,
        Some(&taste),
        hides,
        &mut hidden,
        by,
        budget,
    )
    .await;
    assert_eq!(hidden[0].taste_match, None);
    let without = books_in_scope(&library, hides, result().iter()).await;
    assert_eq!(without[0].work_id, None);

    // A wish nobody holds keeps its work: no scope can judge it.
    let kept = books_in_scope(
        &library,
        hides,
        [&result()[0]].into_iter().map(|hit| MatchBook {
            work_id: Some("w-nobody-holds".into()),
            ..MatchBook::from(hit)
        }),
    )
    .await;
    assert_eq!(kept[0].work_id.as_deref(), Some("w-nobody-holds"));
}

#[tokio::test]
async fn a_patrons_matches_are_read_from_their_own_taste() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let reader = library.list_users().await.unwrap()[0].id;
    let subject = bookclerk_library::DiscoverSubject::User(reader);
    store_taste_of(&state, &library, &subject).await;
    let song = work(&library, "Dragon Song").await.work_id.unwrap();
    let books = || {
        vec![
            MatchBook {
                work_id: None,
                text: listing_text("Dragon Flight", None, None, Some("Fantasy"), None),
            },
            MatchBook {
                work_id: Some(song.clone()),
                text: String::new(),
            },
            MatchBook {
                work_id: None,
                text: String::new(),
            },
        ]
    };
    let answer = patron_matches(&state, &library, reader, None, books(), None).await;
    let known: Vec<bool> = answer.iter().map(|item| item.percent.is_some()).collect();
    assert_eq!(known, [true, true, false], "the last says nothing");
    assert!(answer.iter().all(|item| item.radar.is_empty()));
    let embedded = model.texts_embedded();
    let request = || {
        Some(PatronRadar {
            limit: 6,
            genres: Some("Fantasy"),
        })
    };
    for (book, item) in books().into_iter().zip(answer) {
        let detail = patron_matches(&state, &library, reader, None, vec![book], request()).await;
        assert_eq!(detail[0].percent, item.percent);
        assert_eq!(detail[0].radar.is_empty(), item.percent.is_none());
    }
    assert_eq!(
        model.texts_embedded(),
        embedded,
        "same vectors for both shapes"
    );

    let other = library
        .create_user(
            bookclerk_library::models::UserRole::Member,
            Some("New"),
            None,
        )
        .await
        .unwrap();
    let nothing = patron_matches(
        &state,
        &library,
        other.id,
        None,
        vec![books().remove(0)],
        request(),
    )
    .await;
    assert_eq!(nothing[0].percent, None, "nobody else's taste stands in");
    assert!(nothing[0].radar.is_empty());
}
