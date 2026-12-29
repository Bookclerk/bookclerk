//! What plugins look up in the library through `env.LIBRARY`, under every
//! database profile.

use bookclerk_plugin_abi::activity::BookName;
use bookclerk_plugin_abi::library::{CheckedHoldingQuery, CheckedPage};
use bookclerk_plugin_abi::{
    BookSummary, DownloadFilter, DownloadState, LibraryNameKind, PluginErrorCode,
};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait as _, ActiveValue::Set, ColumnTrait as _, ConnectionTrait as _,
    EntityTrait as _, IntoActiveModel as _, QueryFilter as _, QueryOrder as _,
};

use crate::entities::{edition_acquisitions, holdings, works};
use crate::models::{AcquireStatus, UserRole};
use crate::test_support::{sqlite::memory, Profile};
use crate::{facet_key, EntityBrowseCursor, LibraryStore, NewBook, WorkFacet, WorkScope};

/// The plugin the tests look up as.
const PLUGIN: &str = "local:discord";

/// A library with three books of one account, linked to a patron.
struct Shelf {
    /// The library.
    store: LibraryStore,
    /// The patron the account is linked to.
    riley: i64,
    /// A patron who holds the first book themselves.
    sam: i64,
    /// The works, in the order of their titles.
    works: Vec<String>,
    /// The first book's edition.
    edition: String,
}

/// The first page of `limit` entries, or the one after `cursor`.
fn page(cursor: Option<&str>, limit: u32) -> CheckedPage<'_> {
    CheckedPage { cursor, limit }
}

