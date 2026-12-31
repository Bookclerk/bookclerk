//! Tests for the price watch: who is told of which price, and how often.

use std::sync::{Arc, Mutex};

use bookclerk_control_plane::{
    set_member_control_overrides, set_patron_scope, ControlOverrides, PatronScope, RuleEffect,
    ScopeField, ScopeRule,
};
use bookclerk_library::notifications::PatronChoice;
use bookclerk_library::{
    CatalogListing, ChangeOrigin, ListingDetail, ListingOffer, NewTitleRequest,
    NewTitleRequestSource, OfferAudience, OfferTerms, SeedScope, TargetPrice, UserRole, WishWork,
};
use bookclerk_source::{
    ContentSource, PurchaseHintOpts, SourceError, SourcePurchaseHint, SourceRegistry,
};

use super::*;

/// A store that asks one price for everything it sells.
struct Shop {
    /// Its id; each test has its own, as answers are remembered by it.
    id: &'static str,
    /// The products it was asked about.
    asked: Arc<Mutex<Vec<String>>>,
    /// What it asks, in cents.
    cents: i64,
    /// The product it names for a book it is asked about without one.
    finds: Option<&'static str>,
    /// Whether it answers a title search with the records it found, as most
    /// stores do, rather than with one pick.
    lists: bool,
    /// Who may see no more prices once it is asked, and where.
    revokes: Revoked,
}

/// A patron who is to lose the sight of prices, and their library.
type Revoked = Arc<Mutex<Option<(LibraryStore, i64)>>>;

