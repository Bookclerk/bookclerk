//! Tests of the similar series, authors and narrators: over a library with
//! a small model, its own books beside a store's.

use bookclerk_library::NewBook;
use bookclerk_resolve as resolve;
use serde_json::Value;

use super::*;
use crate::embedding::tests::FakeModel;
use crate::taste_radar::tests::{embed, library};
use axum::extract::Query;
use bookclerk_library::WorkFacet;

/// A store's book: its title, author, genre and series, as listed.
struct Sold {
    /// The store's product id.
    product: &'static str,
    /// Its title.
    title: &'static str,
    /// Who wrote it; the store's id for them is made of the name.
    author: &'static str,
    /// Who reads it.
    narrator: &'static str,
    /// Its genre text.
    genres: &'static str,
    /// Its series; the store's id for it is made of the name.
    series: &'static str,
    /// Its place in the series.
    number: &'static str,
}

/// Shorthand for a [`Sold`].
const fn sold(
    product: &'static str,
    title: &'static str,
    author: &'static str,
    narrator: &'static str,
    genres: &'static str,
    series: &'static str,
    number: &'static str,
) -> Sold {
    Sold {
        product,
        title,
        author,
        narrator,
        genres,
        series,
        number,
    }
}

/// Two dragon series and one of starships, by an author each. The model
/// tells books by those words alone.
const SOLD: [Sold; 7] = [
    sold(
        "W1",
        "Dragon Dawn",
        "Ann Drake",
        "Rae Reed",
        "Epic Fantasy",
        "Wings",
        "1",
    ),
    sold(
        "W2",
        "Dragon Dusk",
        "Ann Drake",
        "Rae Reed",
        "Epic Fantasy",
        "Wings",
        "2",
    ),
    sold(
        "F1",
        "Dragon Fire",
        "Bo Finch",
        "Sam Lark",
        "Epic Fantasy",
        "Embers",
        "1",
    ),
    sold(
        "F2",
        "Dragon Ash",
        "Bo Finch",
        "Sam Lark",
        "Epic Fantasy",
        "Embers",
        "2",
    ),
    sold(
        "G1",
        "Dragon Gate",
        "Cy Gale",
        "Tam Wren",
        "Epic Fantasy",
        "Gates",
        "1",
    ),
    sold(
        "S1",
        "Starship One",
        "Di Holt",
        "Uma Swift",
        "Science Fiction",
        "Hulls",
        "1",
    ),
    sold(
        "S2",
        "Starship Two",
        "Di Holt",
        "Uma Swift",
        "Science Fiction",
        "Hulls",
        "2",
    ),
];

/// Lists every book of [`SOLD`] at the store, and puts those of `held` in
/// the library, with a shelf of cookery books.
async fn stock(library: &LibraryStore, held: &[&str]) {
    stock_of(library, &SOLD, held).await;
}

/// The same for the books of `listed` alone.
async fn stock_of(library: &LibraryStore, listed: &[Sold], held: &[&str]) {
    for book in listed {
        let id = |kind, name: &str| resolve::DraftStoreId {
            kind: Some(kind),
            name: name.into(),
            value: format!("ID-{name}"),
        };
        let listing = resolve::Listing::from_draft(&resolve::ListingDraft {
            plugin_key: "libro".into(),
            marketplace: Some("us".into()),
            product_id: book.product.into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            title: book.title.into(),
            categories: Some(book.genres.into()),
            credits: vec![
                (book.author.into(), resolve::CreditRole::Author, None),
                (book.narrator.into(), resolve::CreditRole::Narrator, None),
            ],
            series: vec![(book.series.into(), Some(book.number.into()))],
            store_ids: vec![
                id(resolve::StoreEntityKind::Series, book.series),
                id(resolve::StoreEntityKind::Contributor, book.author),
                id(resolve::StoreEntityKind::Contributor, book.narrator),
            ],
            ..resolve::ListingDraft::default()
        })
        .unwrap();
        library.record_catalog_listing(&listing).await.unwrap();
        if held.contains(&book.product) {
            let mut row = NewBook::minimal(book.product, "acct", "us", book.title);
            row.source = "libro".into();
            row.plugin_key = "libro".into();
            row.categories = Some(book.genres.into());
            row.authors = Some(book.author.into());
            library.upsert_book(&row).await.unwrap();
        }
    }
    // Enough other books for what all of the library's share to be known.
    for n in 0..12 {
        let mut row = NewBook::minimal(format!("C{n:02}"), "acct", "us", format!("Soup {n}"));
        row.source = "libro".into();
        row.plugin_key = "libro".into();
        row.categories = Some("Cooking".into());
        library.upsert_book(&row).await.unwrap();
    }
    let works = library.list_works_page(None, 100).await.unwrap();
    let ids: Vec<String> = works.into_iter().map(|work| work.id).collect();
    library.refresh_library_works(&ids).await.unwrap();
}

