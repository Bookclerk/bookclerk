//! What a plugin's calls make the daemon do.

// Test code: a failed fixture write or read is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

use bookclerk_library::models::UserRole;
use bookclerk_library::{DiscoverSubject, FoundBook, JobKind, JobPayload, NewBook, WorkFacet};
use bookclerk_plugin_abi::{ActivityChange, ActivityEdit, BookRef, PluginErrorCode, WishAdd};
use bookclerk_source::records::{Credit, CreditRole, ExpressionKind, MediaKind, WorkKind};
use bookclerk_source::{CatalogHit, ContentSource, PortalAuthMode, SourceBrand};

use super::*;

/// The plugin the tests ask as.
const PLUGIN: &str = "local:discord";

/// A store that lists two books for every search.
struct TwoBookStore;

/// A listing of the store.
fn listed(product_id: &str, title: &str, author: &str) -> CatalogHit {
    CatalogHit {
        product_id: product_id.into(),
        title: title.into(),
        credits: vec![Credit {
            name: author.into(),
            role: CreditRole::Author,
            ..Credit::default()
        }],
        language: Some("en".into()),
        work_kind: WorkKind::Book,
        expression_kind: ExpressionKind::Narration,
        media_kind: MediaKind::Audio,
        ..CatalogHit::default()
    }
}

#[async_trait]
impl ContentSource for TwoBookStore {
    fn id(&self) -> &str {
        "twobooks"
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: "twobooks",
            name: "Two Books",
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

    async fn search_catalog(
        &self,
        _opts: &bookclerk_source::CatalogSearchOpts,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        Ok(vec![
            listed("TB-1", "Wolf Hall", "Hilary Mantel"),
            listed("TB-2", "Wolf Brother", "Michelle Paver"),
        ])
    }
}

/// A daemon whose library holds "Alpha" and "Beta" on one account, with one
/// patron.
struct Fixture {
    /// The daemon's folder.
    _files: tempfile::TempDir,
    /// The daemon.
    state: Arc<AppState>,
    /// Its library.
    library: LibraryStore,
    /// The patron.
    patron: i64,
    /// The books' works.
    works: Vec<String>,
}

impl Fixture {
    /// Builds it.
    async fn new() -> Self {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = bookclerkd_core::test_support::test_state_with(
            &files,
            "[discovery]\nembeddings_enabled = false\n",
        )
        .await;
        crate::daemon_hooks::install(&state);
        let patron = library
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut works = Vec::new();
        for (asin, title) in [("B0ALPHA001", "Alpha"), ("B0BETA0001", "Beta")] {
            let mut book = NewBook::minimal(asin, "acct", "us", title);
            book.authors = Some("Ann Author".into());
            let held = library.upsert_book(&book).await.unwrap();
            works.push(
                library
                    .work_of_holding(&held.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        library.refresh_library_works(&works).await.unwrap();
        Self {
            _files: files,
            state,
            library,
            patron,
            works,
        }
    }

    /// The services over it.
    fn services(&self) -> DaemonLibrary {
        DaemonLibrary {
            state: Arc::downgrade(&self.state),
        }
    }

    /// Asks for a download of the first book, or of one edition of it.
    fn ask(&self, edition_id: Option<String>, patron: Option<i64>) -> PluginDownload {
        PluginDownload {
            plugin_key: PLUGIN.into(),
            book: FoundBook {
                work_id: self.works[0].clone(),
                edition_id,
            },
            patron,
        }
    }
}

/// The page after `cursor`, at most `limit` entries.
fn page(cursor: Option<&str>, limit: u32) -> CheckedPage<'_> {
    CheckedPage { cursor, limit }
}

/// A scope without the books of `author`.
fn without(author: &str) -> WorkScope {
    WorkScope {
        exclude: bookclerk_library::facet_filter_keys(WorkFacet::Author, author)
            .into_iter()
            .map(|key| (WorkFacet::Author, key))
            .collect(),
        ..WorkScope::default()
    }
}

#[tokio::test]
async fn books_are_found_by_words_one_page_at_a_time() {
    let fixture = Fixture::new().await;
    let services = fixture.services();
    let early = services
        .find_books(&fixture.library, "author", None, page(None, 1))
        .await
        .unwrap_err();
    assert_eq!(
        early.code,
        PluginErrorCode::Unavailable,
        "no index yet: {early:?}"
    );
    let dir = fixture
        .state
        .config
        .read()
        .await
        .paths()
        .search_index_dir
        .clone();
    bookclerk_search::WorkSearchIndex::open(&dir)
        .unwrap()
        .rebuild(&fixture.library)
        .await
        .unwrap();
    let (mut found, mut cursor) = (Vec::new(), None::<String>);
    loop {
        let read = services
            .find_books(&fixture.library, "author", None, page(cursor.as_deref(), 1))
            .await
            .unwrap();
        found.extend(read.books.into_iter().map(|book| book.title));
        let Some(next) = read.cursor else { break };
        // A cursor belongs to its words.
        let refused = services
            .find_books(&fixture.library, "alpha", None, page(Some(&next), 1))
            .await
            .unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::InvalidCursor);
        cursor = Some(next);
    }
    found.sort();
    assert_eq!(found, ["Alpha", "Beta"]);
    let hidden = services
        .find_books(
            &fixture.library,
            "author",
            Some(without("Ann Author")),
            page(None, 10),
        )
        .await
        .unwrap();
    assert!(hidden.books.is_empty(), "{hidden:?}");
}

#[tokio::test]
async fn a_download_is_queued_once_and_recorded() {
    let fixture = Fixture::new().await;
    let services = fixture.services();
    let queued = services
        .request_download(&fixture.library, fixture.ask(None, Some(fixture.patron)))
        .await
        .unwrap();
    assert_eq!(queued, DownloadAskOutcome::Queued);
    let recorded = fixture
        .library
        .list_security_audit_events(10)
        .await
        .unwrap();
    assert!(recorded
        .iter()
        .any(|event| event.actor.starts_with("plugin:")
            && event.action == "plugin_download_requested"));
    let again = services
        .request_download(&fixture.library, fixture.ask(None, None))
        .await
        .unwrap();
    assert_eq!(again, DownloadAskOutcome::Unchanged);
    let jobs: Vec<_> = fixture
        .library
        .list_jobs(10)
        .await
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Acquire)
        .collect();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].payload.paced, "it waits for the account's pace");
}

