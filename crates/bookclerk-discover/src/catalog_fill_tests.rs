//! A fill lists a store id page by page, pools each page, and stops at the
//! last page, a rate limit or its call budget.

use std::sync::{Arc, Mutex};

use bookclerk_library::{FillTarget, StoreEntityKey, StoreEntityKindKey};
use bookclerk_source::{CatalogHit, ContentSource, EntityKind, EntityPage, EntityQuery};

use super::{fill_target, FillEnd, FillReport};

/// A store that lists one series in pages of two books.
struct Store {
    /// Books of the series, in order.
    books: Vec<CatalogHit>,
    /// Whether it lists series at all.
    lists_series: bool,
    /// When true every listing is refused as a rate limit.
    limited: bool,
    /// A page the store fails with an API error, when set.
    fail_page: Option<u32>,
    /// The pages it was asked for.
    asked: Arc<Mutex<Vec<u32>>>,
    /// Its related list for any product, when it answers related lists.
    related: Option<Vec<CatalogHit>>,
    /// The seeds its related lists were asked with.
    seeds: Arc<Mutex<Vec<bookclerk_source::ExpandSeed>>>,
    /// Its durable plugin key; the alias stays `audible`.
    key: &'static str,
}

#[async_trait::async_trait]
impl ContentSource for Store {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        self.key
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
        Err(bookclerk_source::SourceError::api("unused"))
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
        Err(bookclerk_source::SourceError::api("unused"))
    }

    fn answers_entity_listing(&self, kind: EntityKind) -> bool {
        self.lists_series && kind == EntityKind::Series
    }

    fn answers_related_listing(&self) -> bool {
        self.related.is_some()
    }

    async fn expand_candidates(
        &self,
        seed: &bookclerk_source::ExpandSeed,
        limit: usize,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        self.seeds.lock().unwrap().push(seed.clone());
        if self.limited {
            return Err(bookclerk_source::SourceError::RateLimited(None));
        }
        Ok(self
            .related
            .clone()
            .unwrap_or_default()
            .into_iter()
            .take(limit)
            .collect())
    }

    async fn list_entity(
        &self,
        query: &EntityQuery,
    ) -> bookclerk_source::Result<Option<EntityPage>> {
        self.asked.lock().unwrap().push(query.page);
        if self.limited {
            return Err(bookclerk_source::SourceError::RateLimited(None));
        }
        if self.fail_page == Some(query.page) {
            return Err(bookclerk_source::SourceError::api("store down"));
        }
        if query.store_id != "SERIES1" {
            return Ok(Some(EntityPage::default()));
        }
        let start = usize::try_from(query.page - 1).unwrap() * 2;
        let page: Vec<CatalogHit> = self.books.iter().skip(start).take(2).cloned().collect();
        let more = start + 2 < self.books.len();
        Ok(Some(EntityPage {
            found: true,
            profile: bookclerk_plugin_abi::EntityProfile {
                name: Some("The Expanse".into()),
                description: Some("A blurb.".into()),
                ..Default::default()
            },
            hits: page,
            next_page: more.then_some(query.page + 1),
            total: u32::try_from(self.books.len()).ok(),
        }))
    }
}

/// Book `n` of the series.
fn book(n: usize) -> CatalogHit {
    CatalogHit {
        product_id: format!("B00000000{n}"),
        title: format!("Book {n}"),
        work_kind: bookclerk_source::records::WorkKind::Book,
        expression_kind: bookclerk_source::records::ExpressionKind::Narration,
        media_kind: bookclerk_source::records::MediaKind::Audio,
        ..CatalogHit::default()
    }
}

/// A store listing five books.
fn store(lists_series: bool, limited: bool) -> Store {
    Store {
        books: (1..=5).map(book).collect(),
        lists_series,
        limited,
        fail_page: None,
        asked: Arc::new(Mutex::new(Vec::new())),
        related: None,
        seeds: Arc::new(Mutex::new(Vec::new())),
        key: "audible",
    }
}

/// The audible series id `value`.
fn target(kind: StoreEntityKindKey, value: &str) -> FillTarget {
    FillTarget {
        key: StoreEntityKey {
            kind,
            scheme: "audible".into(),
            marketplace: "us".into(),
            value: value.into(),
        },
        name: Some("The Expanse".into()),
        listing_id: None,
    }
}

#[tokio::test]
async fn a_series_is_listed_to_its_last_page_and_pooled() {
    let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let store = store(true, false);
    let report = fill_target(
        &store,
        &library,
        &target(StoreEntityKindKey::Series, "SERIES1"),
        50,
    )
    .await;
    assert_eq!(report.calls, 3);
    assert_eq!(report.books, 5);
    let FillEnd::Listed(profile) = report.end else {
        panic!("listed: {report:?}");
    };
    assert!(profile.found);
    assert_eq!(profile.name.as_deref(), Some("The Expanse"));
    assert_eq!(profile.book_count, Some(5));
    assert_eq!(*store.asked.lock().unwrap(), [1, 2, 3]);
    let ids: Vec<String> = (1..=5).map(|n| format!("B00000000{n}")).collect();
    let pooled = library
        .pooled_products(
            &ids.iter()
                .map(|id| bookclerk_library::ListedProduct::new("audible", "us", id))
                .collect::<Vec<_>>(),
        )
        .await
        .unwrap();
    assert_eq!(pooled.len(), 5);
}

