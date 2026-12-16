//! My Taste route tests, over the radar tests' library of seven books.

use super::*;
use crate::embedding::tests::FakeModel;
use crate::taste_radar::tests::{embed, library, radar, store_taste, work};
use crate::taste_radar::RadarPick;

/// The caller's taste.
async fn get(state: &Arc<AppState>) -> MyTaste {
    get_my_taste(State(state.clone()), HeaderMap::new())
        .await
        .map(|Json(taste)| taste)
        .unwrap()
}

/// Changes one axis, or the status the change was refused with.
async fn patch_axis(
    state: &Arc<AppState>,
    axis_id: &str,
    body: AxisChoiceBody,
) -> Result<MyTaste, StatusCode> {
    patch_taste_axis(
        State(state.clone()),
        HeaderMap::new(),
        Path(axis_id.to_string()),
        Json(body),
    )
    .await
    .map(|Json(taste)| taste)
    .map_err(|response| response.status())
}

/// Leaves a work out, or the status it was refused with.
async fn exclude(state: &Arc<AppState>, work_id: &str) -> Result<MyTaste, StatusCode> {
    put_taste_exclusion(
        State(state.clone()),
        HeaderMap::new(),
        Path(work_id.to_string()),
    )
    .await
    .map(|Json(taste)| taste)
    .map_err(|response| response.status())
}

/// The axis of `taste` whose profile calls it `name`.
fn axis<'a>(taste: &'a MyTaste, name: &str) -> &'a MyTasteAxis {
    taste
        .axes
        .iter()
        .find(|axis| axis.profile_name == name)
        .unwrap_or_else(|| panic!("no axis {name}: {:?}", taste.axes))
}

#[tokio::test]
async fn the_page_says_why_it_has_no_taste() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = library(&files, None).await;
    let taste = get(&state).await;
    assert_eq!(taste.state, RadarState::NoTaste);
    assert!(taste.up_to_date && taste.axes.is_empty());
    assert_eq!(taste.library_prior, LibraryPrior::On);
    store_taste(&state, &library).await;
    let taste = get(&state).await;
    assert_eq!(taste.state, RadarState::NoModel);
    assert!(taste.built_at.is_some());
    // Choices can be made before there is a taste to show.
    let Json(off) = patch_my_taste(
        State(state.clone()),
        HeaderMap::new(),
        Json(TasteSettingsBody {
            library_prior: LibraryPrior::Off,
        }),
    )
    .await
    .unwrap();
    assert_eq!(off.library_prior, LibraryPrior::Off);
    assert!(
        !off.up_to_date,
        "the stored taste was built with the library"
    );
}

/// A library with no book, read by a model: the taste stored with no
/// seed work is no taste, not one being built.
#[tokio::test]
async fn an_empty_library_has_no_taste_rather_than_one_being_built() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    state
        .integrations
        .write()
        .await
        .register(Arc::clone(&model) as Arc<dyn bookclerk_integrations::Integration>);
    bookclerk_discover::refresh_subject_taste(
        &library,
        &DiscoverSubject::Operator,
        &bookclerk_discover::RecommendOptions::default(),
    )
    .await
    .unwrap();
    let payload = crate::embedding::tests::payload(&state).await;
    crate::embedding::run_discover_embed(&state, &payload, None)
        .await
        .unwrap();
    let taste = get(&state).await;
    assert_eq!(taste.state, RadarState::NoTaste);
    assert!(taste.axes.is_empty());
}

/// Store listings written as works since the model last read the library
/// cost its space the cover; the profile built in that space is still
/// shown.
#[tokio::test]
async fn a_profile_stays_shown_while_new_works_wait_for_vectors() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    let before = get(&state).await;
    assert_eq!(before.state, RadarState::Ready);
    assert!(!before.axes.is_empty());
    for n in 0..4 {
        let mut book = bookclerk_library::NewBook::minimal(
            format!("B90000{n}"),
            "acct",
            "us",
            format!("A Listing {n}"),
        );
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        library.upsert_book(&book).await.unwrap();
    }
    let standing = Standing::read(&state, &library, ROUTE).await.unwrap();
    assert_eq!(standing.similar(), MeaningState::Embedding);
    let during = get(&state).await;
    assert_eq!(during.state, RadarState::Ready);
    assert_eq!(during.axes.len(), before.axes.len());
}

