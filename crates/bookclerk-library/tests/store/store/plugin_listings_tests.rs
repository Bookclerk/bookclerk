//! What plugins read of the stores' listings through `env.LIBRARY`, under
//! every database profile.

use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    Abridgement, EditionListing, IdentifierScheme, MediaKind, PluginErrorCode, SeriesEntry,
};
use sea_orm::{
    ActiveModelTrait as _, ActiveValue::Set, ColumnTrait as _, EntityTrait as _, ModelTrait as _,
    QueryFilter as _,
};

use crate::entities::{edition_identifiers, editions, holdings, store_listings, works};
use crate::test_support::{sqlite::memory, Profile};
use crate::{AcquireTitle, LibraryStore, NewBook, Reporter};

/// The package the tests give the store's plugin.
fn package_of(plugin_key: &str) -> Option<String> {
    (plugin_key == "audible").then(|| "bookclerk/audible".into())
}

/// A library with one store account.
async fn library(profile: Profile) -> LibraryStore {
    let store = memory(profile).await.into_store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
}

/// Every listing, read `limit` at a time, by title.
async fn listed(store: &LibraryStore, limit: u32) -> Vec<EditionListing> {
    let mut listings = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..40 {
        let page = CheckedPage {
            cursor: cursor.as_deref(),
            limit,
        };
        let page = store.plugin_listings(page, package_of).await.unwrap();
        assert!(page.listings.len() <= usize::try_from(limit).unwrap());
        listings.extend(page.listings);
        cursor = page.cursor;
        if cursor.is_none() {
            listings.sort_by(|a, b| a.title.cmp(&b.title));
            return listings;
        }
    }
    panic!("the walk does not end");
}

/// Changes the stored listing of `book`.
async fn change(
    store: &LibraryStore,
    book: &AcquireTitle,
    with: impl FnOnce(&mut store_listings::ActiveModel),
) {
    let row = store_listings::Entity::find_by_id(book.listing_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut row: store_listings::ActiveModel = row.into();
    with(&mut row);
    row.update(store.db()).await.unwrap();
}

#[tokio::test]
async fn a_listing_says_what_the_store_says_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile).await;
        let mut book = NewBook::minimal("B0SAID0001", "acct", "us", "Tide");
        book.isbn = Some("9780306406157".into());
        book.authors = Some("Martin Luther King, Jr., Ann Author".into());
        book.narrators = Some("Ned Narrator, Nia Narrator".into());
        book.series = Some("Harbor".into());
        book.series_index = Some("2.5".into());
        book.publisher = Some("Tidehouse".into());
        book.length_minutes = Some(754);
        let book = store.upsert_book(&book).await.unwrap();
        change(&store, &book, |row| {
            row.subtitle = Set(Some("A Story".into()));
            row.published_at = Set(Some("2019-05-14".into()));
            row.language = Set(Some("en".into()));
            row.is_abridged = Set(Some(0));
            row.description = Set(Some("Buy it now".into()));
        })
        .await;
        let edition = store
            .edition_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        let work = store.work_of_holding(&book.holding_id).await.unwrap();
        let mut listings = listed(&store, 10).await;
        let listing = listings.remove(0);
        assert!(listings.is_empty(), "{profile:?}");
        let named: Vec<_> = listing
            .identifiers
            .iter()
            .map(|id| (id.scheme, id.value.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                (IdentifierScheme::Asin, "B0SAID0001"),
                (IdentifierScheme::Isbn, "9780306406157"),
            ]
        );
        assert_eq!(
            listing,
            EditionListing {
                work_id: work,
                edition_id: edition,
                identifiers: listing.identifiers.clone(),
                source_package: Some("bookclerk/audible".into()),
                media_kind: MediaKind::Audio,
                title: "Tide".into(),
                subtitle: Some("A Story".into()),
                authors: vec!["Martin Luther King, Jr.".into(), "Ann Author".into()],
                narrators: vec!["Ned Narrator".into(), "Nia Narrator".into()],
                series: vec![SeriesEntry {
                    name: "Harbor".into(),
                    position: Some("2.5".into()),
                    store_series_id: None,
                }],
                publisher: Some("Tidehouse".into()),
                published_at: Some("2019-05-14".into()),
                length_minutes: Some(754),
                language: Some("en".into()),
                abridgement: Abridgement::Unabridged,
            },
            "{profile:?}"
        );
    }
}