#[async_trait::async_trait]
impl ContentSource for Shop {
    fn id(&self) -> &str {
        self.id
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Password
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "shop",
            name: "Shop",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        Err(SourceError::api("not in this test"))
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
        Err(SourceError::api("not in this test"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(SourceError::api("not in this test"))
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CatalogHit>> {
        Ok(Some(bookclerk_source::CatalogHit {
            product_id: product_id.into(),
            title: format!("Book {product_id}"),
            price_cents: Some(self.cents),
            currency: Some("USD".into()),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..Default::default()
        }))
    }

    async fn purchase_hint_answers(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<bookclerk_source::PricedAnswer>> {
        let mut answers = Vec::new();
        for (opts, hint) in opts.iter().zip(self.purchase_hints(opts).await?) {
            let mut answer = bookclerk_source::PricedAnswer::from(hint);
            if let Some(hint) = answer.hint.clone().filter(|_| self.lists) {
                let title = opts.title.clone().unwrap_or_default();
                let author = opts.authors.as_deref().unwrap_or_default();
                let role = bookclerk_source::records::CreditRole::Author;
                let record = bookclerk_source::CatalogHit {
                    product_id: hint.product_id.clone(),
                    title,
                    work_kind: bookclerk_source::records::WorkKind::Book,
                    expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                    media_kind: bookclerk_source::records::MediaKind::Audio,
                    credits: bookclerk_source::records::credit(author, role)
                        .into_iter()
                        .collect(),
                    ..Default::default()
                };
                answer.records = vec![bookclerk_source::PricedListing { record, hint }];
            }
            answers.push(answer);
        }
        Ok(answers)
    }

    async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        let named = opts.product_id.clone();
        let Some(product) = named.or(self.finds.map(str::to_owned)) else {
            return Ok(None);
        };
        self.asked.lock().unwrap().push(product.clone());
        let revoked = self.revokes.lock().unwrap().take();
        if let Some((library, patron)) = revoked {
            hide_prices(&library, patron).await;
        }
        Ok(Some(SourcePurchaseHint {
            product_id: product,
            title: opts.title.clone(),
            price_cents: Some(self.cents),
            currency: Some("USD".into()),
            ..SourcePurchaseHint::default()
        }))
    }
}

/// A library with one store that sells everything for `cents`.
struct World {
    /// The daemon.
    state: Arc<AppState>,
    /// Its library.
    library: LibraryStore,
    /// The store's id.
    shop: &'static str,
    /// The products the store was asked about.
    asked: Arc<Mutex<Vec<String>>>,
    /// Who may see no more prices once the store is asked.
    revokes: Revoked,
    /// The daemon's files, removed with it.
    _files: tempfile::TempDir,
}

impl World {
    /// A library whose store `shop` asks `cents` for everything.
    async fn new(shop: &'static str, cents: i64) -> Self {
        Self::finding(shop, cents, None, false).await
    }

    /// [`Self::new`], whose store names `finds` for a book it is asked about
    /// without a product; with `lists`, among the records of a title search.
    async fn finding(
        shop: &'static str,
        cents: i64,
        finds: Option<&'static str>,
        lists: bool,
    ) -> Self {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let revokes = Revoked::default();
        let mut registry = SourceRegistry::new();
        registry.register(Arc::new(Shop {
            id: shop,
            asked: asked.clone(),
            cents,
            finds,
            lists,
            revokes: revokes.clone(),
        }));
        *state.sources.write().await = registry;
        Self {
            state,
            library,
            shop,
            asked,
            revokes,
            _files: files,
        }
    }

    /// Lists the book `product`, by `author`, at $14.99 since three days
    /// ago. Returns its work.
    async fn listed(&self, product: &str, author: &str) -> String {
        let draft = bookclerk_resolve::ListingDraft {
            plugin_key: self.shop.into(),
            marketplace: Some("us".into()),
            product_id: product.into(),
            work_kind: Some(bookclerk_resolve::WorkKind::Book),
            expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
            media_kind: Some(bookclerk_resolve::MediaKind::Audio),
            title: format!("Book {product}"),
            credits: vec![(author.into(), bookclerk_resolve::CreditRole::Author, None)],
            ..bookclerk_resolve::ListingDraft::default()
        };
        let recorded = self
            .library
            .record_catalog_listings(&[CatalogListing {
                draft,
                detail: ListingDetail {
                    authors: Some(author.into()),
                    ..ListingDetail::default()
                },
                offers: vec![offer(1_499, 72)],
            }])
            .await
            .unwrap();
        let ids: Vec<String> = recorded.ids.into_iter().flatten().collect();
        self.library.catalog_listings(&ids).await.unwrap()[0]
            .work_id
            .clone()
            .unwrap()
    }

    /// Records that the store asks `cents` for `product` now.
    async fn priced(&self, product: &str, cents: i64) {
        let listed = bookclerk_library::ListedProduct::new(self.shop, "us", product);
        self.library
            .record_product_offers(&[(listed, offer(cents, 0))])
            .await
            .unwrap();
    }

    /// A patron named `name`, and the identity their wishes are under.
    async fn patron(&self, name: &str) -> (i64, i64) {
        let user = self
            .library
            .create_user(UserRole::Member, Some(name), None)
            .await
            .unwrap();
        let identity = self
            .library
            .link_portal_identity_to_user("test", name, user.id, Some(name))
            .await
            .unwrap();
        (user.id, identity.id)
    }

    /// A wish of `identity` for the listed book `product`, made two days ago.
    async fn wish(&self, identity: Option<i64>, product: &str, work: &str) -> TitleRequestRecord {
        let wish = self
            .library
            .create_title_request_for(
                &NewTitleRequest {
                    uuid: None,
                    identity_id: identity,
                    title: format!("Book {product}"),
                    authors: None,
                    asin: None,
                    isbn: None,
                    notes: None,
                    status: RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                },
                Some(&WishWork {
                    work_id: work.into(),
                    edition_id: None,
                }),
                ChangeOrigin::Import,
            )
            .await
            .unwrap();
        self.library
            .upsert_title_request_sources(
                wish.id,
                &[NewTitleRequestSource {
                    source: self.shop.into(),
                    product_id: product.into(),
                    ..NewTitleRequestSource::default()
                }],
            )
            .await
            .unwrap();
        let made = (Utc::now() - chrono::Duration::days(2)).to_rfc3339();
        sea_orm::ConnectionTrait::execute_unprepared(
            self.library.connection(),
            &format!(
                "UPDATE title_requests SET created_at = '{made}' WHERE uuid = '{}'",
                wish.uuid
            ),
        )
        .await
        .unwrap();
        wish
    }

    /// Sets the price in cents `wish` waits for.
    async fn wait_for(&self, wish: &TitleRequestRecord, price_cents: i64) {
        let currency = "USD".into();
        let target = TargetPrice {
            price_cents,
            currency,
        };
        self.library
            .set_wish_target_price(&wish.uuid, Some(&target))
            .await
            .unwrap();
    }

    /// Stores recommendations of the listed books for `patron`.
    async fn recommend(&self, patron: i64, books: &[(&str, &str)]) {
        let cards: Vec<serde_json::Value> = books
            .iter()
            .map(|(product, work)| {
                serde_json::to_value(bookclerk_discover::Recommendation {
                    work_id: Some((*work).into()),
                    title: format!("Book {product}"),
                    work_key: format!("soft:{product}"),
                    candidate_source: Some(self.shop.into()),
                    candidate_product_id: Some((*product).into()),
                    ..Default::default()
                })
                .unwrap()
            })
            .collect();
        let refs: Vec<usize> = (0..cards.len()).collect();
        let feed = serde_json::json!({
            "format": bookclerk_discover::STORED_FEED_FORMAT,
            "feed": { "shelves": [{ "id": "for_you", "title": "For you", "refs": refs }] },
            "cards": cards,
        });
        let subject = DiscoverSubject::User(patron);
        self.library
            .put_discover_feed(&subject, &feed.to_string(), SeedScope::Own, None)
            .await
            .unwrap();
    }

    /// Whether `patron` asks for sales of recommended books.
    async fn ask_for_recommended(&self, patron: i64, enabled: bool) {
        self.library
            .set_patron_choice(
                patron,
                &PatronChoice {
                    notification_type: RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE.into(),
                    enabled,
                    destination_ids: Vec::new(),
                },
            )
            .await
            .unwrap();
    }

    /// Runs the job and returns the title and text of every notice `patron`
    /// has, oldest first.
    async fn told(&self, patron: i64) -> Vec<(String, String)> {
        run_price_watch(&self.state, None).await.unwrap();
        let mut told: Vec<(String, String)> = self
            .library
            .inbox(patron, None, 50)
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|entry| {
                let notice = entry.notification.notification;
                (notice.title, notice.text)
            })
            .collect();
        told.reverse();
        told
    }
}

/// Lets `patron` see no prices.
async fn hide_prices(library: &LibraryStore, patron: i64) {
    let overrides = ControlOverrides {
        see_prices: Some(false),
        ..ControlOverrides::default()
    };
    set_member_control_overrides(library, patron, overrides)
        .await
        .unwrap();
}

/// Everyone's price of `cents`, quoted `hours` ago.
fn offer(cents: i64, hours: i64) -> ListingOffer {
    ListingOffer {
        audience: OfferAudience::NonMember,
        price_cents: Some(cents),
        price_label: None,
        currency: Some("USD".into()),
        terms: OfferTerms::default(),
        observed_at: Utc::now() - chrono::Duration::hours(hours),
    }
}

/// The notice titles of `told`.
fn titles(told: &[(String, String)]) -> Vec<&str> {
    told.iter().map(|(title, _)| title.as_str()).collect()
}

#[tokio::test]
async fn a_wished_book_on_sale_is_told_once() {
    let world = World::new("watchshop-a", 499).await;
    let work = world.listed("A1", "Ann").await;
    let (patron, identity) = world.patron("Reader").await;
    world.wish(Some(identity), "A1", &work).await;
    // The operator's wish belongs to nobody who could be told.
    let other = world.listed("A2", "Ann").await;
    world.wish(None, "A2", &other).await;

    assert!(sweep_price_watch(&world.state).await.unwrap());
    let told = world.told(patron).await;
    assert_eq!(titles(&told), ["On sale: Book A1"]);
    assert_eq!(told[0].1, "$4.99 at Watchshop-a, usually $14.99.");
    assert_eq!(*world.asked.lock().unwrap(), ["A1"]);
    // Told already, and the store is not due.
    assert_eq!(world.told(patron).await.len(), 1);
    assert_eq!(world.asked.lock().unwrap().len(), 1);

    // Lower still is news; the same again after the usual price is not,
    // within a week.
    world.priced("A1", 199).await;
    assert_eq!(world.told(patron).await.len(), 2);
    world.priced("A1", 1_499).await;
    assert_eq!(world.told(patron).await.len(), 2);
    let listed = BTreeSet::from([ListedProduct::new("watchshop-a", "us", "A1")]);
    let alerts = world.library.price_alerts(patron, &listed).await.unwrap();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].ended_at.is_some());
    world.priced("A1", 199).await;
    assert_eq!(world.told(patron).await.len(), 2);
}