impl Shelf {
    /// The library, with the title of the second book `long` characters long.
    async fn new(profile: Profile, long: usize) -> Self {
        let store = memory(profile).await.into_store();
        let mut users = Vec::new();
        for name in ["Riley", "Sam"] {
            users.push(
                store
                    .create_user(UserRole::Member, Some(name), None)
                    .await
                    .unwrap()
                    .id,
            );
        }
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let identity = store
            .link_portal_identity_to_user("local", "riley", users[0], Some("Riley"))
            .await
            .unwrap();
        store
            .link_account(identity.id, "audible", "acct", "audible")
            .await
            .unwrap();
        let (mut works, mut edition, mut listing) = (Vec::new(), String::new(), String::new());
        for (asin, title) in [
            ("B0BOOK0001", "Alpha".to_owned()),
            ("B0BOOK0002", format!("Beta {}", "b".repeat(long))),
            ("B0BOOK0003", "Gamma".to_owned()),
        ] {
            let mut book = NewBook::minimal(asin, "acct", "us", &title);
            book.length_minutes = Some(600);
            book.authors = Some("Ann Author".into());
            book.narrators = Some("Ned Narrator".into());
            book.series = Some("The Expanse".into());
            let record = store.upsert_book(&book).await.unwrap();
            store
                .mark_holdings_seen(
                    "audible",
                    "acct",
                    "scan",
                    &[asin.to_owned()],
                    crate::ScanReporter::Library,
                )
                .await
                .unwrap();
            works.push(
                store
                    .work_of_holding(&record.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
            if edition.is_empty() {
                edition = store
                    .edition_of_holding(&record.holding_id)
                    .await
                    .unwrap()
                    .unwrap();
                listing = record.listing_id.clone();
                store
                    .set_holding_acquire_status(
                        &record.holding_id,
                        AcquireStatus::Acquired,
                        Some("Alpha/Alpha.m4b"),
                        None,
                    )
                    .await
                    .unwrap();
            } else if works.len() == 2 {
                store
                    .set_holding_acquire_status(
                        &record.holding_id,
                        AcquireStatus::Error,
                        None,
                        Some("no route"),
                    )
                    .await
                    .unwrap();
            }
        }
        store.refresh_library_works(&works).await.unwrap();
        holdings::ActiveModel {
            id: Set("sams-holding".into()),
            listing_id: Set(listing),
            holder_kind: Set("patron".into()),
            plugin_key: Set(None),
            account_id: Set(None),
            node_id: Set(None),
            user_id: Set(Some(users[1])),
            access: Set("available".into()),
            holder: Set(format!("patron:{}", users[1])),
            entitlement: Set("purchase".into()),
            created_at: Set("2026-12-01T00:00:00Z".into()),
            updated_at: Set("2026-12-01T00:00:00Z".into()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
        Self {
            riley: users[0],
            sam: users[1],
            works,
            edition,
            store,
        }
    }

    /// Every book `scope` shows, read `limit` at a time.
    async fn books(&self, limit: u32, scope: Option<&WorkScope>) -> Vec<BookSummary> {
        let (mut books, mut cursor) = (Vec::new(), None::<String>);
        loop {
            let read = self
                .store
                .plugin_books(page(cursor.as_deref(), limit), scope.cloned())
                .await
                .unwrap();
            books.extend(read.books);
            cursor = read.cursor;
            match &cursor {
                Some(next) => assert!(next.len() <= 512, "a cursor can be sent back"),
                None => return books,
            }
        }
    }
}

/// Hides the books of the author the tests' books are by from patrons.
async fn hide_the_author(store: &LibraryStore) {
    use crate::config_documents::{
        set_default_patron_scope, verify_patron_administrator, PatronScope, RuleEffect, ScopeField,
        ScopeRule,
    };
    let admin = store
        .create_user(UserRole::Administrator, Some("Ada"), None)
        .await
        .unwrap();
    let actor = verify_patron_administrator(store, admin.id).await.unwrap();
    set_default_patron_scope(
        store,
        &actor,
        PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Ann Author".into(),
                effect: RuleEffect::Exclude,
            }],
            explicit: Default::default(),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn every_book_is_listed_once_by_title_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        for long in [1, 900] {
            let shelf = Shelf::new(profile, long).await;
            for limit in [1, 2, 10] {
                let ids: Vec<_> = shelf
                    .books(limit, None)
                    .await
                    .into_iter()
                    .map(|book| book.work_id)
                    .collect();
                assert_eq!(ids, shelf.works, "{name}: {long}, {limit}");
            }
            let first = shelf.books(10, None).await.remove(0);
            assert_eq!(first.title, "Alpha", "{name}");
            assert_eq!(first.authors.as_deref(), Some("Ann Author"), "{name}");
            assert_eq!(first.length_minutes, Some(600), "{name}");
            assert!(first.added_at_unix_ms > 0, "{name}");
            for cursor in ["nonsense", "row:no-such-work"] {
                let refused = shelf
                    .store
                    .plugin_books(page(Some(cursor), 1), None)
                    .await
                    .unwrap_err();
                assert_eq!(refused.code, PluginErrorCode::InvalidCursor, "{name}");
            }
        }
    }
}

#[tokio::test]
async fn a_book_is_answered_in_full_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        works::ActiveModel {
            id: Set(shelf.works[0].clone()),
            description: Set(Some("<p>First.</p><p>A &amp; B</p>".into())),
            ..Default::default()
        }
        .update(shelf.store.db())
        .await
        .unwrap();
        let book = shelf
            .store
            .plugin_book_detail(BookName::Work(&shelf.works[0]), PLUGIN, None)
            .await
            .unwrap();
        assert_eq!(book.title, "Alpha", "{name}");
        assert_eq!(book.description.as_deref(), Some("First.\nA & B"), "{name}");
        assert!(book.held, "{name}");
        let names: Vec<_> = book
            .names
            .iter()
            .map(|found| (found.kind, found.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                (LibraryNameKind::Series, "The Expanse"),
                (LibraryNameKind::Author, "Ann Author"),
                (LibraryNameKind::Narrator, "Ned Narrator"),
            ],
            "{name}"
        );
        assert_eq!(book.editions.len(), 1, "{name}");
        assert_eq!(book.editions[0].edition_id, shelf.edition, "{name}");
        assert_eq!(book.editions[0].asin.as_deref(), Some("B0BOOK0001"));
        let missing = shelf
            .store
            .plugin_book_detail(BookName::Work("no-such-work"), PLUGIN, None)
            .await
            .unwrap_err();
        assert_eq!(missing.code, PluginErrorCode::NotFound, "{name}");
    }
}

