//! What a visitor opens first: the authors and series of the seeded books
//! carry their stores' text and pictures, and the covers of the shelves the
//! visitor lands on are baked ahead of the rest.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookclerk_demo_seed::pages::{fill_pages, FillPagesReport};
use bookclerk_demo_seed::{covers, seed, seed_visitor, SeedStart, StoreRecords, VisitorSeeded};
use bookclerk_library::entities::{
    contributor_identifiers, contributors, store_entities, store_listings,
};
use bookclerk_library::{DiscoverSubject, LibraryStore, SeedScope, StoreEntityKindKey};
use bookclerk_source::records::{self, CreditRole, IdentifierScheme};
use bookclerk_source::{
    CatalogHit, ContentSource, EntityKind, EntityPage, EntityQuery, SourceError,
};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};

/// PluginKey the test's Audible is enrolled under.
const AUDIBLE_KEY: &str = "path:file:///opt/bookclerk/storefronts/audible#audible";

/// Audible's id of Andy Weir, as the records carry it.
const WEIR: &str = "B00G0WYW92";

/// A store that has a page for each author but one, and fails on series.
struct Audible {
    /// The ids it was asked about, with the page.
    asked: Mutex<Vec<(String, u32)>>,
}

#[async_trait::async_trait]
impl ContentSource for Audible {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        AUDIBLE_KEY
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Password
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "fake",
            name: "Fake",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#000000",
            icon_url: "",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        Err(SourceError::api("unused"))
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
        Ok(bookclerk_source::ScanSummary::default())
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(SourceError::api("unused"))
    }

    fn answers_entity_listing(&self, _kind: EntityKind) -> bool {
        true
    }

    async fn list_entity(
        &self,
        query: &EntityQuery,
    ) -> bookclerk_source::Result<Option<EntityPage>> {
        self.asked
            .lock()
            .unwrap()
            .push((query.store_id.clone(), query.page));
        if query.kind == EntityKind::Series {
            return Err(SourceError::api("store down"));
        }
        let mut page = EntityPage {
            found: true,
            hits: vec![record("B0ARTEMIS1", "Artemis", "Andy Weir", WEIR)],
            // More books than the one page the bake reads.
            next_page: Some(query.page + 1),
            ..EntityPage::default()
        };
        page.profile.description = Some(format!("About {}.", query.store_id));
        page.profile.image_url = Some(format!("https://img.example/{}.jpg", query.store_id));
        Ok(Some(page))
    }
}

/// A store record of `title` that names its author by the store's own id.
fn record(product_id: &str, title: &str, author: &str, author_id: &str) -> CatalogHit {
    let mut credits = records::credits_from_display(Some(author), CreditRole::Author);
    credits[0].store_contributor_id = Some(author_id.into());
    CatalogHit {
        product_id: product_id.into(),
        work_kind: records::WorkKind::Book,
        expression_kind: records::ExpressionKind::Narration,
        media_kind: records::MediaKind::Audio,
        title: title.into(),
        credits,
        identifiers: records::identifier(IdentifierScheme::Asin, product_id, None)
            .into_iter()
            .collect(),
        cover_url: Some(format!("https://img.example/{product_id}.jpg")),
        ..CatalogHit::default()
    }
}

/// A fresh library in `dir`, schema applied, seeded with Audible alone and
/// records of three titles.
async fn seeded(dir: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.join("library.db"))
        .await
        .expect("open sqlite file");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    let mut series = record(
        "B0CQ3759C3",
        "Wind and Truth",
        "Brandon Sanderson",
        "B001IGFHW6",
    );
    series.series_entries = records::series_entries(Some("The Stormlight Archive"), Some("5"));
    series.series_entries[0].store_series_id = Some("B006K1RP8I".into());
    let records: StoreRecords = [
        (
            "demo-project-hail-mary",
            record("B08G9PRS1K", "Project Hail Mary", "Andy Weir", WEIR),
        ),
        (
            "demo-the-martian",
            record("B082BHJMFF", "The Martian", "Andy Weir", WEIR),
        ),
        ("demo-wish-wind-and-truth", series),
    ]
    .into_iter()
    .collect();
    let keys = BTreeMap::from([("audible", AUDIBLE_KEY.to_string())]);
    seed(
        &store,
        SeedStart::Fresh,
        "library",
        &keys,
        &records,
        chrono::Utc::now(),
    )
    .await
    .expect("seed");
    store
}

