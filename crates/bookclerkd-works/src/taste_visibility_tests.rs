//! What the taste pages may show a patron whose scope hides some of the
//! library: the radar, My Taste and a search ordered by taste show a
//! profile only when every work in it is one the patron may see.

use axum::http::header;
use bookclerk_control_plane::{set_patron_scope, PatronScope, RuleEffect, ScopeField};
use bookclerk_discover::{AxisDraft, Evidence, ProfileMember, SeedCoverage, SemanticProfile};
use bookclerk_library::{UserRole, VectorSpace};

use super::*;
use crate::embedding::tests::FakeModel;
use crate::library_meaning::Standing;
use crate::taste_radar::tests::{embed, library, work};
use crate::taste_radar::RadarPick;
use crate::taste_radar::{caller_profile, taste_radar, RadarState, TasteRadar};

/// The route the test reads are logged under.
const TEST_ROUTE: &str = "taste visibility test";

/// Turns operator auth on, so a request is the patron its session says.
async fn sign_in_required(state: &AppState) {
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        "visibility-test-token".into(),
        1,
        true,
        5,
        30,
    ));
}

/// A signed-in member with their own subject.
struct Patron {
    /// Their user id.
    id: i64,
    /// Their session, as a request carries it.
    headers: HeaderMap,
    /// Whose taste they read.
    subject: DiscoverSubject,
}

/// Signs in the user `id` through a fresh session of their own.
async fn signed_in(library: &LibraryStore, id: i64) -> Patron {
    let identity = library
        .ensure_local_portal_identity(id, None)
        .await
        .unwrap();
    let raw = uuid::Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &bookclerk_library::hash_token(&raw),
            identity.id,
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        format!("{}={raw}", crate::auth::PORTAL_SESSION_COOKIE)
            .parse()
            .unwrap(),
    );
    Patron {
        id,
        headers,
        subject: DiscoverSubject::User(id),
    }
}

/// A new member called `name`, signed in.
async fn member(library: &LibraryStore, name: &str) -> Patron {
    let user = library
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap();
    signed_in(library, user.id).await
}

/// The test library's reader (who finished six of its books), signed in.
async fn reader(library: &LibraryStore) -> Patron {
    let id = library
        .list_users()
        .await
        .unwrap()
        .into_iter()
        .find(|user| user.display_name.as_deref() == Some("Reader"))
        .unwrap()
        .id;
    signed_in(library, id).await
}

/// The id of the library work titled `title`.
async fn work_id(library: &LibraryStore, title: &str) -> String {
    library
        .list_works_page(None, 100)
        .await
        .unwrap()
        .into_iter()
        .find(|work| work.title == title)
        .unwrap()
        .id
}

/// Gives `patron` a scope that hides the books of `genre`, or with
/// `None` returns them to seeing everything.
async fn hide_genre(library: &LibraryStore, patron: &Patron, genre: Option<&str>) {
    let scope = genre.map(|genre| PatronScope {
        rules: vec![bookclerk_control_plane::ScopeRule {
            field: ScopeField::Genre,
            value: genre.into(),
            effect: RuleEffect::Exclude,
        }],
        explicit: Default::default(),
    });
    set_patron_scope(library, patron.id, scope).await.unwrap();
}

/// A profile in `space` with one axis per `(name, works)`, each work with
/// its evidence. The axes point different ways so each stays its own.
fn profile(space: &VectorSpace, axes: &[(&str, &[(&str, Evidence)])]) -> SemanticProfile {
    let directions = [
        [1.0_f32, 0.0, 0.5],
        [0.0, 1.0, 0.5],
        [0.5, 0.0, 1.0],
        [0.0, 0.5, 1.0],
    ];
    let vectors: Vec<Vec<[f32; 3]>> = axes
        .iter()
        .enumerate()
        .map(|(at, (_, works))| {
            let base = directions[at % directions.len()];
            works
                .iter()
                .enumerate()
                .map(|(n, _)| [base[0], base[1] + 0.02 * n as f32, base[2]])
                .collect()
        })
        .collect();
    let drafts = axes
        .iter()
        .zip(&vectors)
        .map(|((name, works), vectors)| AxisDraft {
            name: (*name).into(),
            named_after: None,
            members: works
                .iter()
                .zip(vectors)
                .map(|((work, evidence), vector)| {
                    (
                        ProfileMember {
                            work_id: (*work).to_string(),
                            weight: 1.0,
                            evidence: vec![*evidence],
                            also: Vec::new(),
                            built_with: None,
                        },
                        vector.as_slice(),
                    )
                })
                .collect(),
        })
        .collect();
    let wanted = axes.iter().map(|(_, works)| works.len()).sum();
    SemanticProfile::assemble(
        space,
        drafts,
        Vec::new(),
        None,
        SeedCoverage {
            wanted,
            with_vector: wanted,
        },
    )
}