/// The id of the series or person called `name`.
async fn id_of(library: &LibraryStore, kind: Kind, name: &str) -> String {
    let works = library.list_works_page(None, 100).await.unwrap();
    let ids: Vec<String> = works.into_iter().map(|work| work.id).collect();
    let found: Vec<EntityRef> = kind
        .of_works(library, &ids)
        .await
        .unwrap()
        .into_iter()
        .map(|group| group.entity)
        .filter(|entity| entity.name == name)
        .collect();
    assert_eq!(found.len(), 1, "one {name}: {found:?}");
    found[0].id.clone()
}

/// The answer for the series called `name`.
async fn series_like(state: &Arc<AppState>, library: &LibraryStore, name: &str) -> Value {
    let id = id_of(library, Kind::Series, name).await;
    let Json(answer) = get_similar_series(State(state.clone()), HeaderMap::new(), AxumPath(id))
        .await
        .unwrap();
    serde_json::to_value(answer).unwrap()
}

/// The answer for the person called `name`, who is compared in `role`.
async fn people_like(
    state: &Arc<AppState>,
    library: &LibraryStore,
    name: &str,
    role: PersonRole,
) -> Value {
    let id = id_of(library, Kind::Person(role), name).await;
    let Json(answer) = get_similar_people(State(state.clone()), HeaderMap::new(), AxumPath(id))
        .await
        .unwrap();
    assert_eq!(answer.role, Some(role.into()));
    serde_json::to_value(answer).unwrap()
}

/// The names listed, in their order.
fn names(answer: &Value) -> Vec<&str> {
    answer["similar"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn series_alike_are_those_whose_books_are() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock(&library, &["W1", "W2", "F1", "S1", "S2"]).await;
    embed(&state, &library).await;

    let answer = series_like(&state, &library, "Wings").await;
    assert_eq!(answer["state"], "ready", "{answer}");
    assert!(names(&answer).contains(&"Embers"), "{answer}");
    assert!(!names(&answer).contains(&"Hulls"), "starships: {answer}");
    assert!(!names(&answer).contains(&"Wings"), "itself: {answer}");
    let embers = answer["similar"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["name"] == "Embers")
        .unwrap();
    // The book nobody holds counts, and stands in its place.
    assert_eq!(embers["books"], 2, "{embers}");
    assert_eq!(embers["held"], 1, "{embers}");
    assert_eq!(embers["authors"][0]["name"], "Bo Finch", "{embers}");
    assert_eq!(embers["covers"][0]["title"], "Dragon Fire", "{embers}");
    assert_eq!(embers["covers"][1]["title"], "Dragon Ash", "{embers}");
    assert_eq!(embers["shared"][0], "Epic Fantasy", "{embers}");
    assert!(embers.get("image_path").is_none());
    let genre = &answer["known_for"]["genres"][0];
    assert_eq!(genre["id"], "epic-fantasy", "{answer}");
    assert_eq!(genre["work_ids"].as_array().unwrap().len(), 2);
}

/// A listed series shows the match its own page shows.
#[tokio::test]
async fn one_listed_has_the_match_its_page_has() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock(&library, &["W1", "W2", "F1", "F2", "S1", "S2"]).await;
    embed(&state, &library).await;

    let answer = series_like(&state, &library, "Wings").await;
    let embers = answer["similar"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["name"] == "Embers")
        .unwrap();
    let id = embers["id"].as_str().unwrap().to_string();
    let Json(page) = crate::entity_pages::get_series_page(
        State(state.clone()),
        HeaderMap::new(),
        AxumPath(id),
        Query::try_from_uri(&"/".parse().unwrap()).unwrap(),
    )
    .await
    .unwrap();
    let page = serde_json::to_value(page).unwrap();
    assert!(embers["taste_match"].is_u64(), "{embers}");
    assert_eq!(embers["taste_match"], page["taste_match"], "{page}");
}

