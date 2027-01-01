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
#[derive(Default)]
struct TwoBookStore {
    /// Optional second storefront for comparing the same recording.
    name: Option<&'static str>,
    /// How long it takes to say what a book costs.
    slow: Duration,
    /// How often it was asked what a book costs.
    asked: Arc<std::sync::atomic::AtomicUsize>,
}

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
        self.name.unwrap_or("twobooks")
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

    /// "Wolf Hall" is dearer for those without an account.
    async fn purchase_hint(
        &self,
        opts: &bookclerk_source::PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<bookclerk_source::SourcePurchaseHint>> {
        let sold = opts.title.as_deref() == Some("Wolf Hall");
        if sold {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(self.slow).await;
        }
        Ok(sold.then(|| bookclerk_source::SourcePurchaseHint {
            product_id: "TB-1".into(),
            title: opts.title.clone(),
            url: Some("https://twobooks.example/wolf-hall".into()),
            price_cents: Some(1499),
            list_price_cents: Some(2999),
            member_price_cents: Some(1499),
            currency: Some("USD".into()),
            ..bookclerk_source::SourcePurchaseHint::default()
        }))
    }

    /// A listing under a store-native product number, like a Chirp search
    /// result. Requests without an ISBN exercise the older bare-hint path.
    async fn purchase_hint_answers(
        &self,
        opts: &[bookclerk_source::PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<bookclerk_source::PricedAnswer>> {
        use bookclerk_source::records::{Identifier, IdentifierScheme};
        let mut answers = Vec::new();
        for query in opts {
            let hint = self.purchase_hint(query).await?;
            let mut answer = bookclerk_source::PricedAnswer::from(hint);
            if let (Some(_), Some(hint)) = (&query.isbn, &answer.hint) {
                let mut record = listed("TB-1", "Wolf Hall", "Hilary Mantel");
                record.identifiers.push(Identifier {
                    scheme: IdentifierScheme::Isbn,
                    value: "978-1-4272-0823-1".into(),
                    marketplace: None,
                });
                answer.records.push(bookclerk_source::PricedListing {
                    record,
                    hint: hint.clone(),
                });
            }
            answers.push(answer);
        }
        Ok(answers)
    }

    fn answers_catalog_detail_by_product_id(&self) -> bool {
        true
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        Ok(Some(CatalogHit {
            sample_url: Some(format!("https://twobooks.example/{product_id}.mp3")),
            ..listed(product_id, "Wolf Hall", "Hilary Mantel")
        }))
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
        .register(Arc::new(TwoBookStore::default()));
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
        .register(Arc::new(TwoBookStore::default()));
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
        .register(Arc::new(TwoBookStore::default()));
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
        .register(Arc::new(TwoBookStore::default()));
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

/// An ask about "Alpha", which the library has, and "Wolf Hall", which the
/// store sells.
fn matched(patron: i64, with_offers: bool) -> MatchQuery {
    let book = |asin: &str, title: &str| MatchBook {
        asin: Some(asin.into()),
        title: title.into(),
        ..MatchBook::default()
    };
    MatchQuery {
        patron_id: patron.to_string(),
        books: vec![book("B0ALPHA001", "Alpha"), book("B0WOLF0001", "Wolf Hall")],
        with_offers,
        radar_limit: None,
    }
}

#[tokio::test]
async fn a_match_says_what_the_patron_can_see_the_library_has() {
    let fixture = Fixture::new().await;
    let services = fixture.services();
    for (scope, held) in [
        (None, true),
        (Some(WorkScope::default()), true),
        (Some(without("Ann Author")), false),
    ] {
        let query = matched(fixture.patron, false);
        let answer = services
            .matches(&fixture.library, fixture.patron, scope, &query)
            .await
            .unwrap();
        let [alpha, wolf] = answer.books.as_slice() else {
            panic!("two books: {answer:?}");
        };
        assert_eq!(alpha.held, held);
        // No taste is stored, and nobody asked where it is sold.
        assert_eq!(wolf, &BookMatch::default());
    }
}

#[tokio::test]
async fn a_match_offers_the_price_the_patron_pays() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore::default()));
    let services = fixture.services();
    let query = matched(fixture.patron, true);
    let ask = async || {
        let answer = services
            .matches(&fixture.library, fixture.patron, None, &query)
            .await
            .unwrap();
        assert!(answer.books[0].offers.is_empty(), "nobody sells it");
        answer.books[1].clone()
    };
    let offer = |price_cents, member: bool| {
        [BookOffer {
            plugin_key: "twobooks".into(),
            price_cents,
            currency: "USD".into(),
            url: Some("https://twobooks.example/wolf-hall".into()),
            audience: Some(if member { "member" } else { "public" }.into()),
            ..BookOffer::default()
        }]
    };
    let mut stranger = ask().await;
    assert!(stranger.offers[0].observed_at.take().is_some());
    assert_eq!(stranger.offers, offer(2999, false));
    assert_eq!(
        stranger.sample_url.as_deref(),
        Some("https://twobooks.example/TB-1.mp3")
    );

    // The account sits on the second of the patron's identities.
    let mut identities = Vec::new();
    for name in ["riley", "riley-too"] {
        let identity = fixture
            .library
            .link_portal_identity_to_user("test", name, fixture.patron, None)
            .await
            .unwrap();
        identities.push(identity);
    }
    let identity = &identities[1];
    fixture
        .library
        .upsert_account("twobooks", "acct", "us", None, true, "twobooks")
        .await
        .unwrap();
    fixture
        .library
        .link_account(identity.id, "twobooks", "acct", "twobooks")
        .await
        .unwrap();
    let mut member = ask().await;
    assert!(member.offers[0].observed_at.take().is_some());
    assert_eq!(member.offers, offer(1499, true), "a member's price");

    bookclerk_control_plane::set_member_control_overrides(
        &fixture.library,
        fixture.patron,
        bookclerk_control_plane::ControlOverrides {
            see_prices: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let hidden = ask().await;
    assert!(hidden.offers.is_empty(), "{hidden:?}");
    assert!(hidden.sample_url.is_some(), "a sample is no price");
}

#[tokio::test]
async fn a_verified_native_product_supplies_the_selected_audio_price_and_sample() {
    let fixture = Fixture::new().await;
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(TwoBookStore::default()));
    let services = fixture.services();
    let book = |isbn: Option<&str>, format: &str| MatchBook {
        title: "Wolf Hall".into(),
        isbn: isbn.map(str::to_owned),
        format: Some(format.into()),
        ..MatchBook::default()
    };
    let query = MatchQuery {
        patron_id: fixture.patron.to_string(),
        books: vec![
            book(Some("9781427208231"), "audio"),
            book(Some("9780441478125"), "audio"),
            book(None, "audio"),
            book(Some("9781427208231"), "print"),
        ],
        with_offers: true,
        radar_limit: None,
    };
    let ask = async || {
        let mut answer = services
            .matches(&fixture.library, fixture.patron, None, &query)
            .await
            .unwrap();
        let verified = answer.books.remove(0);
        for other in answer.books {
            assert!(other.offers.is_empty(), "{other:?}");
            assert_eq!(other.sample_url, None);
        }
        assert_eq!(
            verified.sample_url.as_deref(),
            Some("https://twobooks.example/TB-1.mp3")
        );
        verified.offers
    };
    let public = ask().await;
    assert_eq!(public.len(), 1);
    assert_eq!(public[0].price_cents, 2999);

    let identity = fixture
        .library
        .link_portal_identity_to_user("test", "riley", fixture.patron, None)
        .await
        .unwrap();
    fixture
        .library
        .upsert_account("twobooks", "acct", "us", None, true, "twobooks")
        .await
        .unwrap();
    fixture
        .library
        .link_account(identity.id, "twobooks", "acct", "twobooks")
        .await
        .unwrap();
    let linked = ask().await;
    assert_eq!(linked.len(), 2);
    assert_eq!(linked[0].price_cents, 1499);
    assert_eq!(linked[0].audience.as_deref(), Some("member"));
    assert_eq!(linked[1..], public);
}

#[tokio::test]
async fn a_slow_stores_price_is_left_out_and_kept_for_the_next_ask() {
    let fixture = Fixture::new().await;
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = TwoBookStore {
        slow: PRICE_TIMEOUT + Duration::from_millis(1_500),
        asked: asked.clone(),
        ..Default::default()
    };
    fixture
        .state
        .sources
        .write()
        .await
        .register(Arc::new(store));
    let services = fixture.services();
    let mut query = matched(fixture.patron, true);
    // Not a book another test's store has answered in this process.
    query.books[1].asin = Some("B0WOLFSLOW".into());
    let ask = async || {
        let answer = services
            .matches(&fixture.library, fixture.patron, None, &query)
            .await
            .unwrap();
        answer.books[1].offers.len()
    };
    let started = std::time::Instant::now();
    assert_eq!(ask().await, 0, "the store has not answered yet");
    assert!(started.elapsed() < OFFERS_TIMEOUT + Duration::from_secs(2));
    assert_eq!(ask().await, 1, "its answer was kept");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// The plugin gets the quotes without the store's internal listing.
fn quotes(
    book: &MatchBook,
    answer: &PurchaseHintsResponse,
    keys: &StoreKeys,
    linked: &[String],
) -> Vec<BookOffer> {
    priced_products(book, answer, keys, linked)
        .into_iter()
        .map(|(_, offer)| offer)
        .collect()
}

#[test]
fn an_offer_needs_a_price_a_currency_and_a_public_link() {
    let keys = StoreKeys(HashMap::from([("shop".into(), "platform:shop".into())]));
    let offer_of = |hint| {
        let answer = PurchaseHintsResponse {
            hints: vec![hint],
            ..Default::default()
        };
        quotes(&MatchBook::default(), &answer, &keys, &[]).pop()
    };
    let hint = |change: fn(&mut PurchaseHint)| {
        let mut hint = PurchaseHint::link("shop", "1", None, Some("https://shop.example/1".into()));
        hint.price_cents = Some(0);
        hint.currency = Some("EUR".into());
        change(&mut hint);
        offer_of(hint)
    };
    let free = hint(|_| ()).expect("free is a price");
    assert_eq!(
        (free.price_cents, free.url.as_deref()),
        (0, Some("https://shop.example/1"))
    );
    assert_eq!(hint(|hint| hint.price_cents = None), None);
    assert_eq!(hint(|hint| hint.price_cents = Some(-1)), None);
    assert_eq!(hint(|hint| hint.currency = None), None);
    assert_eq!(hint(|hint| hint.currency = Some("invalid".into())), None);
    assert_eq!(hint(|hint| hint.source = "gone".into()), None);
    for url in [
        "http://shop.example/1",
        "https://me:pw@shop.example/1",
        "https://shop.example/1?code=secret",
    ] {
        let mut hint = PurchaseHint::link("shop", "1", None, Some(url.into()));
        hint.price_cents = Some(1);
        hint.currency = Some("EUR".into());
        assert_eq!(offer_of(hint).expect("an offer").url, None, "{url}");
    }
}

#[test]
fn quotes_require_the_selected_product_and_the_viewers_own_membership() {
    let keys = StoreKeys(HashMap::from([(
        "audible".into(),
        "platform:audible".into(),
    )]));
    let mut book = MatchBook {
        asin: Some("B00WOLF001".into()),
        format: Some("audio".into()),
        ..Default::default()
    };
    let hint = PurchaseHint {
        source: "audible".into(),
        product_id: "B00WOLF001".into(),
        currency: Some("USD".into()),
        price_cents: Some(1199),
        member_price_cents: Some(1199),
        list_price_cents: Some(2199),
        credits_accepted: Some(true),
        credit_price: Some(1),
        ..Default::default()
    };
    let linked = ["audible".into()];
    let mut answer = PurchaseHintsResponse {
        hints: vec![hint],
        member_stores: linked.to_vec(),
        ..Default::default()
    };
    let own = quotes(&book, &answer, &keys, &linked);
    assert_eq!(own.len(), 2);
    assert_eq!(
        (
            own[0].audience.as_deref(),
            own[0].price_cents,
            own[0].credits
        ),
        (Some("member"), 1199, None)
    );
    let other = quotes(&book, &answer, &keys, &[]);
    assert_eq!(other, own[1..]);
    assert_eq!(
        (
            other[0].audience.as_deref(),
            other[0].price_cents,
            other[0].credits
        ),
        (Some("public"), 2199, None)
    );
    answer.hints[0].list_price_cents = None;
    assert!(quotes(&book, &answer, &keys, &[]).is_empty());
    answer.hints[0].credits_accepted = None;
    assert_eq!(quotes(&book, &answer, &keys, &linked)[0].credits, None);
    book.format = Some("print".into());
    assert!(quotes(&book, &answer, &keys, &linked).is_empty());
    book.format = Some("audio".into());
    book.asin = Some("B00OTHER01".into());
    assert!(quotes(&book, &answer, &keys, &linked).is_empty());
}

#[test]
fn discover_opens_the_cheapest_eligible_product_and_yields_to_a_new_holding() {
    let mut sources = SourceRegistry::new();
    sources.register(Arc::new(TwoBookStore::default()));
    sources.register(Arc::new(TwoBookStore {
        name: Some("audible"),
        ..Default::default()
    }));
    let book = MatchBook {
        asin: Some("B0WOLF0001".into()),
        format: Some("audio".into()),
        ..Default::default()
    };
    let audible = PurchaseHint {
        source: "audible".into(),
        product_id: "B0WOLF0001".into(),
        currency: Some("USD".into()),
        member_price_cents: Some(699),
        list_price_cents: Some(2299),
        ..Default::default()
    };
    let native = PurchaseHint {
        source: "twobooks".into(),
        product_id: "TB-1".into(),
        matched_recording: true,
        currency: Some("USD".into()),
        price_cents: Some(1199),
        ..Default::default()
    };
    // Even six member quotes cannot push a cheaper public price out of the reply.
    let mut answer = PurchaseHintsResponse::default();
    for n in 1..=6 {
        answer.hints.push(PurchaseHint {
            product_id: format!("Other-{n}"),
            price_cents: None,
            member_price_cents: Some(3499),
            ..native.clone()
        });
    }
    // A different currency gets its own best price. Never pick its smaller
    // number in preference to a US quote for the US Discover link.
    answer.hints.push(PurchaseHint {
        product_id: "Other-currency".into(),
        price_cents: Some(399),
        currency: Some("EUR".into()),
        ..native.clone()
    });
    answer.hints.extend([audible, native]);
    let keys = store_keys(
        &sources,
        answer.hints.iter().map(|hint| hint.source.clone()),
    );
    let origin = Some("https://books.example.org");
    let sale = |linked: &[String]| {
        let prices = priced_products(&book, &answer, &keys, linked);
        assert_eq!(prices.len(), 6);
        Sold {
            discover_path: discover_path(&book, &sources, prices.iter().map(|(hint, _)| *hint)),
            offers: prices.into_iter().map(|(_, offer)| offer).collect(),
            ..Sold::default()
        }
    };
    let linked = ["twobooks".into()];
    let reader = sale(&linked).for_patron(None, None, origin);
    assert_eq!(reader.offers[0].price_cents, 1199);
    assert_eq!(reader.offers[1].currency, "EUR");
    assert_eq!(
        reader.discover_url.as_deref(),
        Some("https://books.example.org/books/twobooks/TB-1")
    );
    assert_eq!(reader.library_url, None);
    let member = sale(&["twobooks".into(), "audible".into()]).for_patron(None, None, origin);
    assert_eq!(member.offers[0].price_cents, 699);
    assert_eq!(
        member.discover_url.as_deref(),
        Some("https://books.example.org/books/audible/B0WOLF0001")
    );
    let local = sale(&linked).for_patron(None, None, None);
    assert_eq!(local.discover_url, None);
    assert_eq!(local.offers, reader.offers);
    let acquired = sale(&linked).for_patron(None, Some("wrk_1"), origin);
    assert_eq!(
        acquired.library_url.as_deref(),
        Some("https://books.example.org/books/wrk_1")
    );
    assert_eq!(acquired.discover_url, None);
    assert!(acquired.offers.is_empty());
}

#[test]
fn discover_needs_a_safe_exact_product_on_a_deployed_store() {
    let mut sources = SourceRegistry::new();
    sources.register(Arc::new(TwoBookStore::default()));
    let mut book = MatchBook {
        isbn: Some("9781427208231".into()),
        format: Some("audio".into()),
        ..Default::default()
    };
    let page = |store: &str, product: &str, matched_recording: bool| {
        let hint = PurchaseHint {
            source: store.into(),
            product_id: product.into(),
            matched_recording,
            ..Default::default()
        };
        discover_path(&book, &sources, [&hint].into_iter())
    };
    assert_eq!(page("twobooks", "TB-1", false), None);
    assert_eq!(page("missing", "TB-1", true), None);
    for invalid in [
        "",
        "../login",
        "secret?code=abc",
        "view#id",
        "a%2fb",
        &"a".repeat(129),
    ] {
        assert_eq!(page("twobooks", invalid, true), None);
        assert_eq!(page(invalid, "TB-1", true), None);
    }
    assert_eq!(
        page("TwoBooks", "TB-1", true).as_deref(),
        Some("/books/twobooks/TB-1")
    );
    book.asin = Some("B0WOLF0001".into());
    assert_eq!(discover_path(&book, &sources, std::iter::empty()), None);
    sources.register(Arc::new(TwoBookStore {
        name: Some("audible"),
        ..Default::default()
    }));
    let fallback = |book: &MatchBook| discover_path(book, &sources, std::iter::empty());
    assert_eq!(
        fallback(&book).as_deref(),
        Some("/books/audible/B0WOLF0001")
    );
    book.format = Some("print".into());
    assert_eq!(fallback(&book), None);
    book.format = Some("audio".into());
    book.asin = Some("NotAnAsin!".into());
    assert_eq!(fallback(&book), None);
}

#[test]
fn a_library_url_can_only_name_a_work_on_the_checked_origin() {
    assert_eq!(book_url(None, "wrk_1"), None);
    let origin = crate::webhooks::public_web_origin(Some("https://books.example.org"));
    assert_eq!(
        book_url(origin.as_deref(), "wrk_1").as_deref(),
        Some("https://books.example.org/books/wrk_1")
    );
    for work in ["", "../logout", "read?token=t", "secret#key"] {
        assert_eq!(book_url(origin.as_deref(), work), None);
    }
    for invalid in [
        "http://library.example.org",
        "https://192.168.0.1",
        "https://reader.local",
        "https://private",
        "https://user@books.example.org",
    ] {
        assert_eq!(crate::webhooks::public_web_origin(Some(invalid)), None);
    }
}