/// Stores `profile` as `subject`'s taste profile, in place of whatever
/// profile a candidate fetch stored.
async fn put_profile(
    state: &AppState,
    library: &LibraryStore,
    subject: &DiscoverSubject,
    profile: &SemanticProfile,
) {
    let node = crate::embedding::node_embedder(state).await;
    let vectors = crate::embedding::vector_source(library, node)
        .await
        .unwrap();
    bookclerk_discover::refresh_subject_taste(
        library,
        subject,
        &bookclerk_discover::RecommendOptions {
            vectors,
            ..bookclerk_discover::RecommendOptions::default()
        },
    )
    .await
    .unwrap();
    let row = library.get_discover_taste(subject).await.unwrap().unwrap();
    library
        .put_discover_taste(
            subject,
            &row.taste_json,
            Some(&profile.encode().unwrap()),
            row.seed_scope,
        )
        .await
        .unwrap();
}

/// The space the library is read in.
async fn space(state: &AppState, library: &LibraryStore) -> VectorSpace {
    Standing::read(state, library, TEST_ROUTE)
        .await
        .unwrap()
        .reading
}

/// `patron`'s taste page.
async fn page(state: &Arc<AppState>, patron: &Patron) -> MyTaste {
    get_my_taste(State(state.clone()), patron.headers.clone())
        .await
        .map(|Json(taste)| taste)
        .unwrap()
}

/// `patron`'s radar for the library work titled `title`.
async fn radar_of(
    state: &Arc<AppState>,
    library: &LibraryStore,
    patron: &Patron,
    title: &str,
) -> TasteRadar {
    let request = work(library, title).await;
    taste_radar(State(state.clone()), patron.headers.clone(), Json(request))
        .await
        .map(|Json(radar)| radar)
        .unwrap()
}

/// Whether a search by `patron` is ordered by their taste.
async fn orders_search(state: &AppState, library: &LibraryStore, patron: &Patron) -> bool {
    caller_profile(state, library, &patron.headers)
        .await
        .is_some()
}

/// Asserts that neither of `patron`'s taste pages shows their profile,
/// nor names anything in `secrets`, and that their searches are not
/// ordered by it.
async fn shows_nothing(
    state: &Arc<AppState>,
    library: &LibraryStore,
    patron: &Patron,
    secrets: &[&str],
) {
    let taste = page(state, patron).await;
    assert_eq!(taste.state, RadarState::Rebuilding);
    assert!(taste.axes.is_empty() && taste.profile_revision.is_none());
    assert_eq!(taste.unplaced, 0);
    let radar = radar_of(state, library, patron, "Dragon Song").await;
    assert_eq!(radar.state, RadarState::Rebuilding);
    assert!(radar.axes.is_empty());
    assert!(!orders_search(state, library, patron).await);
    let said = format!(
        "{}{}",
        serde_json::to_string(&taste).unwrap(),
        serde_json::to_string(&radar).unwrap()
    );
    // The failure message names only the position, never the value or the
    // payload, so a leak is not copied into the test log.
    for (position, secret) in secrets.iter().enumerate() {
        assert!(
            !said.contains(secret),
            "hidden name {position} leaked into the taste page or the radar"
        );
    }
}

#[tokio::test]
async fn an_interest_made_of_hidden_books_is_not_shown() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    sign_in_required(&state).await;
    let reader = reader(&library).await;
    hide_genre(&library, &reader, Some("Cooking")).await;
    let (bread, soup, tale, returns) = (
        work_id(&library, "Bread at Home").await,
        work_id(&library, "A Year of Soup").await,
        work_id(&library, "A Dragon Tale").await,
        work_id(&library, "The Dragon Returns").await,
    );
    // An axis wholly of books the reader may not see, under a name that
    // says what they are, beside one they may.
    let space = space(&state, &library).await;
    let hidden = profile(
        &space,
        &[
            (
                "The Sourdough Chronicles",
                &[
                    (bread.as_str(), Evidence::Finished),
                    (soup.as_str(), Evidence::Finished),
                ],
            ),
            (
                "Fantasy",
                &[
                    (tale.as_str(), Evidence::Finished),
                    (returns.as_str(), Evidence::Finished),
                ],
            ),
        ],
    );
    put_profile(&state, &library, &reader.subject, &hidden).await;
    shows_nothing(
        &state,
        &library,
        &reader,
        &["Sourdough", "Bread at Home", "A Year of Soup"],
    )
    .await;

    // The same books seen by someone allowed them.
    hide_genre(&library, &reader, None).await;
    let taste = page(&state, &reader).await;
    assert_eq!(taste.state, RadarState::Ready);
    assert!(taste
        .axes
        .iter()
        .any(|axis| axis.name == "The Sourdough Chronicles"));
}