/// Gives an edition an identifier, taking it from any other.
async fn name_edition(store: &LibraryStore, edition: &str, scheme: &str, value: &str) {
    edition_identifiers::Entity::delete_many()
        .filter(edition_identifiers::Column::Value.eq(value))
        .exec(store.db())
        .await
        .unwrap();
    edition_identifiers::ActiveModel {
        edition_id: Set(edition.into()),
        scheme: Set(scheme.into()),
        value: Set(value.into()),
        marketplace: Set(if scheme == "asin" { "us" } else { "" }.into()),
        strength: Set("strong".into()),
        strong_key: Set(Some(format!("test:{scheme}:{value}"))),
        vouched: Set(1),
        created_at: Set("2026-12-01T00:00:00Z".into()),
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// What a store says of an edition names it only by what that store can have
/// said: never by an ASIN a lookup found or by another store's ISBN.
#[tokio::test]
async fn a_listing_names_its_edition_only_by_its_own_ids_under_every_profile() {
    let isbn = "9780306406157";
    for profile in Profile::ALL {
        let store = library(profile).await;
        store
            .upsert_account("shop", "acct", "", None, true, "shop")
            .await
            .unwrap();
        let ids = |listings: &[EditionListing], title: &str| -> Vec<String> {
            listings
                .iter()
                .find(|listing| listing.title == title)
                .unwrap()
                .identifiers
                .iter()
                .map(|id| id.value.clone())
                .collect()
        };
        let sold = |product: &str, title: &str| {
            let mut book = NewBook::minimal(product, "acct", "", title);
            book.plugin_key = "shop".into();
            book.source = "shop".into();
            book.asin = None;
            book.isbn = Some(isbn.into());
            book
        };
        // A store that numbers its books names the ISBN it gave.
        let shop = store.upsert_book(&sold("77", "Shop")).await.unwrap();
        let edition = store
            .edition_of_holding(&shop.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ids(&listed(&store, 10).await, "Shop"), [isbn]);
        // A lookup found an ASIN for the edition.
        name_edition(&store, &edition, "asin", "B0GUESSED1").await;
        assert_eq!(ids(&listed(&store, 10).await, "Shop"), [isbn]);
        // Its own number is the store's to say, and a lookup's never is.
        name_edition(&store, &edition, "source_edition", "shop:77").await;
        name_edition(&store, &edition, "openlibrary_edition", "OL7M").await;
        let named = ids(&listed(&store, 10).await, "Shop");
        assert_eq!(named, [isbn, "shop:77"], "{profile:?}");
        edition_identifiers::Entity::delete_many()
            .filter(edition_identifiers::Column::Scheme.eq("source_edition"))
            .exec(store.db())
            .await
            .unwrap();
        // Bought at the other store too, the edition is listed by both, and
        // neither says what the other knows.
        let audible = store
            .upsert_book(&NewBook::minimal("B0TIDE0001", "acct", "us", "Audible"))
            .await
            .unwrap();
        change(&store, &audible, |row| {
            row.edition_id = Set(edition.clone());
        })
        .await;
        name_edition(&store, &edition, "asin", "B0TIDE0001").await;
        let listings = listed(&store, 10).await;
        assert_eq!(listings.len(), 2, "{profile:?}");
        assert_eq!(listings[0].edition_id, listings[1].edition_id);
        assert_eq!(ids(&listings, "Shop"), [isbn]);
        assert_eq!(ids(&listings, "Audible"), ["B0TIDE0001"]);
        // With a second ISBN nobody can tell which one the shop gave.
        let mut other = sold("9781603935470", "Third");
        other.isbn = Some("9781603935470".into());
        let other = store.upsert_book(&other).await.unwrap();
        assert_eq!(ids(&listed(&store, 10).await, "Third"), ["9781603935470"]);
        change(&store, &other, |row| {
            row.edition_id = Set(edition.clone());
        })
        .await;
        name_edition(&store, &edition, "isbn", "9781603935470").await;
        let listings = listed(&store, 10).await;
        assert!(ids(&listings, "Shop").is_empty(), "{profile:?}");
        assert_eq!(ids(&listings, "Third"), ["9781603935470"]);
    }
}

#[tokio::test]
async fn blanks_are_left_out_and_an_abridged_ebook_says_so_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile).await;
        for (asin, title) in [("B0BLANK001", "Blank"), ("B0SHORT001", "Short")] {
            let book = NewBook::minimal(asin, "acct", "us", title);
            let book = store.upsert_book(&book).await.unwrap();
            change(&store, &book, |row| {
                row.publisher = Set(Some("  ".into()));
                row.length_minutes = Set(Some(0));
                row.is_abridged = Set((title == "Short").then_some(1));
            })
            .await;
            if title == "Short" {
                let edition = store.edition_of_holding(&book.holding_id).await.unwrap();
                editions::ActiveModel {
                    id: Set(edition.unwrap()),
                    media_kind: Set("ebook".into()),
                    ..Default::default()
                }
                .update(store.db())
                .await
                .unwrap();
            }
        }
        let listings = listed(&store, 1).await;
        let [blank, short] = listings.as_slice() else {
            panic!("two listings under {profile:?}: {listings:?}");
        };
        assert_eq!((&blank.publisher, blank.length_minutes), (&None, None));
        assert_eq!(blank.abridgement, Abridgement::Unknown);
        assert_eq!(blank.media_kind, MediaKind::Audio);
        assert_eq!(short.abridgement, Abridgement::Abridged);
        assert_eq!(short.media_kind, MediaKind::Ebook);
    }
}