#[tokio::test]
async fn only_books_a_patron_may_see_and_lacks_are_watched() {
    let world = World::new("watchshop-b", 499).await;
    let hidden = world.listed("B1", "Hidden Author").await;
    let shown = world.listed("B2", "Ann").await;
    let mut readers = Vec::new();
    for name in ["Limited", "Priceless", "Blocked"] {
        let (user, identity) = world.patron(name).await;
        world.wish(Some(identity), "B1", &hidden).await;
        world.wish(Some(identity), "B2", &shown).await;
        readers.push(user);
    }
    set_patron_scope(
        &world.library,
        readers[0],
        Some(PatronScope {
            rules: vec![ScopeRule {
                effect: RuleEffect::Exclude,
                field: ScopeField::Author,
                value: "Hidden Author".into(),
            }],
            explicit: Default::default(),
        }),
    )
    .await
    .unwrap();
    hide_prices(&world.library, readers[1]).await;
    world
        .library
        .set_user_status(readers[2], UserStatus::Disabled)
        .await
        .unwrap();
    assert_eq!(titles(&world.told(readers[0]).await), ["On sale: Book B2"]);
    for other in &readers[1..] {
        assert!(world.told(*other).await.is_empty());
    }
}

#[tokio::test]
async fn a_price_waited_for_is_told_without_a_sale() {
    let world = World::new("watchshop-c", 1_499).await;
    let work = world.listed("C1", "Ann").await;
    let (patron, identity) = world.patron("Reader").await;
    let wish = world.wish(Some(identity), "C1", &work).await;
    assert!(world.told(patron).await.is_empty());
    world.wait_for(&wish, 1_500).await;
    let told = world.told(patron).await;
    assert_eq!(titles(&told), ["At your price: Book C1"]);
    assert_eq!(told[0].1, "$14.99 at Watchshop-c.");
}