#[tokio::test]
async fn a_scope_narrowed_after_the_build_holds_at_once() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    sign_in_required(&state).await;
    let reader = reader(&library).await;
    let (tale, returns) = (
        work_id(&library, "A Dragon Tale").await,
        work_id(&library, "The Dragon Returns").await,
    );
    let space = space(&state, &library).await;
    let dragons = profile(
        &space,
        &[(
            "Dragon Saga",
            &[
                (tale.as_str(), Evidence::Finished),
                (returns.as_str(), Evidence::Finished),
            ],
        )],
    );
    put_profile(&state, &library, &reader.subject, &dragons).await;
    // Read once, so the radar's cache holds the profile.
    let radar = radar_of(&state, &library, &reader, "Dragon Song").await;
    assert_eq!(radar.state, RadarState::Ready);
    assert!(orders_search(&state, &library, &reader).await);
    assert_eq!(page(&state, &reader).await.state, RadarState::Ready);

    hide_genre(&library, &reader, Some("Fantasy")).await;
    shows_nothing(&state, &library, &reader, &["Dragon Saga", "A Dragon Tale"]).await;

    hide_genre(&library, &reader, None).await;
    assert_eq!(page(&state, &reader).await.state, RadarState::Ready);
    assert_eq!(
        radar_of(&state, &library, &reader, "Dragon Song")
            .await
            .state,
        RadarState::Ready
    );
}

#[tokio::test]
async fn patrons_of_one_library_see_by_their_own_scopes_and_tastes() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    sign_in_required(&state).await;
    let (tale, returns, starship, last) = (
        work_id(&library, "A Dragon Tale").await,
        work_id(&library, "The Dragon Returns").await,
        work_id(&library, "Starship Down").await,
        work_id(&library, "The Last Starship").await,
    );
    let space = space(&state, &library).await;
    let dragons = profile(
        &space,
        &[(
            "Alpha dragons",
            &[
                (tale.as_str(), Evidence::Finished),
                (returns.as_str(), Evidence::Finished),
            ],
        )],
    );
    let starships = profile(
        &space,
        &[(
            "Beta starships",
            &[
                (starship.as_str(), Evidence::Finished),
                (last.as_str(), Evidence::Finished),
            ],
        )],
    );
    let ada = member(&library, "Ada").await;
    let bo = member(&library, "Bo").await;
    let cy = member(&library, "Cy").await;
    put_profile(&state, &library, &ada.subject, &dragons).await;
    put_profile(&state, &library, &bo.subject, &starships).await;
    put_profile(&state, &library, &cy.subject, &dragons).await;
    // Cy may not see fantasy; Ada may. The same profile is shown to one.
    hide_genre(&library, &cy, Some("Fantasy")).await;
    assert_eq!(page(&state, &ada).await.state, RadarState::Ready);
    shows_nothing(&state, &library, &cy, &["Alpha dragons"]).await;

    // Each reads their own taste, whoever read before them.
    let names = |taste: &MyTaste| -> Vec<String> {
        taste.axes.iter().map(|axis| axis.name.clone()).collect()
    };
    assert_eq!(names(&page(&state, &bo).await), ["Beta starships"]);
    assert_eq!(names(&page(&state, &ada).await), ["Alpha dragons"]);
    let radar = radar_of(&state, &library, &bo, "Dragon Song").await;
    assert_eq!(
        radar
            .axes
            .iter()
            .filter(|axis| axis.picked != RadarPick::Genre)
            .map(|axis| axis.name.as_str())
            .collect::<Vec<_>>(),
        ["Beta starships"]
    );
    // A name one gives is theirs alone.
    let axis = page(&state, &ada).await.axes[0].id.clone();
    let Json(renamed) = patch_taste_axis(
        State(state.clone()),
        ada.headers.clone(),
        Path(axis.clone()),
        Json(AxisChoiceBody {
            name: Some(Some("Ada's own".into())),
            importance: None,
        }),
    )
    .await
    .unwrap();
    assert_eq!(names(&renamed), ["Ada's own"]);
    assert_eq!(names(&page(&state, &bo).await), ["Beta starships"]);
    hide_genre(&library, &cy, None).await;
    assert_eq!(
        names(&page(&state, &cy).await),
        ["Alpha dragons"],
        "Cy shares the profile, not Ada's name for it"
    );
    // Nor may one patron change another's axis.
    let refused = patch_taste_axis(
        State(state.clone()),
        bo.headers.clone(),
        Path(axis),
        Json(AxisChoiceBody::default()),
    )
    .await
    .map(|_| ())
    .unwrap_err();
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_patrons_own_wish_is_shown_and_someone_elses_is_not() {
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    embed(&state, &library).await;
    sign_in_required(&state).await;
    let reader = reader(&library).await;
    // Any scope at all: a work nobody holds is then shown only as a wish
    // of the reader's own.
    hide_genre(&library, &reader, Some("Cooking")).await;
    let tale = work_id(&library, "A Dragon Tale").await;
    let space = space(&state, &library).await;
    let wishing = |evidence: Evidence| {
        profile(
            &space,
            &[(
                "Dragons",
                &[
                    (tale.as_str(), Evidence::Finished),
                    ("unheld-wished-work", evidence),
                ],
            )],
        )
    };
    put_profile(
        &state,
        &library,
        &reader.subject,
        &wishing(Evidence::Wished),
    )
    .await;
    let taste = page(&state, &reader).await;
    assert_eq!(taste.state, RadarState::Ready, "the reader's own wish");
    assert_eq!(taste.axes[0].books, 2);

    // A wish of someone else's, lent by the library's taste, is private
    // to them: a profile holding one is not shown.
    put_profile(
        &state,
        &library,
        &reader.subject,
        &wishing(Evidence::Household),
    )
    .await;
    shows_nothing(&state, &library, &reader, &["unheld-wished-work"]).await;

    // A wish of the reader's own for a book the library holds is judged
    // by their scope like any book: hidden since, it hides the profile
    // built before, and the taste built again leaves it out.
    let bread = work_id(&library, "Bread at Home").await;
    put_profile(
        &state,
        &library,
        &reader.subject,
        &profile(
            &space,
            &[(
                "Dragons",
                &[
                    (tale.as_str(), Evidence::Finished),
                    (bread.as_str(), Evidence::Wished),
                ],
            )],
        ),
    )
    .await;
    shows_nothing(&state, &library, &reader, &["Bread at Home"]).await;
}