#[tokio::test]
async fn people_alike_are_told_by_role() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock(&library, &["W1", "W2", "F1", "F2", "S1"]).await;
    embed(&state, &library).await;

    let authors = people_like(&state, &library, "Ann Drake", PersonRole::Author).await;
    assert!(names(&authors).contains(&"Bo Finch"), "{authors}");
    assert!(!names(&authors).contains(&"Di Holt"), "{authors}");
    assert!(!names(&authors).contains(&"Sam Lark"), "reads: {authors}");
    let finch = &authors["similar"][0];
    assert_eq!(finch["authors"].as_array().unwrap().len(), 0);
    assert_eq!(finch["books"], 2, "{finch}");

    let narrators = people_like(&state, &library, "Rae Reed", PersonRole::Narrator).await;
    assert!(names(&narrators).contains(&"Sam Lark"), "{narrators}");
    assert!(!names(&narrators).contains(&"Bo Finch"), "{narrators}");
}

/// A store may know one author under two ids. The list names them once, and
/// a page never lists its own author's other id as similar.
#[tokio::test]
async fn one_name_is_listed_once_and_never_beside_its_own_page() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    for (product, title, author) in [
        ("X1", "Dragon Moon", "Bo Finch"),
        ("X2", "Dragon Star", "ANN DRAKE"),
    ] {
        let listing = resolve::Listing::from_draft(&resolve::ListingDraft {
            plugin_key: "libro".into(),
            marketplace: Some("us".into()),
            product_id: product.into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            title: title.into(),
            categories: Some("Epic Fantasy".into()),
            credits: vec![(author.into(), resolve::CreditRole::Author, None)],
            store_ids: vec![resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Contributor),
                name: author.into(),
                value: format!("SECOND-{product}"),
            }],
            ..resolve::ListingDraft::default()
        })
        .unwrap();
        library.record_catalog_listing(&listing).await.unwrap();
        let mut row = NewBook::minimal(product, "acct", "us", title);
        row.source = "libro".into();
        row.plugin_key = "libro".into();
        row.categories = Some("Epic Fantasy".into());
        row.authors = Some(author.into());
        library.upsert_book(&row).await.unwrap();
    }
    stock(&library, &["W1", "W2", "F1", "F2"]).await;
    embed(&state, &library).await;
    let works = library.list_works_page(None, 100).await.unwrap();
    let ids: Vec<String> = works.into_iter().map(|work| work.id).collect();
    let people = library
        .people_of_works(&ids, PersonRole::Author)
        .await
        .unwrap();
    let finches = people.iter().filter(|p| p.entity.name == "Bo Finch");
    assert_eq!(finches.count(), 2, "the library keeps two: {people:?}");

    let answer = people_like(&state, &library, "Ann Drake", PersonRole::Author).await;
    let listed = names(&answer);
    assert_eq!(
        listed.iter().filter(|name| **name == "Bo Finch").count(),
        1,
        "{answer}"
    );
    assert!(!listed.contains(&"ANN DRAKE"), "{answer}");
}

#[tokio::test]
async fn without_a_model_a_page_still_says_what_it_is_known_for() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = library(&files, None).await;
    stock(&library, &["W1", "W2", "F1"]).await;
    let answer = series_like(&state, &library, "Wings").await;
    assert_eq!(answer["state"], "no_model");
    assert_eq!(answer["pending"], false);
    assert!(names(&answer).is_empty());
    assert_eq!(answer["known_for"]["genres"][0]["label"], "Epic Fantasy");

    let missing = get_similar_series(State(state), HeaderMap::new(), AxumPath("nope".into())).await;
    assert_eq!(missing.unwrap_err().0, axum::http::StatusCode::NOT_FOUND);
}