/// A price the patron began to wait for after a cheaper sale is told all the
/// same, once.
#[tokio::test]
async fn a_price_waited_for_after_a_cheaper_sale_is_told() {
    let world = World::new("watchshop-g", 499).await;
    let work = world.listed("G1", "Ann").await;
    let (patron, identity) = world.patron("Reader").await;
    let wish = world.wish(Some(identity), "G1", &work).await;
    assert_eq!(titles(&world.told(patron).await), ["On sale: Book G1"]);
    world.priced("G1", 800).await;
    assert_eq!(world.told(patron).await.len(), 1, "a smaller discount");
    world.wait_for(&wish, 800).await;
    let told = world.told(patron).await;
    assert_eq!(titles(&told)[1..], ["At your price: Book G1"]);
    assert_eq!(world.told(patron).await.len(), 2);
}

/// A book no store sold when it was wished for is priced, and told of, once
/// a store names a product for it.
///
/// A store that lists what a title search found is no different: the wish's
/// own work says which of the records is the book.
#[tokio::test]
async fn a_book_a_store_began_to_sell_is_told() {
    for (shop, lists) in [("watchshop-h", false), ("watchshop-j", true)] {
        began_to_sell(shop, lists).await;
    }
}

/// [`a_book_a_store_began_to_sell_is_told`] at one store.
async fn began_to_sell(shop: &'static str, lists: bool) {
    let world = World::finding(shop, 499, Some("H1"), lists).await;
    let (patron, identity) = world.patron("Reader").await;
    let wish = world
        .library
        .create_title_request_for(
            &NewTitleRequest {
                uuid: None,
                identity_id: Some(identity),
                title: "Book H1".into(),
                authors: Some("Ann".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            },
            None,
            ChangeOrigin::Import,
        )
        .await
        .unwrap();
    world.wait_for(&wish, 500).await;
    // A page of cards that asked first could not tell which record it is, and
    // that answer is not the wish's.
    let registry = world.state.sources.read().await.clone();
    let page = PurchaseHintsQuery {
        title: "Book H1".into(),
        authors: Some("Ann".into()),
        ..PurchaseHintsQuery::default()
    };
    let wait = bookclerk_discover::StoreWait::AllStores;
    let shown =
        bookclerk_discover::resolve_purchase_hints(&registry, Some(&world.library), &page, wait)
            .await
            .unwrap();
    assert_eq!(shown.hints.is_empty(), lists, "{shop}");
    let told = world.told(patron).await;
    assert_eq!(titles(&told), ["At your price: Book H1"], "{shop}");
    // The page listed the record with its price, which is of the wish's work.
    let asked = world.asked.lock().unwrap().len();
    assert_eq!(asked, if lists { 1 } else { 2 }, "{shop}");
    // The Wishlist shows it too.
    let wishes = world.library.list_wishlist(Some(identity)).await.unwrap();
    let sales = wish_sales(&world.state, &world.library, &wishes, &[])
        .await
        .unwrap();
    assert_eq!(sales[&wish.uuid].price_cents, 499);
}

/// What a wish says about which recording it is for.
#[tokio::test]
async fn a_wish_is_known_as_what_it_names() {
    let world = World::new("watchshop-k", 499).await;
    let work = world.listed("K1", "Ann").await;
    let (_, identity) = world.patron("Reader").await;
    world.wish(Some(identity), "K1", &work).await;
    let wishes = world.library.list_wishlist(Some(identity)).await.unwrap();
    let named = &wishes[0];
    let known = |edition: Option<&str>| {
        Some(WatchedWork {
            work_id: work.clone(),
            edition_id: edition.map(str::to_owned),
        })
    };
    assert_eq!(known_as(named), None, "its product says it");
    let placed = TitleRequestRecord {
        edition_id: Some("e".into()),
        ..named.clone()
    };
    assert_eq!(known_as(&placed), known(Some("e")));
    let titled = TitleRequestRecord {
        sources: Vec::new(),
        ..placed.clone()
    };
    assert_eq!(known_as(&titled), known(None), "any recording");
    let coded = TitleRequestRecord {
        isbn: Some("9780441478125".into()),
        ..titled.clone()
    };
    assert_eq!(known_as(&coded), known(Some("e")));
    let unplaced = TitleRequestRecord {
        edition_id: None,
        named_as: serde_json::from_value(serde_json::json!([{ "asin": "B00EMMA123" }])).unwrap(),
        ..titled
    };
    assert_eq!(known_as(&unplaced), None, "nobody knows which yet");
}

/// Two patrons wish for two recordings nobody placed yet: each is priced.
#[tokio::test]
async fn two_recordings_of_a_work_are_both_asked_about() {
    let world = World::new("watchshop-i", 499).await;
    let work = world.listed("I1", "Ann").await;
    world.listed("I2", "Ann").await;
    for (name, product) in [("One", "I1"), ("Two", "I2")] {
        let (_, identity) = world.patron(name).await;
        world.wish(Some(identity), product, &work).await;
    }
    run_price_watch(&world.state, None).await.unwrap();
    let mut asked = world.asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, ["I1", "I2"]);
}