#[tokio::test]
async fn a_patron_renames_weights_and_leaves_out() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    store_taste(&state, &library).await;
    embed(&state, &library).await;

    let taste = get(&state).await;
    assert_eq!(taste.state, RadarState::Ready);
    assert!(taste.up_to_date);
    let mut names: Vec<&str> = taste.axes.iter().map(|a| a.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Cooking", "Fantasy", "Science Fiction"]);
    let fantasy = axis(&taste, "Fantasy");
    assert!(!fantasy.renamed);
    assert_eq!(fantasy.importance, TasteImportance::Usual);
    assert!(fantasy.strength > 0.0 && fantasy.strength <= 1.0);
    let mut titles: Vec<&str> = fantasy.works.iter().map(|w| w.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(
        titles,
        ["A Dragon Tale", "Dragon Song", "The Dragon Returns"]
    );
    let fantasy_id = fantasy.id.clone();
    let tale = fantasy
        .works
        .iter()
        .find(|w| w.title == "A Dragon Tale")
        .unwrap()
        .work_id
        .clone();

    // A name is the patron's at once, here and on the radar.
    let renamed = patch_axis(
        &state,
        &fantasy_id,
        AxisChoiceBody {
            name: Some(Some("  Dragons,   mostly ".into())),
            importance: Some(TasteImportance::More),
        },
    )
    .await
    .unwrap();
    let fantasy = axis(&renamed, "Fantasy");
    assert_eq!(fantasy.name, "Dragons, mostly");
    assert!(fantasy.renamed);
    assert_eq!(fantasy.importance, TasteImportance::More);
    assert!(
        renamed.up_to_date,
        "a name changes nothing the taste is built from"
    );
    let placed = radar(&state, work(&library, "Dragon Song").await)
        .await
        .unwrap();
    assert!(placed.axes.iter().any(|a| a.name == "Dragons, mostly"));
    assert!(placed
        .axes
        .iter()
        .filter(|a| a.picked != RadarPick::Genre)
        .all(|a| a.strength > 0.0));

    for (id, body, status) in [
        (
            fantasy_id.as_str(),
            AxisChoiceBody {
                name: Some(Some("   ".into())),
                importance: None,
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            fantasy_id.as_str(),
            AxisChoiceBody {
                name: Some(Some("x".repeat(61))),
                importance: None,
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            "ax_notmine",
            AxisChoiceBody::default(),
            StatusCode::NOT_FOUND,
        ),
        (
            "not an id",
            AxisChoiceBody::default(),
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(
            patch_axis(&state, id, body).await.unwrap_err(),
            status,
            "{id}"
        );
    }
    // `null` gives back the profile's name.
    let back = patch_axis(
        &state,
        &fantasy_id,
        AxisChoiceBody {
            name: Some(None),
            importance: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(axis(&back, "Fantasy").name, "Fantasy");
    assert_eq!(axis(&back, "Fantasy").importance, TasteImportance::More);

    // Leaving a work out waits for the taste to be built again.
    let left = exclude(&state, &tale).await.unwrap();
    assert!(!left.up_to_date);
    assert_eq!(left.excluded.len(), 1);
    assert_eq!(left.excluded[0].title, "A Dragon Tale");
    for missing in ["no-such-work", "a/b"] {
        assert_eq!(
            exclude(&state, missing).await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
    }
    store_taste(&state, &library).await;
    assert!(get(&state).await.up_to_date);
    let Json(back) = delete_taste_exclusion(State(state.clone()), HeaderMap::new(), Path(tale))
        .await
        .unwrap();
    assert!(back.excluded.is_empty() && !back.up_to_date);

    // A reset forgets every choice.
    let Json(reset) = reset_taste_choices(State(state.clone()), HeaderMap::new())
        .await
        .unwrap();
    assert!(reset
        .axes
        .iter()
        .all(|a| !a.renamed && a.importance == TasteImportance::Usual));
    assert!(reset.excluded.is_empty());
    assert_eq!(reset.library_prior, LibraryPrior::On);
}