/// A caller whose scope hides fantasy finds no fantasy series, and none of
/// its books counts for another.
#[tokio::test]
async fn hidden_books_are_neither_listed_nor_measured() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock(&library, &["W1", "W2", "F1", "F2", "S1", "S2"]).await;
    embed(&state, &library).await;
    let wings = library
        .resolve_series(&id_of(&library, Kind::Series, "Wings").await)
        .await
        .unwrap()
        .unwrap();
    let works = library
        .works_of_series(std::slice::from_ref(&wings.id))
        .await
        .unwrap()
        .remove(&wings.id)
        .unwrap();
    let ask = |scope: WorkScope| {
        let (state, library, wings, works) = (&state, &library, &wings, &works);
        async move {
            let asked = Asked {
                state,
                library,
                scope: Some(&scope),
                taste: None,
                kind: Kind::Series,
                route: "test",
            };
            answer(&asked, wings, works, "series").await
        }
    };
    let hides = |facet, value: &str| WorkScope {
        exclude: bookclerk_library::facet_filter_keys(facet, value)
            .into_iter()
            .map(|key| (facet, key))
            .collect(),
        ..WorkScope::default()
    };
    let all = ask(WorkScope::default()).await.unwrap();
    assert!(all.similar.iter().any(|one| one.name == "Embers"));
    let some = ask(hides(WorkFacet::Series, "Embers")).await.unwrap();
    assert!(some.similar.iter().all(|one| one.name != "Embers"));
    let none = ask(hides(WorkFacet::Genre, "Epic Fantasy")).await;
    assert_eq!(none.unwrap_err().0, axum::http::StatusCode::NOT_FOUND);
}

/// The role compared is the one of the books the caller sees, so hidden
/// books somebody wrote do not empty the list of those they read.
#[test]
fn the_role_is_chosen_from_the_visible_works() {
    let works = BTreeMap::from([
        ("w1".to_owned(), BTreeSet::from([PersonRole::Author])),
        ("w2".to_owned(), BTreeSet::from([PersonRole::Author])),
        ("w3".to_owned(), BTreeSet::from([PersonRole::Narrator])),
    ]);
    let wrote = (PersonRole::Author, vec!["w1".to_owned(), "w2".to_owned()]);
    assert_eq!(compared_works(works.clone(), None), wrote);
    let visible = BTreeSet::from(["w3".to_owned()]);
    assert_eq!(
        compared_works(works.clone(), Some(&visible)),
        (PersonRole::Narrator, vec!["w3".to_owned()])
    );
    // All hidden: the works stay, for the page to be refused.
    assert_eq!(compared_works(works, Some(&BTreeSet::new())), wrote);
}

#[test]
fn a_long_list_is_sampled_with_the_librarys_own_first() {
    let visible: Vec<String> = (0..MAX_OWN_WORKS + 50)
        .map(|n| format!("w{n:04}"))
        .collect();
    let last = visible.last().cloned().unwrap_or_default();
    let held = BTreeSet::from([last.as_str()]);
    let sample = own_sample(visible.clone(), &held);
    assert_eq!(sample.len(), MAX_OWN_WORKS);
    assert_eq!(sample.first(), Some(&last));
    assert_eq!(sample.get(1), visible.first());

    let few = visible.get(..3).unwrap_or_default().to_vec();
    let held = BTreeSet::from(["w0002"]);
    assert_eq!(
        own_sample(few.clone(), &held),
        few,
        "a short list keeps its order"
    );
}