#[tokio::test]
async fn recommended_books_are_told_to_who_asked_once_a_day() {
    let world = World::new("watchshop-d", 499).await;
    let one = world.listed("D1", "Ann").await;
    let two = world.listed("D2", "Ann").await;
    let hidden = world.listed("D3", "Hidden Author").await;
    let wished = world.listed("D4", "Ann").await;
    let (patron, identity) = world.patron("Reader").await;
    set_patron_scope(
        &world.library,
        patron,
        Some(PatronScope {
            rules: vec![ScopeRule {
                effect: RuleEffect::Exclude,
                field: ScopeField::Author,
                value: "Hidden Author".into(),
            }],
            explicit: Default::default(),
        }),
    )
    .await
    .unwrap();
    world.wish(Some(identity), "D4", &wished).await;
    let books = [
        ("D1", one.as_str()),
        ("D2", &two),
        ("D3", &hidden),
        ("D4", &wished),
    ];
    world.recommend(patron, &books[..1]).await;
    assert_eq!(titles(&world.told(patron).await), ["On sale: Book D4"]);

    world.ask_for_recommended(patron, true).await;
    let told = world.told(patron).await;
    assert_eq!(titles(&told)[1..], ["Recommended and on sale: Book D1"]);
    // Another one the same day waits for tomorrow's notice.
    world.recommend(patron, &books).await;
    assert_eq!(world.told(patron).await.len(), 2);
    let asked = world.asked.lock().unwrap().clone();
    assert_eq!(asked, ["D4", "D1", "D2"], "neither hidden nor asked twice");

    world.ask_for_recommended(patron, false).await;
    let patrons = watched_books(&world.state, &world.library, Utc::now())
        .await
        .unwrap();
    assert_eq!(patrons[0].books.len(), 1, "the wish only");
}

#[tokio::test]
async fn without_a_store_or_a_wish_nothing_is_swept() {
    let world = World::new("watchshop-e", 499).await;
    assert!(!sweep_price_watch(&world.state).await.unwrap());
    let work = world.listed("E1", "Ann").await;
    let (_, identity) = world.patron("Reader").await;
    world.wish(Some(identity), "E1", &work).await;
    assert!(sweep_price_watch(&world.state).await.unwrap());
    *world.state.sources.write().await = SourceRegistry::new();
    assert!(!sweep_price_watch(&world.state).await.unwrap());
}

