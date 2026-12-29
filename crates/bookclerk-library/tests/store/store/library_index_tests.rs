//! Page index tests against a store under the kit; the paging and
//! rebuild tests run under every database profile.

use bookclerk_resolve::{MediaKind, WorkFormat, WorkKind};

use super::{
    facet_key, FacetValuesOf, WorkCursor, WorkFacet, WorkFilter, WorkPageQuery, WorkScope, WorkSort,
};
use crate::models::AcquireStatus;
use crate::store::holdings::HoldingSelection;
use crate::store::{LibraryStore, NewBook, ScanReporter};
use crate::test_support::Profile;

/// A store under the kit.
async fn store() -> LibraryStore {
    store_under(Profile::FirstParty).await
}

/// A store under the kit with `profile`'s capability advertisement, holding
/// the two test accounts.
async fn store_under(profile: Profile) -> LibraryStore {
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    for account in ["acct-1", "acct-2"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    store
}

/// Scans `title` (product `asin`) onto `account` with `author`; returns
/// the work id.
async fn scan(
    store: &LibraryStore,
    asin: &str,
    account: &str,
    title: &str,
    author: &str,
) -> String {
    let mut book = NewBook::minimal(asin, account, "us", title);
    book.authors = Some(author.into());
    let saved = store.upsert_book(&book).await.unwrap();
    store
        .mark_holdings_seen(
            "audible",
            account,
            "scan",
            &[asin.to_string()],
            ScanReporter::Library,
        )
        .await
        .unwrap();
    store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a scanned title has a work")
}

/// Every row of `query`, page by page.
async fn walk_rows(store: &LibraryStore, mut query: WorkPageQuery) -> Vec<super::LibraryWorkRow> {
    let mut rows = Vec::new();
    loop {
        let page = store.library_works_page(&query).await.unwrap();
        rows.extend(page.works);
        match page.next {
            Some(next) => query.after = Some(next),
            None => return rows,
        }
    }
}

#[tokio::test]
async fn conditional_page_and_delta_keep_the_ownership_used_by_their_token() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let user = store
            .create_user(crate::UserRole::Member, Some("Patron"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, None)
            .await
            .unwrap();
        let work = scan(&store, "B001", "acct-2", "Dune", "Frank Herbert").await;
        let ids = vec![work];
        store.refresh_library_works(&ids).await.unwrap();
        let query = WorkPageQuery {
            scope: Some(WorkScope {
                include: vec![(WorkFacet::Author, facet_key("Another author"))],
                owner: Some(user.id),
                ..WorkScope::default()
            }),
            limit: 1,
            ..WorkPageQuery::default()
        };
        let mut before_link = query.clone();
        assert!(store.pin_browse_accounts(&mut before_link).await.unwrap());
        store
            .link_account(identity.id, "audible", "acct-2", "test")
            .await
            .unwrap();
        assert_eq!(
            store.library_works_page(&query).await.unwrap().works.len(),
            1
        );
        // The live join can see the new account here. Neither a replacement page
        // nor a delta labeled with the previous ownership may see its work.
        assert!(store
            .library_works_page(&before_link)
            .await
            .unwrap()
            .works
            .is_empty());
        assert!(store
            .library_works_by_ids(&ids, &before_link)
            .await
            .unwrap()
            .is_empty());
        let mut during_link = query.clone();
        let pinned = store.pin_browse_accounts(&mut during_link).await.unwrap();
        // Every profile now binds enough values to pin the accounts.
        assert!(pinned, "{profile:?}");
        store
            .unlink_account(identity.id, "audible", "acct-2")
            .await
            .unwrap();
        assert!(store
            .library_works_page(&query)
            .await
            .unwrap()
            .works
            .is_empty());
        assert_eq!(
            store
                .library_works_page(&during_link)
                .await
                .unwrap()
                .works
                .len(),
            1,
            "{profile:?}"
        );
        assert_eq!(
            store
                .library_works_by_ids(&ids, &during_link)
                .await
                .unwrap()
                .len(),
            1,
            "{profile:?}"
        );
        let mut after_unlink = query;
        assert!(store.pin_browse_accounts(&mut after_unlink).await.unwrap());
        assert_eq!(before_link.owner_accounts, after_unlink.owner_accounts);
    }
}

/// Every row of `query`, page by page, as work titles.
async fn walk(store: &LibraryStore, query: WorkPageQuery) -> Vec<String> {
    walk_rows(store, query)
        .await
        .into_iter()
        .map(|w| w.title)
        .collect()
}

#[tokio::test]
async fn a_refresh_writes_one_row_per_held_work_and_pages_by_title() {
    for profile in Profile::ALL {
        a_refresh_writes_one_row_per_held_work_and_pages_by_title_under(profile).await;
    }
}