#[tokio::test]
async fn a_fill_stops_at_its_budget_a_rate_limit_or_an_unlisted_kind() {
    let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let series = target(StoreEntityKindKey::Series, "SERIES1");

    let report = fill_target(&store(true, false), &library, &series, 2).await;
    assert_eq!((report.calls, report.books), (2, 4));
    // A third page remained, so the series is not listed whole.
    assert!(matches!(report.end, FillEnd::Interrupted(_)), "{report:?}");

    let none = fill_target(&store(true, false), &library, &series, 0).await;
    assert_eq!(
        none,
        FillReport {
            calls: 0,
            books: 0,
            end: FillEnd::OutOfCalls
        }
    );

    let limited = fill_target(&store(true, true), &library, &series, 5).await;
    assert_eq!(limited.end, FillEnd::RateLimited);
    assert_eq!(limited.calls, 1);

    let person = target(StoreEntityKindKey::Contributor, "AUTHOR1");
    let unsupported = fill_target(&store(true, false), &library, &person, 5).await;
    assert_eq!(unsupported.end, FillEnd::Unsupported);
    assert_eq!(unsupported.calls, 0);

    let unknown = fill_target(
        &store(true, false),
        &library,
        &target(StoreEntityKindKey::Series, "NOPE"),
        5,
    )
    .await;
    let FillEnd::Listed(profile) = unknown.end else {
        panic!("listed: {unknown:?}");
    };
    assert!(!profile.found);

    // A store failing after pages that were listed counts every call made.
    let mut failing = store(true, false);
    failing.fail_page = Some(2);
    let failed = fill_target(&failing, &library, &series, 5).await;
    assert_eq!(failed.calls, 2);
    assert_eq!(failed.books, 2);
    assert!(matches!(failed.end, FillEnd::Failed(_)), "{failed:?}");
}

/// A held listing's related list is read with a seed naming only its
/// product id, pooled and kept in the store's order; an empty answer keeps
/// the list read before, and a store that does not answer related lists is
/// not asked.
#[tokio::test]
async fn a_related_list_is_pooled_and_kept_in_order() {
    let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let now = chrono::Utc::now();
    let held = library
        .record_catalog_listings(&[crate::pool::catalog_listing("audible", "us", &book(9), now)])
        .await
        .unwrap()
        .ids
        .into_iter()
        .flatten()
        .next()
        .expect("held listing pooled");
    let mut related = target(StoreEntityKindKey::Related, "B000000009");
    related.listing_id = Some(held.clone());

    // Not asked when the store does not answer related lists.
    let plain = store(false, false);
    let report = fill_target(&plain, &library, &related, 5).await;
    assert_eq!((report.calls, report.end), (0, FillEnd::Unsupported));

    let mut answering = store(false, false);
    answering.related = Some(vec![book(3), book(1), book(9)]);
    let report = fill_target(&answering, &library, &related, 5).await;
    assert_eq!(report.calls, 1);
    assert!(matches!(report.end, FillEnd::Listed(_)), "{report:?}");
    let seed = answering.seeds.lock().unwrap()[0].clone();
    assert_eq!(
        (
            seed.source.as_str(),
            seed.product_id.as_str(),
            seed.title.as_str()
        ),
        ("audible", "B000000009", "")
    );
    assert!(seed.authors.is_none() && seed.series.is_none());
    let stored = library
        .listing_relations_from(
            std::slice::from_ref(&held),
            bookclerk_library::RelationKind::Related,
            now - chrono::Duration::seconds(1),
        )
        .await
        .unwrap();
    let ids = stored.get(&held).cloned().unwrap_or_default();
    // The listing itself is not related to itself, and the store's order
    // is kept: book 3 before book 1.
    assert_eq!(ids.len(), 2, "{ids:?}");
    let products: Vec<String> = library
        .catalog_listings(&ids)
        .await
        .unwrap()
        .into_iter()
        .map(|listing| listing.product_id)
        .collect();
    assert_eq!(products, ["B000000003", "B000000001"]);

    // An empty answer keeps what was read before.
    let mut empty = store(false, false);
    empty.related = Some(Vec::new());
    let report = fill_target(&empty, &library, &related, 5).await;
    assert!(matches!(report.end, FillEnd::Listed(_)), "{report:?}");
    let again = library
        .listing_relations_from(
            std::slice::from_ref(&held),
            bookclerk_library::RelationKind::Related,
            now - chrono::Duration::seconds(1),
        )
        .await
        .unwrap();
    assert_eq!(again.get(&held), Some(&ids));

    // No calls left, a rate limit, or a listing the pool lost.
    assert_eq!(
        fill_target(&answering, &library, &related, 0).await.end,
        FillEnd::OutOfCalls
    );
    let mut limited = store(false, true);
    limited.related = Some(vec![book(1)]);
    assert_eq!(
        fill_target(&limited, &library, &related, 5).await.end,
        FillEnd::RateLimited
    );
    let lost = target(StoreEntityKindKey::Related, "B000000009");
    let report = fill_target(&answering, &library, &lost, 5).await;
    assert_eq!((report.calls, report.end), (0, FillEnd::Retired));

    // An answer that names only the listing itself keeps the list too.
    let mut only_self = store(false, false);
    only_self.related = Some(vec![book(9)]);
    let report = fill_target(&only_self, &library, &related, 5).await;
    assert!(matches!(report.end, FillEnd::Listed(_)), "{report:?}");
    let kept = library
        .listing_relations_from(
            std::slice::from_ref(&held),
            bookclerk_library::RelationKind::Related,
            now - chrono::Duration::seconds(1),
        )
        .await
        .unwrap();
    assert_eq!(kept.get(&held), Some(&ids));

    // A store whose durable key differs from its alias still recognizes
    // the seed as its own: the seed names the alias.
    let mut keyed = store(false, false);
    keyed.key = "github.com/example/audible";
    keyed.related = Some(vec![book(4)]);
    let report = fill_target(&keyed, &library, &related, 5).await;
    assert!(matches!(report.end, FillEnd::Listed(_)), "{report:?}");
    assert_eq!(keyed.seeds.lock().unwrap()[0].source, "audible");
}