/// Asks for what is like the series `name` until nothing is pending.
///
/// # Returns
///
/// The first answer and the last.
async fn asked_until_settled(
    state: &Arc<AppState>,
    library: &LibraryStore,
    name: &str,
) -> (Value, Value) {
    let first = series_like(state, library, name).await;
    let mut last = first.clone();
    for _ in 0..40 {
        if last["pending"] == false {
            return (first, last);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        last = series_like(state, library, name).await;
    }
    panic!("still pending: {last}");
}

/// A series nobody holds a book of has no vector at first: the answer says
/// more is coming, and a later one lists it.
#[tokio::test]
async fn store_books_never_read_are_read_in_the_background() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock_of(&library, &SOLD[..2], &["W1", "W2"]).await;
    stock_of(&library, &SOLD[4..], &[]).await;
    embed(&state, &library).await;
    // Listed since the library was last read.
    stock_of(&library, &SOLD[2..4], &[]).await;
    let before = model.texts_embedded();

    let (first, last) = asked_until_settled(&state, &library, "Wings").await;
    assert_eq!(first["pending"], true, "{first}");
    assert!(!names(&first).contains(&"Embers"), "{first}");
    assert!(names(&last).contains(&"Embers"), "{last}");
    assert!(!names(&last).contains(&"Hulls"), "starships: {last}");
    let embedded = model.texts_embedded();
    assert!(embedded > before);

    // What was read is kept: the model is not asked again.
    let again = series_like(&state, &library, "Wings").await;
    assert_eq!(names(&again), names(&last));
    assert_eq!(model.texts_embedded(), embedded);
}

/// The page itself may be of a series nobody holds a book of.
#[tokio::test]
async fn a_page_of_store_books_alone_is_measured_once_they_are_read() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock_of(&library, &SOLD[2..], &["F1", "F2"]).await;
    embed(&state, &library).await;
    stock_of(&library, &SOLD[..2], &[]).await;
    let (first, last) = asked_until_settled(&state, &library, "Wings").await;
    assert_eq!(first["pending"], true, "{first}");
    assert!(names(&first).is_empty(), "{first}");
    assert!(names(&last).contains(&"Embers"), "{last}");
}

/// A series most of whose books the caller may not see is still measured
/// by the ones they may, and only those are counted.
#[tokio::test]
async fn hidden_books_take_no_places() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    let mut listed: Vec<Sold> = (0..=MEASURED_WORKS)
        .map(|n| {
            sold(
                format!("H{n:02}").leak(),
                format!("Dragon Bone {n}").leak(),
                "Bo Finch",
                "Sam Lark",
                "Horror",
                "Embers",
                format!("{}", n + 1).leak(),
            )
        })
        .collect();
    let last = format!("{}", listed.len() + 1).leak();
    listed.push(sold(
        "H99",
        "Dragon Last",
        "Bo Finch",
        "Sam Lark",
        "Epic Fantasy",
        "Embers",
        last,
    ));
    stock_of(&library, &SOLD[..2], &["W1", "W2"]).await;
    stock_of(&library, &listed, &["H99"]).await;
    embed(&state, &library).await;

    let wings = library
        .resolve_series(&id_of(&library, Kind::Series, "Wings").await)
        .await
        .unwrap()
        .unwrap();
    let works = library
        .works_of_series(std::slice::from_ref(&wings.id))
        .await
        .unwrap()
        .remove(&wings.id)
        .unwrap();
    let hides_horror = WorkScope {
        exclude: bookclerk_library::facet_filter_keys(WorkFacet::Genre, "Horror")
            .into_iter()
            .map(|key| (WorkFacet::Genre, key))
            .collect(),
        ..WorkScope::default()
    };
    let asked = Asked {
        state: &state,
        library: &library,
        scope: Some(&hides_horror),
        taste: None,
        kind: Kind::Series,
        route: "test",
    };
    let answer = answer(&asked, &wings, &works, "series").await.unwrap();
    let embers = answer.similar.iter().find(|one| one.name == "Embers");
    assert_eq!(embers.map(|one| one.books), Some(1), "{answer:?}");
    assert_eq!(embers.map(|one| one.held), Some(1));
}

/// A model that fails is left alone, and nobody is told to keep asking.
#[tokio::test]
async fn a_model_that_fails_is_not_asked_without_end() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    stock_of(&library, &SOLD[2..], &["F1", "F2"]).await;
    embed(&state, &library).await;
    stock_of(&library, &SOLD[..2], &[]).await;
    model.answer_as("another");
    let (_, last) = asked_until_settled(&state, &library, "Wings").await;
    assert!(names(&last).is_empty(), "{last}");
    let asked = model.texts_embedded();
    let again = series_like(&state, &library, "Wings").await;
    assert_eq!(again["pending"], false, "{again}");
    assert_eq!(model.texts_embedded(), asked);
}