/// [`a_refresh_writes_one_row_per_held_work_and_pages_by_title`] under one profile.
async fn a_refresh_writes_one_row_per_held_work_and_pages_by_title_under(profile: Profile) {
    let store = store_under(profile).await;
    let hobbit = scan(&store, "B001", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    let again = scan(&store, "B001", "acct-2", "The Hobbit", "J. R. R. Tolkien").await;
    assert_eq!(hobbit, again, "one product on two accounts is one work");
    let dune = scan(&store, "B002", "acct-1", "Dune", "Frank Herbert").await;
    let anathem = scan(&store, "B003", "acct-2", "Anathem", "Neal Stephenson").await;
    let changed = store
        .refresh_library_works(&[hobbit.clone(), dune, anathem])
        .await
        .unwrap();
    assert_eq!(changed, 3);

    let first = store
        .library_works_page(&WorkPageQuery {
            limit: 2,
            ..WorkPageQuery::default()
        })
        .await
        .unwrap();
    let titles: Vec<&str> = first.works.iter().map(|w| w.title.as_str()).collect();
    // A database that caps result rows below the asked limit serves a
    // shorter page, still in order and still with a next cursor.
    assert!(
        !titles.is_empty() && ["Anathem", "Dune"].starts_with(&titles),
        "{profile:?}: {titles:?}"
    );
    assert!(first.next.is_some(), "{profile:?}");
    let rows = walk_rows(
        &store,
        WorkPageQuery {
            limit: 10,
            ..WorkPageQuery::default()
        },
    )
    .await;
    let row = &rows[2];
    assert_eq!(row.work_id, hobbit);
    assert_eq!(row.kind, WorkKind::Book);
    assert_eq!(row.formats, vec![WorkFormat::Audiobook]);
    assert_eq!(
        row.held_formats,
        [super::HeldFormat {
            format: WorkFormat::Audiobook,
            acquire_status: AcquireStatus::NotAcquired,
            acquirable_editions: 1,
        }]
    );
    assert_eq!(row.holding_count, 2);
    assert_eq!(row.acquire_status, AcquireStatus::NotAcquired);
    assert!(
        row.authors
            .as_deref()
            .is_some_and(|a| a.contains("Tolkien")),
        "{row:?}"
    );

    let all = walk(
        &store,
        WorkPageQuery {
            limit: 1,
            ..WorkPageQuery::default()
        },
    )
    .await;
    assert_eq!(
        all,
        ["Anathem", "Dune", "The Hobbit"],
        "the hobbit sorts under h"
    );
    let newest = walk(
        &store,
        WorkPageQuery {
            sort: WorkSort::Added,
            limit: 2,
            ..WorkPageQuery::default()
        },
    )
    .await;
    assert_eq!(newest.len(), 3);

    // The ids alone, whole and in the order the pages come in.
    for sort in [
        WorkSort::Title,
        WorkSort::Author,
        WorkSort::Added,
        WorkSort::Series,
        WorkSort::Purchased,
        WorkSort::Length,
    ] {
        let query = WorkPageQuery {
            sort,
            limit: 1,
            ..WorkPageQuery::default()
        };
        let ids = store.library_work_ids(&query).await.unwrap();
        let rows = walk_rows(&store, query).await;
        let paged: Vec<String> = rows.into_iter().map(|row| row.work_id).collect();
        assert_eq!(ids, paged, "{profile:?} {sort:?}");
    }
    let one_author = WorkPageQuery {
        filter: Some(WorkFilter::Facet {
            facet: WorkFacet::Author,
            value: "Frank Herbert".into(),
        }),
        ..WorkPageQuery::default()
    };
    assert_eq!(store.library_work_ids(&one_author).await.unwrap().len(), 1);
    assert_eq!(newest[0], "Anathem", "the newest holding comes first");
    let by_author = walk(
        &store,
        WorkPageQuery {
            sort: WorkSort::Author,
            limit: 1,
            ..WorkPageQuery::default()
        },
    )
    .await;
    assert_eq!(by_author, ["Dune", "Anathem", "The Hobbit"]);
}

#[tokio::test]
async fn filters_narrow_the_page() {
    let store = store().await;
    let a = scan(&store, "B010", "acct-1", "Alpha", "A. Author").await;
    let b = scan(&store, "B011", "acct-2", "Beta", "B. Author").await;
    store.refresh_library_works(&[a, b]).await.unwrap();
    let held_by = |account: &str| WorkPageQuery {
        account: Some(account.into()),
        limit: 10,
        ..WorkPageQuery::default()
    };
    assert_eq!(walk(&store, held_by("acct-1")).await, ["Alpha"]);
    assert_eq!(walk(&store, held_by("acct-2")).await, ["Beta"]);
    assert!(walk(&store, held_by("nobody")).await.is_empty());
    let audio = WorkPageQuery {
        format: Some(WorkFormat::Audiobook),
        limit: 10,
        ..WorkPageQuery::default()
    };
    assert_eq!(walk(&store, audio).await.len(), 2);
    let ebooks = WorkPageQuery {
        format: Some(WorkFormat::Ebook),
        limit: 10,
        ..WorkPageQuery::default()
    };
    assert!(walk(&store, ebooks).await.is_empty());
    let podcasts = WorkPageQuery {
        format: Some(WorkFormat::Podcast),
        limit: 10,
        ..WorkPageQuery::default()
    };
    assert!(walk(&store, podcasts).await.is_empty());
    let acquired = WorkPageQuery {
        status: Some(AcquireStatus::Acquired),
        limit: 10,
        ..WorkPageQuery::default()
    };
    assert!(walk(&store, acquired).await.is_empty());
}

#[tokio::test]
async fn a_cursor_of_another_order_is_refused() {
    let store = store().await;
    let err = store
        .library_works_page(&WorkPageQuery {
            sort: WorkSort::Added,
            after: Some(WorkCursor {
                sort: WorkSort::Title,
                key: "a".into(),
                title: None,
                work_id: "w".into(),
            }),
            limit: 10,
            ..WorkPageQuery::default()
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cursor"), "{err}");
}

#[tokio::test]
async fn a_work_that_loses_its_last_holding_leaves_the_list() {
    let store = store().await;
    let work = scan(&store, "B020", "acct-1", "Gone Soon", "C. Author").await;
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    assert_eq!(
        store
            .library_works_page(&WorkPageQuery {
                limit: 5,
                ..WorkPageQuery::default()
            })
            .await
            .unwrap()
            .works
            .len(),
        1
    );
    store
        .remove_account_holdings("audible", "acct-1", HoldingSelection::All)
        .await
        .unwrap();
    assert_eq!(
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap(),
        1
    );
    assert!(store
        .library_works_page(&WorkPageQuery {
            limit: 5,
            ..WorkPageQuery::default()
        })
        .await
        .unwrap()
        .works
        .is_empty());
    assert_eq!(
        store
            .refresh_library_works(&["no-such-work".into()])
            .await
            .unwrap(),
        0,
        "an unknown work has no row to delete"
    );
}

#[tokio::test]
async fn an_acquire_moves_the_works_status_and_a_rebuild_walks_every_work() {
    for profile in Profile::ALL {
        an_acquire_moves_the_works_status_and_a_rebuild_walks_every_work_under(profile).await;
    }
}

/// [`an_acquire_moves_the_works_status_and_a_rebuild_walks_every_work`] under one profile.
async fn an_acquire_moves_the_works_status_and_a_rebuild_walks_every_work_under(profile: Profile) {
    let store = store_under(profile).await;
    let mut book = NewBook::minimal("B030", "acct-1", "us", "Rebuilt");
    book.authors = Some("D. Author".into());
    let saved = store.upsert_book(&book).await.unwrap();
    let other = scan(&store, "B031", "acct-1", "Also Rebuilt", "E. Author").await;
    store
        .set_acquire_status(
            &saved.holding_id,
            "acct-1",
            AcquireStatus::Acquired,
            Some("k.m4b"),
            None,
        )
        .await
        .unwrap();
    assert!(!store.library_index_built().await.unwrap());
    let mut after = None;
    while let Some(last) = store
        .rebuild_library_index_page(after.as_deref())
        .await
        .unwrap()
    {
        after = Some(last);
    }
    store.finish_library_index_build().await.unwrap();
    assert!(store.library_index_built().await.unwrap());
    store.finish_library_index_build().await.unwrap();
    let page = store
        .library_works_page(&WorkPageQuery {
            status: Some(AcquireStatus::Acquired),
            limit: 10,
            ..WorkPageQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.works.len(), 1);
    assert_eq!(page.works[0].title, "Rebuilt");
    let all = walk(
        &store,
        WorkPageQuery {
            limit: 10,
            ..WorkPageQuery::default()
        },
    )
    .await;
    assert_eq!(all, ["Also Rebuilt", "Rebuilt"]);
    assert_eq!(
        store.work_of_listing("no-such-listing").await.unwrap(),
        None
    );
    assert_eq!(
        store.work_of_edition("no-such-edition").await.unwrap(),
        None
    );
    let edition = store
        .edition_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .unwrap();
    let work = store.work_of_edition(&edition).await.unwrap().unwrap();
    assert_ne!(work, other);
}

#[tokio::test]
async fn edition_subtitles_name_only_editions_that_have_one() {
    for profile in Profile::ALL {
        edition_subtitles_name_only_editions_that_have_one_under(profile).await;
    }
}

/// [`edition_subtitles_name_only_editions_that_have_one`] under `profile`.
async fn edition_subtitles_name_only_editions_that_have_one_under(profile: Profile) {
    let store = store_under(profile).await;
    let mut book = NewBook::minimal(
        "B00DAGGERS",
        "acct-1",
        "us",
        "Path of Daggers: Book Eight of The Wheel of Time",
    );
    book.subtitle = Some("Book Eight of The Wheel of Time".into());
    let with = store.upsert_book(&book).await.unwrap();
    let without = store
        .upsert_book(&NewBook::minimal(
            "B00HOBBIT1",
            "acct-1",
            "us",
            "The Hobbit",
        ))
        .await
        .unwrap();
    let mut editions = Vec::new();
    for holding in [&with.holding_id, &without.holding_id] {
        editions.push(store.edition_of_holding(holding).await.unwrap().unwrap());
    }
    let subtitles = store.edition_subtitles(&editions).await.unwrap();
    assert_eq!(
        subtitles.get(&editions[0]).map(String::as_str),
        Some("Book Eight of The Wheel of Time")
    );
    assert!(
        !subtitles.contains_key(&editions[1]),
        "an edition without a subtitle is left out"
    );
}

#[tokio::test]
async fn a_work_detail_names_an_all_digit_asin_as_an_asin() {
    for profile in Profile::ALL {
        a_work_detail_names_an_all_digit_asin_as_an_asin_under(profile).await;
    }
}

/// [`a_work_detail_names_an_all_digit_asin_as_an_asin`] under `profile`.
async fn a_work_detail_names_an_all_digit_asin_as_an_asin_under(profile: Profile) {
    let store = store_under(profile).await;
    // Audible sells some editions under an ASIN shaped like an ISBN-10.
    let mut book = NewBook::minimal("1004032994", "acct-1", "us", "Something to Die For");
    book.isbn = Some("9781004032991".into());
    let saved = store.upsert_book(&book).await.unwrap();
    let work = store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a scanned title has a work");
    let detail = store.library_work_detail(&work).await.unwrap().unwrap();
    let identifiers: Vec<_> = detail.editions[0]
        .identifiers
        .iter()
        .map(|id| (id.scheme, id.value.as_str(), id.marketplace.as_deref()))
        .collect();
    assert_eq!(
        identifiers,
        [
            (
                bookclerk_resolve::IdentifierScheme::Asin,
                "1004032994",
                Some("us")
            ),
            (
                bookclerk_resolve::IdentifierScheme::Isbn,
                "9781004032991",
                None
            ),
        ],
        "{profile:?}"
    );
}

#[tokio::test]
async fn a_work_detail_lists_its_editions_listings_and_holdings() {
    let store = store().await;
    let hobbit = scan(&store, "B001", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    scan(&store, "B001", "acct-2", "The Hobbit", "J. R. R. Tolkien").await;

    let detail = store
        .library_work_detail(&hobbit)
        .await
        .unwrap()
        .expect("the work has a detail");
    assert_eq!(detail.title, "The Hobbit");
    assert_eq!(detail.kind, WorkKind::Book);
    assert_eq!(detail.authors, ["J. R. R. Tolkien"]);
    assert_eq!(detail.editions.len(), 1);
    let edition = &detail.editions[0];
    assert_eq!(edition.work_id, hobbit);
    assert_eq!(edition.media_kind, MediaKind::Audio);
    assert_eq!(edition.acquire_status, AcquireStatus::NotAcquired);
    assert_eq!(edition.listings.len(), 1);
    let listing = &edition.listings[0];
    assert_eq!(listing.plugin_key, "audible");
    assert_eq!(listing.product_id, "B001");
    let mut accounts: Vec<String> = listing
        .holdings
        .iter()
        .map(|h| match &h.holder {
            super::super::work_detail::HoldingHolder::Account { account_id, .. } => {
                account_id.clone()
            }
            super::super::work_detail::HoldingHolder::Node { node_id } => node_id.clone(),
            super::super::work_detail::HoldingHolder::Patron { user_id } => user_id.to_string(),
        })
        .collect();
    accounts.sort();
    assert_eq!(accounts, ["acct-1", "acct-2"]);
    assert!(
        store
            .edition_cover_urls(std::slice::from_ref(&edition.id))
            .await
            .unwrap()
            .is_empty(),
        "a scanned edition without a cover has no cover URL"
    );

    assert!(store
        .library_work_detail("no-such-work")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_users_state_for_one_work_reads_back() {
    let store = store().await;
    let hobbit = scan(&store, "B001", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    let user = store
        .create_user(crate::models::UserRole::Member, Some("Reader"), None)
        .await
        .unwrap();
    assert!(store
        .user_title_state(user.id, &hobbit)
        .await
        .unwrap()
        .is_none());
    store
        .set_user_title_state(
            user.id,
            &hobbit,
            &crate::store::UserBookFields {
                is_finished: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let state = store
        .user_title_state(user.id, &hobbit)
        .await
        .unwrap()
        .expect("the state was written");
    assert!(state.is_finished);
}

#[tokio::test]
async fn a_stale_refresh_cannot_bring_back_a_work_that_lost_its_holdings() {
    let store = store().await;
    let work = scan(&store, "B030", "acct-1", "Briefly Held", "D. Author").await;
    // A refresh reads the work while it is still held, then stalls.
    let stale_stamp = "2000-01-01T00:00:00.000000Z";
    let stale = super::build_work_row(&store.work_row_inputs(&work).await.unwrap(), stale_stamp)
        .expect("a held work has a row");
    assert_eq!(stale.holding_count, 1);
    // Meanwhile the holding goes and a later refresh records it.
    store
        .remove_account_holdings("audible", "acct-1", HoldingSelection::All)
        .await
        .unwrap();
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    // The stalled refresh now writes: the fence row refuses it.
    assert_eq!(
        store
            .write_work_rows(&[(work.clone(), Some(stale), Vec::new())], stale_stamp)
            .await
            .unwrap(),
        0
    );
    assert!(walk(
        &store,
        WorkPageQuery {
            limit: 5,
            ..WorkPageQuery::default()
        }
    )
    .await
    .is_empty());
}

#[tokio::test]
async fn rows_by_id_keep_the_given_order_and_apply_the_filters() {
    let store = store().await;
    let hobbit = scan(&store, "B040", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    let dune = scan(&store, "B041", "acct-2", "Dune", "Frank Herbert").await;
    store
        .refresh_library_works(&[hobbit.clone(), dune.clone()])
        .await
        .unwrap();
    let ids = vec![dune.clone(), "no-such-work".into(), hobbit.clone()];
    let all = store
        .library_works_by_ids(&ids, &WorkPageQuery::default())
        .await
        .unwrap();
    let order: Vec<&str> = all.iter().map(|w| w.work_id.as_str()).collect();
    assert_eq!(order, [dune.as_str(), hobbit.as_str()]);
    let narrowed = store
        .library_works_by_ids(
            &ids,
            &WorkPageQuery {
                account: Some("acct-1".into()),
                ..WorkPageQuery::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].work_id, hobbit);
    assert_eq!(
        store.top_level_work_ids_page(None, 1).await.unwrap().len(),
        1
    );
}

/// What [`scan_full`] scans besides the title and author.
#[derive(Default)]
struct Extras {
    /// Narrator text.
    narrators: Option<&'static str>,
    /// Series name and position.
    series: Option<(&'static str, &'static str)>,
    /// Publisher.
    publisher: Option<&'static str>,
    /// Category text.
    categories: Option<&'static str>,
    /// Runtime in minutes.
    length: Option<i64>,
    /// Purchase time (RFC 3339).
    purchased: Option<&'static str>,
}

/// Scans `title` (product `asin`) onto `acct-1` with `author` and
/// `extras`; returns the work id.
async fn scan_full(
    store: &LibraryStore,
    asin: &str,
    title: &str,
    author: &str,
    extras: Extras,
) -> String {
    let mut book = NewBook::minimal(asin, "acct-1", "us", title);
    book.authors = Some(author.into());
    book.narrators = extras.narrators.map(Into::into);
    if let Some((name, position)) = extras.series {
        book.series = Some(name.into());
        book.series_index = Some(position.into());
    }
    book.publisher = extras.publisher.map(Into::into);
    book.categories = extras.categories.map(Into::into);
    book.length_minutes = extras.length;
    book.purchased_at = extras.purchased.map(|at| {
        chrono::DateTime::parse_from_rfc3339(at)
            .unwrap()
            .with_timezone(&chrono::Utc)
    });
    let saved = store.upsert_book(&book).await.unwrap();
    store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a scanned title has a work")
}

/// Four works with series, narrators, publishers, genres, runtimes and
/// purchase times, refreshed into the index.
async fn faceted_library(store: &LibraryStore) -> Vec<String> {
    let ids = vec![
        scan_full(
            store,
            "B101",
            "Dune Messiah",
            "Frank Herbert",
            Extras {
                narrators: Some("Scott Brick, Katherine Kellgren"),
                series: Some(("Dune", "2")),
                publisher: Some("Macmillan Audio"),
                categories: Some("Science Fiction; Classics"),
                length: Some(530),
                purchased: Some("2024-05-01T00:00:00Z"),
            },
        )
        .await,
        scan_full(
            store,
            "B102",
            "Dune",
            "Frank Herbert",
            Extras {
                narrators: Some("Scott Brick"),
                series: Some(("Dune", "1")),
                publisher: Some("Macmillan Audio"),
                categories: Some("science fiction; Romance > Fantasy"),
                length: Some(1260),
                purchased: Some("2023-01-01T00:00:00Z"),
            },
        )
        .await,
        scan_full(
            store,
            "B103",
            "Children of Dune",
            "Frank Herbert",
            Extras {
                series: Some(("Dune", "10")),
                categories: Some("Science Fiction; Epic"),
                ..Extras::default()
            },
        )
        .await,
        scan_full(
            store,
            "B104",
            "Piranesi",
            "Susanna Clarke",
            Extras {
                narrators: Some("Chiwetel Ejiofor"),
                publisher: Some("Bloomsbury"),
                categories: Some("Fantasy; Dreamlike Houses"),
                length: Some(500),
                ..Extras::default()
            },
        )
        .await,
    ];
    store.refresh_library_works(&ids).await.unwrap();
    ids
}

/// Titles of every row of `query` with `filter`, by title.
async fn filtered(store: &LibraryStore, filter: WorkFilter) -> Vec<String> {
    walk(
        store,
        WorkPageQuery {
            filter: Some(filter),
            limit: 10,
            ..WorkPageQuery::default()
        },
    )
    .await
}

/// A facet filter.
fn facet(facet: WorkFacet, value: &str) -> WorkFilter {
    WorkFilter::Facet {
        facet,
        value: value.into(),
    }
}

#[tokio::test]
async fn facets_filter_works_and_list_their_values() {
    for profile in Profile::ALL {
        facets_filter_works_and_list_their_values_under(profile).await;
    }
}

/// [`facets_filter_works_and_list_their_values`] under one profile.
async fn facets_filter_works_and_list_their_values_under(profile: Profile) {
    let store = store_under(profile).await;
    faceted_library(&store).await;
    assert_eq!(
        filtered(&store, facet(WorkFacet::Narrator, "scott brick")).await,
        ["Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Genre, "Science Fiction")).await,
        ["Children of Dune", "Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Genre, "classics")).await,
        ["Dune Messiah"],
        "{profile:?}"
    );
    // A label no concept matches filters by the stores' own labels.
    assert_eq!(
        filtered(&store, facet(WorkFacet::Genre, "Dreamlike Houses")).await,
        ["Piranesi"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(
            &store,
            facet(WorkFacet::Genre, "Fiction > Dreamlike Houses")
        )
        .await,
        ["Piranesi"],
        "{profile:?}"
    );
    // A concept matches only its subtree, not a store's "Fantasy" under
    // another parent ("Romance > Fantasy").
    assert_eq!(
        filtered(&store, facet(WorkFacet::Genre, "fantasy")).await,
        ["Piranesi"],
        "{profile:?}"
    );
    // A word that names a concept only in context ("Epic" under
    // "Fantasy") still finds a work that carries it alone.
    assert_eq!(
        filtered(&store, facet(WorkFacet::Genre, "Epic")).await,
        ["Children of Dune"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Publisher, "Bloomsbury")).await,
        ["Piranesi"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Author, "FRANK HERBERT")).await,
        ["Children of Dune", "Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Series, "dune")).await,
        ["Children of Dune", "Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Series, "")).await,
        ["Piranesi"],
        "{profile:?}: an empty series value is works in no series"
    );
    assert_eq!(
        filtered(&store, facet(WorkFacet::Source, "audible"))
            .await
            .len(),
        4,
        "{profile:?}"
    );

    // Values page by key; a database capped at one row a read still walks
    // them all.
    let mut values = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = store
            .library_facet_values(
                FacetValuesOf::Facet(WorkFacet::Genre),
                after.as_deref(),
                2,
                None,
            )
            .await
            .unwrap();
        values.extend(page.values);
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let listed: Vec<(&str, u64)> = values.iter().map(|v| (v.key.as_str(), v.works)).collect();
    assert_eq!(
        listed,
        [
            ("classics", 1),
            ("fantasy", 1),
            ("paranormal-romance", 1),
            ("romance", 1),
            ("science-fiction", 3)
        ],
        "{profile:?}"
    );
}

#[tokio::test]
async fn series_purchase_and_length_orders_page_by_cursor() {
    for profile in Profile::ALL {
        series_purchase_and_length_orders_page_by_cursor_under(profile).await;
    }
}

/// [`series_purchase_and_length_orders_page_by_cursor`] under one profile.
async fn series_purchase_and_length_orders_page_by_cursor_under(profile: Profile) {
    let store = store_under(profile).await;
    faceted_library(&store).await;
    let by = |sort| WorkPageQuery {
        sort,
        limit: 1,
        ..WorkPageQuery::default()
    };
    assert_eq!(
        walk(&store, by(WorkSort::Series)).await,
        ["Dune", "Dune Messiah", "Children of Dune", "Piranesi"],
        "{profile:?}: by position, 10 after 2, no series last"
    );
    let purchased = walk_rows(&store, by(WorkSort::Purchased)).await;
    assert_eq!(purchased[0].title, "Dune Messiah", "{profile:?}");
    assert_eq!(purchased[1].title, "Dune", "{profile:?}");
    assert!(
        purchased[2..].iter().all(|w| w.purchased_at.is_none()),
        "{profile:?}: works with no purchase time last"
    );
    assert_eq!(
        walk(&store, by(WorkSort::Length)).await[..3],
        ["Dune", "Dune Messiah", "Piranesi"],
        "{profile:?}: longest first, unknown last"
    );
    let length = walk_rows(&store, by(WorkSort::Length)).await;
    assert_eq!(length[0].length_minutes, Some(1260));
    assert_eq!(length[3].length_minutes, None);
}

#[tokio::test]
async fn tags_and_progress_filter_by_the_users_own_state() {
    for profile in Profile::ALL {
        tags_and_progress_filter_by_the_users_own_state_under(profile).await;
    }
}

/// [`tags_and_progress_filter_by_the_users_own_state`] under one profile.
async fn tags_and_progress_filter_by_the_users_own_state_under(profile: Profile) {
    use crate::models::UserRole;
    use crate::store::UserBookFields;
    let store = store_under(profile).await;
    let ids = faceted_library(&store).await;
    let (messiah, piranesi) = (&ids[0], &ids[3]);
    let ana = store
        .create_user(UserRole::Owner, Some("Ana"), None)
        .await
        .unwrap();
    let ben = store
        .create_user(UserRole::Member, Some("Ben"), None)
        .await
        .unwrap();
    let tag = |tags: &str| UserBookFields {
        tags: Some(tags.into()),
        ..UserBookFields::default()
    };
    store
        .set_user_title_state(ana.id, messiah, &tag("Reread  favourite reread"))
        .await
        .unwrap();
    store
        .set_user_title_state(ana.id, piranesi, &tag("favourite"))
        .await
        .unwrap();
    store
        .set_user_title_state(
            ana.id,
            piranesi,
            &UserBookFields {
                is_finished: Some(true),
                ..UserBookFields::default()
            },
        )
        .await
        .unwrap();
    store
        .set_user_title_state(ben.id, messiah, &tag("dnf"))
        .await
        .unwrap();

    let tagged = |user_id, tag: &str| WorkFilter::Tag {
        user_id,
        tag: tag.into(),
    };
    assert_eq!(
        filtered(&store, tagged(Some(ana.id), "FAVOURITE")).await,
        ["Dune Messiah", "Piranesi"],
        "{profile:?}: a finished flag write keeps the tags"
    );
    assert_eq!(
        filtered(&store, tagged(Some(ben.id), "favourite")).await,
        Vec::<String>::new(),
        "{profile:?}: tags are per person"
    );
    assert!(filtered(&store, tagged(None, "favourite")).await.is_empty());

    // Retagging replaces the work's tags.
    store
        .set_user_title_state(ana.id, messiah, &tag("reread"))
        .await
        .unwrap();
    assert_eq!(
        filtered(&store, tagged(Some(ana.id), "favourite")).await,
        ["Piranesi"],
        "{profile:?}"
    );
    let mut tags = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = store
            .library_facet_values(FacetValuesOf::Tags(ana.id), after.as_deref(), 10, None)
            .await
            .unwrap();
        tags.extend(page.values);
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let listed: Vec<(&str, &str, u64)> = tags
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str(), v.works))
        .collect();
    assert_eq!(
        listed,
        [("favourite", "favourite", 1), ("reread", "reread", 1)],
        "{profile:?}"
    );

    let finished = |user_id, finished| WorkFilter::Finished { user_id, finished };
    assert_eq!(
        filtered(&store, finished(Some(ana.id), true)).await,
        ["Piranesi"],
        "{profile:?}"
    );
    assert_eq!(
        filtered(&store, finished(Some(ana.id), false)).await,
        ["Children of Dune", "Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert!(filtered(&store, finished(None, true)).await.is_empty());
    assert_eq!(filtered(&store, finished(None, false)).await.len(), 4);
}

#[tokio::test]
async fn a_partially_committed_refresh_requires_replacement_even_after_another_delta() {
    use sea_orm::EntityTrait;

    for profile in Profile::ALL {
        for lose_final_reply in [false, true] {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            store
                .upsert_account("audible", "acct-1", "us", None, true, "audible")
                .await
                .unwrap();
            // More distinct author facets than the smallest supported batch.
            let authors = (0..bookclerk_plugin_abi::HOST_MIN_STATEMENTS)
                .map(|i| format!("Writer {i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let first = scan(store, "SPLIT", "acct-1", "Split", &authors).await;
            let next = scan(store, "NEXT", "acct-1", "Next", "Another author").await;
            let before = store.browse_revision().await.unwrap();
            let mut caps = kit.capabilities().clone();
            caps.max_statements = bookclerk_plugin_abi::HOST_MIN_STATEMENTS;
            let small_batches = store.clone().with_db_capabilities(caps);

            // Earlier batches commit the row with facets_ready = 0. The final
            // one either rolls back or commits but loses its reply.
            kit.aim_faults_at(Some("UPDATE library_work_rows SET facets_ready = 1"));
            if lose_final_reply {
                kit.lose_next_replies(1);
            } else {
                kit.lock_next_requests(1);
            }
            assert!(small_batches
                .refresh_library_works(std::slice::from_ref(&first))
                .await
                .is_err());
            let row = super::library_work_rows::Entity::find_by_id(&first)
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.facets_ready, i64::from(lose_final_reply));
            let partial = store.browse_revision().await.unwrap();
            assert_eq!(
                partial,
                before + 1 + i64::from(lose_final_reply),
                "{profile:?}"
            );
            let since = format!("scope.{before}");
            assert_eq!(
                store.browse_revision_decision(&since, "scope", partial),
                super::BrowseRevisionDecision::Replace
            );

            store
                .refresh_library_works(std::slice::from_ref(&next))
                .await
                .unwrap();
            let current = store.browse_revision().await.unwrap();
            assert_eq!(current, partial + 1);
            assert_eq!(
                store.browse_revision_decision(&format!("scope.{partial}"), "scope", current),
                super::BrowseRevisionDecision::Changed(vec![next])
            );
            assert_eq!(
                store.browse_revision_decision(&since, "scope", current),
                super::BrowseRevisionDecision::Replace
            );
        }
    }
}

#[tokio::test]
async fn one_refresh_of_many_works_writes_each_row_and_its_values() {
    for profile in Profile::ALL {
        one_refresh_of_many_works_writes_each_row_and_its_values_under(profile).await;
    }
}

/// [`one_refresh_of_many_works_writes_each_row_and_its_values`] under one
/// profile: the rows and values of many works share batches, cut to the
/// profile's limits, and each row is still counted once and fenced alone.
async fn one_refresh_of_many_works_writes_each_row_and_its_values_under(profile: Profile) {
    let store = store_under(profile).await;
    let mut works = Vec::new();
    for i in 0..40 {
        let mut book = NewBook::minimal(format!("M{i:03}"), "acct-1", "us", format!("Many {i:03}"));
        book.authors = Some(format!("Author {i:03}, Shared Author"));
        book.narrators = Some(format!("Narrator {i:03}"));
        book.series = Some(format!("Series {}", i % 4));
        book.series_index = Some(format!("{i}"));
        let saved = store.upsert_book(&book).await.unwrap();
        works.push(
            store
                .work_of_holding(&saved.holding_id)
                .await
                .unwrap()
                .expect("a scanned title has a work"),
        );
    }
    works.push("no-such-work".to_string());
    assert_eq!(
        store.refresh_library_works(&works).await.unwrap(),
        40,
        "{profile:?}: every held work's row is written once"
    );
    let rows = walk_rows(
        &store,
        WorkPageQuery {
            limit: 7,
            ..WorkPageQuery::default()
        },
    )
    .await;
    assert_eq!(rows.len(), 40, "{profile:?}");
    let first = &rows[0];
    assert_eq!(first.title, "Many 000", "{profile:?}");
    assert_eq!(
        first.authors.as_deref(),
        Some("Author 000, Shared Author"),
        "{profile:?}"
    );
    assert_eq!(first.series.as_deref(), Some("Series 0"), "{profile:?}");
    let values = |facet| {
        let store = store.clone();
        async move {
            let mut values = Vec::new();
            let mut after: Option<String> = None;
            loop {
                let page = store
                    .library_facet_values(FacetValuesOf::Facet(facet), after.as_deref(), 500, None)
                    .await
                    .unwrap();
                values.extend(page.values);
                match page.next {
                    Some(next) => after = Some(next),
                    None => return values,
                }
            }
        }
    };
    let authors = values(WorkFacet::Author).await;
    assert_eq!(
        authors.len(),
        41,
        "{profile:?}: 40 own authors and one shared"
    );
    let shared = authors
        .iter()
        .find(|v| v.value == "Shared Author")
        .expect("the shared author is a value");
    assert_eq!(shared.works, 40, "{profile:?}");
    assert_eq!(values(WorkFacet::Narrator).await.len(), 40, "{profile:?}");
    assert_eq!(values(WorkFacet::Series).await.len(), 4, "{profile:?}");
    // A refresh stamped earlier than the rows now writes none of them.
    let stale_stamp = "2000-01-01T00:00:00.000000Z";
    let stale: Vec<_> = works[..40]
        .iter()
        .map(|work| (work.clone(), None, Vec::new()))
        .collect();
    assert_eq!(
        store.write_work_rows(&stale, stale_stamp).await.unwrap(),
        0,
        "{profile:?}: the fence refuses an older refresh"
    );
    assert_eq!(walk(&store, WorkPageQuery::default()).await.len(), 40);
}

/// The page index row of `work`, when it has one.
async fn row_of(store: &LibraryStore, work: &str) -> Option<super::LibraryWorkRow> {
    walk_rows(
        store,
        WorkPageQuery {
            limit: 50,
            ..WorkPageQuery::default()
        },
    )
    .await
    .into_iter()
    .find(|row| row.work_id == work)
}

#[tokio::test]
async fn a_works_cover_comes_from_its_edition_listing_or_work() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
    let store = store().await;
    let work = scan(&store, "B0C1", "acct-1", "Covered", "A. Author").await;
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    // A held work names its cover edition even before any cover is known.
    let edition = row_of(&store, &work)
        .await
        .expect("the held work has a row")
        .cover_edition_id
        .expect("a held work names a cover edition");
    let covers = |store: &LibraryStore, edition: &str| {
        let ids = [edition.to_string()];
        let store = store.clone();
        async move {
            store
                .edition_cover_urls(&ids)
                .await
                .unwrap()
                .get(&ids[0])
                .cloned()
        }
    };
    assert_eq!(covers(&store, &edition).await, None);

    // The work's cover (a title's enrichment) shows once it is stored,
    // without the row being refreshed.
    let stored = crate::entities::works::Entity::find_by_id(work.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut am: crate::entities::works::ActiveModel = stored.into();
    am.cover_url = Set(Some("https://img.example/work.jpg".into()));
    am.update(store.db()).await.unwrap();
    assert_eq!(
        covers(&store, &edition).await.as_deref(),
        Some("https://img.example/work.jpg")
    );

    // A store's cover on the edition's listing wins over the work's.
    let detail = store.library_work_detail(&work).await.unwrap().unwrap();
    let listing = detail.editions[0].listings[0].id.clone();
    store
        .record_listing_detail(
            &listing,
            &crate::ListingDetail {
                cover_url: Some("https://img.example/store.jpg".into()),
                ..crate::ListingDetail::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        covers(&store, &edition).await.as_deref(),
        Some("https://img.example/store.jpg")
    );
    let detail = store.library_work_detail(&work).await.unwrap().unwrap();
    assert_eq!(
        detail.editions[0].cover_url.as_deref(),
        Some("https://img.example/store.jpg")
    );
    assert_eq!(covers(&store, "no-such-edition").await, None);

    // The store's cover became the edition's own; a later store text,
    // written by store key, updates the listing but keeps the edition's.
    let edition_cover = |store: &LibraryStore, id: &str| {
        let id = id.to_owned();
        let db = store.db().clone();
        async move {
            crate::entities::editions::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .cover_url
        }
    };
    assert_eq!(
        edition_cover(&store, &edition).await.as_deref(),
        Some("https://img.example/store.jpg")
    );
    let row = crate::entities::store_listings::Entity::find_by_id(listing.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let key = bookclerk_resolve::ListingKey {
        plugin_key: row.plugin_key,
        marketplace: row.marketplace,
        product_id: row.product_id,
    };
    let missing = bookclerk_resolve::ListingKey {
        product_id: "not-listed".into(),
        ..key.clone()
    };
    let later = crate::ListingDetail {
        cover_url: Some("https://img.example/later.jpg".into()),
        description: Some("From the store.".into()),
        ..crate::ListingDetail::default()
    };
    let named = store
        .record_store_text(&[(key, later.clone()), (missing, later)])
        .await
        .unwrap();
    assert_eq!(named, 1, "a key with no listing is skipped");
    let row = crate::entities::store_listings::Entity::find_by_id(listing)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.cover_url.as_deref(),
        Some("https://img.example/later.jpg")
    );
    assert_eq!(row.description.as_deref(), Some("From the store."));
    assert_eq!(
        edition_cover(&store, &edition).await.as_deref(),
        Some("https://img.example/store.jpg")
    );
}

#[tokio::test]
async fn a_found_cover_is_kept_once_and_a_stored_cover_comes_first() {
    for profile in Profile::ALL {
        a_found_cover_is_kept_once_and_a_stored_cover_comes_first_under(profile).await;
    }
}

/// [`a_found_cover_is_kept_once_and_a_stored_cover_comes_first`] under one
/// profile.
async fn a_found_cover_is_kept_once_and_a_stored_cover_comes_first_under(profile: Profile) {
    use sea_orm::EntityTrait;
    let store = store_under(profile).await;
    let work = scan(&store, "B0F1", "acct-1", "Found", "A. Author").await;
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let audible = |id: &str| ("audible".to_string(), id.to_string());

    // Nothing stored yet: no cover, and a product the library does not
    // list keeps nothing.
    assert_eq!(
        store
            .stored_cover_of_products(&[audible("B0F1")])
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .keep_found_cover(&[audible("B0NOPE")], "https://img.example/found.jpg")
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .keep_found_cover(
                &[("libro".into(), "B0F1".into())],
                "https://img.example/x.jpg"
            )
            .await
            .unwrap(),
        0,
        "another store's product of the same id is not this listing"
    );

    // A found cover lands on the listing, its edition and the work's row.
    assert_eq!(
        store
            .keep_found_cover(&[audible("B0F1")], "https://img.example/found.jpg")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .stored_cover_of_products(&[audible("B0NOPE"), audible("B0F1")])
            .await
            .unwrap()
            .as_deref(),
        Some("https://img.example/found.jpg")
    );
    let edition = row_of(&store, &work)
        .await
        .expect("the held work has a row")
        .cover_edition_id
        .expect("a held work names a cover edition");
    let stored = crate::entities::editions::Entity::find_by_id(edition)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.cover_url.as_deref(),
        Some("https://img.example/found.jpg")
    );

    // A later find never replaces the kept cover.
    assert_eq!(
        store
            .keep_found_cover(&[audible("B0F1")], "https://img.example/later.jpg")
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .stored_cover_of_products(&[audible("B0F1")])
            .await
            .unwrap()
            .as_deref(),
        Some("https://img.example/found.jpg")
    );
    assert_eq!(store.stored_cover_of_products(&[]).await.unwrap(), None);
    assert_eq!(
        store
            .keep_found_cover(&[audible("B0F1")], " ")
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_patron_scope_filters_lists_search_and_facets() {
    for profile in Profile::ALL {
        a_patron_scope_filters_lists_search_and_facets_under(profile).await;
    }
}

/// [`a_patron_scope_filters_lists_search_and_facets`] under one profile.
async fn a_patron_scope_filters_lists_search_and_facets_under(profile: Profile) {
    let store = store_under(profile).await;
    let hobbit = scan(&store, "B001", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    let dune = scan(&store, "B002", "acct-1", "Dune", "Frank Herbert").await;
    let anathem = scan(&store, "B003", "acct-2", "Anathem", "Neal Stephenson").await;
    let ids = [hobbit.clone(), dune.clone(), anathem.clone()];
    store.refresh_library_works(&ids).await.unwrap();
    let author = |name: &str| (WorkFacet::Author, facet_key(name));
    let scoped = |scope: WorkScope| WorkPageQuery {
        limit: 10,
        scope: Some(scope),
        ..WorkPageQuery::default()
    };

    let tolkien_only = WorkScope {
        include: vec![author("J. R. R. Tolkien")],
        ..WorkScope::default()
    };
    assert_eq!(
        walk(&store, scoped(tolkien_only.clone())).await,
        ["The Hobbit"],
        "{profile:?}: include"
    );
    let no_herbert = WorkScope {
        exclude: vec![author(" FRANK HERBERT ")],
        ..WorkScope::default()
    };
    assert_eq!(
        walk(&store, scoped(no_herbert)).await,
        ["Anathem", "The Hobbit"],
        "{profile:?}: exclude"
    );
    let both = WorkScope {
        include: vec![author("J. R. R. Tolkien"), author("Frank Herbert")],
        exclude: vec![author("Frank Herbert")],
        ..WorkScope::default()
    };
    assert_eq!(
        walk(&store, scoped(both)).await,
        ["The Hobbit"],
        "{profile:?}: exclude wins"
    );

    // A refresh that has replaced only some of a work's facets hides it
    // from scoped patrons until the last of them is written.
    let half_written = |ready: i64| {
        let store = store.clone();
        let dune = dune.clone();
        async move {
            use sea_orm::ConnectionTrait as _;
            store
                .db()
                .execute_unprepared(&format!(
                    "UPDATE library_work_rows SET facets_ready = {ready} WHERE work_id = '{dune}'"
                ))
                .await
                .unwrap();
            store
                .db()
                .execute_unprepared(&format!(
                    "DELETE FROM library_work_facets WHERE work_id = '{dune}'"
                ))
                .await
                .unwrap();
        }
    };
    half_written(0).await;
    let no_tolkien = WorkScope {
        exclude: vec![author("J. R. R. Tolkien")],
        ..WorkScope::default()
    };
    assert_eq!(
        walk(&store, scoped(no_tolkien.clone())).await,
        ["Anathem"],
        "{profile:?}: half-written facets"
    );
    assert_eq!(
        walk(
            &store,
            WorkPageQuery {
                limit: 10,
                ..WorkPageQuery::default()
            }
        )
        .await
        .len(),
        3,
        "{profile:?}: unscoped reads still see it"
    );
    store.refresh_library_works(&ids).await.unwrap();
    assert_eq!(
        walk(&store, scoped(no_tolkien)).await,
        ["Anathem", "Dune"],
        "{profile:?}: a finished refresh shows it again"
    );

    // What the patron's own account holds always passes.
    let patron = |name: &'static str, plugin: &'static str| {
        let store = store.clone();
        async move {
            let user = store
                .create_user(crate::models::UserRole::Member, Some(name), None)
                .await
                .unwrap();
            store
                .upsert_account(plugin, "acct-2", "us", None, true, plugin)
                .await
                .unwrap();
            let identity = store
                .ensure_local_portal_identity(user.id, None)
                .await
                .unwrap();
            store
                .link_account(identity.id, plugin, "acct-2", plugin)
                .await
                .unwrap();
            user.id
        }
    };
    let own = WorkScope {
        include: vec![author("J. R. R. Tolkien")],
        exclude: vec![author("Neal Stephenson")],
        owner: Some(patron("Sam", "audible").await),
    };
    assert_eq!(
        walk(&store, scoped(own.clone())).await,
        ["Anathem", "The Hobbit"],
        "{profile:?}: own books"
    );
    let other_plugin = WorkScope {
        owner: Some(patron("Kim", "libro").await),
        ..own
    };
    assert_eq!(
        walk(&store, scoped(other_plugin)).await,
        ["The Hobbit"],
        "{profile:?}: own accounts match by plugin too"
    );

    // Search results and work pages read through the same filter.
    let found = store
        .library_works_by_ids(&ids, &scoped(tolkien_only.clone()))
        .await
        .unwrap();
    assert_eq!(
        found.iter().map(|w| w.work_id.as_str()).collect::<Vec<_>>(),
        [hobbit.as_str()],
        "{profile:?}: search"
    );

    // Facet values count only the works in scope.
    assert_eq!(
        author_values(&store, Some(&tolkien_only)).await,
        ["J. R. R. Tolkien"],
        "{profile:?}: facet values"
    );
    assert_eq!(
        author_values(&store, Some(&WorkScope::default()))
            .await
            .len(),
        3,
        "{profile:?}: empty scope"
    );
}

#[tokio::test]
async fn a_scope_of_the_most_rules_fits_every_bind_budget() {
    for profile in Profile::ALL {
        a_scope_of_the_most_rules_fits_every_bind_budget_under(profile).await;
    }
}

/// [`a_scope_of_the_most_rules_fits_every_bind_budget`] under one profile:
/// a scope of [`crate::config_documents::MAX_SCOPE_RULES`] values still reads
/// through every Library path, because its values are joined from
/// `patron_scope_keys` rather than bound one by one.
async fn a_scope_of_the_most_rules_fits_every_bind_budget_under(profile: Profile) {
    let store = store_under(profile).await;
    let hobbit = scan(&store, "B001", "acct-1", "The Hobbit", "J. R. R. Tolkien").await;
    let dune = scan(&store, "B002", "acct-1", "Dune", "Frank Herbert").await;
    let anathem = scan(&store, "B003", "acct-2", "Anathem", "Neal Stephenson").await;
    let ids = [hobbit.clone(), dune.clone(), anathem.clone()];
    store.refresh_library_works(&ids).await.unwrap();
    let user = store
        .create_user(crate::models::UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, None)
        .await
        .unwrap();
    store
        .link_account(identity.id, "audible", "acct-2", "audible")
        .await
        .unwrap();

    let half = crate::config_documents::MAX_SCOPE_RULES / 2;
    let mut include = vec![(WorkFacet::Author, facet_key("J. R. R. Tolkien"))];
    include.extend((1..half).map(|n| (WorkFacet::Genre, format!("genre {n}"))));
    let mut exclude = vec![(WorkFacet::Author, facet_key("Frank Herbert"))];
    exclude.extend((1..half).map(|n| (WorkFacet::Series, format!("series {n}"))));
    let scope = WorkScope {
        include,
        exclude,
        owner: Some(user.id),
    };
    assert_eq!(
        scope.include.len() + scope.exclude.len(),
        crate::config_documents::MAX_SCOPE_RULES
    );
    let query = WorkPageQuery {
        limit: 1,
        scope: Some(scope.clone()),
        filter: Some(WorkFilter::Facet {
            facet: WorkFacet::Author,
            value: "J. R. R. Tolkien".into(),
        }),
        ..WorkPageQuery::default()
    };
    assert_eq!(walk(&store, query).await, ["The Hobbit"], "{profile:?}");
    let all = WorkPageQuery {
        limit: 1,
        scope: Some(scope.clone()),
        ..WorkPageQuery::default()
    };
    assert_eq!(
        walk(&store, all.clone()).await,
        ["Anathem", "The Hobbit"],
        "{profile:?}: own books pass"
    );
    let found = store.library_works_by_ids(&ids, &all).await.unwrap();
    assert_eq!(found.len(), 2, "{profile:?}: search");
    assert!(store.work_in_scope(&hobbit, &scope).await.unwrap());
    assert!(!store.work_in_scope(&dune, &scope).await.unwrap());
    assert_eq!(
        author_values(&store, Some(&scope)).await,
        ["J. R. R. Tolkien", "Neal Stephenson"],
        "{profile:?}: facet values"
    );

    // The value set's rows are written once and shared by an equal scope.
    let rows = || async {
        use sea_orm::{EntityTrait as _, PaginatorTrait as _};
        crate::entities::patron_scope_keys::Entity::find()
            .count(store.db())
            .await
            .unwrap()
    };
    let written = rows().await;
    assert_eq!(
        written,
        u64::try_from(crate::config_documents::MAX_SCOPE_RULES).unwrap(),
        "{profile:?}"
    );
    let mut reordered = scope.clone();
    reordered.include.reverse();
    reordered.owner = None;
    assert_eq!(reordered.key_set_id(), scope.key_set_id());
    assert!(store.work_in_scope(&hobbit, &reordered).await.unwrap());
    assert_eq!(rows().await, written, "{profile:?}: shared rows");
}

/// Every author value inside `scope`, page by page.
async fn author_values(store: &LibraryStore, scope: Option<&WorkScope>) -> Vec<String> {
    let mut values = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = store
            .library_facet_values(
                FacetValuesOf::Facet(WorkFacet::Author),
                after.as_deref(),
                50,
                scope,
            )
            .await
            .unwrap();
        values.extend(page.values.into_iter().map(|v| v.value));
        match page.next {
            Some(next) => after = Some(next),
            None => return values,
        }
    }
}

/// A store lists a work's other recordings too. The library names the
/// narrators of the one it holds, not those of a recording nobody here can
/// listen to.
#[tokio::test]
async fn a_work_names_the_narrators_of_its_held_recordings_only() {
    let store = store().await;
    let work = scan_full(
        &store,
        "B0HELDREC1",
        "Atomic Days",
        "A. Author",
        Extras {
            narrators: Some("Held Reader"),
            ..Extras::default()
        },
    )
    .await;
    let listing = crate::CatalogListing {
        draft: bookclerk_resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B0OTHERREC".into(),
            title: "Atomic Days".into(),
            language: Some("en".into()),
            work_kind: Some(WorkKind::Book),
            expression_kind: Some(bookclerk_resolve::ExpressionKind::Dramatisation),
            media_kind: Some(MediaKind::Audio),
            credits: vec![
                (
                    "A. Author".into(),
                    bookclerk_resolve::CreditRole::Author,
                    None,
                ),
                (
                    "Other Reader".into(),
                    bookclerk_resolve::CreditRole::Narrator,
                    None,
                ),
            ],
            ..bookclerk_resolve::ListingDraft::default()
        },
        detail: crate::ListingDetail::default(),
        offers: Vec::new(),
    };
    let recorded = store.record_catalog_listings(&[listing]).await.unwrap();
    assert_eq!(
        store
            .work_of_listing(recorded.ids[0].as_deref().unwrap())
            .await
            .unwrap()
            .as_deref(),
        Some(work.as_str()),
        "both recordings are of one work"
    );
    let ids = std::slice::from_ref(&work);
    store.refresh_library_works(ids).await.unwrap();
    let names = store.work_row_names(ids).await.unwrap();
    assert_eq!(names[&work].narrators, ["Held Reader"]);
    // The Narrators tab agrees.
    let browsed = store
        .library_entities_page(
            crate::BrowseKind::Person(crate::PersonRole::Narrator),
            None,
            10,
            None,
            None,
        )
        .await
        .unwrap();
    let browsed: Vec<&str> = browsed
        .rows
        .iter()
        .map(|r| r.entity.name.as_str())
        .collect();
    assert_eq!(browsed, ["Held Reader"]);
}

#[tokio::test]
async fn a_catalog_cover_on_a_held_edition_refreshes_its_row() {
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    let store = store().await;
    let work = scan(&store, "B0CAT1", "acct-1", "Held Cover", "A. Author").await;
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let stamp = |store: &LibraryStore, work: &str| {
        let db = store.db().clone();
        let work = work.to_owned();
        async move {
            crate::entities::library_work_rows::Entity::find_by_id(work)
                .one(&db)
                .await
                .unwrap()
                .map(|row| row.refreshed_at)
        }
    };
    let before = stamp(&store, &work).await.expect("the held work has a row");
    let edition = row_of(&store, &work)
        .await
        .unwrap()
        .cover_edition_id
        .unwrap();
    let updates = |store: &LibraryStore, edition: &str| {
        let db = store.db().clone();
        let edition = edition.to_owned();
        async move {
            crate::entities::domain_events::Entity::find()
                .filter(crate::entities::domain_events::Column::EventType.eq("edition_updated"))
                .filter(crate::entities::domain_events::Column::OrderingKey.eq(edition))
                .count(&db)
                .await
                .unwrap()
        }
    };
    let announced = updates(&store, &edition).await;
    assert_eq!(
        store
            .held_works_of_editions(&[edition.clone(), "no-such-edition".into()])
            .await
            .unwrap(),
        std::slice::from_ref(&work)
    );
    // Another store's catalog answer names the same edition (by its ASIN)
    // with a cover, beside a title nobody holds.
    let listing = |plugin: &str, product: &str, title: &str| crate::CatalogListing {
        draft: bookclerk_resolve::ListingDraft {
            plugin_key: plugin.into(),
            marketplace: Some("us".into()),
            product_id: product.into(),
            title: title.into(),
            work_kind: Some(WorkKind::Book),
            expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
            media_kind: Some(MediaKind::Audio),
            identifiers: vec![(
                bookclerk_resolve::IdentifierScheme::Asin,
                product.into(),
                Some("us".into()),
            )],
            credits: vec![
                (
                    "A. Author".into(),
                    bookclerk_resolve::CreditRole::Author,
                    None,
                ),
                (
                    "N. Reader".into(),
                    bookclerk_resolve::CreditRole::Narrator,
                    None,
                ),
            ],
            ..bookclerk_resolve::ListingDraft::default()
        },
        detail: crate::ListingDetail {
            cover_url: Some(format!("https://img.example/{product}.jpg")),
            ..crate::ListingDetail::default()
        },
        offers: Vec::new(),
    };
    let recorded = store
        .record_catalog_listings(&[
            listing("libro", "B0CAT1", "Held Cover"),
            listing("libro", "B0CAT2", "Nobody Holds This"),
        ])
        .await
        .unwrap();
    assert!(recorded.ids.iter().all(Option::is_some), "{recorded:?}");
    let after = stamp(&store, &work).await.unwrap();
    assert!(after > before, "the held work's row was refreshed");
    let unheld = store
        .work_of_listing(recorded.ids[1].as_deref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stamp(&store, &unheld).await,
        None,
        "an unheld work gets no row"
    );
    // The catalog answer fills its listing's fields on the held edition
    // (one announcement) and adds the narrator as a new credit (a second,
    // after the credit batches); the unheld edition announces nothing.
    assert_eq!(updates(&store, &edition).await, announced + 2);
    let unheld_edition =
        crate::entities::store_listings::Entity::find_by_id(recorded.ids[1].clone().unwrap())
            .one(store.db())
            .await
            .unwrap()
            .unwrap()
            .edition_id;
    assert_eq!(updates(&store, &unheld_edition).await, 0);
}

#[tokio::test]
async fn a_refresh_that_writes_nothing_keeps_the_browse_revision() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let work = scan(&store, "B090", "acct-1", "Overtaken", "D. Author").await;
        let stale_stamp = "2000-01-01T00:00:00.000000Z";
        let stale =
            super::build_work_row(&store.work_row_inputs(&work).await.unwrap(), stale_stamp)
                .expect("a held work has a row");
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        let before = store.browse_revision().await.unwrap();
        // A later refresh already wrote the row, so every guard fails.
        assert_eq!(
            store
                .write_work_rows(&[(work.clone(), Some(stale), Vec::new())], stale_stamp)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store.browse_revision().await.unwrap(),
            before,
            "{profile:?}"
        );
        assert_eq!(
            store.browse_revision_decision(&format!("scope.{before}"), "scope", before),
            super::BrowseRevisionDecision::Unchanged
        );
        // A refresh that does write moves it and names the work.
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        let after = store.browse_revision().await.unwrap();
        assert_eq!(after, before + 1, "{profile:?}");
        assert_eq!(
            store.browse_revision_decision(&format!("scope.{before}"), "scope", after),
            super::BrowseRevisionDecision::Changed(vec![work])
        );
    }
}

#[tokio::test]
async fn finishing_or_tagging_a_work_advances_the_browse_revision() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let work = scan(&store, "B091", "acct-1", "Read Through", "D. Author").await;
        let user = store
            .create_user(crate::models::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap();
        let before = store.browse_revision().await.unwrap();
        // A rating alone changes no Library page.
        store
            .set_user_title_state(
                user.id,
                &work,
                &crate::store::UserBookFields {
                    rating_overall: Some(4.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store.browse_revision().await.unwrap(),
            before,
            "{profile:?}"
        );
        store
            .set_user_title_state(
                user.id,
                &work,
                &crate::store::UserBookFields {
                    is_finished: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let finished = store.browse_revision().await.unwrap();
        assert_eq!(finished, before + 1, "{profile:?}");
        assert_eq!(
            store.browse_revision_decision(&format!("scope.{before}"), "scope", finished),
            super::BrowseRevisionDecision::Changed(vec![work.clone()])
        );
        let edit = crate::store::user_title_state::UserStateEdit {
            tags: crate::store::user_title_state::FieldEdit::Set("favourite".into()),
            ..Default::default()
        };
        store
            .edit_user_title_state(user.id, &work, &edit)
            .await
            .unwrap();
        assert_eq!(
            store.browse_revision().await.unwrap(),
            finished + 1,
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn stale_row_and_facet_batches_preserve_the_last_committed_browse_change() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let stale = scan(&store, "STALE", "acct-1", "Stale", "A").await;
        let fresh = scan(&store, "FRESH", "acct-1", "Fresh", "B").await;
        let earlier = "2099-01-01T00:00:00.000000Z";
        let later = "2099-01-02T00:00:00.000000Z";
        let inputs = store.work_row_inputs(&stale).await.unwrap();
        let winner = (
            stale.clone(),
            super::build_work_row(&inputs, later),
            Vec::new(),
        );
        store.write_work_rows(&[winner], later).await.unwrap();
        let loser = (
            stale.clone(),
            super::build_work_row(&inputs, earlier),
            Vec::new(),
        );
        let other_inputs = store.work_row_inputs(&fresh).await.unwrap();
        let accepted = (
            fresh.clone(),
            super::build_work_row(&other_inputs, earlier),
            Vec::new(),
        );
        let before = store.browse_revision().await.unwrap();
        assert_eq!(
            store
                .write_work_rows(&[loser.clone(), accepted], earlier)
                .await
                .unwrap(),
            1
        );
        let after = store.browse_revision().await.unwrap();
        assert_eq!(after, before + 1, "{profile:?}");
        let previous = format!("scope.{before}");
        let only_fresh = super::BrowseRevisionDecision::Changed(vec![fresh.clone()]);
        assert_eq!(
            store.browse_revision_decision(&previous, "scope", after),
            only_fresh
        );

        // Even facet-only transactions split off the obsolete row must see
        // its winning stamp. The no-op cannot overwrite the previous history.
        let mut caps = store.db_capabilities().clone();
        caps.max_statements = bookclerk_plugin_abi::HOST_MIN_STATEMENTS;
        let small = store.clone().with_db_capabilities(caps);
        let facets = (0..(bookclerk_plugin_abi::HOST_MIN_STATEMENTS * 2))
            .map(|i| (WorkFacet::Author, i.to_string(), i.to_string()))
            .collect();
        let later_than_fresh = "2099-01-01T01:00:00.000000Z";
        let first = (
            fresh.clone(),
            super::build_work_row(&other_inputs, later_than_fresh),
            Vec::new(),
        );
        let loser = (
            stale.clone(),
            super::build_work_row(&inputs, later_than_fresh),
            facets,
        );
        let writes = [first, loser];
        let planned = small.plan_work_refresh(&writes, later_than_fresh).unwrap();
        assert!(planned.len() >= 3);
        let lock = super::lock_facet_continuation(&stale, later_than_fresh);
        assert!(
            planned
                .iter()
                .skip(1)
                .all(|batch| batch.statements.first() == Some(&lock)),
            "each continued facet write must hold its work row until the counter commits"
        );
        assert_eq!(
            small
                .write_work_rows(&writes, later_than_fresh)
                .await
                .unwrap(),
            1
        );
        let split = store.browse_revision().await.unwrap();
        assert_eq!(
            split,
            after + 1,
            "{profile:?}: only the first of three batches wrote a work"
        );
        assert_eq!(
            store.browse_revision_decision(&previous, "scope", after),
            only_fresh
        );
        // A stale delete is also a no-op. An accepted delete bumps once and
        // repeated cleanup of the absent row leaves that revision intact.
        let remove = [(stale.clone(), None, Vec::new())];
        assert_eq!(store.write_work_rows(&remove, earlier).await.unwrap(), 0);
        assert_eq!(store.browse_revision().await.unwrap(), split);
        assert_eq!(store.write_work_rows(&remove, later).await.unwrap(), 1);
        assert_eq!(store.write_work_rows(&remove, later).await.unwrap(), 0);
        assert_eq!(store.browse_revision().await.unwrap(), split + 1);
        assert_eq!(
            store.browse_revision_decision(&format!("scope.{split}"), "scope", split + 1),
            super::BrowseRevisionDecision::Changed(vec![stale])
        );
    }
}

/// A split facet write and its browse counter stay fenced against a later
/// refresh on a second PostgreSQL connection.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_split_library_facet_cannot_outlive_its_browse_counter() {
    if crate::test_support::postgres::postgres_tests_enabled() {
        let (old, winner) = crate::test_support::postgres::postgres_stores().await;
        verify_postgres_facet_continuation(old, winner).await;
    }
}

/// Exercises the planned continuation in an open transaction so a second
/// PostgreSQL connection can try to supersede it before its counter trailer.
///
/// # Arguments
///
/// * `old` - Pool that starts the older multi-batch refresh.
/// * `winner` - Independent pool that writes a newer stamp for the same work.
///
/// # Panics
///
/// Panics if the winner passes the row fence or an obsolete facet remains.
#[cfg(test)]
pub(crate) async fn verify_postgres_facet_continuation(old: LibraryStore, winner: LibraryStore) {
    use crate::store_support::batch;
    use sea_orm::{
        ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, Statement,
        TransactionTrait,
    };
    use std::time::Duration;

    // Use the same canonical lowering and bound values as the database adapter.
    let pg = |stmt: &bookclerk_plugin_abi::TypedDbStatement| {
        Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            bookclerk_db_exec::lower_canonical_sql(DatabaseBackend::Postgres, &stmt.sql),
            stmt.parameters
                .iter()
                .map(bookclerk_db_exec::db_value_to_sea),
        )
    };
    old.upsert_account("audible", "acct-1", "us", None, true, "audible")
        .await
        .unwrap();
    let work = scan(&old, "RACE", "acct-1", "Race", "Author").await;
    let inputs = old.work_row_inputs(&work).await.unwrap();
    let first_stamp = "2099-01-01T00:00:00.000000Z";
    let next_stamp = "2099-01-02T00:00:00.000000Z";
    let mut caps = old.db_capabilities().clone();
    caps.max_statements = bookclerk_plugin_abi::HOST_MIN_STATEMENTS;
    let facets = (0..caps.max_statements * 2)
        .map(|i| {
            let key = format!("old-{i}");
            (WorkFacet::Author, key.clone(), key)
        })
        .collect();
    let old = old.with_db_capabilities(caps);
    let rows = [(
        work.clone(),
        super::build_work_row(&inputs, first_stamp),
        facets,
    )];
    let mut batches = old
        .plan_work_refresh(&rows, first_stamp)
        .unwrap()
        .into_iter();
    let first = batches.next().unwrap();
    old.execute_host_batch(batch::request("older-row", first.statements))
        .await
        .unwrap();
    let before = old.browse_revision().await.unwrap();
    // The middle batch has no readiness UPDATE or work-row upsert to take
    // an incidental row lock. It contains only the continuation fence and facets.
    let middle = batches.next().unwrap();
    let last = batches.next().unwrap();
    assert!(batches.next().is_none());
    assert!(middle.statements[1..middle.bump_at].iter().all(|stmt| stmt
        .sql
        .starts_with("INSERT OR IGNORE INTO library_work_facets")));
    // This native PostgreSQL test pauses a real adapter batch between statements
    // to expose the competing writer. Production still submits the whole batch.
    #[allow(clippy::disallowed_methods)]
    let open = old.db().begin().await.unwrap();
    let holder: i32 = open
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS holder",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "holder")
        .unwrap();
    for stmt in &middle.statements[..middle.bump_at] {
        open.execute_raw(pg(stmt)).await.unwrap();
    }
    let winner_rows = [(
        work.clone(),
        super::build_work_row(&inputs, next_stamp),
        vec![(WorkFacet::Author, "winner".into(), "Winner".into())],
    )];
    let task = bookclerk_config::task::spawn(async move {
        winner.write_work_rows(&winner_rows, next_stamp).await
    });
    // A separate connection sees fresh pg_stat_activity snapshots. A failed
    // fence lets the winner finish before the older transaction can publish.
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            assert!(
                !task.is_finished(),
                "winner passed the open facet transaction"
            );
            let blocked = old
                .db()
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
                    [holder.into()],
                ))
                .await
                .unwrap();
            if blocked.is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("later refresh blocks on the same work");
    assert_eq!(
        open.execute_raw(pg(&middle.statements[middle.bump_at]))
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    let revision: i64 = open
        .query_one_raw(pg(middle.statements.last().unwrap()))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "revision")
        .unwrap();
    assert_eq!(revision, before + 1);
    open.commit().await.unwrap();
    assert_eq!(task.await.unwrap().unwrap(), 1);
    let obsolete = old
        .execute_host_batch(batch::request("older-unfinished", last.statements))
        .await
        .unwrap();
    assert_eq!(batch::rows_affected(&obsolete, last.bump_at), 0);
    assert_eq!(old.browse_revision().await.unwrap(), before + 2);
    let facets = super::library_work_facets::Entity::find()
        .filter(super::library_work_facets::Column::WorkId.eq(work))
        .all(old.db())
        .await
        .unwrap();
    assert_eq!(
        facets
            .iter()
            .map(|row| row.key.as_str())
            .collect::<Vec<_>>(),
        ["winner"]
    );
}

#[tokio::test]
async fn several_filters_narrow_each_other_and_count_what_they_leave() {
    for profile in Profile::ALL {
        several_filters_narrow_each_other_and_count_what_they_leave_under(profile).await;
    }
}

/// [`several_filters_narrow_each_other_and_count_what_they_leave`] under
/// one profile.
async fn several_filters_narrow_each_other_and_count_what_they_leave_under(profile: Profile) {
    let store = store_under(profile).await;
    let ids = faceted_library(&store).await;
    let mut book = NewBook::minimal("B104", "acct-1", "us", "Piranesi");
    book.authors = Some("Susanna Clarke".into());
    let saved = store.upsert_book(&book).await.unwrap();
    store
        .set_acquire_status(
            &saved.holding_id,
            "acct-1",
            AcquireStatus::Acquired,
            Some("p.m4b"),
            None,
        )
        .await
        .unwrap();
    store.refresh_library_works(&ids).await.unwrap();
    let any = |facet, values: &[&str]| WorkFilter::AnyFacet {
        facet,
        values: values.iter().map(|value| (*value).to_string()).collect(),
    };
    let nothing: Vec<String> = Vec::new();
    for (filter, titles) in [
        // Values of one facet widen it, whichever way each is matched.
        (
            any(WorkFacet::Genre, &["classics", "Dreamlike Houses"]),
            vec!["Dune Messiah", "Piranesi"],
        ),
        (
            any(WorkFacet::Series, &["", "DUNE"]),
            vec!["Children of Dune", "Dune", "Dune Messiah", "Piranesi"],
        ),
        (any(WorkFacet::Author, &[]), vec![]),
        // Facets narrow each other.
        (
            WorkFilter::All(vec![
                any(WorkFacet::Narrator, &["Scott Brick", "Chiwetel Ejiofor"]),
                any(WorkFacet::Genre, &["classics", "fantasy"]),
            ]),
            vec!["Dune Messiah", "Piranesi"],
        ),
        (
            WorkFilter::AnyStatus(vec![AcquireStatus::Acquired, AcquireStatus::Queued]),
            vec!["Piranesi"],
        ),
        (
            WorkFilter::All(vec![
                WorkFilter::AnyFormat(vec![WorkFormat::Audiobook, WorkFormat::Ebook]),
                WorkFilter::Any(vec![
                    any(WorkFacet::Publisher, &["Bloomsbury"]),
                    any(WorkFacet::Genre, &["classics"]),
                ]),
            ]),
            vec!["Dune Messiah", "Piranesi"],
        ),
        (WorkFilter::AnyFormat(vec![WorkFormat::Print]), vec![]),
        (WorkFilter::AnyFormat(vec![]), vec![]),
        (WorkFilter::Any(vec![]), vec![]),
    ] {
        assert_eq!(
            filtered(&store, filter.clone()).await,
            titles,
            "{profile:?}: {filter:?}"
        );
        let count = store
            .library_works_count(&WorkPageQuery {
                filter: Some(filter.clone()),
                limit: 1,
                ..WorkPageQuery::default()
            })
            .await
            .unwrap();
        assert_eq!(
            usize::try_from(count).unwrap(),
            titles.len(),
            "{profile:?}: {filter:?}"
        );
    }
    assert_eq!(
        filtered(&store, WorkFilter::All(vec![])).await.len(),
        4,
        "{profile:?}: no filter lets everything through"
    );

    let counts = async |of: FacetValuesOf| -> Vec<(String, u64)> {
        let mut listed = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = store
                .library_facet_values(of, after.as_deref(), 1, None)
                .await
                .unwrap();
            listed.extend(page.values.into_iter().map(|v| (v.key, v.works)));
            match page.next {
                Some(next) => after = Some(next),
                None => return listed,
            }
        }
    };
    assert_eq!(
        counts(FacetValuesOf::Status).await,
        [("acquired".to_string(), 1), ("not_acquired".to_string(), 3)],
        "{profile:?}"
    );
    assert_eq!(
        counts(FacetValuesOf::Format).await,
        [("audiobook".to_string(), 4)],
        "{profile:?}"
    );

    let names = store.work_row_names(&ids).await.unwrap();
    assert_eq!(
        names[&ids[0]].narrators,
        ["Katherine Kellgren", "Scott Brick"],
        "{profile:?}"
    );
    assert_eq!(names[&ids[0]].sources, ["audible"], "{profile:?}");
    assert_eq!(names[&ids[2]].narrators, nothing, "{profile:?}");
    assert!(store.work_row_names(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_most_filter_values_a_request_may_name_fit_every_bind_budget() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        faceted_library(&store).await;
        let words: Vec<String> = (0..36).map(|n| format!("\"No such label {n}\"")).collect();
        let filters = crate::store::parse_works_filters(&format!(
            r#"{{"genre":[{}],"series":["dune"],"tag":["a"],"progress":["listening","not_started"]}}"#,
            words.join(",")
        ))
        .unwrap();
        assert_eq!(filters.values(), crate::store::MAX_WORKS_FILTER_VALUES);
        let user = store
            .create_user(crate::models::UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        let every = WorkFilter::All(filters.page_filters(Some(user.id)));
        assert!(
            filtered(&store, every.clone()).await.is_empty(),
            "{profile:?}"
        );
        let query = WorkPageQuery {
            filter: Some(every),
            limit: 1,
            ..WorkPageQuery::default()
        };
        assert_eq!(store.library_works_count(&query).await.unwrap(), 0);
    }
}

#[tokio::test]
async fn listening_filters_and_places_follow_every_player() {
    for profile in Profile::ALL {
        listening_filters_and_places_follow_every_player_under(profile).await;
    }
}

/// [`listening_filters_and_places_follow_every_player`] under one profile.
async fn listening_filters_and_places_follow_every_player_under(profile: Profile) {
    use crate::models::UserRole;
    use crate::store::{ListeningStage, NewListeningProgress, UserBookFields, WorkListening};
    use bookclerk_library::{EditionProgressEdit, PlaybackMs};
    let store = store_under(profile).await;
    let ids = faceted_library(&store).await;
    let [messiah, dune, children, piranesi] = <&[String; 4]>::try_from(ids.as_slice()).unwrap();
    let user = async |role, name| {
        let user = store.create_user(role, Some(name), None).await.unwrap();
        store
            .ensure_local_portal_identity(user.id, Some(name))
            .await
            .unwrap();
        user.id
    };
    let ana = user(UserRole::Owner, "Ana").await;
    let ben = user(UserRole::Member, "Ben").await;
    let ms = |value| PlaybackMs::new(value).unwrap();
    // Part way through one here, at the end of another.
    let edition_of = async |work: &str| {
        let detail = store.library_work_detail(work).await.unwrap().unwrap();
        detail.editions[0].id.clone()
    };
    for (work, position) in [(messiah, 60_000), (dune, 600_000)] {
        store
            .set_edition_progress(
                ana,
                &edition_of(work).await,
                Some(work),
                &EditionProgressEdit {
                    position: Some(ms(position)),
                    duration: Some(ms(600_000)),
                    finished: None,
                },
            )
            .await
            .unwrap();
    }
    // Part way through a third in another app, and only opened a fourth.
    let identity = store
        .ensure_local_portal_identity(ana, Some("Ana"))
        .await
        .unwrap();
    let heard = |work: &str, at: f64| NewListeningProgress {
        identity_id: Some(identity.id),
        provider: "audiobookshelf".into(),
        external_user_id: "ana".into(),
        work_id: work.to_string(),
        edition_id: None,
        external_item_id: format!("item-{work}"),
        progress: Some(at / 600.0),
        current_time_seconds: Some(at),
        duration_seconds: Some(600.0),
        is_finished: false,
        last_listened_at: Some(chrono::Utc::now()),
    };
    for (work, at) in [(children, 120.0), (piranesi, 0.0)] {
        store
            .upsert_listening_progress(&heard(work, at))
            .await
            .unwrap();
    }

    let at = |stage: ListeningStage, user| filtered_owned(&store, stage.filter(user));
    assert_eq!(
        at(ListeningStage::Listening, Some(ana)).await,
        ["Children of Dune", "Dune Messiah"],
        "{profile:?}"
    );
    assert_eq!(
        at(ListeningStage::NotStarted, Some(ana)).await,
        ["Piranesi"],
        "{profile:?}: opening a title does not start it"
    );
    assert_eq!(
        at(ListeningStage::Finished, Some(ana)).await,
        ["Dune"],
        "{profile:?}"
    );
    assert_eq!(
        at(ListeningStage::NotFinished, Some(ana)).await.len(),
        3,
        "{profile:?}"
    );
    for nobody in [Some(ben), None] {
        assert!(
            at(ListeningStage::Listening, nobody).await.is_empty(),
            "{profile:?}"
        );
        assert_eq!(
            at(ListeningStage::NotStarted, nobody).await.len(),
            4,
            "{profile:?}"
        );
    }

    let places = store.work_listening(ana, &ids).await.unwrap();
    assert_eq!(
        places[messiah],
        WorkListening {
            is_finished: false,
            is_started: true,
            played_here: true,
            position: Some(ms(60_000)),
            duration: Some(ms(600_000)),
        },
        "{profile:?}"
    );
    assert_eq!(
        places[dune],
        WorkListening {
            is_finished: true,
            is_started: true,
            played_here: true,
            position: None,
            duration: Some(ms(600_000)),
        },
        "{profile:?}"
    );
    assert_eq!(places[children].position, Some(ms(120_000)), "{profile:?}");
    assert!(!places.contains_key(piranesi), "{profile:?}");
    assert!(store.work_listening(ben, &ids).await.unwrap().is_empty());

    // A report without a time counts from when it arrived, so an older one
    // from another account does not take its place.
    let identity = store
        .ensure_local_portal_identity(ben, Some("Ben"))
        .await
        .unwrap();
    for (account, seconds, last_listened_at) in [
        ("ben", 300.0, None),
        (
            "ben-old",
            60.0,
            Some(chrono::Utc::now() - chrono::Duration::days(1)),
        ),
    ] {
        store
            .upsert_listening_progress(&NewListeningProgress {
                identity_id: Some(identity.id),
                external_user_id: account.into(),
                last_listened_at,
                ..heard(piranesi, seconds)
            })
            .await
            .unwrap();
    }
    let places = store.work_listening(ben, &ids).await.unwrap();
    assert_eq!(places[piranesi].position, Some(ms(300_000)), "{profile:?}");

    // Marking a title finished by hand ends it wherever it was played, and
    // its older position no longer shows.
    for work in [children, messiah] {
        store
            .set_user_title_state(
                ana,
                work,
                &UserBookFields {
                    is_finished: Some(true),
                    ..UserBookFields::default()
                },
            )
            .await
            .unwrap();
    }
    assert!(
        at(ListeningStage::Listening, Some(ana)).await.is_empty(),
        "{profile:?}"
    );
    let places = store.work_listening(ana, &ids).await.unwrap();
    let ended = WorkListening {
        is_finished: true,
        is_started: true,
        played_here: false,
        position: None,
        duration: None,
    };
    assert_eq!(places[children], ended, "{profile:?}: heard elsewhere");
    let ended_here = WorkListening {
        played_here: true,
        ..ended
    };
    assert_eq!(places[messiah], ended_here, "{profile:?}");

    // Playing it again, here or there, is listening again.
    store
        .set_edition_progress(
            ana,
            &edition_of(messiah).await,
            Some(messiah),
            &EditionProgressEdit {
                position: Some(ms(0)),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
    store
        .upsert_listening_progress(&heard(children, 240.0))
        .await
        .unwrap();
    assert_eq!(
        at(ListeningStage::Listening, Some(ana)).await,
        ["Children of Dune", "Dune Messiah"],
        "{profile:?}"
    );
    let places = store.work_listening(ana, &ids).await.unwrap();
    assert_eq!(places[children].position, Some(ms(240_000)), "{profile:?}");
    assert_eq!(places[messiah].position, Some(ms(0)), "{profile:?}");
    assert!(places[messiah].is_finished, "{profile:?}");

    // Finishing one in the other app finishes it here, with no mark of its
    // own, until it is marked unfinished.
    store
        .upsert_listening_progress(&NewListeningProgress {
            is_finished: true,
            ..heard(piranesi, 600.0)
        })
        .await
        .unwrap();
    let finished = at(ListeningStage::Finished, Some(ana)).await;
    assert!(finished.contains(&"Piranesi".to_string()), "{profile:?}");
    let open = at(ListeningStage::NotFinished, Some(ana)).await;
    assert!(open.is_empty(), "{profile:?}: {open:?}");
    let places = store.work_listening(ana, &ids).await.unwrap();
    assert!(places[piranesi].is_finished, "{profile:?}");
    assert_eq!(places[piranesi].position, None, "{profile:?}");
    store
        .set_user_title_state(
            ana,
            piranesi,
            &UserBookFields {
                is_finished: Some(false),
                ..UserBookFields::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        at(ListeningStage::NotFinished, Some(ana)).await,
        ["Piranesi"],
        "{profile:?}"
    );
    let places = store.work_listening(ana, &ids).await.unwrap();
    assert!(!places[piranesi].is_finished, "{profile:?}");
    assert!(places[piranesi].is_started, "{profile:?}");

    // Reaching the end in the other app also ends an older place here and
    // one another of its accounts reported, until the title plays again.
    store
        .upsert_listening_progress(&NewListeningProgress {
            external_user_id: "ana-old".into(),
            last_listened_at: Some(chrono::Utc::now() - chrono::Duration::days(1)),
            ..heard(messiah, 30.0)
        })
        .await
        .unwrap();
    store
        .upsert_listening_progress(&NewListeningProgress {
            is_finished: true,
            ..heard(messiah, 600.0)
        })
        .await
        .unwrap();
    assert_eq!(
        at(ListeningStage::Listening, Some(ana)).await,
        ["Children of Dune"],
        "{profile:?}"
    );
    let places = store.work_listening(ana, &ids).await.unwrap();
    assert_eq!(places[messiah].position, None, "{profile:?}");
    assert!(places[messiah].is_finished, "{profile:?}");
    store
        .set_edition_progress(
            ana,
            &edition_of(messiah).await,
            Some(messiah),
            &EditionProgressEdit {
                position: Some(ms(90_000)),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        at(ListeningStage::Listening, Some(ana)).await,
        ["Children of Dune", "Dune Messiah"],
        "{profile:?}"
    );
    let places = store.work_listening(ana, &ids).await.unwrap();
    assert_eq!(places[messiah].position, Some(ms(90_000)), "{profile:?}");
}

/// [`filtered`] over a filter the future owns.
async fn filtered_owned(store: &LibraryStore, filter: WorkFilter) -> Vec<String> {
    filtered(store, filter).await
}

/// A holding only the patron's own branch reported does not open its book
/// against their reading limit, whichever way the page reads what they own;
/// once the library lists it, it does, and a conditional read is told.
#[tokio::test]
async fn a_holding_the_library_never_listed_opens_no_hidden_book() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let user = store
            .create_user(crate::UserRole::Member, Some("Patron"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, None)
            .await
            .unwrap();
        store
            .link_account(identity.id, "audible", "acct-2", "test")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B001", "acct-2", "us", "Dune");
        book.authors = Some("Frank Herbert".into());
        let saved = store.upsert_book(&book).await.unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        store.refresh_library_works(&[work]).await.unwrap();
        let query = WorkPageQuery {
            scope: Some(WorkScope {
                exclude: vec![(WorkFacet::Author, facet_key("Frank Herbert"))],
                owner: Some(user.id),
                ..WorkScope::default()
            }),
            limit: 5,
            ..WorkPageQuery::default()
        };
        let shown = |store: LibraryStore, query: WorkPageQuery| async move {
            let mut pinned = query.clone();
            assert!(store.pin_browse_accounts(&mut pinned).await.unwrap());
            [
                walk_rows(&store, query).await.len(),
                walk_rows(&store, pinned).await.len(),
            ]
        };
        let listed = ["B001".to_string()];
        store
            .mark_holdings_seen(
                "audible",
                "acct-2",
                "p1",
                &listed,
                ScanReporter::MemberBranch,
            )
            .await
            .unwrap();
        assert_eq!(
            shown(store.clone(), query.clone()).await,
            [0, 0],
            "{profile:?}: only their branch says so"
        );

        let before = store.browse_revision().await.unwrap();
        store
            .mark_holdings_seen("audible", "acct-2", "p2", &listed, ScanReporter::Library)
            .await
            .unwrap();
        assert_eq!(
            shown(store.clone(), query.clone()).await,
            [1, 1],
            "{profile:?}"
        );
        let vouched = store.browse_revision().await.unwrap();
        assert!(vouched > before, "{profile:?}: a kept page is stale");

        // Listing it again changes nothing.
        store
            .mark_holdings_seen("audible", "acct-2", "p3", &listed, ScanReporter::Library)
            .await
            .unwrap();
        assert_eq!(
            shown(store.clone(), query.clone()).await,
            [1, 1],
            "{profile:?}"
        );
        assert_eq!(
            store.browse_revision().await.unwrap(),
            vouched,
            "{profile:?}"
        );

        // The branch may have rewritten the listing, so its word takes the
        // library's back.
        store
            .mark_holdings_seen(
                "audible",
                "acct-2",
                "p4",
                &listed,
                ScanReporter::MemberBranch,
            )
            .await
            .unwrap();
        assert_eq!(shown(store.clone(), query).await, [0, 0], "{profile:?}");
    }
}