/// The Wishlist shows a sale the patron was told of long ago.
#[tokio::test]
async fn the_wishlist_shows_the_books_on_sale() {
    let world = World::new("watchshop-f", 499).await;
    let (_, identity) = world.patron("Reader").await;
    let mut wishes = Vec::new();
    for product in ["F1", "F2"] {
        let work = world.listed(product, "Ann").await;
        world.wish(Some(identity), product, &work).await;
    }
    world.priced("F1", 499).await;
    wishes.extend(world.library.list_wishlist(Some(identity)).await.unwrap());
    let sales = wish_sales(&world.state, &world.library, &wishes, &[])
        .await
        .unwrap();
    assert_eq!(sales.len(), 1);
    let (uuid, sale) = sales.first_key_value().unwrap();
    let wish = wishes.iter().find(|wish| wish.uuid == *uuid).unwrap();
    assert_eq!(wish.title, "Book F1");
    assert_eq!(sale.store, "Watchshop-f");
    assert_eq!(
        (sale.price_cents, sale.price_label.as_str()),
        (499, "$4.99")
    );
    assert_eq!(sale.usual_label.as_deref(), Some("$14.99"));
    assert!(world.asked.lock().unwrap().is_empty(), "no store is asked");
}

/// A watched book and a price of it, for the notices' words.
fn book(work: &str) -> Book {
    Book {
        from: Watched::Wish,
        work_id: work.into(),
        title: format!("Book {work}"),
        card: PricedCard {
            key: work.into(),
            work: None,
            query: PurchaseHintsQuery::default(),
            since: Utc::now(),
            target: None,
        },
    }
}

/// The product `id` at Audible.
fn product(id: &str) -> ListedProduct {
    ListedProduct::new("audible-key", "us", id)
}

/// A price of `cents` at Audible, usually $14.99.
fn price(cents: i64) -> PriceDrop {
    PriceDrop {
        source: "audible".into(),
        product: product("p"),
        url: None,
        reason: if cents == 0 {
            DropReason::Free
        } else {
            DropReason::Lower
        },
        price_cents: cents,
        currency: "USD".into(),
        price_label: format!("{cents} cents"),
        usual_label: Some("$14.99".into()),
        began_at: Utc::now() - chrono::Duration::days(1),
        ends_at: DateTime::from_timestamp(1_800_000_000, 0),
    }
}

#[test]
fn many_books_at_once_make_one_notice() {
    let books: Vec<Book> = (0..12).map(|n| book(&format!("w{n}"))).collect();
    let found: Vec<News<'_>> = books
        .iter()
        .map(|book| News {
            book,
            price: price(0),
        })
        .collect();
    let one = wish_notices(&found[..1], 7);
    assert_eq!(one[0].0.title, "Free now: Book w0");
    assert_eq!(
        one[0].0.text,
        "Free at Audible, usually $14.99. The sale ends on January 15 at 08:00 UTC."
    );
    assert_eq!(one[0].0.link_path.as_deref(), Some("/books/w0"));
    assert_eq!(wish_notices(&found[..5], 7).len(), 5);
    let all = wish_notices(&found, 7);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].0.title, "12 books on your wishlist are on sale");
    assert!(all[0]
        .0
        .text
        .starts_with("Book w0: Free at Audible, usually $14.99\n"));
    assert!(all[0].0.text.ends_with("\nand 2 more"));
    assert_eq!(all[0].1.len(), 12, "the counted ones too");
    assert!(wish_notices(&[], 7).is_empty());
    let lots: Vec<News<'_>> = found.iter().cycle().take(81).cloned().collect();
    let split = wish_notices(&lots, 7);
    let told: Vec<usize> = split.iter().map(|(_, told, _)| told.len()).collect();
    assert_eq!(told, [30, 30, 21], "no more than one batch takes");
    assert_eq!(split[2].0.title, "21 books on your wishlist are on sale");
    assert_eq!(recommendation_notice(&lots, 7).unwrap().1.len(), 30);
    let recommended = recommendation_notice(&found[..3], 7).unwrap();
    assert_eq!(
        recommended.0.title,
        "3 books recommended to you are on sale"
    );
    assert!(recommendation_notice(&[], 7).is_none());
}

/// What a patron was told of the product `id`: `cents`, `days` ago.
fn alert(id: &str, cents: i64, days: i64, ended: bool) -> PriceAlert {
    let at = Utc::now() - chrono::Duration::days(days);
    PriceAlert {
        product: product(id),
        currency: "USD".into(),
        price_cents: cents,
        target_cents: None,
        alerted_at: at,
        ended_at: ended.then_some(at),
    }
}