#[tokio::test]
async fn names_are_listed_once_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        for (kind, expected) in [
            (LibraryNameKind::Series, "The Expanse"),
            (LibraryNameKind::Author, "Ann Author"),
            (LibraryNameKind::Narrator, "Ned Narrator"),
        ] {
            let (mut ids, mut cursor) = (Vec::new(), None::<String>);
            loop {
                let read = shelf
                    .store
                    .plugin_names(kind, page(cursor.as_deref(), 1), None)
                    .await
                    .unwrap();
                for found in read.names {
                    assert_eq!((found.kind, found.name.as_str()), (kind, expected));
                    ids.push(found.id);
                }
                cursor = read.cursor;
                if cursor.is_none() {
                    break;
                }
            }
            let listed = ids.len();
            assert!(listed > 0, "{name}");
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), listed, "{name}: every name once");
            let refused = shelf
                .store
                .plugin_names(kind, page(Some("nonsense"), 10), None)
                .await
                .unwrap_err();
            assert_eq!(refused.code, PluginErrorCode::InvalidCursor, "{name}");
        }
    }
}

#[tokio::test]
async fn a_lookup_for_a_patron_shows_only_what_they_may_see_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        hide_the_author(&shelf.store).await;
        // Riley's own books stay theirs to see.
        let scope = shelf.store.plugin_view(Some(shelf.riley)).await.unwrap();
        assert_eq!(shelf.books(10, scope.as_ref()).await.len(), 3, "{name}");
        let scope = shelf.store.plugin_view(Some(shelf.sam)).await.unwrap();
        assert!(shelf.books(10, scope.as_ref()).await.is_empty(), "{name}");
        let hidden = shelf
            .store
            .plugin_book_detail(BookName::Work(&shelf.works[0]), PLUGIN, scope.as_ref())
            .await
            .unwrap_err();
        let missing = shelf
            .store
            .plugin_book_detail(BookName::Work("no-such-work"), PLUGIN, scope.as_ref())
            .await
            .unwrap_err();
        assert_eq!(hidden, missing, "{name}: hidden books are not told apart");
        assert!(
            shelf
                .store
                .plugin_names(LibraryNameKind::Series, page(None, 10), scope.as_ref())
                .await
                .unwrap()
                .names
                .is_empty(),
            "{name}"
        );
        assert_eq!(shelf.store.plugin_view(None).await.unwrap(), None);
        let unknown = shelf.store.plugin_view(Some(9_999)).await.unwrap_err();
        assert_eq!(unknown.code, PluginErrorCode::NotFound, "{name}");
    }
}

/// A rule about one role hides the person in the other as well: their books
/// stay, and nothing names them.
#[tokio::test]
async fn a_person_hidden_in_one_role_is_named_in_neither_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        for (facet, person, gone, kept) in [
            (
                WorkFacet::Narrator,
                "Ann Author",
                LibraryNameKind::Author,
                LibraryNameKind::Narrator,
            ),
            (
                WorkFacet::Author,
                "Ned Narrator",
                LibraryNameKind::Narrator,
                LibraryNameKind::Author,
            ),
        ] {
            let scope = WorkScope {
                exclude: vec![(facet, facet_key(person))],
                ..WorkScope::default()
            };
            assert_eq!(shelf.books(10, Some(&scope)).await.len(), 3, "{name}");
            for (kind, listed) in [(gone, false), (kept, true), (LibraryNameKind::Series, true)] {
                let read = shelf
                    .store
                    .plugin_names(kind, page(None, 10), Some(&scope))
                    .await
                    .unwrap();
                assert_eq!(!read.names.is_empty(), listed, "{name}: {kind:?}");
                assert!(read.names.iter().all(|named| named.name != person));
            }
            let book = shelf
                .store
                .plugin_book_detail(BookName::Work(&shelf.works[0]), PLUGIN, Some(&scope))
                .await
                .unwrap();
            let kinds: Vec<_> = book.names.iter().map(|named| named.kind).collect();
            assert_eq!(kinds, [LibraryNameKind::Series, kept], "{name}");
        }
    }
}

