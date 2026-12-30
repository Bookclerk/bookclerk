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

    async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        let Some(product) = opts.product_id.clone() else {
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
        let files = tempfile::tempdir().unwrap();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let mut registry = SourceRegistry::new();
        registry.register(Arc::new(Shop {
            id: shop,
            asked: asked.clone(),
            cents,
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
    assert!(alerts.values().all(|alert| alert.ended_at.is_some()));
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
    world
        .library
        .set_wish_target_price(
            &wish.uuid,
            Some(&TargetPrice {
                price_cents: 1_500,
                currency: "USD".into(),
            }),
        )
        .await
        .unwrap();
    let told = world.told(patron).await;
    assert_eq!(titles(&told), ["At your price: Book C1"]);
    assert_eq!(told[0].1, "$14.99 at Watchshop-c.");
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
        key: work.into(),
        card: PricedCard {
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
    assert_eq!(told, [40, 40, 1], "no more than one batch takes");
    assert_eq!(split[2].0.title, "On sale: Book w8");
    assert_eq!(recommendation_notice(&lots, 7).unwrap().1.len(), 40);
    let recommended = recommendation_notice(&found[..3], 7).unwrap();
    assert_eq!(
        recommended.0.title,
        "3 books recommended to you are on sale"
    );
    assert!(recommendation_notice(&[], 7).is_none());
}

#[test]
fn two_recordings_of_a_work_make_one_news() {
    let books = [book("w"), book("w")];
    let drops = |cents: &[i64], at_usual: bool| CardPrices {
        drops: cents
            .iter()
            .map(|cents| bookclerk_discover::CardDrop {
                drop: price(*cents),
                is_news: true,
            })
            .collect(),
        at_usual: at_usual
            .then(|| UsualPrice {
                plugin_key: "audible-key".into(),
                currency: "USD".into(),
            })
            .into_iter()
            .collect(),
    };
    let now = Utc::now();
    let key = ("w".to_owned(), "USD".to_owned());
    let told = |cents, days, ended: bool| {
        let at = now - chrono::Duration::days(days);
        HashMap::from([(
            key.clone(),
            PriceAlert {
                plugin_key: "audible-key".into(),
                price_cents: cents,
                alerted_at: at,
                ended_at: ended.then_some(at),
            },
        )])
    };
    let read = |prices: Vec<CardPrices>, alerts: &HashMap<_, _>| {
        let (news, over) = news(&books, prices, alerts, now);
        let cents: Vec<i64> = news.iter().map(|n| n.price.price_cents).collect();
        (cents, over)
    };
    let both = || vec![drops(&[500], false), drops(&[400], false)];
    assert_eq!(read(both(), &HashMap::new()), (vec![400], vec![]));
    assert_eq!(read(both(), &told(400, 1, false)), (vec![], vec![]));
    assert_eq!(read(both(), &told(401, 1, false)), (vec![400], vec![]));
    // A sale that ended is news again after a week.
    assert_eq!(read(both(), &told(400, 6, true)), (vec![], vec![]));
    assert_eq!(read(both(), &told(400, 7, true)), (vec![400], vec![]));
    // One recording at its usual price does not end the other's sale.
    let one = || vec![drops(&[], true), drops(&[400], false)];
    assert_eq!(read(one(), &told(400, 1, false)), (vec![], vec![]));
    let none = || vec![drops(&[], true), drops(&[], true)];
    assert_eq!(
        read(none(), &told(400, 1, false)),
        (
            vec![],
            vec![EndedPrice {
                work_id: "w".into(),
                currency: "USD".into(),
                plugin_key: "audible-key".into(),
            }]
        )
    );
    // Another store's usual price ends nothing: this node may not have the
    // store that has the sale.
    let mut elsewhere = told(400, 1, false);
    elsewhere.get_mut(&key).unwrap().plugin_key = "libro-key".into();
    assert_eq!(read(none(), &elsewhere), (vec![], vec![]));
    assert_eq!(read(none(), &told(400, 1, true)), (vec![], vec![]));
}