/// What a patron was told of `id` because they waited for `target`.
fn awaited(id: &str, cents: i64, target: i64) -> PriceAlert {
    PriceAlert {
        target_cents: Some(target),
        ..alert(id, cents, 1, false)
    }
}

/// A book of the recording that `ids` list, whose first one is at a lower
/// price of `cents`, or at its usual one without.
fn asks(ids: &[&str], cents: Option<i64>) -> CardPrices {
    let first = PricedProduct {
        product: product(ids[0]),
        currency: "USD".into(),
    };
    CardPrices {
        drops: cents
            .map(|cents| bookclerk_discover::CardDrop {
                drop: PriceDrop {
                    product: first.product.clone(),
                    ..price(cents)
                },
                is_news: true,
            })
            .into_iter()
            .collect(),
        lower: cents.map(|_| first.clone()).into_iter().collect(),
        at_usual: cents.is_none().then_some(first).into_iter().collect(),
        listings: ids.iter().map(|id| product(id)).collect(),
    }
}

/// [`asks`] for a book the patron waits for at `target`, which it meets.
fn meets(ids: &[&str], cents: i64) -> CardPrices {
    let mut prices = asks(ids, Some(cents));
    prices.drops[0].drop.reason = DropReason::Target;
    prices
}

/// A book the patron waits for at `target` cents.
fn waiting(target: i64) -> Book {
    let mut book = book("w");
    book.card.target = Some(TargetPrice {
        price_cents: target,
        currency: "USD".into(),
    });
    book
}

/// The products told of, each with its price and the one waited for, and
/// the products whose sale is over, for a patron who was told `alerts`.
type Judged = (Vec<(String, i64, Option<i64>)>, Vec<String>);

/// What [`news`] makes of `books`.
fn judged(books: Vec<(Book, CardPrices)>, alerts: &[PriceAlert]) -> Judged {
    let (books, prices): (Vec<Book>, Vec<CardPrices>) = books.into_iter().unzip();
    let (news, over) = news(&books, prices, alerts, Utc::now());
    let told = news.iter().map(News::told);
    (
        told.map(|t| (t.product.product_id, t.price_cents, t.target_cents))
            .collect(),
        over.into_iter().map(|o| o.product.product_id).collect(),
    )
}

/// [`judged`], when the patron has one book: whether it is told.
fn is_told(book: Book, prices: CardPrices, alerts: &[PriceAlert]) -> bool {
    !judged(vec![(book, prices)], alerts).0.is_empty()
}

#[test]
fn a_sale_is_news_once() {
    let told = |alerts: &[PriceAlert]| is_told(book("w"), asks(&["p"], Some(400)), alerts);
    assert!(told(&[]));
    assert!(!told(&[alert("p", 400, 1, false)]));
    assert!(told(&[alert("p", 401, 1, false)]), "lower still");
    // A sale that ended is news again after a week.
    assert!(!told(&[alert("p", 400, 6, true)]));
    assert!(told(&[alert("p", 400, 7, true)]));
    // Unless it is another store's, which began before that one ended.
    let mut other = alert("q", 400, 8, true);
    other.ended_at = Some(Utc::now());
    let both = asks(&["p", "q"], Some(400));
    assert!(!is_told(book("w"), both, &[other]), "it ran all along");
    // One nobody saw end is, after a month, when another price began since.
    assert!(!told(&[alert("p", 299, 29, false)]));
    assert!(told(&[alert("p", 299, 30, false)]));
    let mut same = asks(&["p"], Some(400));
    same.drops[0].drop.began_at = Utc::now() - chrono::Duration::days(40);
    let goes_on = is_told(book("w"), same, &[alert("p", 400, 31, false)]);
    assert!(!goes_on, "the sale they were told of");
    let mut euros = alert("p", 400, 1, false);
    euros.currency = "EUR".into();
    assert!(told(&[euros]), "another currency says nothing");
}

/// What was told of one listing counts for every other of the recording, so
/// the next shop with the same price is no news.
#[test]
fn a_recording_is_told_once_whichever_store_has_the_sale() {
    let told = |alerts: &[PriceAlert]| is_told(book("w"), asks(&["p", "q"], Some(400)), alerts);
    assert!(!told(&[alert("q", 400, 1, false)]));
    assert!(told(&[alert("q", 500, 1, false)]));
    assert!(
        told(&[alert("other", 100, 1, false)]),
        "another recording hides no sale"
    );
    // The newest of several is not what counts: any that says it is enough.
    let both = [alert("p", 400, 3, false), alert("q", 900, 1, false)];
    assert!(!told(&both));
}