#[tokio::test]
async fn a_visited_book_nobody_holds_is_judged_by_its_store_listing() {
    use bookclerk_resolve as resolve;
    let files = tempfile::tempdir().unwrap();
    let model = FakeModel::new();
    let (state, library) = library(&files, Some(&model)).await;
    sign_in_required(&state).await;
    let reader = reader(&library).await;
    let listing = resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: "libro".into(),
        marketplace: Some("us".into()),
        product_id: "visited-1".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: "A Visited Tale".into(),
        categories: Some("Westerns".into()),
        ..resolve::ListingDraft::default()
    })
    .unwrap();
    library.record_catalog_listing(&listing).await.unwrap();
    embed(&state, &library).await;
    let tale = work_id(&library, "A Dragon Tale").await;
    let visited = work_id(&library, "A Visited Tale").await;
    let space = space(&state, &library).await;
    put_profile(
        &state,
        &library,
        &reader.subject,
        &profile(
            &space,
            &[(
                "Dragons",
                &[
                    (tale.as_str(), Evidence::Finished),
                    (visited.as_str(), Evidence::Visited),
                ],
            )],
        ),
    )
    .await;

    // A scope that admits the listing shows the profile, and names the book.
    hide_genre(&library, &reader, Some("Cooking")).await;
    let taste = page(&state, &reader).await;
    assert_eq!(taste.state, RadarState::Ready);
    let mut titles: Vec<&str> = taste.axes[0]
        .works
        .iter()
        .map(|work| work.title.as_str())
        .collect();
    titles.sort_unstable();
    assert_eq!(titles, ["A Dragon Tale", "A Visited Tale"]);
    let radar = radar_of(&state, &library, &reader, "Dragon Song").await;
    assert_eq!(radar.state, RadarState::Ready);
    assert!(orders_search(&state, &library, &reader).await);

    // One that refuses it hides the profile, as for a held book.
    hide_genre(&library, &reader, Some("Westerns")).await;
    shows_nothing(&state, &library, &reader, &["A Visited Tale"]).await;
}