#[tokio::test]
async fn authors_of_the_seeded_books_get_their_biography_and_picture() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path()).await;

    // Both of the author's books name one person, known by the store's id.
    let weirs = contributors::Entity::find()
        .filter(contributors::Column::Name.eq("Andy Weir"))
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(weirs.len(), 1, "{weirs:?}");
    let ids = contributor_identifiers::Entity::find()
        .filter(contributor_identifiers::Column::ContributorId.eq(&weirs[0].id))
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(ids.len(), 1, "{ids:?}");
    assert_eq!(
        (ids[0].scheme.as_str(), ids[0].value.as_str()),
        (AUDIBLE_KEY, WEIR)
    );

    let audible = Arc::new(Audible {
        asked: Mutex::new(Vec::new()),
    });
    let sources: Vec<Arc<dyn ContentSource>> = vec![audible.clone()];
    let report = fill_pages(&store, &sources, Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(
        report,
        FillPagesReport {
            filled: 2,
            pictures: 2,
            left: 1,
        },
        "both authors, and not the series the store failed on"
    );
    let mut asked = audible.asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(
        asked,
        [
            (WEIR.to_string(), 1),
            ("B001IGFHW6".to_string(), 1),
            ("B006K1RP8I".to_string(), 1),
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>(),
        "one page each"
    );
    let weir = store_entities::Entity::find()
        .filter(store_entities::Column::Value.eq(WEIR))
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(weir.kind, StoreEntityKindKey::Contributor.as_str());
    assert_eq!(weir.description, Some(format!("About {WEIR}.")));
    // The first page's books are pooled, and their author's page is not due
    // again, so bookclerkd does not list the rest.
    assert_eq!(
        store_listings::Entity::find()
            .filter(store_listings::Column::ProductId.eq("B0ARTEMIS1"))
            .count(store.db())
            .await
            .unwrap(),
        1
    );
    let due = store
        .due_store_entities(
            AUDIBLE_KEY,
            &[StoreEntityKindKey::Contributor, StoreEntityKindKey::Series],
            chrono::Utc::now() - chrono::Duration::days(1),
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        due.iter().map(|t| t.key.value.as_str()).collect::<Vec<_>>(),
        ["B006K1RP8I"]
    );
}

#[tokio::test]
async fn pages_out_of_time_are_left_for_the_container() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path()).await;
    /// A store that never answers.
    struct Stuck(Audible);
    #[async_trait::async_trait]
    impl ContentSource for Stuck {
        fn id(&self) -> &str {
            self.0.id()
        }
        fn plugin_key(&self) -> &str {
            self.0.plugin_key()
        }
        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            self.0.portal_auth_mode()
        }
        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            self.0.portal_brand()
        }
        async fn login(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            self.0.login(scope, opts).await
        }
        async fn list_accounts(
            &self,
            scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            self.0.list_accounts(scope).await
        }
        async fn scan(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            self.0.scan(scope, opts).await
        }
        async fn fetch_title(
            &self,
            scope: &bookclerk_library::SourceScope,
            account_id: &str,
            title_id: &str,
            opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            self.0.fetch_title(scope, account_id, title_id, opts).await
        }
        fn answers_entity_listing(&self, _kind: EntityKind) -> bool {
            true
        }
        async fn list_entity(
            &self,
            _query: &EntityQuery,
        ) -> bookclerk_source::Result<Option<EntityPage>> {
            std::future::pending().await
        }
    }
    let sources: Vec<Arc<dyn ContentSource>> = vec![Arc::new(Stuck(Audible {
        asked: Mutex::new(Vec::new()),
    }))];
    let report = fill_pages(&store, &sources, Duration::from_millis(50))
        .await
        .unwrap();
    assert_eq!(
        report,
        FillPagesReport {
            left: 3,
            ..FillPagesReport::default()
        }
    );
}

/// Stores a feed for the visitor `user_id` whose shelves show the given
/// covers.
async fn store_shelves(store: &LibraryStore, user_id: i64, shelves: &[Vec<String>]) {
    let mut cards = Vec::new();
    let mut rows = Vec::new();
    for (index, covers) in shelves.iter().enumerate() {
        let first = cards.len();
        for cover in covers {
            let card = bookclerk_discover::Recommendation {
                title: cover.clone(),
                cover_url: Some(cover.clone()),
                ..Default::default()
            };
            cards.push(serde_json::to_value(card).unwrap());
        }
        rows.push(serde_json::json!({
            "id": format!("author:{index}"),
            "title": "A shelf",
            "subtitle": null,
            "refs": (first..cards.len()).collect::<Vec<_>>(),
        }));
    }
    let feed = serde_json::json!({
        "format": bookclerk_discover::STORED_FEED_FORMAT,
        "feed": { "shelves": rows },
        "cards": cards,
    });
    store
        .put_discover_feed(
            &DiscoverSubject::User(user_id),
            &feed.to_string(),
            SeedScope::Own,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn the_shelves_a_visitor_lands_on_are_baked_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path()).await;
    let password = format!("{:032x}", rand::random::<u128>());
    let VisitorSeeded::Wrote { user_id } = seed_visitor(&store, &password).await.unwrap() else {
        panic!("a library without an Owner gets the visitor");
    };
    let mut after = None;
    while let Some(next) = store
        .rebuild_library_index_page(after.as_deref())
        .await
        .unwrap()
    {
        after = Some(next);
    }
    let sources: Vec<Arc<dyn ContentSource>> = vec![Arc::new(Audible {
        asked: Mutex::new(Vec::new()),
    })];
    fill_pages(&store, &sources, Duration::from_secs(60))
        .await
        .unwrap();
    let cover = |shelf: &str, n: usize| format!("https://img.example/{shelf}-{n:02}.jpg");
    let shelf = |name: &str| (0..14).map(|n| cover(name, n)).collect::<Vec<_>>();
    store_shelves(&store, user_id, &[shelf("one"), shelf("two")]).await;

    let urls = covers::cover_urls(&store).await.unwrap();
    let place = |url: &str| {
        urls.iter()
            .position(|u| u == url)
            .unwrap_or_else(|| panic!("{url} is listed: {urls:?}"))
    };
    let expected: Vec<String> = ["one", "two"]
        .iter()
        .flat_map(|name| (0..12).map(|n| cover(name, n)))
        .collect();
    assert_eq!(urls[..24], expected[..], "the rows' first cards lead");
    let held = place("https://img.example/B08G9PRS1K.jpg");
    let wished = place("https://img.example/B0CQ3759C3.jpg");
    let author = place(&format!("https://img.example/{WEIR}.jpg"));
    let rest = place(&cover("one", 12));
    assert!(
        24 <= held && held < wished && wished < author && author < rest,
        "{urls:?}"
    );
    assert!(place(&cover("two", 13)) > rest);
}
