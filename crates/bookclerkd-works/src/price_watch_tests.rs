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
}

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

    async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        let named = opts.product_id.clone();
        let Some(product) = named.or(self.finds.map(str::to_owned)) else {
            return Ok(None);
        };
        self.asked.lock().unwrap().push(product.clone());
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
    /// The daemon's files, removed with it.
    _files: tempfile::TempDir,
}

impl World {
    /// A library whose store `shop` asks `cents` for everything.
    async fn new(shop: &'static str, cents: i64) -> Self {
        Self::finding(shop, cents, None).await
    }

    /// [`Self::new`], whose store names `finds` for a book it is asked about
    /// without a product.
    async fn finding(shop: &'static str, cents: i64, finds: Option<&'static str>) -> Self {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let mut registry = SourceRegistry::new();
        registry.register(Arc::new(Shop {
            id: shop,
            asked: asked.clone(),
            cents,
            finds,
        }));
        *state.sources.write().await = registry;
        Self {
            state,
            library,
            shop,
            asked,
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
    let alerts = world.library.price_alerts(patron, &[work]).await.unwrap();
    assert_eq!(alerts.len(), 1);
    assert!(alerts
        .values()
        .flatten()
        .all(|alert| alert.ended_at.is_some()));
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
    set_member_control_overrides(
        &world.library,
        readers[1],
        ControlOverrides {
            see_prices: Some(false),
            ..ControlOverrides::default()
        },
    )
    .await
    .unwrap();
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
#[tokio::test]
async fn a_book_a_store_began_to_sell_is_told() {
    let world = World::finding("watchshop-h", 499, Some("H1")).await;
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
    let told = world.told(patron).await;
    assert_eq!(titles(&told), ["At your price: Book H1"]);
    assert_eq!(*world.asked.lock().unwrap(), ["H1"]);
    // The Wishlist shows it too.
    let wishes = world.library.list_wishlist(Some(identity)).await.unwrap();
    let sales = wish_sales(&world.state, &world.library, &wishes, &[])
        .await
        .unwrap();
    assert_eq!(sales[&wish.uuid].price_cents, 499);
}

/// Two wishes for one recording wait for one price, so neither is told
/// because the other was.
#[test]
fn wishes_for_one_recording_share_the_price_waited_for() {
    let waiting = |edition, price_cents, currency: &str| {
        let mut book = recording(edition);
        let currency = currency.into();
        book.card.target = Some(TargetPrice {
            price_cents,
            currency,
        });
        book
    };
    let mut books = [
        waiting(None, 500, "USD"),
        waiting(None, 600, "USD"),
        waiting(None, 900, "EUR"),
        waiting(Some("drama"), 700, "USD"),
        recording(None),
    ];
    share_targets(&mut books);
    let cents: Vec<Option<i64>> = books
        .iter()
        .map(|book| book.card.target.as_ref().map(|t| t.price_cents))
        .collect();
    assert_eq!(cents, [Some(600), Some(600), Some(900), Some(700), None]);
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
        edition_id: None,
        title: format!("Book {work}"),
        card: PricedCard {
            key: work.into(),
            query: PurchaseHintsQuery::default(),
            since: Utc::now(),
            target: None,
        },
    }
}

/// A price of `cents` at Audible, usually $14.99.
fn price(cents: i64) -> PriceDrop {
    PriceDrop {
        source: "audible".into(),
        plugin_key: "audible-key".into(),
        product_id: "p".into(),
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

/// What a patron was told of the work `w`: `cents` at Audible, `days` ago.
fn alert(edition: Option<&str>, cents: i64, days: i64, ended: bool) -> PriceAlert {
    let at = Utc::now() - chrono::Duration::days(days);
    PriceAlert {
        edition_id: edition.map(str::to_owned),
        plugin_key: "audible-key".into(),
        price_cents: cents,
        target_cents: None,
        alerted_at: at,
        ended_at: ended.then_some(at),
    }
}

/// The work `w` watched in the recording `edition`.
fn recording(edition: Option<&str>) -> Book {
    Book {
        edition_id: edition.map(str::to_owned),
        ..book("w")
    }
}

/// Prices of a book: those at Audible that are lower, with whether each is
/// news, or its usual one there.
fn prices(drops: &[(i64, bool)], at_usual: bool) -> CardPrices {
    CardPrices {
        drops: drops
            .iter()
            .map(|(cents, is_news)| bookclerk_discover::CardDrop {
                drop: price(*cents),
                is_news: *is_news,
            })
            .collect(),
        at_usual: at_usual
            .then(|| UsualPrice {
                plugin_key: "audible-key".into(),
                currency: "USD".into(),
            })
            .into_iter()
            .collect(),
    }
}

/// The prices told of `books`, and the recordings whose sale is over, for a
/// patron who was told `alerts` of the work `w` before.
fn judged(
    books: &[Book],
    prices: Vec<CardPrices>,
    alerts: Vec<PriceAlert>,
) -> (Vec<i64>, Vec<Option<String>>) {
    let alerts = HashMap::from([(("w".to_owned(), "USD".to_owned()), alerts)]);
    let (news, over) = news(books, prices, &alerts, Utc::now());
    (
        news.iter().map(|n| n.price.price_cents).collect(),
        over.into_iter().map(|ended| ended.edition_id).collect(),
    )
}

#[test]
fn a_sale_is_news_once() {
    let books = [book("w"), book("w")];
    let both = || vec![prices(&[(500, true)], false), prices(&[(400, true)], false)];
    let told = |alerts| judged(&books, both(), alerts).0;
    assert_eq!(told(vec![]), [400], "one book, at its lowest price");
    assert!(told(vec![alert(None, 400, 1, false)]).is_empty());
    assert_eq!(told(vec![alert(None, 401, 1, false)]), [400]);
    // A sale that ended is news again after a week.
    assert!(told(vec![alert(None, 400, 6, true)]).is_empty());
    assert_eq!(told(vec![alert(None, 400, 7, true)]), [400]);
    // One nobody saw end is, after a month, when another price began since.
    assert!(told(vec![alert(None, 299, 29, false)]).is_empty());
    assert_eq!(told(vec![alert(None, 299, 30, false)]), [400]);
    let mut same = both();
    for prices in &mut same {
        prices.drops[0].drop.began_at = Utc::now() - chrono::Duration::days(40);
    }
    let told = judged(&books, same, vec![alert(None, 400, 31, false)]);
    assert!(told.0.is_empty(), "the sale they were told of goes on");
}

#[test]
fn a_sale_is_over_when_its_own_store_asks_the_usual_price() {
    let two = [book("w"), book("w")];
    let one_on_sale = vec![prices(&[], true), prices(&[(400, true)], false)];
    let last = vec![alert(None, 400, 1, false)];
    assert!(judged(&two, one_on_sale, last).1.is_empty());
    let one = [book("w")];
    let over = |last| judged(&one, vec![prices(&[], true)], vec![last]).1;
    assert_eq!(over(alert(None, 400, 1, false)), [None]);
    assert!(over(alert(None, 400, 1, true)).is_empty(), "already");
    // Another store's usual price ends nothing: this node may not have the
    // store that has the sale.
    let elsewhere = PriceAlert {
        plugin_key: "libro-key".into(),
        ..alert(None, 400, 1, false)
    };
    assert!(over(elsewhere).is_empty());
}

/// A cheap recording the patron knows the price of hides no sale of another
/// one, and each keeps what was told of it.
#[test]
fn each_recording_of_a_work_has_its_own_news() {
    let books = [recording(Some("plain")), recording(Some("drama"))];
    let seen = || {
        vec![
            prices(&[(500, false)], false),
            prices(&[(800, true)], false),
        ]
    };
    assert_eq!(judged(&books, seen(), vec![]).0, [800]);
    let cheap = || vec![alert(Some("plain"), 500, 1, false)];
    assert_eq!(judged(&books, seen(), cheap()).0, [800]);
    let both = || {
        let mut told = cheap();
        told.push(alert(Some("drama"), 800, 1, false));
        told
    };
    assert!(judged(&books, seen(), both()).0.is_empty());
    let one_over = vec![prices(&[], true), prices(&[(800, true)], false)];
    assert_eq!(
        judged(&books, one_over, both()),
        (vec![], vec![Some("plain".into())])
    );
    // Told before the recording was known: not told again.
    let early = vec![alert(None, 800, 1, false)];
    assert!(judged(&books[1..], seen().split_off(1), early).0.is_empty());
    // A book watched in any recording goes by the last one told, and ends
    // no other recording's sale.
    let any = [recording(None)];
    let told = judged(&any, vec![prices(&[(800, true)], false)], both()).0;
    assert!(told.is_empty());
    assert!(judged(&any, vec![prices(&[], true)], both()).1.is_empty());
}