#[tokio::test]
async fn a_download_that_cannot_be_recorded_does_not_start() {
    use sea_orm::ConnectionTrait as _;

    let fixture = Fixture::new().await;
    fixture
        .library
        .db()
        .execute_unprepared("DROP TABLE security_audit_events")
        .await
        .unwrap();
    let refused = fixture
        .services()
        .request_download(&fixture.library, fixture.ask(None, None))
        .await
        .unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Unavailable);
    assert!(fixture.library.list_jobs(10).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_download_nobody_can_make_is_refused() {
    let fixture = Fixture::new().await;
    let services = fixture.services();
    let refused = services
        .request_download(
            &fixture.library,
            fixture.ask(Some("no-such-edition".into()), None),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Forbidden);
    // The patron's own controls stand.
    bookclerk_control_plane::set_member_control_overrides(
        &fixture.library,
        fixture.patron,
        bookclerk_control_plane::ControlOverrides {
            request_books: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let refused = services
        .request_download(&fixture.library, fixture.ask(None, Some(fixture.patron)))
        .await
        .unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Forbidden);
    assert!(fixture.library.list_jobs(10).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_stores_answer_books_without_prices() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore));
    let services = fixture.services();
    let read = services
        .search_stores(&fixture.library, "wolf", None, page(None, 10))
        .await
        .unwrap();
    let mut found: Vec<_> = read
        .books
        .iter()
        .map(|book| (book.title.as_str(), book.listings.as_slice()))
        .collect();
    found.sort_by_key(|(title, _)| *title);
    let listing = |product: &str| {
        [StoreListing {
            plugin_key: "twobooks".into(),
            product_id: product.into(),
        }]
    };
    assert_eq!(
        found,
        [
            ("Wolf Brother", listing("TB-2").as_slice()),
            ("Wolf Hall", listing("TB-1").as_slice()),
        ]
    );
    let scoped = services
        .search_stores(
            &fixture.library,
            "wolf",
            Some(without("Michelle Paver")),
            page(None, 10),
        )
        .await
        .unwrap();
    assert_eq!(scoped.books.len(), 1, "{scoped:?}");
}

#[tokio::test]
async fn a_store_search_goes_on_only_with_its_own_cursor() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore));
    let services = fixture.services();
    let search =
        |query, cursor| services.search_stores(&fixture.library, query, None, page(cursor, 1));
    let first = search("wolf", None).await.unwrap();
    let cursor = first.cursor.expect("a second book");
    for (query, cursor) in [
        ("wolf", "abc"),
        ("wolf", "s1:00000000-0000-4000-8000-000000000000"),
        ("fox", cursor.as_str()),
    ] {
        let refused = search(query, Some(cursor)).await.unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::InvalidCursor, "{query}");
    }
    let second = search("wolf", Some(&cursor)).await.unwrap();
    assert_ne!(first.books, second.books);
}