/// A page that ends at somebody the scope hides does not spell their name in
/// its cursor, which still leads to the next one.
#[tokio::test]
async fn a_cursor_does_not_tell_a_hidden_name_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let mut book = NewBook::minimal("B0BOOK0009", "acct", "us", "Omega");
        book.authors = Some("Zed Writer".into());
        let record = shelf.store.upsert_book(&book).await.unwrap();
        shelf
            .store
            .mark_holdings_seen(
                "audible",
                "acct",
                "scan",
                &["B0BOOK0009".to_owned()],
                crate::ScanReporter::Library,
            )
            .await
            .unwrap();
        let work = shelf
            .store
            .work_of_holding(&record.holding_id)
            .await
            .unwrap();
        shelf
            .store
            .refresh_library_works(&[work.unwrap()])
            .await
            .unwrap();
        let scope = WorkScope {
            exclude: vec![(WorkFacet::Narrator, facet_key("Ann Author"))],
            ..WorkScope::default()
        };
        let (mut names, mut cursor) = (Vec::new(), None::<String>);
        loop {
            let read = shelf
                .store
                .plugin_names(
                    LibraryNameKind::Author,
                    page(cursor.as_deref(), 1),
                    Some(&scope),
                )
                .await
                .unwrap();
            let hidden = read.names.is_empty();
            names.extend(read.names.into_iter().map(|named| named.name));
            let Some(next) = read.cursor else { break };
            let told = EntityBrowseCursor::decode(&next).unwrap();
            assert_eq!(told.name_key.is_none(), hidden, "{profile:?}");
            cursor = Some(next);
        }
        assert_eq!(names, ["Zed Writer"], "{profile:?}");
    }
}

#[tokio::test]
async fn downloads_are_told_by_their_state_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        for (filter, expected) in [
            (DownloadFilter::Acquired, vec![DownloadState::Acquired]),
            (DownloadFilter::Failed, vec![DownloadState::Failed]),
            (DownloadFilter::Queued, vec![]),
        ] {
            let read = shelf
                .store
                .plugin_downloads(filter, None, page(None, 10))
                .await
                .unwrap();
            let states: Vec<_> = read.downloads.iter().map(|entry| entry.state).collect();
            assert_eq!(states, expected, "{name}");
        }
        let first = shelf
            .store
            .plugin_downloads(DownloadFilter::All, None, page(None, 1))
            .await
            .unwrap();
        let second = shelf
            .store
            .plugin_downloads(DownloadFilter::All, None, page(first.cursor.as_deref(), 1))
            .await
            .unwrap();
        assert_ne!(first.downloads, second.downloads, "{name}");
        assert_eq!(second.cursor, None, "{name}");
        let of_book = shelf
            .store
            .plugin_downloads(DownloadFilter::All, Some(&shelf.works[0]), page(None, 10))
            .await
            .unwrap();
        assert_eq!(of_book.downloads.len(), 1, "{name}");
        assert_eq!(of_book.downloads[0].edition_id, shelf.edition, "{name}");
        assert_eq!(of_book.downloads[0].title, "Alpha", "{name}");
        assert_eq!(
            of_book.downloads[0].work_id.as_ref(),
            Some(&shelf.works[0]),
            "{name}"
        );
    }
}