/// Two wishes of one patron for one recording make one notice, and nothing
/// about it is told again the next day.
#[test]
fn wishes_for_one_recording_are_told_once() {
    let two = || {
        vec![
            (book("w"), asks(&["p", "q"], Some(499))),
            (waiting(500), meets(&["p", "q"], 499)),
            (waiting(600), meets(&["q", "p"], 499)),
        ]
    };
    let (told, _) = judged(two(), &[]);
    assert_eq!(told, [("q".to_owned(), 499, Some(600))]);
    let after = judged(two(), &[awaited("q", 499, 600)]);
    assert_eq!(after, (vec![], vec![]));
    // The lowest price goes first.
    let lowest = vec![
        (book("w"), asks(&["p", "q"], Some(500))),
        (book("w"), asks(&["q", "p"], Some(400))),
    ];
    assert_eq!(judged(lowest, &[]).0, [("q".to_owned(), 400, None)]);
    // Two recordings of a work are two, in the order of the books.
    let recordings = || {
        vec![
            (book("w"), asks(&["drama"], Some(899))),
            (book("w"), asks(&["plain"], Some(299))),
        ]
    };
    let told: Vec<i64> = judged(recordings(), &[]).0.iter().map(|t| t.1).collect();
    assert_eq!(told, [899, 299]);
    let both = [alert("plain", 299, 1, false), alert("drama", 899, 1, false)];
    assert!(judged(recordings(), &both).0.is_empty());
}

#[test]
fn a_price_waited_for_is_told_once() {
    let told = |alerts: &[PriceAlert]| is_told(waiting(800), meets(&["p"], 700), alerts);
    assert!(told(&[]));
    assert!(told(&[alert("p", 299, 1, false)]), "told of a sale before");
    assert!(!told(&[awaited("p", 700, 800)]));
    assert!(!told(&[awaited("p", 700, 900)]), "the target was changed");
    assert!(
        told(&[awaited("p", 499, 500)]),
        "they waited for less than this then"
    );
}

/// The stores can take minutes to answer.
#[tokio::test]
async fn a_patron_who_may_see_no_prices_since_the_stores_were_asked_is_told_none() {
    let world = World::new("watchshop-revoked", 499).await;
    let work = world.listed("R1", "Ann").await;
    let (revoked, first) = world.patron("Revoked").await;
    let (reader, second) = world.patron("Reader").await;
    for identity in [first, second] {
        world.wish(Some(identity), "R1", &work).await;
    }
    *world.revokes.lock().unwrap() = Some((world.library.clone(), revoked));
    assert!(world.told(revoked).await.is_empty());
    assert_eq!(titles(&world.told(reader).await), ["On sale: Book R1"]);
}

/// As when the store was down while the wish was made.
#[tokio::test]
async fn a_product_a_wish_names_is_listed_when_its_store_answers() {
    let world = World::new("watchshop-unlisted", 499).await;
    let work = world.listed("U1", "Ann").await;
    let (reader, identity) = world.patron("Reader").await;
    world.wish(Some(identity), "U2", &work).await;
    let named = [ListedProduct::new(world.shop, "us", "U2")];
    let listed = async || {
        world
            .library
            .listing_expressions(&named)
            .await
            .unwrap()
            .len()
    };
    assert_eq!(listed().await, 0);
    world.told(reader).await;
    assert_eq!(listed().await, 1);
}

#[test]
fn a_sale_is_over_when_its_own_store_asks_the_usual_price() {
    let over = |books, alerts: &[PriceAlert]| judged(books, alerts).1;
    let usual = |id: &str| (book("w"), asks(&[id], None));
    let last = [alert("p", 400, 1, false)];
    assert_eq!(over(vec![usual("p")], &last), ["p"]);
    assert!(over(vec![usual("q")], &last).is_empty(), "another listing");
    let ended = [alert("p", 400, 1, true)];
    assert!(over(vec![usual("p")], &ended).is_empty(), "already");
    // It is a sale still for the wish that waits for more.
    let one_waits = vec![usual("p"), (waiting(500), meets(&["p"], 400))];
    assert!(over(one_waits, &last).is_empty());
}