#[tokio::test]
async fn only_books_an_account_holds_are_listed_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile).await;
        let mut books = Vec::new();
        for n in 0..5 {
            let title = format!("Book {n}");
            let book = NewBook::minimal(format!("B0HELD000{n}"), "acct", "us", title);
            books.push(store.upsert_book(&book).await.unwrap());
        }
        // Nobody holds the first, and only a patron the second.
        for holding in [&books[0].holding_id, &books[1].holding_id] {
            holdings::Entity::delete_by_id(holding)
                .exec(store.db())
                .await
                .unwrap();
        }
        let patron = store
            .create_user(crate::models::UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        holdings::ActiveModel {
            id: Set("sams-holding".into()),
            listing_id: Set(books[1].listing_id.clone()),
            holder: Set(format!("patron:{patron}")),
            holder_kind: Set("patron".into()),
            user_id: Set(Some(patron)),
            entitlement: Set("own".into()),
            access: Set("available".into()),
            created_at: Set("2026-12-01T00:00:00Z".into()),
            updated_at: Set("2026-12-01T00:00:00Z".into()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
        // The third is a podcast.
        let podcast = store.work_of_holding(&books[2].holding_id).await.unwrap();
        works::ActiveModel {
            id: Set(podcast.unwrap()),
            kind: Set("podcast".into()),
            ..Default::default()
        }
        .update(store.db())
        .await
        .unwrap();
        for limit in [1, 2, 10] {
            let titles: Vec<String> = listed(&store, limit)
                .await
                .into_iter()
                .map(|listing| listing.title)
                .collect();
            assert_eq!(titles, ["Book 3", "Book 4"], "{profile:?} by {limit}");
        }
    }
}

/// What a patron's own branch says of an account's books is not what a store
/// said, so plugins are told of it only once the library's scan says it too.
#[tokio::test]
async fn what_only_outside_word_says_is_not_listed_under_every_profile() {
    for profile in Profile::ALL {
        let store = library(profile).await;
        let own = store
            .upsert_book(&NewBook::minimal("B0OWNED001", "acct", "us", "Owned"))
            .await
            .unwrap();
        let told = NewBook::minimal("B0TOLD0001", "acct", "us", "Told");
        store
            .upsert_reported_title(&told.clone().into(), Reporter::Outside)
            .await
            .unwrap();
        // An identifier outside word gave the library's own edition.
        let edition = store.edition_of_holding(&own.holding_id).await.unwrap();
        let edition = edition.unwrap();
        name_edition(&store, &edition, "isbn", "9780306406157").await;
        edition_identifiers::Entity::update_many()
            .col_expr(
                edition_identifiers::Column::Vouched,
                sea_orm::sea_query::Expr::value(0),
            )
            .filter(edition_identifiers::Column::Value.eq("9780306406157"))
            .exec(store.db())
            .await
            .unwrap();
        for limit in [1, 10] {
            let listings = listed(&store, limit).await;
            let [listing] = listings.as_slice() else {
                panic!("one listing under {profile:?} by {limit}: {listings:?}");
            };
            assert_eq!(listing.title, "Owned");
            let ids: Vec<&str> = listing
                .identifiers
                .iter()
                .map(|id| id.value.as_str())
                .collect();
            assert_eq!(ids, ["B0OWNED001"], "{profile:?}");
        }
        store.upsert_book(&told).await.unwrap();
        let titles: Vec<String> = listed(&store, 10)
            .await
            .into_iter()
            .map(|listing| listing.title)
            .collect();
        assert_eq!(titles, ["Owned", "Told"], "{profile:?}");
    }
}

#[tokio::test]
async fn an_unknown_cursor_is_refused() {
    let store = library(Profile::ALL[0]).await;
    let page = CheckedPage {
        cursor: Some("nonsense"),
        limit: 1,
    };
    let refused = store.plugin_listings(page, package_of).await.unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::InvalidCursor);
}