#[tokio::test]
async fn holdings_say_who_only_with_identity_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        let query = |patron, work_id| CheckedHoldingQuery {
            work_id,
            patron,
            page: page(None, 10),
        };
        let everyone = shelf
            .store
            .plugin_holdings(&query(None, None), false)
            .await
            .unwrap()
            .holdings;
        assert_eq!(everyone.len(), 4, "{name}");
        assert!(everyone.iter().all(|held| held.patron_id.is_none()));

        let first = shelf
            .store
            .plugin_holdings(&query(None, Some(&shelf.works[0])), true)
            .await
            .unwrap()
            .holdings;
        let mut who: Vec<_> = first
            .iter()
            .map(|held| (held.patron_id.clone(), held.downloadable))
            .collect();
        who.sort();
        let mut expected = vec![
            (Some(shelf.riley.to_string()), true),
            (Some(shelf.sam.to_string()), false),
        ];
        expected.sort();
        assert_eq!(who, expected, "{name}");
        assert!(first.iter().all(|held| held.edition_id == shelf.edition
            && held.plugin_key == "audible"
            && held.work_id.as_ref() == Some(&shelf.works[0])));

        holdings::Entity::update_many()
            .col_expr(holdings::Column::Access, Expr::value("ended"))
            .exec(shelf.store.db())
            .await
            .unwrap();
        let ended = shelf
            .store
            .plugin_holdings(&query(None, None), false)
            .await
            .unwrap()
            .holdings;
        assert!(ended.iter().all(|held| !held.downloadable), "{name}");

        for (patron, count) in [(shelf.riley, 3), (shelf.sam, 1), (9_999, 0)] {
            let theirs = shelf
                .store
                .plugin_holdings(&query(Some(patron), None), true)
                .await
                .unwrap()
                .holdings;
            assert_eq!(theirs.len(), count, "{name}");
            assert!(theirs
                .iter()
                .all(|held| held.patron_id == Some(patron.to_string())));
        }
        let refused = shelf
            .store
            .plugin_holdings(&query(Some(shelf.riley), None), false)
            .await
            .unwrap_err();
        assert_eq!(refused.code, PluginErrorCode::Forbidden, "{name}");

        // One at a time, every holding once.
        let (mut seen, mut cursor) = (0, None::<String>);
        loop {
            let read = shelf
                .store
                .plugin_holdings(
                    &CheckedHoldingQuery {
                        work_id: None,
                        patron: None,
                        page: page(cursor.as_deref(), 1),
                    },
                    false,
                )
                .await
                .unwrap();
            seen += read.holdings.len();
            cursor = read.cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(seen, 4, "{name}");
    }
}

/// An episode shows no more of its podcast than the podcast does itself.
#[tokio::test]
async fn an_episode_does_not_show_a_hidden_podcast_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        // An episode the stores list and nobody holds, of a held podcast.
        let mut listed = NewBook::minimal("B0EPISODE1", "acct", "us", "Episode");
        listed.authors = Some("Zed Host".into());
        let record = shelf.store.upsert_book(&listed).await.unwrap();
        let episode = shelf
            .store
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        holdings::Entity::delete_by_id(&record.holding_id)
            .exec(shelf.store.db())
            .await
            .unwrap();
        let podcast = shelf.works[0].clone();
        let shown = |scope: Option<WorkScope>| {
            let (store, episode) = (shelf.store.clone(), episode.clone());
            async move {
                store
                    .plugin_book_detail(BookName::Work(&episode), PLUGIN, scope.as_ref())
                    .await
            }
        };
        hide_the_author(&shelf.store).await;
        let scope = shelf.store.plugin_view(Some(shelf.sam)).await.unwrap();
        assert!(scope.is_some(), "{name}");
        // On its own the episode is a listed book Sam may see.
        assert_eq!(shown(scope.clone()).await.unwrap().work_id, episode);

        works::ActiveModel {
            id: Set(episode.clone()),
            parent_work_id: Set(Some(podcast.clone())),
            ..Default::default()
        }
        .update(shelf.store.db())
        .await
        .unwrap();
        shelf
            .store
            .refresh_library_works(&[episode.clone(), podcast.clone()])
            .await
            .unwrap();
        assert_eq!(shown(None).await.unwrap().work_id, podcast, "{name}");
        let hidden = shown(scope.clone()).await.unwrap_err();
        assert_eq!(hidden.code, PluginErrorCode::NotFound, "{name}");
        // Neither can it be named for a download or a rating.
        let named = shelf
            .store
            .plugin_book(BookName::Work(&episode), PLUGIN, scope.as_ref())
            .await;
        assert!(named.is_err(), "{name}");
    }
}