/// The library files the book under a tag its store listing does not have.
#[tokio::test]
async fn a_store_search_does_not_tell_of_a_hidden_book() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore));
    let mut book = NewBook::minimal("TB-1", "acct", "us", "Wolf Hall");
    book.source = "twobooks".into();
    book.authors = Some("Hilary Mantel".into());
    book.narrators = Some("Hidden Reader".into());
    let held = fixture.library.upsert_book(&book).await.unwrap();
    let work = fixture
        .library
        .work_of_holding(&held.holding_id)
        .await
        .unwrap()
        .unwrap();
    fixture
        .library
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let hidden = WorkScope {
        exclude: bookclerk_library::facet_filter_keys(WorkFacet::Narrator, "Hidden Reader")
            .into_iter()
            .map(|key| (WorkFacet::Narrator, key))
            .collect(),
        ..WorkScope::default()
    };
    let services = fixture.services();
    for (scope, expected) in [
        (None, Some(work.as_str())),
        (Some(WorkScope::default()), Some(work.as_str())),
        (Some(hidden), None),
    ] {
        let read = services
            .search_stores(&fixture.library, "wolf", scope, page(None, 10))
            .await
            .unwrap();
        let hit = read
            .books
            .iter()
            .find(|book| book.title == "Wolf Hall")
            .expect("the store sells it");
        assert_eq!(hit.work_id.as_deref(), expected);
    }
}

#[tokio::test]
async fn a_patrons_shelves_are_read_as_they_see_them() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore));
    let services = fixture.services();
    let read = |scope| services.shelves(&fixture.library, fixture.patron, scope);
    // None is worked out yet.
    assert!(read(None).await.unwrap().shelves.is_empty());
    let wish = async |product: &str, title: &str| {
        fixture
            .library
            .change_patron_activity(
                PLUGIN,
                &ActivityEdit {
                    patron_id: fixture.patron.to_string(),
                    change: ActivityChange::AddWish(WishAdd {
                        book: BookRef {
                            plugin_key: Some("twobooks".into()),
                            product_id: Some(product.into()),
                            ..BookRef::default()
                        },
                        title: Some(title.into()),
                        authors: Some("Hilary Mantel".into()),
                    }),
                },
            )
            .await
            .unwrap();
    };
    wish("TB-1", "Wolf Hall").await;
    wish("TB-2", "Wolf Brother").await;
    let payload = JobPayload {
        subject: Some(DiscoverSubject::User(fixture.patron).key()),
        ..JobPayload::default()
    };
    crate::discover_jobs::run_discover_candidates(&fixture.state, &payload, None)
        .await
        .unwrap();
    crate::discover_jobs::run_discover_feed(&fixture.state, &payload, None)
        .await
        .unwrap();
    let shelves = read(None).await.unwrap().shelves;
    let shelf = shelves
        .iter()
        .find(|shelf| shelf.books == 2)
        .unwrap_or_else(|| panic!("a shelf of the two wishes: {shelves:?}"));
    let (mut titles, mut cursor) = (Vec::new(), None::<String>);
    loop {
        let read = services
            .shelf(
                &fixture.library,
                fixture.patron,
                None,
                &shelf.shelf_id,
                page(cursor.as_deref(), 1),
            )
            .await
            .unwrap();
        titles.extend(read.books.into_iter().map(|book| book.title));
        cursor = read.cursor;
        if cursor.is_none() {
            break;
        }
    }
    titles.sort();
    assert_eq!(titles, ["Wolf Brother", "Wolf Hall"]);

    // A new ranking ends the pages of the one before.
    let shelf_page = |cursor| {
        services.shelf(
            &fixture.library,
            fixture.patron,
            None,
            &shelf.shelf_id,
            page(cursor, 1),
        )
    };
    let first = shelf_page(None).await.unwrap().cursor.expect("two books");
    wish("TB-3", "Wolf Moon").await;
    crate::discover_jobs::run_discover_candidates(&fixture.state, &payload, None)
        .await
        .unwrap();
    crate::discover_jobs::run_discover_feed(&fixture.state, &payload, None)
        .await
        .unwrap();
    let refused = shelf_page(Some(&first)).await.unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::InvalidCursor);
    let missing = services
        .shelf(
            &fixture.library,
            fixture.patron,
            None,
            "no-such-shelf",
            page(None, 1),
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, PluginErrorCode::NotFound);
}

#[test]
fn a_position_cursor_belongs_to_what_it_was_made_for() {
    let cursor = position_cursor(7, "wolf");
    assert_eq!(position_of(Some(&cursor), "wolf").unwrap(), 7);
    assert_eq!(position_of(None, "wolf").unwrap(), 0);
    for (cursor, what) in [
        (cursor.as_str(), "fox"),
        ("7", "wolf"),
        ("-7.00", "wolf"),
        ("99999999999.00", "wolf"),
    ] {
        let refused = position_of(Some(cursor), what).unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::InvalidCursor, "{cursor}");
    }
}

#[tokio::test]
async fn a_daemon_that_is_gone_answers_unavailable() {
    let gone = DaemonLibrary { state: Weak::new() };
    let refused = gone.state().err().unwrap();
    assert_eq!(refused.code, PluginErrorCode::Unavailable);
}