/// A holding that goes away between two pages takes no other with it.
#[tokio::test]
async fn a_holding_that_ends_hides_no_other_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        let read = |cursor: Option<String>, limit| {
            let store = shelf.store.clone();
            async move {
                store
                    .plugin_holdings(
                        &CheckedHoldingQuery {
                            work_id: None,
                            patron: None,
                            page: page(cursor.as_deref(), limit),
                        },
                        false,
                    )
                    .await
                    .unwrap()
            }
        };
        let all = read(None, 10).await.holdings;
        let first = read(None, 1).await;
        assert!(first.cursor.as_ref().unwrap().len() <= 512, "{name}");
        let gone = holdings::Entity::find()
            .order_by_asc(holdings::Column::ListingId)
            .order_by_asc(holdings::Column::CreatedAt)
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap();
        holdings::Entity::delete_by_id(gone.id)
            .exec(shelf.store.db())
            .await
            .unwrap();
        let rest = read(first.cursor, 10).await.holdings;
        assert_eq!(rest, all[1..], "{name}");
    }
}

/// A download that leaves the state asked for takes no other with it.
#[tokio::test]
async fn a_download_that_moves_on_hides_no_other_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        for row in edition_acquisitions::Entity::find()
            .all(shelf.store.db())
            .await
            .unwrap()
        {
            set_state(&shelf.store, row, AcquireStatus::Queued).await;
        }
        let first = shelf
            .store
            .plugin_downloads(DownloadFilter::Queued, None, page(None, 1))
            .await
            .unwrap();
        let started = edition_acquisitions::Entity::find_by_id(&first.downloads[0].edition_id)
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap();
        set_state(&shelf.store, started, AcquireStatus::Downloading).await;
        let second = shelf
            .store
            .plugin_downloads(
                DownloadFilter::Queued,
                None,
                page(first.cursor.as_deref(), 10),
            )
            .await
            .unwrap();
        assert_eq!(second.downloads.len(), 1, "{name}");
        assert_ne!(
            second.downloads[0].edition_id, first.downloads[0].edition_id,
            "{name}"
        );
    }
}

/// Stores `state` for the download `row`.
async fn set_state(store: &LibraryStore, row: edition_acquisitions::Model, state: AcquireStatus) {
    let mut row = row.into_active_model();
    row.status = Set(state.as_str().into());
    row.update(store.db()).await.unwrap();
}

/// What a branch shares of a title can be larger than one cell a database
/// plugin may answer; no lookup reads it.
#[tokio::test]
async fn a_large_shared_title_stops_no_lookup_under_every_profile() {
    for profile in Profile::ALL {
        let shelf = Shelf::new(profile, 1).await;
        let name = profile.name();
        let cap = u64::from(shelf.store.db_capabilities().max_cell_bytes);
        shelf
            .store
            .db()
            .execute_unprepared(
                "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
                     heartbeat_at, software_version, schema_state, compatible) VALUES \
                     ('branch', 'c1', '2026-01-01T00:00:00Z', 'i', '2026-01-01T00:00:00Z', \
                     'v', 's', 1)",
            )
            .await
            .unwrap();
        let mut size = 1_024_u64;
        let mut held = holdings::Entity::find_by_id("sams-holding")
            .one(shelf.store.db())
            .await
            .unwrap()
            .unwrap()
            .into_active_model();
        held.holder_kind = Set("node".into());
        held.holder = Set("node:branch".into());
        held.node_id = Set(Some("branch".into()));
        held.user_id = Set(None);
        held.share_title = Set(Some("s".repeat(1_024)));
        held.update(shelf.store.db()).await.unwrap();
        while size <= cap.min(4 << 20) {
            holdings::Entity::update_many()
                .col_expr(
                    holdings::Column::ShareTitle,
                    Expr::cust("share_title || share_title"),
                )
                .filter(holdings::Column::Id.eq("sams-holding"))
                .exec(shelf.store.db())
                .await
                .unwrap();
            size *= 2;
        }
        let query = CheckedHoldingQuery {
            work_id: Some(&shelf.works[0]),
            patron: None,
            page: page(None, 10),
        };
        let read = shelf.store.plugin_holdings(&query, false).await.unwrap();
        assert_eq!(read.holdings.len(), 2, "{name}");
        let detail = shelf
            .store
            .library_work_detail(&shelf.works[0])
            .await
            .unwrap();
        assert!(detail.is_some(), "{name}");
    }
}
